//! Selecting text with the mouse, a character at a time, on either side.
//!
//! It copies as it reads, not as it's laid out: lines that were wrapped are
//! joined again, and what's drawn around the text (quote bars, table
//! borders, the padding of code) is left out, of the highlight too.

use super::{Doc, Side, digits};
use crate::wrap::{self, Join};
use ratatui::text::Span;
use unicode_segmentation::UnicodeSegmentation;

/// A cell of the text: its line, on its side, and column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Point {
    line: usize,
    col: usize,
}

/// Text selected with the mouse, both ends included.
#[derive(Clone, Copy, Debug)]
pub(super) struct Selected {
    side: Side,
    from: Point,
    to: Point,
}

impl Selected {
    /// The columns of line `i` selected, of the text in columns `text`.
    pub(super) fn on(&self, side: Side, i: usize, text: (usize, usize)) -> Option<(usize, usize)> {
        let (a, b) = (self.from.min(self.to), self.from.max(self.to));
        if side != self.side || i < a.line || i > b.line {
            return None;
        }
        let start = if i == a.line { a.col } else { 0 };
        let end = if i == b.line { b.col + 1 } else { usize::MAX };
        let (start, end) = (start.max(text.0), end.min(text.1));
        (start < end).then_some((start, end))
    }
}

/// How much a click selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// Nothing, until it's dragged.
    Char,
    Word,
    /// A line, with what it wrapped onto.
    Line,
}

impl Doc {
    /// The mouse went down at (x, y). Returns whether that's on the text.
    pub fn press(&mut self, x: u16, y: u16, unit: Unit) -> bool {
        self.unselect();
        let Some(side) = self.side_at(x, y) else {
            return false;
        };
        let Some(at) = self.point_at(side, x, y) else {
            return false;
        };
        self.pressed = Some((side, at.line, at.col));
        let ends = match unit {
            Unit::Char => None,
            Unit::Word => self.word_at(side, at),
            Unit::Line => Some(self.line_at(side, at.line)),
        };
        self.selected = ends.map(|(from, to)| Selected { side, from, to });
        true
    }

    /// The mouse was dragged to (x, y), from where it was pressed.
    pub fn drag(&mut self, x: u16, y: u16) {
        let Some((side, line, col)) = self.pressed else {
            return;
        };
        let from = Point { line, col };
        let Some(to) = self.point_at(side, x, y) else {
            return;
        };
        // A click that wobbles within a character isn't a drag.
        if self.selected.is_some() || to != from {
            self.selected = Some(Selected { side, from, to });
        }
    }

    /// The mouse was let go, or must have been. Returns whether it was
    /// pressed on the text.
    pub fn release(&mut self) -> bool {
        self.pressed.take().is_some()
    }

    /// Whether the mouse is down, having been pressed on the text.
    pub fn pressed(&self) -> bool {
        self.pressed.is_some()
    }

    /// Scrolls a line on if row `y` is past the edge of the text being
    /// dragged over. Returns whether it is.
    pub fn drag_scroll(&mut self, y: u16) -> bool {
        let Some((side, ..)) = self.pressed else {
            return false;
        };
        let area = self.area(side);
        let delta = if y < area.y {
            -1
        } else if y >= area.bottom() {
            1
        } else {
            return false;
        };
        self.scroll_by(delta, side);
        true
    }

    /// Forgets the selection. Returns whether there was one.
    pub fn unselect(&mut self) -> bool {
        self.pressed = None;
        self.selected.take().is_some()
    }

    /// The text selected, if any.
    pub fn selected_text(&self) -> Option<String> {
        let s = self.selected?;
        let (a, b) = (s.from.min(s.to), s.from.max(s.to));
        let mut out = String::new();
        for i in a.line..=b.line {
            let Some((spans, text, join)) = self.line(s.side, i) else {
                break;
            };
            match join {
                Join::Skip => continue,
                _ if i == a.line => {}
                Join::Line => out.push('\n'),
                Join::Space => out.push(' '),
                Join::Word => {}
            }
            if let Some((start, end)) = s.on(s.side, i, text) {
                let cells = cells(spans).filter(|&(col, _)| start <= col && col < end);
                out.extend(cells.map(|(_, g)| g));
                // Code's drawn without the spaces it was wrapped after.
                let drawn = wrap::spans_width(spans).max(start);
                out.extend(std::iter::repeat_n(' ', end.saturating_sub(drawn)));
            }
        }
        let out = out.trim_matches('\n');
        (!out.trim().is_empty()).then(|| out.to_string())
    }

    fn area(&self, side: Side) -> ratatui::layout::Rect {
        match side {
            Side::Rendered => self.rendered_area,
            Side::Source => self.source_area,
        }
    }

