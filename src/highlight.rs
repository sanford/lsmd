//! Syntax highlighting for code blocks.

use crate::theme::Theme;
use omarchy_theme::{Palette, Rgb};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use syntect::highlighting::{
    Color, FontStyle, ScopeSelectors, StyleModifier, Theme as SyntaxTheme, ThemeItem, ThemeSettings,
};

fn syntax_theme(theme: &Theme) -> &SyntaxTheme {
    theme
        .syntax
        .as_ref()
        .unwrap_or_else(|| mdplus::code::builtin_theme(theme.dark))
}

/// A syntax theme in an Omarchy palette's colors, scope for scope what
/// Omarchy's own Helix template picks.
pub fn palette_theme(p: &Palette) -> SyntaxTheme {
    let italic = FontStyle::ITALIC;
    let bold = FontStyle::BOLD;
    let none = FontStyle::empty();
    let rules: [(&str, Rgb, FontStyle); 29] = [
        ("comment", p.ansi(8), italic),
        // Quotes and comment markers go with what they mark.
        (
            "punctuation - punctuation.definition.string - punctuation.definition.comment",
            p.ansi(8),
            none,
        ),
        ("keyword, storage", p.magenta(), none),
        ("keyword.control", p.magenta(), italic),
        ("keyword.operator", p.cyan(), none),
        ("string", p.green(), none),
        ("string.regexp", p.magenta(), none),
        ("constant", p.yellow(), none),
        ("constant.character", p.cyan(), none),
        ("constant.character.escape", p.magenta(), none),
        (
            "entity.name.function, support.function, meta.function-call",
            p.blue(),
            none,
        ),
        (
            "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum",
            p.yellow(),
            none,
        ),
        ("support.type, support.class", p.yellow(), none),
        (
            "entity.name.namespace, entity.name.module",
            p.yellow(),
            italic,
        ),
        ("variable.parameter", p.magenta(), italic),
        ("variable.language", p.red(), none),
        ("variable.other.member", p.blue(), none),
        ("entity.name.tag", p.blue(), none),
        ("entity.other.attribute-name", p.yellow(), none),
        ("markup.heading", p.red(), bold),
        (
            "punctuation.definition.list_item, punctuation.definition.list",
            p.cyan(),
            none,
        ),
        ("markup.bold", p.red(), bold),
        ("markup.italic", p.red(), italic),
        ("markup.raw", p.green(), none),
        ("markup.quote", p.magenta(), none),
        ("markup.underline.link", p.blue(), italic),
        ("markup.inserted", p.green(), none),
        ("markup.deleted", p.red(), none),
        ("markup.changed", p.blue(), none),
    ];
    let color = |c: Rgb| Color {
        r: c.r,
        g: c.g,
        b: c.b,
        a: 0xff,
    };
    SyntaxTheme {
        name: Some("omarchy".to_string()),
        settings: ThemeSettings {
            foreground: Some(color(p.foreground())),
            ..ThemeSettings::default()
        },
        scopes: rules
            .into_iter()
            .map(|(scope, fg, font_style)| ThemeItem {
                scope: scope.parse::<ScopeSelectors>().expect("valid selector"),
                style: StyleModifier {
                    foreground: Some(color(fg)),
                    background: None,
                    font_style: Some(font_style),
                },
            })
            .collect(),
        ..SyntaxTheme::default()
    }
}

/// Highlights `code`, returning one line of spans per source line, with
/// tabs expanded. Unknown languages come back unstyled (apart from `base`).
pub fn highlight(code: &str, lang: &str, theme: &Theme, base: Style) -> Vec<Vec<Span<'static>>> {
    let plain = |line: &str| vec![Span::styled(expand_tabs(line), base)];
    let tokens = if theme.color {
        mdplus::code::highlight(code, lang, syntax_theme(theme))
    } else {
        None
    };
    let Some(lines) = tokens else {
        let code = code.strip_suffix('\n').unwrap_or(code);
        return code.split('\n').map(plain).collect();
    };
    lines
        .into_iter()
        .map(|line| {
            line.into_iter()
                .map(|t| {
                    let [r, g, b] = t.rgb;
                    let mut s = base.fg(theme.rgb(r, g, b));
                    if t.bold {
                        s = s.add_modifier(Modifier::BOLD);
                    }
                    if t.italic {
                        s = s.add_modifier(Modifier::ITALIC);
                    }
                    Span::styled(expand_tabs(&t.text), s)
                })
                .collect()
        })
        .collect()
}

/// Replaces tabs with spaces up to the next multiple of 4 columns. Terminals
/// would do this themselves, but we need to know the width to wrap and pad.
pub fn expand_tabs(s: &str) -> String {
    if !s.contains('\t') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut col = 0;
    for c in s.chars() {
        if c == '\t' {
            let n = 4 - col % 4;
            out.extend(std::iter::repeat_n(' ', n));
            col += n;
        } else {
            out.push(c);
            col += crate::wrap::width(c.encode_utf8(&mut [0; 4]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_code_from_an_omarchy_palette() {
        let palette = Palette::parse(
            "background = \"#1a1b26\"\nforeground = \"#a9b1d6\"\nred = \"#f7768e\"\n\
             green = \"#9ece6a\"\nyellow = \"#e0af68\"\nblue = \"#7aa2f7\"\n\
             magenta = \"#ad8ee6\"\ncyan = \"#449dab\"\nlighter_background = \"#24283b\"\n",
        )
        .unwrap();
        let theme = Theme::new(crate::theme::Mode::Auto, true, Some(&palette));
        assert!(theme.dark);
        let rgb = |c: Rgb| theme.rgb(c.r, c.g, c.b);
        assert_eq!(theme.code_bg, Some(rgb(palette.lighter_background())));

        let line = &highlight(
            "let s = \"hi\"; // note\n",
            "rust",
            &theme,
            Style::default(),
        )[0];
        let fg = |text: &str| {
            line.iter()
                .find(|s| s.content.contains(text))
                .and_then(|s| s.style.fg)
        };
        assert_eq!(fg("let"), Some(rgb(palette.magenta())));
        assert_eq!(fg("hi"), Some(rgb(palette.green())));
        assert_eq!(fg("note"), Some(rgb(palette.ansi(8))));
    }

    #[test]
    fn expands_tabs_to_stops() {
        assert_eq!(expand_tabs("a\tb"), "a   b");
        assert_eq!(expand_tabs("\tx"), "    x");
    }
}
