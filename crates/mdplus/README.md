# mdplus

Markdown+ documents for Rust: GitHub-flavored Markdown read into blocks and
inline text that any renderer can lay out, a terminal's or a window's. It's
the part of [lsmd](https://github.com/sanford/lsmd) that isn't about the
terminal, and SuperCapture uses it to show notes.

```rust
let doc = mdplus::parse("---\ntype: note\n---\n# Trip plan\n\nPack the **camera**.\n");
assert_eq!(doc.front_matter.unwrap().get("type"), Some("note"));
for block in &doc.blocks {
    // Heading, Paragraph, List, Table, Code, Alert, Pictures, Footnote…
    // each with the source lines it came from.
}
```

What it reads: everything GitHub renders (tables, task lists, footnotes,
`> [!NOTE]` alerts, strikethrough, autolinks), `$math$`, description lists,
the `---` header, and the HTML READMEs start with (logos, badges,
`<details>`), as text and pictures.

Inline text says what it is (bold, code, a link) rather than how it looks;
the renderer picks the look. Every block knows its source lines, so a
renderer can show the source beside it, lined up.

With its default features:

- `highlight`: code in a syntax theme's colors (syntect, with bat's
  syntaxes and themes).
- `diagrams`: Mermaid diagrams and SVG files drawn to pixels
  (mermaid-rs-renderer and resvg).

`links` resolves links that point into the file system, and `html` reads
HTML blocks on their own.

Licensed under the [Mozilla Public License 2.0](LICENSE): use it in
anything, open or closed; changes to its own files stay open.
