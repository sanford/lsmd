// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A document read into blocks and inline text, for any renderer to lay
//! out: what each piece is (a heading, a link, code), not how it looks.
//! Every block knows the source lines it came from, so a renderer can keep
//! the text and its source lined up.

use crate::code;
use comrak::nodes::{AlertType, ListDelimType, ListType, NodeValue, TableAlignment};
use comrak::{Anchorizer, Arena, Node, parse_document};

/// How deeply blocks, or inline text, may nest before the rest is kept as
/// plain text. Hostile files can nest thousands deep, which would overflow
/// the stack; nothing real comes near this.
const MAX_DEPTH: usize = 64;

/// A Markdown+ document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    /// The `---` header, if it has one.
    pub front_matter: Option<FrontMatter>,
    pub blocks: Vec<Block>,
    /// Link targets, as written, in order. [`Inline::LinkStart`] indexes it.
    pub links: Vec<String>,
}

/// The `---` header: `key: value` lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrontMatter {
    /// Its text, between the `---` lines.
    pub text: String,
    /// The 1-based source lines (first, last) it came from, `---` lines
    /// and all; its text starts on the line after the first.
    pub lines: (usize, usize),
}

impl FrontMatter {
    /// Its `key: value` lines, values trimmed; other lines are left out.
    pub fn fields(&self) -> impl Iterator<Item = (&str, &str)> {
        self.text.lines().filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            (!key.is_empty() && !key.starts_with([' ', '\t', '-', '#']))
                .then(|| (key.trim(), value.trim()))
        })
    }

    /// The value of `key`, with any quotes around it taken off.
    pub fn get(&self, key: &str) -> Option<&str> {
        let (_, value) = self.fields().find(|(k, _)| *k == key)?;
        let unquoted = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')));
        Some(unquoted.unwrap_or(value))
    }
}

/// A block, and the 1-based source lines (first, last) it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: BlockKind,
    pub lines: (usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockKind {
    Paragraph(Vec<Inline>),
    Heading {
        level: u8,
        text: Vec<Inline>,
        /// Its anchor, as GitHub makes them: `#getting-started`.
        slug: String,
    },
    Quote(Vec<Block>),
    /// GitHub's `> [!NOTE]` and the like.
    Alert {
        kind: Alert,
        /// The title it was given, or the kind's name.
        title: String,
        blocks: Vec<Block>,
    },
    List {
        /// The first number, for a numbered list.
        start: Option<usize>,
        /// `)` after the numbers rather than `.`.
        paren: bool,
        /// Its items aren't separated by blank lines.
        tight: bool,
        items: Vec<Item>,
    },
    /// Code; see [`code::is_mermaid`] for diagrams.
    Code {
        /// The fence's info string: `rust,ignore`.
        info: String,
        /// The language it names: `rust`.
        lang: String,
        text: String,
        /// The 1-based source line of its first line of code.
        first: usize,
    },
    /// HTML, as written; [`crate::html`] reads it.
    Html(String),
    Rule,
    Table {
        align: Vec<Align>,
        /// The header row first.
        rows: Vec<Row>,
    },
    /// A paragraph of nothing but pictures (each maybe a link), and the
    /// paragraph as text, for a renderer that can't show them.
    Pictures {
        pictures: Vec<Picture>,
        text: Vec<Inline>,
    },
    Footnote {
        name: String,
        blocks: Vec<Block>,
    },
    Definitions(Vec<Definition>),
}

/// A term, and what it means.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    /// `None` for more of what the term before it means.
    pub term: Option<Vec<Inline>>,
    /// The term's 1-based source line.
    pub line: usize,
    pub details: Vec<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// A task list item: done or not.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
    /// Its 1-based first source line.
    pub line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub header: bool,
    pub cells: Vec<Vec<Inline>>,
    /// Its 1-based source line.
    pub line: usize,
}

/// A picture to show: Markdown's `![alt](url)` or an `<img>` tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub url: String,
    /// Its alt text, formatting dropped.
    pub alt: String,
    /// The size an `<img>` tag asks for, in pixels.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// It's an `<img>` tag.
    pub tag: bool,
}

