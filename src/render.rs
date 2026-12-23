//! Renders Markdown to styled lines wrapped to a given width.

use crate::highlight::{self, expand_tabs};
use crate::theme::Theme;
use crate::wrap::{self, Join, LinkSpan, Piece, WLine};
use comrak::nodes::AlertType;
use mdplus::{Alert, Align, Block, BlockKind, Definition, FrontMatter, Inline, Item, Picture, Row};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use std::path::Path;

/// One rendered line.
#[derive(Clone, Debug)]
pub struct RLine {
    pub spans: Vec<Span<'static>>,
    /// The 1-based source lines (first, last) of the top-level block this
    /// line was rendered from. `None` for blank lines between blocks.
    pub src: Option<(usize, usize)>,
    /// The 1-based source line this line starts, when it's the first
    /// rendered from it: a paragraph, heading, list item, table row or
    /// line of code. `None` for the rest (wrapped lines, borders, gaps).
    pub line: Option<usize>,
    /// The links on this line, by column. Their ids index [`Rendered::links`].
    pub links: Vec<LinkSpan>,
    /// The columns its text is in, for copying: without quote bars, the
    /// indent of anything but a list item's first line, or code's padding.
    pub text: (usize, usize),
    /// How the text goes on from the line before.
    pub join: Join,
}

/// A rendered document.
pub struct Rendered {
    pub lines: Vec<RLine>,
    pub headings: Vec<Heading>,
    /// Link targets, as written.
    pub links: Vec<String>,
    pub code_blocks: Vec<CodeBlock>,
    /// Pictures to draw over the blank lines left for them.
    pub figures: Vec<Figure>,
    /// Lines of headings to draw at twice the size, over the blank line
    /// below each (see `sizing`).
    pub big: Vec<usize>,
}

/// An image a document shows: its address, the size in pixels its `<img>`
/// tag asked for, and what to show instead if it can't be.
struct Wanted {
    url: String,
    size: (Option<u32>, Option<u32>),
    alt: Vec<Piece>,
}

/// A picture in the document (a diagram or an image), the rendered line it
/// starts on, how far in, and its size in cells.
#[derive(Clone)]
pub struct Figure {
    pub picture: std::sync::Arc<crate::picture::Picture>,
    pub line: usize,
    pub x: usize,
    pub cols: usize,
    pub rows: usize,
}

pub struct CodeBlock {
    /// The rendered lines it covers.
    pub lines: std::ops::Range<usize>,
    pub lang: String,
    /// The code, as written.
    pub code: String,
}

pub struct Heading {
    /// The rendered line it starts on.
    pub line: usize,
    pub level: u8,
    pub text: String,
    /// Its anchor, as GitHub makes them: `#getting-started`.
    pub slug: String,
}

impl RLine {
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.content.as_ref()).collect()
    }
}

/// Renders `md` into lines at most `width` columns wide (except where the
/// width is too small for a table's borders or a list's indent).
/// Relative links are checked against the files in `base`, the document's
/// directory.
pub fn render(
    md: &str,
    width: usize,
    theme: &Theme,
    base: Option<&Path>,
    site: Option<&Path>,
) -> Rendered {
    render_with(md, width, theme, base, site, crate::sizing::enabled())
}

/// [`render`], with `big` headings or not.
fn render_with(
    md: &str,
    width: usize,
    theme: &Theme,
    base: Option<&Path>,
    site: Option<&Path>,
    big: bool,
) -> Rendered {
    let doc = mdplus::parse(md);
    let mut r = Renderer {
        theme,
        width: width.max(1),
        out: Vec::new(),
        prefix: Vec::new(),
        gap: false,
        src: None,
        mark: None,
        list_depth: 0,
        footnotes: false,
        base,
        site,
        links: &doc.links,
        headings: Vec::new(),
        code_blocks: Vec::new(),
        figures: Vec::new(),
        big_headings: big,
        big: Vec::new(),
    };
    if let Some(fm) = &doc.front_matter {
        r.src = Some(fm.lines);
        r.front_matter(fm);
    }
    for block in &doc.blocks {
        r.src = Some(block.lines);
        r.block(block, false);
    }
    Rendered {
        lines: r.out,
        headings: r.headings,
        links: link_targets(&doc.links, base),
        code_blocks: r.code_blocks,
        figures: r.figures,
        big: r.big,
    }
}

/// What goes in front of each line inside a container block: a quote bar,
/// or a list marker on the first line and an indent on the rest.
struct Prefix {
    first: Vec<Span<'static>>,
    rest: Vec<Span<'static>>,
    used: bool,
}

