// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Markdown+ documents: Markdown as GitHub renders it, read into a form any
//! renderer can draw (lsmd's terminal one, or a window's), with the links,
//! diagrams and pictures that come with it.

pub mod code;
#[cfg(feature = "diagrams")]
pub mod diagram;
pub mod links;

pub use comrak;
use comrak::nodes::NodeValue;
use comrak::{Node, Options};

/// GitHub-flavored Markdown, plus the extensions GitHub renders.
pub fn options() -> Options<'static> {
    let mut options = Options::default();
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

/// The text of a node's descendants with formatting dropped (image alt text).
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