/// A run of inline text, or a mark in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(String, Style),
    /// A hard line break.
    Break,
    /// The text up to the next `LinkEnd` links to [`Document::links`]`[id]`.
    LinkStart(usize),
    LinkEnd,
    /// A picture in a line of text, which a renderer may show as its alt.
    /// `tag`: it's an `<img>` tag.
    Image {
        url: String,
        alt: String,
        style: Style,
        tag: bool,
    },
    /// `[^name]`.
    FootnoteRef(String),
}

/// What a run of text is, for a renderer to style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
    /// `==marked==`.
    pub highlight: bool,
    /// `||spoiler||`.
    pub spoiler: bool,
    /// Inline code (and `<kbd>` and the like).
    pub code: bool,
    /// `$math$`, kept as its source.
    pub math: bool,
    /// Inside a link.
    pub link: bool,
    /// Inside an HTML heading: its level.
    pub heading: u8,
}

/// GitHub-flavored Markdown, plus the extensions GitHub renders.
pub fn options() -> comrak::Options<'static> {
    let mut options = comrak::Options::default();
    let ext = &mut options.extension;
    ext.strikethrough = true;
    ext.table = true;
    ext.autolink = true;
    ext.tasklist = true;
    ext.footnotes = true;
    ext.alerts = true;
    ext.math_dollars = true;
    ext.description_lists = true;
    ext.front_matter_delimiter = Some("---".into());
    options
}

/// Reads `md`.
pub fn parse(md: &str) -> Document {
    let arena = Arena::new();
    let root = parse_document(&arena, md, &options());
    let mut r = Reader {
        doc: Document::default(),
        anchors: Anchorizer::new(),
        depth: 0,
    };
    r.doc.blocks = r.blocks(root);
    r.doc
}

/// The text of a node's descendants with formatting dropped (alt text).
pub fn plain_text(node: Node<'_>) -> String {
    let mut s = String::new();
    for d in node.descendants().skip(1) {
        match &d.data().value {
            NodeValue::Text(t) => s.push_str(t),
            NodeValue::Code(c) => s.push_str(&c.literal),
            NodeValue::SoftBreak | NodeValue::LineBreak => s.push(' '),
            _ => {}
        }
    }
    s
}

/// The text of inline runs with formatting dropped.
pub fn inline_text(inlines: &[Inline]) -> String {
    let mut s = String::new();
    for i in inlines {
        match i {
            Inline::Text(t, _) => s.push_str(t),
            Inline::Break => s.push(' '),
            Inline::Image { alt, .. } => s.push_str(alt),
            _ => {}
        }
    }
    s
}

struct Reader {
    doc: Document,
    anchors: Anchorizer,
    depth: usize,
}

impl Reader {
    fn blocks(&mut self, node: Node<'_>) -> Vec<Block> {
        let mut out = Vec::new();
        for child in node.children() {
            self.block(child, &mut out);
        }
        out
    }

    fn block(&mut self, node: Node<'_>, out: &mut Vec<Block>) {
        let pos = node.data().sourcepos;
        let lines = (pos.start.line, pos.end.line);
        if self.depth >= MAX_DEPTH {
            let text = plain_text(node);
            out.push(Block {
                kind: BlockKind::Paragraph(vec![Inline::Text(text, Style::default())]),
                lines,
            });
            return;
        }
        self.depth += 1;
        let kind = self.block_kind(node, out);
        self.depth -= 1;
        if let Some(kind) = kind {
            out.push(Block { kind, lines });
        }
    }