    /// Line `i` of a side, the columns its text is in, and how it goes on
    /// from the line before.
    fn line(&self, side: Side, i: usize) -> Option<(&[Span<'static>], (usize, usize), Join)> {
        match side {
            Side::Rendered => self.lines.get(i).map(|l| (&l.spans[..], l.text, l.join)),
            Side::Source => self.source.get(i).map(|l| {
                let join = if l.seg == 0 { Join::Line } else { Join::Word };
                (&l.spans[..], (0, wrap::spans_width(&l.spans)), join)
            }),
        }
    }

    /// The character at (x, y) on `side`, or the nearest if it's outside.
    fn point_at(&self, side: Side, x: u16, y: u16) -> Option<Point> {
        let area = self.area(side);
        let row = y.clamp(area.y, area.bottom().saturating_sub(1).max(area.y)) - area.y;
        let mut col = usize::from(x.saturating_sub(area.x));
        let (top, len) = match side {
            Side::Rendered => (self.top, self.lines.len()),
            Side::Source => (self.source_top, self.source.len()),
        };
        let last = len.checked_sub(1)?;
        let mut line = top + usize::from(row);
        if line > last {
            // Below the end: all of the last line.
            line = last;
            col = usize::from(u16::MAX);
        }
        match side {
            Side::Source => {
                let gutter = digits(self.source.last().map_or(1, |s| s.line)) + 1;
                col = col.saturating_sub(gutter);
            }
            Side::Rendered => {
                // A big heading covers the line below it, at twice the width.
                if line > 0 && self.big.contains(&(line - 1)) {
                    line -= 1;
                }
                if self.big.contains(&line) {
                    col /= 2;
                }
            }
        }
        // The right half of a wide character is that character.
        let (spans, ..) = self.line(side, line)?;
        if let Some((start, _)) = cells(spans).find(|&(c, g)| c <= col && col < c + wrap::width(g))
        {
            col = start;
        }
        Some(Point { line, col })
    }

    /// The ends of the word at `at`: paths and addresses are one word.
    fn word_at(&self, side: Side, at: Point) -> Option<(Point, Point)> {
        let (spans, text, _) = self.line(side, at.line)?;
        let cells: Vec<(usize, &str)> = cells(spans)
            .filter(|&(col, _)| text.0 <= col && col < text.1)
            .collect();
        let part = |i: usize| {
            let g = cells[i].1;
            !g.trim().is_empty() && !g.contains(|c| "\"'`“”‘’()[]{}<>|│,;*".contains(c))
        };
        let i = cells.iter().position(|&(col, _)| col == at.col)?;
        if !part(i) {
            return None;
        }
        let start = (0..=i).rev().take_while(|&k| part(k)).last()?;
        let mut end = (i..cells.len()).take_while(|&k| part(k)).last()?;
        // The end of a sentence isn't part of its last word.
        while end > i && matches!(cells[end].1, "." | ":" | "!" | "?") {
            end -= 1;
        }
        let point = |k: usize| Point {
            line: at.line,
            col: cells[k].0,
        };
        Some((point(start), point(end)))
    }

    /// The ends of line `i`, with the lines it was wrapped from and onto.
    fn line_at(&self, side: Side, i: usize) -> (Point, Point) {
        let goes_on = |i: usize| {
            self.line(side, i)
                .is_some_and(|(_, _, join)| matches!(join, Join::Space | Join::Word))
        };
        // The gap below a line of a big heading is passed over.
        let skip = |i: usize| self.line(side, i).is_some_and(|l| l.2 == Join::Skip);
        let (mut first, mut last) = (i, i);
        while first > 0 && goes_on(first) {
            first -= 1;
            while first > 0 && skip(first) {
                first -= 1;
            }
        }
        loop {
            let mut next = last + 1;
            while skip(next) {
                next += 1;
            }
            if !goes_on(next) {
                break;
            }
            last = next;
        }
        let from = Point {
            line: first,
            col: 0,
        };
        let to = Point {
            line: last,
            col: usize::from(u16::MAX),
        };
        (from, to)
    }
}

/// The characters of a line, each with the column it starts at.
fn cells<'a>(spans: &'a [Span<'static>]) -> impl Iterator<Item = (usize, &'a str)> {
    let mut col = 0;
    spans
        .iter()
        .flat_map(|s| s.content.graphemes(true))
        .map(move |g| {
            let at = col;
            col += wrap::width(g);
            (at, g)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use ratatui::layout::Rect;

    fn open(md: &str, width: u16) -> Doc {
        let mut doc = Doc::new(md.into());
        doc.layout(width.into(), &Theme::plain());
        doc.layout_source(width.into(), &Theme::plain());
        doc.height = 30;
        doc.rendered_area = Rect::new(0, 0, width, 30);
        doc.source_area = Rect::new(100, 0, width, 30);
        doc
    }

    fn dragged(doc: &mut Doc, from: (u16, u16), to: (u16, u16)) -> Option<String> {
        assert!(doc.press(from.0, from.1, Unit::Char));
        doc.drag(to.0, to.1);
        doc.release();
        doc.selected_text()
    }

    fn clicked(doc: &mut Doc, x: u16, y: u16, unit: Unit) -> Option<String> {
        doc.press(x, y, unit);
        doc.release();
        doc.selected_text()
    }

    #[test]
    fn selects_part_of_a_line_either_way_round() {
        let mut doc = open("one two three\n", 40);
        assert_eq!(dragged(&mut doc, (4, 0), (6, 0)).unwrap(), "two");
        assert_eq!(dragged(&mut doc, (6, 0), (4, 0)).unwrap(), "two");
        // Past the end, and below it.
        assert_eq!(dragged(&mut doc, (8, 0), (30, 0)).unwrap(), "three");
        assert_eq!(dragged(&mut doc, (8, 0), (0, 9)).unwrap(), "three");
        // A click selects nothing.
        assert_eq!(dragged(&mut doc, (4, 0), (4, 0)), None);
    }

    #[test]
    fn joins_wrapped_lines_but_not_others() {
        let mut doc = open("aaa bbb ccc\\\nddd\n\neee\n", 8);
        // aaa bbb / ccc / ddd / (blank) / eee
        assert_eq!(
            dragged(&mut doc, (4, 0), (7, 4)).unwrap(),
            "bbb ccc\nddd\n\neee"
        );
        let mut doc = open("abcdefghij\n", 4);
        assert_eq!(dragged(&mut doc, (1, 0), (1, 2)).unwrap(), "bcdefghij");
    }

    #[test]
    fn leaves_out_what_is_drawn_around_the_text() {
        let mut doc = open("> one two three\n", 9);
        assert_eq!(dragged(&mut doc, (0, 0), (8, 1)).unwrap(), "one two three");
        // List markers are text; so is the indent of what's nested.
        let mut doc = open("- a\n  - b\n- c\n", 20);
        assert_eq!(
            dragged(&mut doc, (0, 0), (9, 2)).unwrap(),
            "• a\n  ◦ b\n• c"
        );
        // Code, without the room at its left, joined where it's wrapped.
        let mut doc = open("```\nab cd ef\n  gh\n```\n", 10);
        assert_eq!(dragged(&mut doc, (0, 0), (9, 2)).unwrap(), "ab cd ef\n  gh");
        let mut doc = open("```\nab cd ef\n```\n", 7);
        assert_eq!(dragged(&mut doc, (0, 0), (9, 2)).unwrap(), "ab cd ef");
        // The rule under a heading.
        let mut doc = open("# T\n\nx\n", 10);
        assert_eq!(dragged(&mut doc, (0, 0), (9, 3)).unwrap(), "T\n\nx");
        // The borders between a table's rows.
        let mut doc = open("| a |\n|---|\n| b |\n", 10);
        assert_eq!(dragged(&mut doc, (0, 0), (9, 4)).unwrap(), "│ a │\n│ b │");
    }

    #[test]
    fn selects_wide_characters_whole() {
        let mut doc = open("a漢字b\n", 20);
        assert_eq!(dragged(&mut doc, (2, 0), (3, 0)).unwrap(), "漢字");
    }

    #[test]
    fn clicks_select_words_and_lines() {
        let mut doc = open("see (src/tui/mod.rs), or that.\n\nnext\n", 22);
        let word = clicked(&mut doc, 9, 0, Unit::Word);
        assert_eq!(word.unwrap(), "src/tui/mod.rs");
        assert_eq!(clicked(&mut doc, 4, 1, Unit::Word).unwrap(), "that");
        assert_eq!(clicked(&mut doc, 3, 0, Unit::Word), None);
        let line = clicked(&mut doc, 0, 1, Unit::Line);
        assert_eq!(line.unwrap(), "see (src/tui/mod.rs), or that.");
    }

    #[test]
    fn selects_the_source_as_written() {
        let mut doc = open("**one** two three\n\n- x\n", 12);
        // The line numbers take two columns.
        assert_eq!(dragged(&mut doc, (102, 0), (108, 0)).unwrap(), "**one**");
        let all = dragged(&mut doc, (100, 0), (111, 9));
        assert_eq!(all.unwrap(), "**one** two three\n\n- x");
    }

    #[test]
    fn dragging_past_the_edge_scrolls() {
        let md: String = (0..50).map(|n| format!("p{n}\n\n")).collect();
        let mut doc = open(&md, 20);
        doc.height = 10;
        doc.rendered_area = Rect::new(0, 1, 20, 10);
        doc.press(0, 1, Unit::Char);
        assert!(!doc.drag_scroll(5));
        for _ in 0..4 {
            assert!(doc.drag_scroll(11));
        }
        doc.drag(19, 11);
        assert_eq!(doc.top, 4);
        let text = doc.selected_text().unwrap();
        assert!(
            text.starts_with("p0\n\np1") && text.ends_with("p6"),
            "{text}"
        );
    }
}
