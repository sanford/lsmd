//! The mouse: the wheel scrolls what's under the pointer, clicks choose
//! files and follow links, and dragging over the text, or clicking it two or
//! three times, copies what's selected.

use super::nav::Prompt;
use super::{App, Focus};
use crate::doc::{Side, Unit};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Position;
use std::time::{Duration, Instant};

/// Lines per wheel notch.
const WHEEL: isize = 3;

/// Clicks on the same spot this soon after each other count together.
const AGAIN: Duration = Duration::from_millis(400);

/// The last click on the text: when, where, and how many in a row.
pub(super) struct Click {
    at: Instant,
    spot: (u16, u16),
    count: u8,
}

impl App {
    pub(super) fn mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        let down = match m.kind {
            MouseEventKind::ScrollDown => Some(true),
            MouseEventKind::ScrollUp => Some(false),
            _ => None,
        };
        // A menu takes clicks: on an item, it does it; outside, it closes.
        if let Some(Prompt::Menu(menu)) = &mut self.prompt {
            if m.kind == MouseEventKind::Down(MouseButton::Left) {
                match menu.click(x, y) {
                    super::menu::Outcome::Stay => {}
                    super::menu::Outcome::Close => self.prompt = None,
                    super::menu::Outcome::Choose(action) => {
                        self.prompt = None;
                        self.act(action);
                    }
                }
            }
            return;
        }
        // A popup takes the wheel for its list; clicks outside close it.
        if let Some(Prompt::Pick(picker)) = &mut self.prompt {
            if let Some(down) = down {
                let code = if down { KeyCode::Down } else { KeyCode::Up };
                picker.key(KeyEvent::new(code, KeyModifiers::NONE), false);
            }
            return;
        }
        if self.select_mouse(m) {
            return;
        }
        // The scrollbar and the outline pane take clicks and drags.
        if matches!(
            m.kind,
            MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left)
        ) {
            if let Some(doc) = self.current()
                && doc.scrollbar_jump(x, y)
            {
                return;
            }
            if m.kind == MouseEventKind::Down(MouseButton::Left) && self.outline_click(x, y) {
                return;
            }
        }
        let over_list = self.list_area.contains(Position { x, y });
        match m.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp if over_list => {
                self.select_by(if down == Some(true) { 1 } else { -1 });
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let delta = if down == Some(true) { WHEEL } else { -WHEEL };
                if let Some(doc) = self.current()
                    && let Some(side) = doc.side_at(x, y)
                {
                    doc.scroll_by(delta, side);
                }
            }
            MouseEventKind::Down(MouseButton::Left) if over_list => self.click_list(y),
            _ => {}
        }
    }

    /// Selecting text: dragging over it takes in what's between, two clicks
    /// a word, three a line; letting go copies it. A plain click waits for
    /// the button to come up, in case it's the start of a drag. Returns
    /// whether it took the event.
    fn select_mouse(&mut self, m: MouseEvent) -> bool {
        let (x, y) = (m.column, m.row);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // A click ends a selection made with the keyboard.
                if matches!(self.prompt, Some(Prompt::Select { .. })) {
                    self.prompt = None;
                    self.end_select();
                }
                self.drag_edge = None;
                let count = match &self.click {
                    Some(c) if c.spot == (x, y) && c.at.elapsed() < AGAIN => c.count % 3 + 1,
                    _ => 1,
                };
                self.click = Some(Click {
                    at: Instant::now(),
                    spot: (x, y),
                    count,
                });
                let unit = match count {
                    1 => Unit::Char,
                    2 => Unit::Word,
                    _ => Unit::Line,
                };
                self.current().is_some_and(|d| d.press(x, y, unit))
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some(doc) = self.current().filter(|d| d.pressed()) else {
                    return false;
                };
                doc.drag(x, y);
                let off = doc.drag_scroll(y);
                self.drag_edge = off.then_some((x, y));
                true
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.drag_edge = None;
                let Some(doc) = self.current() else {
                    return false;
                };
                if !doc.release() {
                    return false;
                }
                match doc.selected_text() {
                    Some(text) => self.copy_text(&text),
                    None if self.click.as_ref().is_none_or(|c| c.count == 1) => {
                        self.click_text(x, y);
                    }
                    None => {}
                }
                true
            }
            // No button's down: it came up where the terminal couldn't see.
            MouseEventKind::Moved => {
                self.drag_edge = None;
                if let Some(doc) = self.current() {
                    doc.release();
                }
                true
            }
            _ => false,
        }
    }

    /// While a drag's held past the edge of the text, scrolls on. The
    /// terminal only says when the mouse moves, so this is on a timer. Returns whether it did.
    pub(super) fn drag_on(&mut self) -> bool {
        let Some((x, y)) = self.drag_edge else {
            return false;
        };
        if let Some(doc) = self.current()
            && doc.drag_scroll(y)
        {
            doc.drag(x, y);
            return true;
        }
        self.drag_edge = None;
        false
    }

    /// A click on the document gives its side the keyboard, and follows a
    /// link.
    fn click_text(&mut self, x: u16, y: u16) {
        // First, while the document's still where it was clicked.
        let url = self.current().and_then(|d| d.link_at(x, y));
        if let Some(side) = self.current().and_then(|d| d.side_at(x, y)) {
            if self.split {
                self.source_focus = side == Side::Source;
            }
            if self.focus == Focus::List {
                self.switch_view();
            }
        }
        if let Some(url) = url {
            if self.focus == Focus::List {
                self.reading = self.selected().map(|e| e.path.clone());
                self.focus = Focus::Reader;
            }
            self.follow(&url);
        }
    }

    /// A click on row `y` of the file list selects that row, or if it was
    /// already selected, opens the file or opens or closes the folder.
    fn click_list(&mut self, y: u16) {
        let row = usize::from(y.saturating_sub(self.list_area.y));
        let i = self.list.offset() + row;
        if i >= self.shown.len() || matches!(self.shown[i], super::Shown::Rule(_)) {
            return;
        }
        if self.list.selected() == Some(i) {
            if self.on_up() {
                self.leave_dir();
            } else if self.selected_dir().is_some() {
                self.toggle_dir();
            } else if let Some(e) = self.selected() {
                self.reading = Some(e.path.clone());
                self.focus = Focus::Reader;
                self.history.clear();
            }
        } else {
            self.moved = true;
            self.list.select(Some(i));
            self.focus = Focus::List;
        }
    }
}