    /// The block `node` is, or `None` where it's nothing, or its children
    /// were added to `out` in its place.
    fn block_kind(&mut self, node: Node<'_>, out: &mut Vec<Block>) -> Option<BlockKind> {
        let ast = node.data();
        Some(match &ast.value {
            NodeValue::FrontMatter(text) => {
                // Past the opening `---`, up to the closing one.
                let body: Vec<&str> = text
                    .lines()
                    .skip(1)
                    .take_while(|l| l.trim_end() != "---")
                    .collect();
                self.doc.front_matter = Some(FrontMatter {
                    text: body.join("\n"),
                    lines: (ast.sourcepos.start.line, ast.sourcepos.end.line),
                });
                return None;
            }
            NodeValue::Paragraph => match self.pictures(node) {
                Some(pictures) => BlockKind::Pictures {
                    pictures,
                    text: self.inlines(node),
                },
                None => BlockKind::Paragraph(self.inlines(node)),
            },
            NodeValue::Heading(h) => {
                let text = self.inlines(node);
                BlockKind::Heading {
                    level: h.level,
                    slug: self.anchors.anchorize(&plain_text(node)),
                    text,
                }
            }
            NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => {
                BlockKind::Quote(self.blocks(node))
            }
            NodeValue::Alert(alert) => {
                let kind = match alert.alert_type {
                    AlertType::Tip => Alert::Tip,
                    AlertType::Important => Alert::Important,
                    AlertType::Warning => Alert::Warning,
                    AlertType::Caution => Alert::Caution,
                    // Any kind added later reads as a note.
                    _ => Alert::Note,
                };
                let title = alert.title.clone().unwrap_or_else(|| {
                    match kind {
                        Alert::Note => "Note",
                        Alert::Tip => "Tip",
                        Alert::Important => "Important",
                        Alert::Warning => "Warning",
                        Alert::Caution => "Caution",
                    }
                    .to_string()
                });
                BlockKind::Alert {
                    kind,
                    title,
                    blocks: self.blocks(node),
                }
            }
            NodeValue::List(list) => {
                let items = node
                    .children()
                    .map(|item| Item {
                        task: match &item.data().value {
                            NodeValue::TaskItem(t) => Some(t.symbol.is_some()),
                            _ => None,
                        },
                        line: item.data().sourcepos.start.line,
                        blocks: self.blocks(item),
                    })
                    .collect();
                BlockKind::List {
                    start: (list.list_type == ListType::Ordered).then_some(list.start),
                    paren: list.delimiter == ListDelimType::Paren,
                    tight: list.tight,
                    items,
                }
            }
            NodeValue::CodeBlock(c) => BlockKind::Code {
                lang: code::language(&c.info).to_string(),
                info: c.info.clone(),
                text: c.literal.clone(),
                first: ast.sourcepos.start.line + usize::from(c.fenced),
            },
            NodeValue::HtmlBlock(html) => BlockKind::Html(html.literal.clone()),
            NodeValue::ThematicBreak(_) => BlockKind::Rule,
            NodeValue::Table(table) => BlockKind::Table {
                align: table
                    .alignments
                    .iter()
                    .map(|a| match a {
                        TableAlignment::Left => Align::Left,
                        TableAlignment::Center => Align::Center,
                        TableAlignment::Right => Align::Right,
                        TableAlignment::None => Align::None,
                    })
                    .collect(),
                rows: node
                    .children()
                    .map(|row| Row {
                        header: matches!(row.data().value, NodeValue::TableRow(ref r) if r.header),
                        line: row.data().sourcepos.start.line,
                        cells: row.children().map(|cell| self.inlines(cell)).collect(),
                    })
                    .collect(),
            },
            NodeValue::FootnoteDefinition(def) => BlockKind::Footnote {
                name: def.name.clone(),
                blocks: self.blocks(node),
            },
            NodeValue::DescriptionList => {
                let mut defs = Vec::new();
                for item in node.children() {
                    let mut term = None;
                    let mut line = item.data().sourcepos.start.line;
                    let mut details = Vec::new();
                    for part in item.children() {
                        match part.data().value {
                            NodeValue::DescriptionTerm => {
                                term = Some(self.inlines(part));
                                line = part.data().sourcepos.start.line;
                            }
                            NodeValue::DescriptionDetails => {
                                details.extend(self.blocks(part));
                            }
                            _ => {}
                        }
                    }
                    defs.push(Definition {
                        term,
                        line,
                        details,
                    });
                }
                BlockKind::Definitions(defs)
            }
            // Anything else: what's in it.
            _ => {
                let inner = self.blocks(node);
                out.extend(inner);
                return None;
            }
        })
    }

