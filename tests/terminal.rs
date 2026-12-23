//! lsmd in a terminal, end to end: it runs in a pseudo-terminal that answers
//! its questions as Kitty, iTerm2, a Sixel terminal or a plain one would.
//! The pictures it sends are decoded and looked at, and it's quiet when
//! there's nothing to draw.
#![cfg(unix)]

use base64::Engine;
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const COLS: u16 = 80;
const ROWS: u16 = 24;
/// A cell, in pixels.
const CELL: (u32, u32) = (10, 20);
/// How long to wait for lsmd to do something.
const PATIENCE: Duration = Duration::from_secs(15);

/// What the terminal says it can do.
#[derive(Clone, Copy, Default)]
struct Says {
    kitty: bool,
    sixel: bool,
    /// Its cell's size, when asked.
    cell: bool,
}

struct Terminal {
    child: Child,
    keys: File,
    /// Everything lsmd has written.
    out: Arc<Mutex<Vec<u8>>>,
    dir: PathBuf,
}

impl Terminal {
    /// Opens a document showing `picture` in a terminal that `says` what it
    /// can do, with `env` to say which it is.
    fn open(name: &str, says: Says, env: &[(&str, &str)], picture: &RgbaImage) -> Terminal {
        let dir = std::env::temp_dir().join(format!("lsmd-pty-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        picture.save(dir.join("p.png")).unwrap();
        let after: String = (0..60).map(|n| format!("\n\nafter {n}")).collect();
        std::fs::write(
            dir.join("a.md"),
            format!("before\n\n![the words](p.png){after}\n"),
        )
        .unwrap();

        let (mut master, mut slave) = (0, 0);
        let mut size = libc::winsize {
            ws_row: ROWS,
            ws_col: COLS,
            ws_xpixel: COLS * CELL.0 as u16,
            ws_ypixel: ROWS * CELL.1 as u16,
        };
        // SAFETY: the pointers are to live variables, or null where allowed.
        let made = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        assert_eq!(made, 0, "openpty: {}", std::io::Error::last_os_error());
        // SAFETY: openpty has just made both, and nothing else has them.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };

        // Not for the other tests' lsmds, started at the same time.
        for fd in [&master, &slave] {
            // SAFETY: it's open, and this only sets a flag.
            unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        }

        let mut command = Command::new(env!("CARGO_BIN_EXE_lsmd"));
        command
            .arg(dir.join("a.md"))
            // Nothing of the terminal or settings the tests are run with.
            .env_clear()
            .env("HOME", &dir)
            .env("XDG_CONFIG_HOME", &dir)
            .env("TERM", "xterm-256color")
            .envs(env.iter().copied())
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave));
        // SAFETY: both calls are allowed between fork and exec.
        unsafe {
            command.pre_exec(|| {
                // Its own terminal, for /dev/tty.
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().unwrap();
        // The slave's copies go with it, so reading ends when lsmd does.
        drop(command);

        let keys = File::from(master);
        let out = Arc::new(Mutex::new(Vec::new()));
        let (mut from, mut to) = (keys.try_clone().unwrap(), keys.try_clone().unwrap());
        let written = out.clone();
        std::thread::spawn(move || {
            let mut answered = 0;
            let mut bytes = [0; 65536];
            while let Ok(n @ 1..) = from.read(&mut bytes) {
                let mut out = written.lock().unwrap();
                out.extend(&bytes[..n]);
                let (answers, end) = answer(&out, answered, says);
                answered = end;
                drop(out);
                if to.write_all(answers.as_bytes()).is_err() {
                    break;
                }
            }
        });
        Terminal {
            child,
            keys,
            out,
            dir,
        }
    }

    fn mark(&self) -> usize {
        self.out.lock().unwrap().len()
    }

    /// What `find` makes of the output since `from`, once it's something.
    fn wait<T>(&self, from: usize, what: &str, find: impl Fn(&[u8]) -> Option<T>) -> T {
        let start = Instant::now();
        loop {
            let out = self.out.lock().unwrap()[from..].to_vec();
            if let Some(found) = find(&out) {
                return found;
            }
            if start.elapsed() > PATIENCE {
                let end = &out[out.len().saturating_sub(600)..];
                panic!("no {what}; it ended {:?}", String::from_utf8_lossy(end));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Everything written since `from`, once it's gone quiet.
    fn settled(&self, from: usize) -> Vec<u8> {
        let start = Instant::now();
        let mut len = self.mark();
        loop {
            std::thread::sleep(Duration::from_millis(400));
            let now = self.mark();
            if now == len {
                return self.out.lock().unwrap()[from..].to_vec();
            }
            assert!(start.elapsed() < PATIENCE, "still drawing");
            len = now;
        }
    }

    fn press(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The terminal's answers to the questions in `out` from `from` on, and how
/// far they've been answered.
fn answer(out: &[u8], from: usize, says: Says) -> (String, usize) {
    let questions: [(&[u8], &str); 5] = [
        (
            b"\x1b_Gi=31,",
            if says.kitty {
                "\x1b_Gi=31;OK\x1b\\"
            } else {
                ""
            },
        ),
        (
            b"\x1b[c",
            if says.sixel {
                "\x1b[?62;4c"
            } else {
                "\x1b[?62c"
            },
        ),
        (b"\x1b[16t", if says.cell { "\x1b[6;20;10t" } else { "" }),
        (b"\x1b[6n", "\x1b[1;1R"),
        (b"\x1b[5n", "\x1b[0n"),
    ];
    let mut answers = String::new();
    let mut at = from;
    let mut end = from;
    while at < out.len() {
        match questions.iter().find(|(q, _)| out[at..].starts_with(q)) {
            Some((q, a)) => {
                answers.push_str(a);
                at += q.len();
                end = at;
            }
            None => at += 1,
        }
    }
    // One may have been cut short by the end: look at it again.
    (answers, end.max(out.len().saturating_sub(8)))
}

/// The bodies of the escapes that start with `start` and end with `end`.
fn escapes<'a>(out: &'a [u8], start: &[u8], end: &[u8]) -> Vec<&'a [u8]> {
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let mut found = Vec::new();
    let mut rest = out;
    while let Some(i) = find(rest, start) {
        let body = &rest[i + start.len()..];
        let Some(n) = find(body, end) else { break };
        found.push(&body[..n]);
        rest = &body[n + end.len()..];
    }
    found
}

fn decoded(base64: &[u8]) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(base64)
        .unwrap()
}

/// Kitty's picture: what the first piece says of it, and it.
fn kitty(out: &[u8]) -> Option<(String, DynamicImage)> {
    let mut said = String::new();
    let mut data = Vec::new();
    for piece in escapes(out, b"\x1b_G", b"\x1b\\") {
        let piece = std::str::from_utf8(piece).unwrap();
        let (says, body) = piece.split_once(';').unwrap_or((piece, ""));
        if says.contains("a=q") || says.contains("a=d") {
            continue;
        }
        if said.is_empty() {
            said = says.to_string();
        }
        data.extend(body.as_bytes());
        if says.ends_with("m=0") {
            return Some((said, image::load_from_memory(&decoded(&data)).unwrap()));
        }
    }
    None
}

/// iTerm2's pictures: what each says of itself, and it.
fn iterm(out: &[u8]) -> Vec<(String, DynamicImage)> {
    escapes(out, b"\x1b]1337;File=", b"\x07")
        .into_iter()
        .map(|body| {
            let colon = body.iter().position(|&b| b == b':').unwrap();
            let bytes = decoded(&body[colon + 1..]);
            let says = String::from_utf8(body[..colon].to_vec()).unwrap();
            assert!(says.contains(&format!("size={};", bytes.len())), "{says}");
            (says, image::load_from_memory(&bytes).unwrap())
        })
        .collect()
}

/// The last Sixel picture, as drawn: only what it has pixels for.
fn sixel(out: &[u8]) -> Option<RgbaImage> {
    let body = *escapes(out, b"\x1bP", b"\x1b\\").last()?;
    let body = &body[body.iter().position(|&b| b == b'q')? + 1..];
    let mut colors = std::collections::HashMap::new();
    let mut color = Rgba([0; 4]);
    let mut pixels = Vec::new();
    let (mut x, mut band, mut times) = (0u32, 0u32, 1u32);
    let mut i = 0;
    while i < body.len() {
        let c = body[i];
        i += 1;
        let mut numbers = || {
            let from = i;
            while i < body.len() && (body[i].is_ascii_digit() || body[i] == b';') {
                i += 1;
            }
            std::str::from_utf8(&body[from..i])
                .unwrap()
                .split(';')
                .map(|n| n.parse().unwrap_or(0))
                .collect::<Vec<u32>>()
        };
        match c {
            b'"' => {
                numbers();
            }
            b'#' => {
                let n = numbers();
                if let [id, 2, r, g, b] = n[..] {
                    let part = |p: u32| (p * 255 / 100) as u8;
                    colors.insert(id, Rgba([part(r), part(g), part(b), 255]));
                }
                color = colors.get(&n[0]).copied().unwrap_or(color);
            }
            b'!' => times = numbers()[0],
            b'$' => x = 0,
            b'-' => (x, band) = (0, band + 1),
            b'?'..=b'~' => {
                for bit in (0..6).filter(|bit| (c - b'?') >> bit & 1 == 1) {
                    pixels.extend((x..x + times).map(|x| (x, band * 6 + bit, color)));
                }
                x += times;
                times = 1;
            }
            _ => {}
        }
    }
    let w = pixels.iter().map(|p| p.0).max()? + 1;
    let h = pixels.iter().map(|p| p.1).max()? + 1;
    let mut picture = RgbaImage::new(w, h);
    for (x, y, color) in pixels {
        picture.put_pixel(x, y, color);
    }
    Some(picture)
}

const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
const GREEN: Rgba<u8> = Rgba([0, 255, 0, 255]);
const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);

/// 10 columns by 5 rows, a colour in each quarter: any way it could be
/// turned round, stretched or cut would show.
fn quarters() -> RgbaImage {
    RgbaImage::from_fn(100, 100, |x, y| match (x < 50, y < 50) {
        (true, true) => RED,
        (false, true) => GREEN,
        (true, false) => BLUE,
        (false, false) => WHITE,
    })
}

#[track_caller]
fn assert_near(got: Rgba<u8>, want: Rgba<u8>, at: &str) {
    let near = (0..3).all(|i| got[i].abs_diff(want[i]) < 16);
    assert!(near, "{at}: {got:?}, not {want:?}");
}

#[track_caller]
fn assert_quarters(picture: &impl GenericImageView<Pixel = Rgba<u8>>) {
    assert_eq!(picture.dimensions(), (100, 100));
    for (x, y, want) in [
        (5, 5, RED),
        (94, 5, GREEN),
        (5, 94, BLUE),
        (94, 94, WHITE),
        // Either side of the middle.
        (45, 45, RED),
        (54, 54, WHITE),
    ] {
        assert_near(picture.get_pixel(x, y), want, &format!("({x}, {y})"));
    }
}

/// How often `what` is in the output.
fn count(out: &[u8], what: &str) -> usize {
    String::from_utf8_lossy(out).matches(what).count()
}

const KITTY: Says = Says {
    kitty: true,
    sixel: false,
    cell: true,
};
const SIXEL: Says = Says {
    kitty: false,
    sixel: true,
    cell: true,
};

#[test]
fn kitty_is_sent_a_picture_once_and_places_it() {
    let mut term = Terminal::open("kitty", KITTY, &[("TERM", "xterm-kitty")], &quarters());
    let (says, picture) = term.wait(0, "picture", kitty);
    for part in ["a=T", "U=1", "f=100", "c=10", "r=5", "q=2"] {
        assert!(says.split(',').any(|p| p == part), "{part} in {says}");
    }
    assert_quarters(&picture.to_rgba8());
    // A placeholder in each cell it covers.
    let out = term.settled(0);
    assert_eq!(count(&out, "\u{10EEEE}") % 50, 0);
    assert!(count(&out, "\u{10EEEE}") >= 50);

    // Scrolled, it's placed again but not sent again.
    let from = term.mark();
    term.press("j");
    term.wait(from, "move", |out| {
        (count(out, "\u{10EEEE}") > 0).then_some(())
    });
    assert!(kitty(&term.settled(from)).is_none());
}

#[test]
fn iterm2_is_sent_a_picture_a_row() {
    // It says it can do Sixel too, and its own is better.
    let env = [("TERM_PROGRAM", "iTerm.app")];
    let term = Terminal::open("iterm", SIXEL, &env, &quarters());
    let rows = term.wait(0, "picture", |out| {
        let rows = iterm(out);
        (rows.len() >= 5).then_some(rows)
    });
    let mut whole = RgbaImage::new(100, 100);
    for (i, (says, row)) in rows[..5].iter().enumerate() {
        assert!(says.contains("inline=1"), "{says}");
        assert!(says.contains("width=100px;height=20px"), "{says}");
        assert_eq!(row.dimensions(), (100, 20));
        image::imageops::replace(&mut whole, &row.to_rgba8(), 0, i as i64 * 20);
    }
    assert_quarters(&whole);
    assert!(sixel(&term.settled(0)).is_none());
}

#[test]
fn newer_iterm2_is_sent_kittys() {
    let says = Says {
        kitty: true,
        ..SIXEL
    };
    let env = [("TERM_PROGRAM", "iTerm.app")];
    let term = Terminal::open("iterm-kitty", says, &env, &quarters());
    let (_, picture) = term.wait(0, "picture", kitty);
    assert_quarters(&picture.to_rgba8());
    assert!(iterm(&term.settled(0)).is_empty());
}

#[test]
fn sixel_terminals_are_sent_sixel() {
    let term = Terminal::open("sixel", SIXEL, &[], &quarters());
    let picture = term.wait(0, "picture", sixel);
    // Sixels are drawn six rows of pixels at a time: what's left over of
    // its last ones is dropped.
    assert_eq!(picture.width(), 100);
    assert!((95..=100).contains(&picture.height()));
    let mut whole = quarters();
    image::imageops::replace(&mut whole, &picture, 0, 0);
    assert_quarters(&whole);
    assert_near(*picture.get_pixel(5, 90), BLUE, "bottom left");
    assert_near(*picture.get_pixel(94, 90), WHITE, "bottom right");
}

/// A picture taller than the screen, scrolled partly off the top, is cut at
/// both ends: it mustn't run on over what's below, nor show the wrong part.
#[test]
fn sixel_is_cut_to_the_screen() {
    // 40 rows, a band of colour every 10.
    let tall = RgbaImage::from_fn(100, 800, |_, y| {
        [RED, GREEN, BLUE, WHITE][(y / 200) as usize]
    });
    let mut term = Terminal::open("sixel-cut", SIXEL, &[], &tall);
    term.wait(0, "picture", sixel);
    // Two lines a step: four take off the 2 lines above the picture and its
    // first 6 rows, leaving 34 for the 22 between the header and footer.
    for _ in 0..4 {
        term.press("j");
    }
    let picture = sixel(&term.settled(0)).unwrap();
    let room = u32::from(ROWS - 2) * CELL.1;
    assert!(
        (room - 12..=room).contains(&picture.height()),
        "{} pixels high, in room for {room}",
        picture.height()
    );
    // 4 rows of red left, then 10 of green, then blue.
    let at = |row: u32| *picture.get_pixel(50, row * CELL.1 + 10);
    assert_near(at(1), RED, "row 1");
    assert_near(at(6), GREEN, "row 6");
    assert_near(at(12), GREEN, "row 12");
    assert_near(at(16), BLUE, "row 16");
}

/// Without a way to draw it, or to know how big it'd be, the picture's
/// words are shown, and nothing's sent that the terminal would print.
#[test]
fn other_terminals_show_the_words() {
    let unsized_ = Says {
        cell: false,
        ..SIXEL
    };
    for (name, says) in [
        (
            "plain",
            Says {
                sixel: false,
                ..SIXEL
            },
        ),
        ("unsized", unsized_),
    ] {
        let term = Terminal::open(name, says, &[], &quarters());
        term.wait(0, "words", |out| (count(out, "words") > 0).then_some(()));
        let out = term.settled(0);
        assert!(kitty(&out).is_none(), "{name}");
        assert!(iterm(&out).is_empty(), "{name}");
        assert!(sixel(&out).is_none(), "{name}");
    }
}

/// With nothing going on, nothing's written; a change to the file still
/// shows by itself.
#[test]
fn draws_only_when_something_has_changed() {
    let mut term = Terminal::open("idle", KITTY, &[("TERM", "xterm-kitty")], &quarters());
    term.wait(0, "picture", kitty);
    term.settled(0);
    let from = term.mark();
    std::thread::sleep(Duration::from_secs(2));
    // The mouse moving over it is nothing either.
    term.press("\x1b[<35;5;5M\x1b[<35;6;5M");
    std::thread::sleep(Duration::from_millis(500));
    let wrote = term.mark() - from;
    assert_eq!(wrote, 0, "bytes written while idle");

    std::fs::write(term.dir.join("a.md"), "changed on disk\n").unwrap();
    term.wait(from, "new text", |out| {
        // Only the cells that differ are written: a word with none alike.
        (count(out, "disk") > 0).then_some(())
    });
}
