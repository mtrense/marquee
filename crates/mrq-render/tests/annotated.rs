//! Documents annotated by `mrq_core::diff::annotate` in the HTML and ANSI backends, and
//! that Typst compiles them.

use mrq_core::Document;
use mrq_core::diff::annotate;
use mrq_render::Theme;
use mrq_render::ansi::{AnsiOptions, AnsiRenderer, Capabilities, ColorLevel};
use mrq_render::html::{HtmlOptions, HtmlRenderer};

const OLD: &str = "\
# Guide

The quick (brown) fox; it jumps.

## Usage

Read [the docs](a.md) first.

1. open the box
2. shake the box
3. close the box

- [ ] write it down

| k | v |
|---|---|
| a | 1 |

```sh
set -e
make all
```

> [!NOTE]
> Mind the old gap.

Nothing in common here.

# Reference

All of it[^1].

[^1]: An old footnote.
";

const NEW: &str = "\
# Guide

The slow (red) fox; it jumps high.

# Reference

All of it[^1].

## Usage

Read [the docs](b.md) first.

1. open the box
2. close the box

- [x] write it down

| k | v | w |
|---|---|---|
| a | 2 | x |

```sh
set -e
make check
```

> [!TIP]
> Mind the new gap.

---

[^1]: A new footnote.
";

fn merged(old: &str, new: &str) -> Document {
    annotate(&Document::parse(old), &Document::parse(new)).document
}

fn html(doc: &Document, fragment: bool) -> String {
    let options = HtmlOptions {
        fragment,
        ..HtmlOptions::default()
    };
    HtmlRenderer::new(&Theme::default(), options)
        .unwrap()
        .render(doc)
}

fn ansi(doc: &Document, markers: bool) -> String {
    let options = AnsiOptions {
        width: 60,
        diff_markers: markers,
        ..AnsiOptions::default()
    };
    let caps = Capabilities {
        color: if markers {
            ColorLevel::None
        } else {
            ColorLevel::TrueColor
        },
        ..Capabilities::plain()
    };
    AnsiRenderer::new(&Theme::default(), options)
        .unwrap()
        .render(doc)
        .to_ansi(&caps)
}

#[test]
fn html_marks_changes() {
    insta::assert_snapshot!("annotated_html", html(&merged(OLD, NEW), true));
}

#[test]
fn ansi_marks_changes_with_text_without_colors() {
    insta::assert_snapshot!("annotated_ansi_plain", ansi(&merged(OLD, NEW), true));
}

#[test]
fn ansi_paints_changes() {
    let out = ansi(&merged("one two\n", "one three\n"), false);
    assert_eq!(
        out,
        "one \u{1b}[0;9;38;2;192;28;40mtwo\u{1b}[0;38;2;26;127;55mthree\u{1b}[0m\n"
    );
}

#[test]
fn only_annotated_pages_get_the_rules() {
    let plain = html(&Document::parse(NEW), false);
    assert!(!plain.contains("diff-"), "{plain}");
    let page = html(&merged(OLD, NEW), false);
    assert!(page.contains(".diff-line.diff-ins::before"));
    // The title is that of the new version.
    let page = html(&merged("# Old name\n", "# New name\n"), false);
    assert!(page.contains("<title>New name</title>"), "{page}");
}

/// Every tag is closed in the element it was opened in, also when highlighting spans
/// several lines.
#[test]
fn html_stays_well_formed() {
    let old = "```rust\n/* a\n   b\n   c */\nfn x() {}\n```\n\n- **a _b_** c\n";
    let new = "```rust\n/* a\n   B\n   c */\nfn y() {}\n```\n\n- **a _d_ e** c\n";
    for doc in [merged(old, new), merged(new, old), merged(OLD, NEW)] {
        let html = html(&doc, true);
        let mut open: Vec<&str> = Vec::new();
        for tag in html.split('<').skip(1) {
            let tag = tag.split('>').next().unwrap();
            if tag.ends_with('/') || tag.starts_with('!') {
                continue;
            }
            if let Some(name) = tag.strip_prefix('/') {
                assert_eq!(open.pop(), Some(name), "{html}");
            } else {
                open.push(tag.split(' ').next().unwrap());
            }
        }
        assert_eq!(open, Vec::<&str>::new(), "{html}");
    }
}

#[test]
fn a_changed_diagram_is_shown_twice() {
    let doc = merged(
        "```dot\ndigraph { a -> b }\n```\n",
        "```dot\ndigraph { a -> c }\n```\n",
    );
    let hook = |block: &mrq_core::ast::CodeBlock,
                _: &mut mrq_render::html::CodeBlockContext<'_>| {
        Some(format!("<svg>{}</svg>", block.literal.trim().len()))
    };
    let options = HtmlOptions {
        fragment: true,
        ..HtmlOptions::default()
    };
    let html = HtmlRenderer::new(&Theme::default(), options)
        .unwrap()
        .with_code_hook(hook)
        .render(&doc);
    assert_eq!(
        html,
        "<del class=\"diff-block\">\n<svg>18</svg>\n</del>\n<ins class=\"diff-block\">\n<svg>18</svg>\n</ins>\n"
    );
}

#[cfg(feature = "pdf")]
mod pdf {
    use super::*;
    use mrq_render::pdf::{PdfOptions, PdfRenderer};

    #[test]
    fn pdf_compiles() {
        let renderer = PdfRenderer::new(&Theme::default(), PdfOptions::default()).unwrap();
        for (old, new) in [(OLD, NEW), (NEW, OLD), ("", NEW), (OLD, "")] {
            let out = renderer
                .render_with_diagnostics(&merged(old, new))
                .unwrap_or_else(|err| panic!("{err}"));
            assert!(out.pdf.starts_with(b"%PDF"));
        }
    }
}

#[test]
fn toc_shows_the_new_headings_only() {
    let doc = merged(
        "# Guide\n\n## Old way\n\nGone.\n\n## Usage\n\nText.\n",
        "# Guide\n\n## Usage notes\n\nText.\n\n## Fresh\n\nNew.\n",
    );
    let options = HtmlOptions {
        toc: true,
        ..HtmlOptions::default()
    };
    let page = HtmlRenderer::new(&Theme::default(), options)
        .unwrap()
        .render(&doc);
    let (_, rest) = page.split_once("<nav").unwrap();
    let (nav, body) = rest.split_once("</nav>").unwrap();
    assert!(!nav.contains("Old way"), "{nav}");
    assert!(body.contains("Old way"), "{body}");
    for (slug, text) in [("usage-notes", "Usage notes"), ("fresh", "Fresh")] {
        assert!(
            nav.contains(&format!("<a href=\"#{slug}\">{text}</a>")),
            "{nav}"
        );
        assert!(body.contains(&format!("id=\"{slug}\"")), "{body}");
    }
}