    /// The pictures in a paragraph of nothing but pictures (Markdown's or
    /// `<img>` tags, each maybe a link). `None` if it has anything else.
    fn pictures(&self, node: Node<'_>) -> Option<Vec<Picture>> {
        let mut pictures = Vec::new();
        for child in node.children() {
            match &child.data().value {
                NodeValue::Image(link) => pictures.push(Picture {
                    url: link.url.clone(),
                    alt: plain_text(child),
                    width: None,
                    height: None,
                    tag: false,
                }),
                // A linked image, and nothing else in the link.
                NodeValue::Link(_) if child.children().count() == 1 => {
                    let image = child.first_child()?;
                    let NodeValue::Image(link) = &image.data().value else {
                        return None;
                    };
                    pictures.push(Picture {
                        url: link.url.clone(),
                        alt: plain_text(image),
                        width: None,
                        height: None,
                        tag: false,
                    });
                }
                NodeValue::HtmlInline(tag) => match crate::html::inline_img(tag) {
                    Some(img) => pictures.push(Picture {
                        url: img.src,
                        alt: img.alt,
                        width: img.width,
                        height: img.height,
                        tag: true,
                    }),
                    None if crate::html::invisible(tag) => {}
                    None => return None,
                },
                NodeValue::Text(t) if t.trim().is_empty() => {}
                NodeValue::SoftBreak | NodeValue::LineBreak => {}
                _ => return None,
            }
        }
        (!pictures.is_empty()).then_some(pictures)
    }

    fn inlines(&mut self, node: Node<'_>) -> Vec<Inline> {
        let mut out = Vec::new();
        let depth = self.depth;
        self.depth = 0;
        for child in node.children() {
            self.inline(child, Style::default(), &mut out);
        }
        self.depth = depth;
        out
    }

    fn inline(&mut self, node: Node<'_>, style: Style, out: &mut Vec<Inline>) {
        if self.depth >= MAX_DEPTH {
            out.push(Inline::Text(plain_text(node), style));
            return;
        }
        self.depth += 1;
        self.inline_inner(node, style, out);
        self.depth -= 1;
    }

    fn inline_inner(&mut self, node: Node<'_>, style: Style, out: &mut Vec<Inline>) {
        let with = |f: fn(&mut Style)| {
            let mut s = style;
            f(&mut s);
            s
        };
        match &node.data().value {
            NodeValue::Text(text) => out.push(Inline::Text(text.to_string(), style)),
            NodeValue::SoftBreak => out.push(Inline::Text(" ".into(), style)),
            NodeValue::LineBreak => out.push(Inline::Break),
            NodeValue::Code(c) => {
                out.push(Inline::Text(c.literal.clone(), with(|s| s.code = true)))
            }
            NodeValue::Math(m) => {
                out.push(Inline::Text(m.literal.clone(), with(|s| s.math = true)))
            }
            NodeValue::Emph(_) => self.children(node, with(|s| s.italic = true), out),
            NodeValue::Strong(_) => self.children(node, with(|s| s.bold = true), out),
            NodeValue::Strikethrough(_) => self.children(node, with(|s| s.strike = true), out),
            NodeValue::Underline | NodeValue::Insert => {
                self.children(node, with(|s| s.underline = true), out)
            }
            NodeValue::Highlight => self.children(node, with(|s| s.highlight = true), out),
            NodeValue::SpoileredText => self.children(node, with(|s| s.spoiler = true), out),
            NodeValue::Link(link) => {
                out.push(Inline::LinkStart(self.add_link(&link.url)));
                self.children(node, with(|s| s.link = true), out);
                out.push(Inline::LinkEnd);
            }
            NodeValue::WikiLink(link) => {
                out.push(Inline::LinkStart(self.add_link(&link.url)));
                self.children(node, with(|s| s.link = true), out);
                out.push(Inline::LinkEnd);
            }
            NodeValue::Image(link) => out.push(Inline::Image {
                url: link.url.clone(),
                alt: plain_text(node),
                style,
                tag: false,
            }),
            NodeValue::FootnoteReference(r) => out.push(Inline::FootnoteRef(r.name.clone())),
            NodeValue::HtmlInline(html) => out.extend(crate::html::inline(html)),
            NodeValue::Raw(text) => out.push(Inline::Text(text.clone(), style)),
            // Paragraphs inside description terms and anything unexpected.
            _ => self.children(node, style, out),
        }
    }

    fn children(&mut self, node: Node<'_>, style: Style, out: &mut Vec<Inline>) {
        for child in node.children() {
            self.inline(child, style, out);
        }
    }