/// Where each link goes: its address, or for a wiki link the note it
/// names, found by name under the note's repository or home folder, as
/// Obsidian finds it in the vault (empty if it isn't there).
fn link_targets(links: &[mdplus::Link], base: Option<&Path>) -> Vec<String> {
    let mut index = None;
    links
        .iter()
        .map(|l| {
            if !l.wiki {
                return l.url.clone();
            }
            let Some(base) = base else {
                return String::new();
            };
            let index = index.get_or_insert_with(|| {
                mdplus::links::WikiIndex::build(&mdplus::links::root_for(&base.join("_")))
            });
            index
                .resolve(&l.url)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect()
}

struct Renderer<'t> {
    theme: &'t Theme,
    /// Lay out top-level headings to be drawn twice the size.
    big_headings: bool,
    /// Lines of big headings: see [`Rendered::big`].
    big: Vec<usize>,
    width: usize,
    out: Vec<RLine>,
    prefix: Vec<Prefix>,
    /// A blank line is due before the next line.
    gap: bool,
    src: Option<(usize, usize)>,
    /// The source line for the next line emitted: see [`RLine::line`].
    mark: Option<usize>,
    list_depth: usize,
    footnotes: bool,
    base: Option<&'t Path>,
    /// Where links starting with `/` start from: see `files::site_root`.
    site: Option<&'t Path>,
    /// The document's link targets.
    links: &'t [mdplus::Link],
    headings: Vec<Heading>,
    code_blocks: Vec<CodeBlock>,
    figures: Vec<Figure>,
}

impl Renderer<'_> {
    /// Columns left for content inside the current prefixes.
    fn avail(&self) -> usize {
        self.width.saturating_sub(self.prefix_width()).max(1)
    }

    fn push_prefix(&mut self, first: Vec<Span<'static>>, rest: Vec<Span<'static>>) {
        // A blank line owed from before this container belongs outside it.
        self.flush_gap();
        self.prefix.push(Prefix {
            first,
            rest,
            used: false,
        });
    }

    fn pop_prefix(&mut self) {
        self.prefix.pop();
    }

    fn gap(&mut self) {
        self.gap = true;
    }

    fn flush_gap(&mut self) {
        if std::mem::take(&mut self.gap) && !self.out.is_empty() {
            let mut blank: Vec<Span<'static>> = self
                .prefix
                .iter()
                .flat_map(|p| p.rest.iter().cloned())
                .collect();
            trim_end(&mut blank);
            self.out.push(RLine {
                spans: blank,
                src: None,
                line: None,
                links: Vec::new(),
                text: (0, 0),
                join: Join::Line,
            });
        }
    }

    fn emit(&mut self, spans: Vec<Span<'static>>) {
        self.flush_gap();
        let mut line = Vec::new();
        // The text starts after the prefixes; but on a line with a list
        // marker, that and any indent are text too, and only bars aren't.
        let marker = self.prefix.iter().any(|p| !p.used && p.first != p.rest);
        let (mut col, mut start) = (0, 0);
        for p in &mut self.prefix {
            col += wrap::spans_width(&p.rest);
            let bar = p.first == p.rest && p.rest.iter().any(|s| !s.content.trim().is_empty());
            if bar || !marker {
                start = col;
            }
            line.extend(if p.used {
                p.rest.clone()
            } else {
                p.first.clone()
            });
            p.used = true;
        }
        // Every rendered line comes through here: the one place to make
        // sure nothing in a document can act on the terminal.
        line.extend(spans.into_iter().map(|mut span| {
            if let std::borrow::Cow::Owned(text) = crate::safe::printable(&span.content) {
                span.content = text.into();
            }
            span
        }));
        let end = wrap::spans_width(&line);
        self.out.push(RLine {
            spans: line,
            src: self.src,
            line: self.mark.take(),
            links: Vec::new(),
            text: (start, end),
            join: Join::Line,
        });
    }

    /// Emits a line that isn't text: a border, or room for a picture.
    fn emit_bare(&mut self, spans: Vec<Span<'static>>) {
        self.emit(spans);
        if let Some(out) = self.out.last_mut() {
            out.text = (0, 0);
            out.join = Join::Skip;
        }
    }

    /// Emits a line of code: `width` columns of it, `pad` in; `wrapped` if
    /// it's the rest of the line before.
    fn emit_code(&mut self, spans: Vec<Span<'static>>, pad: usize, width: usize, wrapped: bool) {
        let start = self.prefix_width() + pad;
        self.emit(spans);
        if let Some(out) = self.out.last_mut() {
            out.text = (start, start + width);
            if wrapped {
                out.join = Join::Word;
            }
        }
    }

    fn prefix_width(&self) -> usize {
        self.prefix.iter().map(|p| wrap::spans_width(&p.rest)).sum()
    }

    /// Emits a wrapped line, keeping track of its links.
    fn emit_wrapped(&mut self, line: WLine) {
        let shift = self.prefix_width();
        self.emit(line.spans);
        if let Some(out) = self.out.last_mut() {
            out.join = line.join;
            out.links = line
                .links
                .into_iter()
                .map(|l| LinkSpan {
                    start: l.start + shift,
                    end: l.end + shift,
                    ..l
                })
                .collect();
        }
    }

    fn para(&mut self, pieces: &[Piece]) {
        for line in wrap::wrap_links(pieces, self.avail()) {
            self.emit_wrapped(line);
        }
    }

    fn blocks(&mut self, blocks: &[Block], tight: bool) {
        for block in blocks {
            self.block(block, tight);
        }
    }

    /// Renders a block. `tight` is set inside tight lists, where paragraphs
    /// aren't separated by blank lines.
    fn block(&mut self, block: &Block, tight: bool) {
        // The first line it renders is numbered with its first line.
        self.mark = Some(block.lines.0);
        match &block.kind {
            BlockKind::Paragraph(text) => self.paragraph(text, tight),
            BlockKind::Pictures { pictures, text, .. } => {
                let wanted = pictures.iter().map(|p| self.wanted(p)).collect();
                if !self.images(wanted) {
                    self.paragraph(text, tight);
                }
            }
            BlockKind::Heading {
                level, text, slug, ..
            } => self.heading(*level, text, slug),
            BlockKind::Quote(blocks) => {
                let bar = Span::styled("│ ", self.theme.quote());
                self.push_prefix(vec![bar.clone()], vec![bar]);
                self.blocks(blocks, false);
                self.pop_prefix();
                self.gap();
            }
            BlockKind::Alert {
                kind,
                title,
                blocks,
                ..
            } => self.alert(*kind, title, blocks),
            BlockKind::List {
                start,
                paren,
                tight: list_tight,
                items,
                ..
            } => self.list(*start, *paren, *list_tight, items, tight),
            BlockKind::Code {
                info, text, first, ..
            } => {
                if mdplus::diagram::is_mermaid(info) {
                    self.diagram(info, text, *first);
                } else {
                    self.code_block(info, text, *first);
                }
                self.gap();
            }
            BlockKind::Html(html) => self.html_block(html),
            BlockKind::Rule => {
                let rule = "─".repeat(self.avail());
                self.emit_bare(vec![Span::styled(rule, self.theme.dim())]);
                self.gap();
            }
            BlockKind::Table { align, rows, .. } => {
                self.table(align, rows);
                self.gap();
            }
            BlockKind::Footnote { name, blocks, .. } => self.footnote(name, blocks),
            // Display math, as its source, the way inline math reads.
            BlockKind::Math(source) => {
                let mut math = mdplus::Style::default();
                math.math = true;
                self.paragraph(&[Inline::Text(source.clone(), math)], tight);
            }
            // Open: the terminal has nothing to click to open it.
            BlockKind::Details {
                summary, blocks, ..
            } => {
                let bold = self.theme.modifier(Style::default(), Modifier::BOLD);
                let pieces = self.pieces(summary, bold);
                if !pieces.is_empty() {
                    self.para(&pieces);
                    self.gap();
                }
                self.blocks(blocks, false);
            }
            BlockKind::Definitions(defs) => {
                for def in defs {
                    self.definition(def);
                }
                self.gap();
            }
            // Kinds of block added later: nothing.
            _ => {}
        }
    }

    fn paragraph(&mut self, text: &[Inline], tight: bool) {
        let pieces = self.pieces(text, Style::default());
        self.para(&pieces);
        if !tight {
            self.gap();
        }
    }

    fn definition(&mut self, def: &Definition) {
        self.mark = Some(def.line);
        if let Some(term) = &def.term {
            let bold = self.theme.modifier(Style::default(), Modifier::BOLD);
            let pieces = self.pieces(term, bold);
            self.para(&pieces);
        }
        let indent = vec![Span::raw("    ")];
        self.push_prefix(indent.clone(), indent);
        self.blocks(&def.details, false);
        self.pop_prefix();
    }

    fn heading(&mut self, level: u8, text: &[Inline], slug: &str) {
        let style = self.theme.heading(level);
        let mut pieces = Vec::new();
        if level >= 3 {
            pieces.push(Piece::Text(
                format!("{} ", "#".repeat(level.into())),
                self.theme.dim(),
            ));
        }
        pieces.extend(self.pieces(text, style));
        // Top-level ones, where the terminal can draw them twice the size.
        let big = level <= 2 && self.prefix.is_empty() && self.big_headings;
        let avail = if big {
            (self.avail() / 2).max(1)
        } else {
            self.avail()
        };
        let lines = wrap::wrap_links(&pieces, avail);
        let w = lines
            .iter()
            .map(|l| wrap::spans_width(&l.spans))
            .max()
            .unwrap_or(0);
        self.flush_gap();
        self.headings.push(Heading {
            line: self.out.len(),
            level,
            slug: slug.to_string(),
            text: mdplus::inline_text(text),
        });
        for line in lines {
            if big {
                self.big.push(self.out.len());
            }
            self.emit_wrapped(line);
            if big {
                self.emit_bare(Vec::new());
            }
        }
        if level <= 2 {
            let rule = if level == 1 { "═" } else { "─" };
            let w = if big { w * 2 } else { w };
            self.emit_bare(vec![Span::styled(rule.repeat(w), style)]);
        }
        self.gap();
    }

    fn alert(&mut self, kind: Alert, title: &[Inline], blocks: &[Block]) {
        // In the color of the GitHub kind it's nearest.
        let style = self.theme.alert(match kind.github() {
            Alert::Tip => AlertType::Tip,
            Alert::Important => AlertType::Important,
            Alert::Warning => AlertType::Warning,
            Alert::Caution => AlertType::Caution,
            _ => AlertType::Note,
        });
        let bar = Span::styled("│ ", style);
        self.push_prefix(vec![bar.clone()], vec![bar]);
        let title_style = self.theme.modifier(style, Modifier::BOLD);
        let title = self.pieces(title, title_style);
        self.para(&title);
        self.blocks(blocks, false);
        self.pop_prefix();
        self.gap();
    }

    fn list(
        &mut self,
        start: Option<usize>,
        paren: bool,
        list_tight: bool,
        items: &[Item],
        tight: bool,
    ) {
        let first = start.unwrap_or(1);
        let last = first + items.len().saturating_sub(1);
        let num_w = last.to_string().len();
        let delim = if paren { ')' } else { '.' };
        let bullet = ["•", "◦", "▪"][self.list_depth % 3];
        self.list_depth += 1;
        for (i, item) in items.iter().enumerate() {
            let (marker, style) = match item.task {
                Some(true) => ("☑".to_string(), self.theme.task_done()),
                Some(false) => ("☐".to_string(), self.theme.bullet()),
                None if start.is_some() => {
                    (format!("{:>num_w$}{delim}", first + i), self.theme.bullet())
                }
                None => (bullet.to_string(), self.theme.bullet()),
            };
            let indent = " ".repeat(wrap::width(&marker) + 1);
            self.push_prefix(
                vec![Span::styled(marker, style), Span::raw(" ")],
                vec![Span::raw(indent)],
            );
            if item.blocks.is_empty() {
                self.emit(Vec::new());
            }
            self.blocks(&item.blocks, list_tight);
            self.pop_prefix();
        }
        self.list_depth -= 1;
        if !tight {
            self.gap();
        }
    }

    /// A Mermaid diagram: room for its picture once it's drawn, if the
    /// terminal can show one; until then, or if it can't be drawn, the code.
    fn diagram(&mut self, info: &str, source: &str, first: usize) {
        use crate::picture::State;
        use mdplus::diagram::Look;
        let background = match self.theme.code_bg {
            Some(ratatui::style::Color::Rgb(r, g, b)) => Some([r, g, b]),
            _ => None,
        };
        let look = Look {
            dark: self.theme.dark,
            background,
        };
        let state = self
            .theme
            .color
            .then(|| crate::picture::diagram(source, look))
            .flatten();
        match state {
            Some(State::Ready(diagram)) => {
                let start = self.figure(diagram, (None, None));
                // `y` copies the diagram's source.
                self.code_blocks.push(CodeBlock {
                    lines: start..self.out.len(),
                    lang: "mermaid".into(),
                    code: source.to_string(),
                });
            }
            Some(State::Failed(why)) => {
                self.code_block(info, source, first);
                let note = format!("Couldn't draw this diagram: {why}");
                self.para(&[Piece::Text(note, self.theme.dim())]);
            }
            _ => self.code_block(info, source, first),
        }
    }

    /// Blank lines for `picture` to be drawn over, centred in the room
    /// inside any quote or list, at the `size` in pixels asked for (either
    /// way), if any, or else its own. Returns the first.
    fn figure(
        &mut self,
        picture: std::sync::Arc<crate::picture::Picture>,
        size: (Option<u32>, Option<u32>),
    ) -> usize {
        self.flush_gap();
        let avail = self.avail();
        let (pw, ph) = (
            u64::from(picture.width.max(1)),
            u64::from(picture.height.max(1)),
        );
        let (w, h) = match size {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, (u64::from(w) * ph / pw) as u32),
            (None, Some(h)) => ((u64::from(h) * pw / ph) as u32, h),
            (None, None) => (picture.width, picture.height),
        };
        let (cols, rows) = crate::figure::cells(w.max(1), h.max(1), avail, crate::figure::MAX_ROWS);
        let start = self.out.len();
        self.figures.push(Figure {
            picture,
            line: start,
            x: self.prefix_width() + (avail - cols) / 2,
            cols,
            rows,
        });
        for _ in 0..rows {
            self.emit_bare(Vec::new());
        }
        start
    }

    /// A picture, to show, with its text for if it can't be.
    fn wanted(&self, picture: &Picture) -> Wanted {
        Wanted {
            url: picture.url.clone(),
            size: (picture.width, picture.height),
            alt: self.image_pieces(picture, Style::default()),
        }
    }

    /// A picture that isn't shown, as text: `[image: alt] (url)`.
    fn image_pieces(&self, picture: &Picture, style: Style) -> Vec<Piece> {
        let theme = self.theme;
        let label = crate::html::image_label(&picture.alt);
        // An `<img>` tag: what it shows.
        if picture.tag {
            return vec![Piece::Text(label, theme.key())];
        }
        let mut out = vec![Piece::Text(label, style.patch(theme.key()))];
        if !picture.url.is_empty() {
            out.push(Piece::Text(format!(" ({})", picture.url), theme.dim()));
        }
        out
    }

    /// An `<img>` tag's image, to show.
    fn wanted_html(&self, img: mdplus::html::Img) -> Wanted {
        Wanted {
            alt: vec![Piece::Text(
                crate::html::image_label(&img.alt),
                self.theme.key(),
            )],
            url: img.src,
            size: (img.width, img.height),
        }
    }

    /// Images, one after another: the pictures of those that are files here
    /// and ready, and the rest as text. False, drawing nothing, if none is
    /// ready yet (though asking for them gets them ready).
    fn images(&mut self, images: Vec<Wanted>) -> bool {
        use crate::picture::State;
        if images.is_empty() || !self.theme.color {
            return false;
        }
        let states: Vec<Option<State>> = images
            .iter()
            .map(|image| {
                let base = self.base?;
                let path = mdplus::links::local_path(&image.url).filter(|p| !p.is_empty())?;
                crate::picture::file(&mdplus::links::local_target(base, self.site, &path))
            })
            .collect();
        if !states.iter().any(|s| matches!(s, Some(State::Ready(_)))) {
            return false;
        }
        for (image, state) in images.into_iter().zip(states) {
            match state {
                Some(State::Ready(picture)) => {
                    self.figure(picture, image.size);
                }
                _ => self.para(&image.alt),
            }
            self.gap();
        }
        true
    }

    /// A block of code whose first line is source line `first`.
    fn code_block(&mut self, info: &str, literal: &str, first: usize) {
        self.flush_gap();
        let start = self.out.len();
        self.code_block_lines(info, literal, first);
        self.code_blocks.push(CodeBlock {
            lines: start..self.out.len(),
            lang: mdplus::code::language(info).to_string(),
            code: literal.to_string(),
        });
    }

    fn code_block_lines(&mut self, info: &str, literal: &str, first_line: usize) {
        let lang = mdplus::code::language(info);
        let theme = self.theme;
        let base = theme.code_block();
        let lines = highlight::highlight(literal, lang, theme, base);
        // Where a long line wraps, its continuations start with a mark, so
        // they can't be taken for lines of their own.
        const MORE: &str = "↪";
        if !theme.color {
            // No background to set the code apart, so indent it instead.
            let avail = self.avail().saturating_sub(4);
            for (n, line) in lines.into_iter().enumerate() {
                self.mark = Some(first_line + n);
                for (i, chunk) in wrap::hard_wrap(line, avail).into_iter().enumerate() {
                    let mut spans = vec![Span::raw(if i == 0 {
                        "    ".into()
                    } else {
                        format!("  {MORE} ")
                    })];
                    let w = wrap::spans_width(&chunk);
                    spans.extend(chunk);
                    trim_end(&mut spans);
                    self.emit_code(spans, 4, w, i > 0);
                }
            }
            return;
        }
        // A block of background color the full width, with a column of
        // padding on each side (where continuations get their mark) and the
        // language in the top right corner.
        let inner = self.avail().saturating_sub(2).max(1);
        let mut first = true;
        for (n, line) in lines.into_iter().enumerate() {
            self.mark = Some(first_line + n);
            for (i, chunk) in wrap::hard_wrap(line, inner).into_iter().enumerate() {
                let w = wrap::spans_width(&chunk);
                let mut pad = inner.saturating_sub(w) + 1;
                let mut spans = vec![if i == 0 {
                    Span::styled(" ", base)
                } else {
                    Span::styled(MORE, base.patch(theme.dim()))
                }];
                spans.extend(chunk);
                let label_w = wrap::width(lang);
                if first && label_w > 0 && pad > label_w + 2 {
                    spans.push(Span::styled(" ".repeat(pad - label_w - 1), base));
                    spans.push(Span::styled(lang.to_string(), base.patch(theme.dim())));
                    pad = 1;
                }
                spans.push(Span::styled(" ".repeat(pad), base));
                self.emit_code(spans, 1, w, i > 0);
                first = false;
            }
        }
    }

    fn html_block(&mut self, literal: &str) {
        // A centred logo and the like: the pictures, if they're here.
        let left;
        let mut literal = literal;
        if let Some((images, rest)) = mdplus::html::leading_images(literal, self.theme.dark) {
            let images = images.into_iter().map(|i| self.wanted_html(i)).collect();
            if self.images(images) {
                // Then what's after them: a name under a logo.
                left = rest;
                literal = &left;
            }
        }
        let pieces = crate::html::block(literal, self.theme);
        if !pieces.is_empty() {
            self.para(&pieces);
            self.gap();
        }
    }

    /// YAML front matter as dimmed `key: value` lines.
    fn front_matter(&mut self, fm: &FrontMatter) {
        let first = fm.lines.0 + 1;
        for (n, line) in fm.text.lines().enumerate() {
            let line = expand_tabs(line.trim_end());
            if line.is_empty() || line == "---" {
                continue;
            }
            self.mark = Some(first + n);
            let pieces = match line.split_once(':') {
                Some((key, value)) if !key.starts_with([' ', '-', '#']) => vec![
                    Piece::Text(format!("{key}:"), self.theme.key()),
                    Piece::Text(value.to_string(), self.theme.dim()),
                ],
                _ => vec![Piece::Text(line, self.theme.dim())],
            };
            self.para(&pieces);
        }
        self.gap();
    }

    fn footnote(&mut self, name: &str, blocks: &[Block]) {
        if !self.footnotes {
            self.footnotes = true;
            let rule = "─".repeat(self.avail().min(20));
            self.emit_bare(vec![Span::styled(rule, self.theme.dim())]);
            self.gap();
        }
        let label = format!("[{name}]");
        let indent = " ".repeat(wrap::width(&label) + 1);
        self.push_prefix(
            vec![Span::styled(label, self.theme.key()), Span::raw(" ")],
            vec![Span::raw(indent)],
        );
        self.blocks(blocks, false);
        self.pop_prefix();
        self.gap();
    }

    fn table(&mut self, aligns: &[Align], table_rows: &[Row]) {
        let ncols = aligns.len();
        if ncols == 0 {
            return;
        }
        let header_style = self.theme.table_header();
        let rows: Vec<(bool, Vec<Vec<Piece>>)> = table_rows
            .iter()
            .map(|row| {
                let base = if row.header {
                    header_style
                } else {
                    Style::default()
                };
                let mut cells: Vec<_> = row.cells.iter().map(|c| self.pieces(c, base)).collect();
                cells.resize_with(ncols, Vec::new);
                (row.header, cells)
            })
            .collect();

        let natural: Vec<usize> = (0..ncols)
            .map(|c| {
                rows.iter()
                    .flat_map(|(_, cells)| wrap::wrap(&cells[c], usize::MAX / 2))
                    .map(|l| wrap::spans_width(&l))
                    .max()
                    .unwrap_or(0)
                    .max(1)
            })
            .collect();
        let words: Vec<usize> = (0..ncols)
            .map(|c| {
                rows.iter()
                    .map(|(_, cells)| wrap::longest_word(&cells[c]))
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let borders = 3 * ncols + 1;
        let widths = fit_columns(&natural, &words, self.avail().saturating_sub(borders));

        let border = self.theme.border();
        let rule = |l: &str, m: &str, r: &str| {
            let mut s = l.to_string();
            for (i, w) in widths.iter().enumerate() {
                s.push_str(&"─".repeat(w + 2));
                s.push_str(if i + 1 == ncols { r } else { m });
            }
            vec![Span::styled(s, border)]
        };
        let row_lines: Vec<usize> = table_rows.iter().map(|row| row.line).collect();
        // The border isn't the header's line.
        self.mark = None;
        self.emit_bare(rule("┌", "┬", "┐"));
        let nrows = rows.len();
        for (r, (header, cells)) in rows.iter().enumerate() {
            self.mark = row_lines.get(r).copied();
            let mut wrapped: Vec<_> = cells
                .iter()
                .zip(&widths)
                .map(|(cell, &w)| wrap::wrap_links(cell, w))
                .collect();
            let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
            for i in 0..height {
                let mut row = WLine {
                    join: Join::Line,
                    spans: vec![Span::styled("│", border)],
                    links: Vec::new(),
                };
                let mut col = 1;
                for (c, lines) in wrapped.iter_mut().enumerate() {
                    let line = lines.get_mut(i).map(std::mem::take).unwrap_or_default();
                    let line_w = wrap::spans_width(&line.spans);
                    let slack = widths[c].saturating_sub(line_w);
                    let left = match aligns[c] {
                        Align::Center => slack / 2,
                        Align::Right => slack,
                        _ => 0,
                    };
                    let start = col + left + 1;
                    row.spans.push(Span::raw(" ".repeat(left + 1)));
                    row.spans.extend(line.spans);
                    row.links.extend(line.links.into_iter().map(|l| LinkSpan {
                        start: l.start + start,
                        end: l.end + start,
                        ..l
                    }));
                    row.spans.push(Span::raw(" ".repeat(slack - left + 1)));
                    row.spans.push(Span::styled("│", border));
                    col += widths[c] + 3;
                }
                self.emit_wrapped(row);
            }
            if *header && r + 1 < nrows {
                self.emit_bare(rule("├", "┼", "┤"));
            }
        }
        self.emit_bare(rule("└", "┴", "┘"));
    }

    /// Inline text as pieces to wrap, in the theme's styles over `base`.
    fn pieces(&self, inlines: &[Inline], base: Style) -> Vec<Piece> {
        let theme = self.theme;
        let mut out = Vec::new();
        // The link being read: its target, its style, and where its text
        // starts in `out`.
        let mut link: Option<(&str, Style, usize)> = None;
        for inline in inlines {
            match inline {
                Inline::Text(text, s) => out.push(Piece::Text(
                    text.clone(),
                    self.styled(*s, base, link.map(|l| l.1)),
                )),
                Inline::Break => out.push(Piece::Break),
                Inline::LinkStart(id) => {
                    let found = self.links.get(*id);
                    // A wiki link names a note anywhere in the vault: not
                    // looked for, and its target not shown.
                    let wiki = found.is_some_and(|l| l.wiki);
                    let url = found.filter(|_| !wiki).map_or("", |l| l.url.as_str());
                    let style = if self.broken(url) {
                        theme.broken_link()
                    } else {
                        theme.link()
                    };
                    out.push(Piece::LinkStart(*id as u32));
                    link = Some((url, style, out.len()));
                }
                Inline::LinkEnd => {
                    out.push(Piece::LinkEnd);
                    let Some((url, _, start)) = link.take() else {
                        continue;
                    };
                    let text: String = out[start..]
                        .iter()
                        .filter_map(|p| match p {
                            Piece::Text(t, _) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect();
                    let shown = url.strip_prefix("mailto:").unwrap_or(url);
                    if !url.is_empty() && !url.starts_with('#') && text != shown {
                        out.push(Piece::Text(format!(" ({url})"), theme.dim()));
                    }
                }
                Inline::Image { picture, style, .. } => {
                    let style = self.styled(*style, base, link.map(|l| l.1));
                    out.extend(self.image_pieces(picture, style));
                }
                Inline::FootnoteRef(name) => {
                    out.push(Piece::Text(format!("[{name}]"), theme.key()));
                }
                _ => {}
            }
        }
        out
    }

    /// A run of text's style: `base`, then what the run is.
    fn styled(&self, s: mdplus::Style, base: Style, link: Option<Style>) -> Style {
        let theme = self.theme;
        let mut style = base;
        if s.heading > 0 {
            style = style.patch(theme.heading(s.heading));
        }
        for (on, m) in [
            (s.bold, Modifier::BOLD),
            (s.italic, Modifier::ITALIC),
            (s.strike, Modifier::CROSSED_OUT),
            (s.underline, Modifier::UNDERLINED),
            (s.highlight, Modifier::REVERSED),
            (s.spoiler, Modifier::DIM),
        ] {
            if on {
                style = theme.modifier(style, m);
            }
        }
        if s.link {
            style = style.patch(link.unwrap_or_else(|| theme.link()));
        }
        if s.code || s.math {
            style = style.patch(theme.inline_code());
        }
        style
    }

    /// Whether `url` is a relative link to a file that isn't there.
    fn broken(&self, url: &str) -> bool {
        let Some(base) = self.base else { return false };
        let Some(path) = mdplus::links::local_path(url) else {
            return false;
        };
        !path.is_empty() && !mdplus::links::local_target(base, self.site, &path).exists()
    }
}

/// Shares `room` columns between table columns that would like `natural`
/// widths. If there's room, every column first gets enough for its longest
/// word (`words`), so words aren't split. Every column gets at least 1, even
/// if that overflows `room`.
fn fit_columns(natural: &[usize], words: &[usize], room: usize) -> Vec<usize> {
    if natural.iter().sum::<usize>() <= room {
        return natural.to_vec();
    }
    let min: Vec<usize> = natural.iter().zip(words).map(|(&n, &w)| n.min(w)).collect();
    let min_total: usize = min.iter().sum();
    let widths = if min_total <= room {
        let want: Vec<usize> = natural.iter().zip(&min).map(|(n, m)| n - m).collect();
        let extra = share(&want, room - min_total);
        min.iter().zip(extra).map(|(m, e)| m + e).collect()
    } else {
        share(natural, room)
    };
    widths.into_iter().map(|w| w.max(1)).collect()
}

/// Splits `room` among claims of `want`: small claims are met in full, and
/// the rest split what's left evenly.
fn share(want: &[usize], mut room: usize) -> Vec<usize> {
    let mut got = vec![0; want.len()];
    let mut open: Vec<usize> = (0..want.len()).collect();
    open.sort_by_key(|&c| want[c]);
    while !open.is_empty() {
        let each = room / open.len();
        if want[open[0]] <= each {
            let c = open.remove(0);
            got[c] = want[c];
            room -= want[c];
            continue;
        }
        let extra = room % open.len();
        for (i, &c) in open.iter().enumerate() {
            got[c] = each + usize::from(i < extra);
        }
        break;
    }
    got
}

/// Drops trailing whitespace from a line.
fn trim_end(spans: &mut Vec<Span<'static>>) {
    while let Some(last) = spans.last_mut() {
        let trimmed = last.content.trim_end();
        if trimmed.is_empty() {
            spans.pop();
        } else {
            if trimmed.len() != last.content.len() {
                last.content = trimmed.to_string().into();
            }
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(md: &str, width: usize) -> String {
        render(md, width, &Theme::plain(), None, None)
            .lines
            .iter()
            .map(|l| l.text() + "\n")
            .collect()
    }

    #[test]
    fn lays_out_big_headings() {
        let md = "# Big title here\n\ntext\n\n> ## Quoted\n\n### Small\n";
        let r = render_with(md, 20, &Theme::plain(), None, None, true);
        let text: Vec<_> = r.lines.iter().map(RLine::text).collect();
        // Wrapped at half the width, a line left under each for its bottom
        // half, and the rule as wide as it'll be drawn.
        assert_eq!(
            text[..6],
            ["Big title", "", "here", "", "══════════════════", ""]
        );
        assert_eq!(r.big, [0, 2]);
        assert!(text.contains(&"│ Quoted".to_string()), "{text:?}");
        assert!(text.contains(&"### Small".to_string()), "{text:?}");
    }

    #[test]
    fn fits_columns() {
        assert_eq!(fit_columns(&[3, 4], &[3, 4], 10), [3, 4]);
        assert_eq!(fit_columns(&[3, 40, 40], &[3, 5, 5], 23), [3, 10, 10]);
        // The long-worded column keeps its word whole.
        assert_eq!(fit_columns(&[20, 20], &[12, 3], 20), [15, 5]);
        assert_eq!(fit_columns(&[5, 5], &[5, 5], 1), [1, 1]);
    }

    #[test]
    fn records_source_lines() {
        let lines = render(
            "# Title\n\npara one\nstill one\n\npara two\n",
            80,
            &Theme::plain(),
            None,
            None,
        )
        .lines;
        let src: Vec<_> = lines.iter().map(|l| l.src).collect();
        assert_eq!(
            src,
            [
                Some((1, 1)),
                Some((1, 1)),
                None,
                Some((3, 4)),
                None,
                Some((6, 6))
            ]
        );
    }

    #[test]
    fn numbers_lines_with_where_they_start_in_the_source() {
        let md = "---\ntitle: x\n---\n\n# Title\n\n- one\n- two\n  wrapped\n\n```\nfn a() {}\nfn b() {}\n```\n\n| a |\n|---|\n| 1 |\n";
        let numbered: Vec<String> = render(md, 80, &Theme::plain(), None, None)
            .lines
            .iter()
            .map(|l| match l.line {
                Some(n) => format!("{n:>2} {}", l.text().trim_end()),
                None => format!("   {}", l.text().trim_end()),
            })
            .collect();
        assert_eq!(
            numbered.iter().map(|l| l.trim_end()).collect::<Vec<_>>(),
            [
                " 2 title: x",
                "",
                " 5 Title",
                "   ═════",
                "",
                " 7 • one",
                " 8 • two wrapped",
                "",
                "12     fn a() {}",
                "13     fn b() {}",
                "",
                "   ┌───┐",
                "16 │ a │",
                "   ├───┤",
                "18 │ 1 │",
                "   └───┘",
            ]
        );
    }

    #[test]
    fn diagrams_show_as_code_until_drawn_then_as_room_for_the_picture() {
        crate::picture::enable();
        let md = "Before.\n\n```mermaid\nflowchart LR; Draw-->Me\n```\n\nAfter.\n";
        let theme = Theme::new(crate::theme::Mode::Dark, true, None);
        let first = render(md, 80, &theme, None, None);
        assert!(first.figures.is_empty(), "not drawn yet: the code");
        assert!(first.lines.iter().any(|l| l.text().contains("Draw-->Me")));
        let start = std::time::Instant::now();
        while crate::picture::making() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let drawn = render(md, 80, &theme, None, None);
        let [figure] = &drawn.figures[..] else {
            panic!("one picture");
        };
        // Blank lines for it, the first numbered with the fence's line.
        let rows = &drawn.lines[figure.line..figure.line + figure.rows];
        assert!(rows.iter().all(|l| l.text().trim().is_empty()));
        assert_eq!(rows[0].line, Some(3));
        assert!(figure.cols <= 80 && figure.x + figure.cols <= 80);
        assert!(
            drawn.lines[figure.line + figure.rows..]
                .iter()
                .any(|l| l.text() == "After.")
        );
        // `y` copies its source.
        assert_eq!(drawn.code_blocks[0].code, "flowchart LR; Draw-->Me\n");

        // One that can't be drawn: the code, and why.
        let bad = "```mermaid\nnot a diagram\n```\n";
        render(bad, 80, &theme, None, None);
        while crate::picture::making() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let text = plain_themed(bad, &theme);
        assert!(text.contains("not a diagram"));
        assert!(text.contains("Couldn't draw this diagram"), "{text}");
    }

    #[test]
    fn paragraphs_of_images_show_the_pictures() {
        crate::picture::enable();
        let dir = std::env::temp_dir().join(format!("lsmd-images-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("img")).unwrap();
        image::RgbaImage::from_pixel(400, 200, image::Rgba([0, 120, 200, 255]))
            .save(dir.join("img/shot.png"))
            .unwrap();
        let md = "# T\n\n![A shot](img/shot.png)\n\nSee ![inline](img/shot.png) here.\n\n![web](https://example.com/a.png)\n\n[![linked](img/shot.png)](https://example.com) ![gone](img/missing.png)\n";
        let theme = Theme::new(crate::theme::Mode::Dark, true, None);
        let draw = || render(md, 80, &theme, Some(&dir), None);
        assert!(draw().figures.is_empty(), "not loaded yet: the alt text");
        let start = std::time::Instant::now();
        while crate::picture::making() && start.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let rendered = draw();
        let text: Vec<String> = rendered.lines.iter().map(|l| l.text()).collect();
        // The picture alone, and the linked one; the missing one as text.
        assert_eq!(rendered.figures.len(), 2);
        let first = &rendered.figures[0];
        assert_eq!(rendered.lines[first.line].line, Some(3));
        assert!(!text.iter().any(|l| l.contains("[image: A shot]")));
        assert!(
            text.iter().any(|l| l.contains("See [image: inline]")),
            "in a sentence: text"
        );
        assert!(
            text.iter().any(|l| l.contains("[image: web]")),
            "not a file here: text"
        );
        assert!(text.iter().any(|l| l.contains("[image: gone]")));
        // Its own size: 400×200 pixels, in 10×20 cells, is 40 by 10.
        assert_eq!((first.cols, first.rows), (40, 10));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn img_tags_show_their_pictures() {
        crate::picture::enable();
        let dir = std::env::temp_dir().join(format!("lsmd-img-tags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, color) in [("light.png", 250), ("dark.png", 20)] {
            image::RgbaImage::from_pixel(800, 400, image::Rgba([color, color, color, 255]))
                .save(dir.join(name))
                .unwrap();
        }
        let md = r#"<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="dark.png">
    <img src="light.png" alt="Logo" width="200">
  </picture>
</p>

Text first.

<a href="x"><img src="light.png" alt="inline"></a>

<p><img src="light.png"> and words</p>
"#;
        let theme = Theme::new(crate::theme::Mode::Dark, true, None);
        let draw = || render(md, 80, &theme, Some(&dir), None);
        draw();
        while crate::picture::making() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let rendered = draw();
        let [logo, inline, _before_words] = &rendered.figures[..] else {
            panic!("three pictures, not {}", rendered.figures.len());
        };
        // The dark screen's source, at the 200 pixels asked for: 20 by 5
        // in 10×20 cells.
        assert_eq!(logo.picture.image.to_rgba8().get_pixel(0, 0).0[0], 20);
        assert_eq!((logo.cols, logo.rows), (20, 5));
        assert_eq!(rendered.lines[logo.line].line, Some(1));
        assert_eq!(inline.cols, 80, "its own size, to the width there is");
        // Before words, a picture, then the words.
        let text: Vec<String> = rendered.lines.iter().map(|l| l.text()).collect();
        assert!(text.iter().any(|l| l.trim() == "and words"), "{text:?}");
        assert!(!text.iter().any(|l| l.contains("[image]")), "{text:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn plain_themed(md: &str, theme: &Theme) -> String {
        render(md, 80, theme, None, None)
            .lines
            .iter()
            .map(|l| l.text() + "\n")
            .collect()
    }

    #[test]
    fn wraps_long_code_with_a_mark() {
        let md = "> ```\n> a long line of code\n> ```\n";
        let lines = render(md, 16, &Theme::plain(), None, None).lines;
        let code: Vec<_> = lines
            .iter()
            .map(RLine::text)
            .filter(|t| t.len() > 2)
            .collect();
        assert_eq!(code, ["│     a long lin", "│   ↪ e of code"]);
    }

    #[test]
    fn resolves_slash_links_from_the_site_root() {
        let dir = std::env::temp_dir().join(format!("lsmd-slash-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/guide.md"), "").unwrap();
        let base = dir.join("docs");
        assert_eq!(
            mdplus::links::local_target(&base, Some(&dir), "/docs/guide.md"),
            dir.join("docs/guide.md")
        );
        assert_eq!(
            mdplus::links::local_target(&base, Some(&dir), "guide.md"),
            dir.join("docs/guide.md")
        );
        // Broken only when the file really isn't there.
        let md = "[ok](/docs/guide.md) [gone](/docs/nope.md)\n";
        let r = render(md, 80, &Theme::plain(), Some(&base), Some(&dir));
        let r_plain = render(
            md,
            80,
            &Theme::new(crate::theme::Mode::Dark, true, None),
            Some(&base),
            Some(&dir),
        );
        let styles: Vec<_> = r_plain.lines[0]
            .spans
            .iter()
            .filter(|s| s.content == "ok" || s.content == "gone")
            .map(|s| {
                (
                    s.content.to_string(),
                    s.style.add_modifier.contains(Modifier::CROSSED_OUT),
                )
            })
            .collect();
        assert_eq!(
            styles,
            [("ok".to_string(), false), ("gone".to_string(), true)]
        );
        assert_eq!(r.links, ["/docs/guide.md", "/docs/nope.md"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn records_headings_and_links() {
        let md = "# Intro\n\nSee [the guide](guide.md#setup) and [web](https://x.io).\n\n## Intro\n\n| a |\n|---|\n| [t](#intro) |\n";
        let r = render(md, 80, &Theme::plain(), None, None);
        let slugs: Vec<_> = r
            .headings
            .iter()
            .map(|h| (h.line, h.slug.as_str()))
            .collect();
        assert_eq!(slugs, [(0, "intro"), (5, "intro-1")]);
        assert_eq!(r.links, ["guide.md#setup", "https://x.io", "#intro"]);
        let para = &r.lines[3];
        assert_eq!(
            para.links[0],
            LinkSpan {
                start: 4,
                end: 13,
                id: 0
            }
        );
        let cell = r
            .lines
            .iter()
            .find(|l| l.text().starts_with("│ t"))
            .unwrap();
        assert_eq!(
            cell.links,
            [LinkSpan {
                start: 2,
                end: 3,
                id: 2
            }]
        );
    }

    #[test]
    fn neutralizes_escape_sequences() {
        let md = "Title \u{1b}]0;x\u{7} and &#27;]52;c;eA==&#7; and `\u{1b}[2J`\n\n[l](https://x/\u{1b}) ![\u{1b}](i.png)\n";
        let text = plain(md, 80);
        assert!(
            text.lines().all(|l| !l.chars().any(crate::safe::is_unsafe)),
            "{text:?}"
        );
        assert!(text.contains('\u{fffd}'));
    }

    #[test]
    fn survives_deep_nesting() {
        // Wide enough for 64 levels of quote bars, so the text fits.
        let quotes = format!("{} deep\n", ">".repeat(10_000));
        assert!(plain(&quotes, 300).contains("deep"));
        let lists: String = (0..2000)
            .map(|i| format!("{}- x\n", "  ".repeat(i)))
            .collect();
        plain(&lists, 80);
        let links = format!("{}x{}", "[".repeat(5000), "](u)".repeat(5000));
        plain(&links, 80);
    }

    #[test]
    fn corpus() {
        let md = include_str!("../tests/corpus/everything.md");
        insta::assert_snapshot!("everything_60", plain(md, 60));
        insta::assert_snapshot!("everything_24", plain(md, 24));
    }
}
