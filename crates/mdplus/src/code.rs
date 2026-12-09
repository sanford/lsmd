// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Code blocks: the language a fence names, and (with the `highlight`
//! feature) its text in a syntax theme's colors.

/// The language named by a fence's info string: `rust` in "rust,ignore" or
/// "rust {.class}".
pub fn language(info: &str) -> &str {
    info.split([' ', ',', '{', '\t']).next().unwrap_or("")
}

/// Whether a fence's info string makes it a Mermaid diagram.
pub fn is_mermaid(info: &str) -> bool {
    info.split_whitespace()
        .next()
        .is_some_and(|lang| lang.eq_ignore_ascii_case("mermaid"))
}

#[cfg(feature = "highlight")]
pub use highlighting::*;

#[cfg(feature = "highlight")]
mod highlighting {
    use std::sync::OnceLock;
    use syntect::easy::HighlightLines;
    use syntect::highlighting::FontStyle;
    pub use syntect::highlighting::Theme;
    use syntect::parsing::SyntaxSet;
    use syntect::util::LinesWithEndings;
    use two_face::theme::EmbeddedThemeName;

    /// A run of code in one color.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Token {
        pub text: String,
        pub rgb: [u8; 3],
        pub bold: bool,
        pub italic: bool,
    }

    /// The syntax definitions take a few milliseconds to load, so they're
    /// only loaded for documents that have code in them.
    pub fn syntaxes() -> &'static SyntaxSet {
        static SET: OnceLock<SyntaxSet> = OnceLock::new();
        SET.get_or_init(two_face::syntax::extra_newlines)
    }

    /// One Half, dark or light.
    pub fn builtin_theme(dark: bool) -> &'static Theme {
        static DARK: OnceLock<Theme> = OnceLock::new();
        static LIGHT: OnceLock<Theme> = OnceLock::new();
        let (cell, name) = if dark {
            (&DARK, EmbeddedThemeName::OneHalfDark)
        } else {
            (&LIGHT, EmbeddedThemeName::OneHalfLight)
        };
        cell.get_or_init(|| two_face::theme::extra().get(name).clone())
    }

    /// `code` in `theme`'s colors, a line of tokens per source line, line
    /// endings left off. `None` when `lang` isn't one it knows.
    pub fn highlight(code: &str, lang: &str, theme: &Theme) -> Option<Vec<Vec<Token>>> {
        let code = code.strip_suffix('\n').unwrap_or(code);
        if lang.is_empty() {
            return None;
        }
        let set = syntaxes();
        let syntax = set.find_syntax_by_token(lang)?;
        let mut hl = HighlightLines::new(syntax, theme);
        let mut out = Vec::new();
        for line in LinesWithEndings::from(code) {
            let Ok(ranges) = hl.highlight_line(line, set) else {
                let text = line.trim_end_matches(['\n', '\r']).to_string();
                let fg = theme
                    .settings
                    .foreground
                    .unwrap_or(syntect::highlighting::Color::WHITE);
                out.push(vec![Token {
                    text,
                    rgb: [fg.r, fg.g, fg.b],
                    bold: false,
                    italic: false,
                }]);
                continue;
            };
            let tokens = ranges
                .into_iter()
                .filter_map(|(style, text)| {
                    let text = text.trim_end_matches(['\n', '\r']);
                    if text.is_empty() {
                        return None;
                    }
                    let fg = style.foreground;
                    Some(Token {
                        text: text.to_string(),
                        rgb: [fg.r, fg.g, fg.b],
                        bold: style.font_style.contains(FontStyle::BOLD),
                        italic: style.font_style.contains(FontStyle::ITALIC),
                    })
                })
                .collect();
            out.push(tokens);
        }
        if out.is_empty() {
            out.push(Vec::new());
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_info_strings() {
        assert_eq!(language("rust,ignore"), "rust");
        assert_eq!(language("python {.numberLines}"), "python");
        assert_eq!(language(""), "");
    }

    #[cfg(feature = "highlight")]
    #[test]
    fn colors_code_and_leaves_the_unknown() {
        let lines = highlight("let x = 1;\nlet y = 2;\n", "rust", builtin_theme(true)).unwrap();
        assert_eq!(lines.len(), 2);
        let words: String = lines[0].iter().map(|t| t.text.as_str()).collect();
        assert_eq!(words, "let x = 1;");
        assert!(
            lines[0]
                .iter()
                .map(|t| t.rgb)
                .collect::<std::collections::HashSet<_>>()
                .len()
                > 1
        );
        assert!(highlight("x", "no-such-language", builtin_theme(true)).is_none());
    }
}