    fn add_link(&mut self, url: &str) -> usize {
        self.doc.links.push(url.to_string());
        self.doc.links.len() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(style: Style, s: &str) -> Inline {
        Inline::Text(s.into(), style)
    }

    #[test]
    fn reads_a_note() {
        let md = "---\nsupercapture: note\ntype: bookmark\nurl: \"https://x.io/\"\n---\n\n# Trip *plan*\n\nPack the **camera** and [the list](list.md).\n\n- [x] Day 1\n- [ ] Day 2\n\n```rust\nfn main() {}\n```\n";
        let doc = parse(md);
        let fm = doc.front_matter.as_ref().unwrap();
        assert_eq!(fm.get("type"), Some("bookmark"));
        assert_eq!(fm.get("url"), Some("https://x.io/"));
        assert_eq!(fm.lines, (1, 5));
        assert_eq!(fm.text.lines().next(), Some("supercapture: note"));
        assert_eq!(doc.links, ["list.md"]);
        let kinds: Vec<_> = doc.blocks.iter().map(|b| (b.lines, &b.kind)).collect();
        let italic = Style {
            italic: true,
            ..Style::default()
        };
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        let link = Style {
            link: true,
            ..Style::default()
        };
        let plain = Style::default();
        assert_eq!(
            kinds[0],
            (
                (7, 7),
                &BlockKind::Heading {
                    level: 1,
                    slug: "trip-plan".into(),
                    text: vec![text(plain, "Trip "), text(italic, "plan")],
                }
            )
        );
        assert_eq!(
            kinds[1].1,
            &BlockKind::Paragraph(vec![
                text(plain, "Pack the "),
                text(bold, "camera"),
                text(plain, " and "),
                Inline::LinkStart(0),
                text(link, "the list"),
                Inline::LinkEnd,
                text(plain, "."),
            ])
        );
        let BlockKind::List {
            start,
            tight,
            items,
            ..
        } = kinds[2].1
        else {
            panic!("{:?}", kinds[2]);
        };
        assert_eq!((*start, *tight), (None, true));
        assert_eq!(
            items.iter().map(|i| (i.task, i.line)).collect::<Vec<_>>(),
            [(Some(true), 11), (Some(false), 12)]
        );
        assert_eq!(
            kinds[3],
            (
                (14, 16),
                &BlockKind::Code {
                    info: "rust".into(),
                    lang: "rust".into(),
                    text: "fn main() {}\n".into(),
                    first: 15,
                }
            )
        );
    }

    #[test]
    fn reads_alerts_tables_pictures_and_footnotes() {
        let md = "> [!WARNING]\n> Hot.\n\n| a | b |\n|:--|--:|\n| 1 | `2` |\n\n[![logo](l.png)](x) <img src=b.svg width=20>\n\nSee[^n].\n\n[^n]: A note.\n";
        let doc = parse(md);
        let BlockKind::Alert {
            kind,
            title,
            blocks,
        } = &doc.blocks[0].kind
        else {
            panic!()
        };
        assert_eq!(
            (*kind, title.as_str(), blocks.len()),
            (Alert::Warning, "Warning", 1)
        );
        let BlockKind::Table { align, rows } = &doc.blocks[1].kind else {
            panic!()
        };
        assert_eq!(align, &[Align::Left, Align::Right]);
        assert_eq!(
            rows.iter().map(|r| (r.header, r.line)).collect::<Vec<_>>(),
            [(true, 4), (false, 6)]
        );
        let code = Style {
            code: true,
            ..Style::default()
        };
        assert_eq!(rows[1].cells[1], [text(code, "2")]);
        let BlockKind::Pictures { pictures, .. } = &doc.blocks[2].kind else {
            panic!("{:?}", doc.blocks[2])
        };
        assert_eq!(
            pictures
                .iter()
                .map(|p| (p.url.as_str(), p.alt.as_str(), p.width))
                .collect::<Vec<_>>(),
            [("l.png", "logo", None), ("b.svg", "", Some(20))]
        );
        let BlockKind::Paragraph(p) = &doc.blocks[3].kind else {
            panic!()
        };
        assert_eq!(p[1], Inline::FootnoteRef("n".into()));
        assert!(matches!(&doc.blocks[4].kind, BlockKind::Footnote { name, .. } if name == "n"));
    }

    #[test]
    fn survives_deep_nesting() {
        let md = format!("{}x\n", "> ".repeat(500));
        let doc = parse(&md);
        assert_eq!(doc.blocks.len(), 1);
        let md = format!("{}x{}\n", "*".repeat(300), "*".repeat(300));
        parse(&md);
    }
}
