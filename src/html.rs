//! The HTML people put in Markdown, read by mdplus, in the theme's styles.

use crate::theme::Theme;
use crate::wrap::Piece;
use mdplus::Inline;
use ratatui::style::{Modifier, Style};

/// A block of HTML as wrappable pieces.
pub fn block(html: &str, theme: &Theme) -> Vec<Piece> {
    mdplus::html::block(html)
        .into_iter()
        .filter_map(|i| piece(i, theme))
        .collect()
}

/// The piece for one inline tag, if it has any visible effect.
pub fn inline(tag: &str, theme: &Theme) -> Option<Piece> {
    piece(mdplus::html::inline(tag)?, theme)
}

fn piece(inline: Inline, theme: &Theme) -> Option<Piece> {
    Some(match inline {
        Inline::Text(text, style) => Piece::Text(text, styled(style, theme)),
        Inline::Break => Piece::Break,
        Inline::Image { alt, .. } => Piece::Text(image_label(&alt), theme.key()),
        _ => return None,
    })
}

/// How an image that isn't shown reads: `[image: alt]`.
pub fn image_label(alt: &str) -> String {
    if alt.is_empty() {
        "[image]".into()
    } else {
        format!("[image: {alt}]")
    }
}

/// A run of HTML's text in the theme's styles.
fn styled(s: mdplus::Style, theme: &Theme) -> Style {
    let mut style = Style::default();
    if s.heading > 0 {
        style = style.patch(theme.heading(s.heading));
    }
    for (on, m) in [
        (s.bold, Modifier::BOLD),
        (s.italic, Modifier::ITALIC),
        (s.strike, Modifier::CROSSED_OUT),
        (s.underline, Modifier::UNDERLINED),
    ] {
        if on {
            style = theme.modifier(style, m);
        }
    }
    if s.code {
        style = style.patch(theme.inline_code());
    }
    if s.link {
        style = style.patch(theme.link());
    }
    style
}
