//! `mrq_core::diff::annotate`: the merged tree, printed by [`show`] as one line per block
//! with `{+inserted+}`, `[-deleted-]` and `<notes>`.

use mrq_core::Document;
use mrq_core::ast::{NodeId, NodeKind};
use mrq_core::diff::{self, Change, Hidden, LineChange};
use mrq_core::document::DocumentOptions;

fn annotate(old: &str, new: &str) -> diff::Annotated {
    diff::annotate(&Document::parse(old), &Document::parse(new))
}

fn write(doc: &Document, id: NodeId, out: &mut String) {
    let ast = doc.ast();
    let (open, close) = match doc.change(id) {
        Some(Change::Inserted) => ("{+", "+}".to_owned()),
        Some(Change::Deleted) => ("[-", "-]".to_owned()),
        Some(Change::Note(note)) => ("", format!("<{note}>")),
        _ => ("", String::new()),
    };
    out.push_str(open);
    let kind = ast.kind(id);
    let (before, after) = match kind {
        NodeKind::Heading(h) => ("#".repeat(h.level.into()) + " ", ""),
        NodeKind::ListItem(_) => ("* ".to_owned(), ""),
        NodeKind::BlockQuote => ("> ".to_owned(), ""),
        NodeKind::TableCell => ("|".to_owned(), ""),
        NodeKind::Strong => ("**".to_owned(), "**"),
        NodeKind::Emphasis => ("_".to_owned(), "_"),
        NodeKind::Link(link) => ("(".to_owned(), if link.url.is_empty() { "" } else { ")" }),
        NodeKind::Text(text) => (text.clone(), ""),
        NodeKind::Code(code) => (format!("`{code}`"), ""),
        NodeKind::HtmlInline(html) | NodeKind::HtmlBlock(html) => (html.clone(), ""),
        NodeKind::SoftBreak => ("/".to_owned(), ""),
        NodeKind::ThematicBreak => ("---".to_owned(), ""),
        NodeKind::FootnoteReference(r) => (format!("[^{}]", r.label), ""),
        NodeKind::CodeBlock(block) => {
            let text = match doc.change(id) {
                Some(Change::Code(lines)) => block
                    .literal
                    .lines()
                    .zip(lines)
                    .map(|(line, change)| match change {
                        LineChange::Equal => format!(" {line}\n"),
                        LineChange::Inserted => format!("+{line}\n"),
                        LineChange::Deleted => format!("-{line}\n"),
                    })
                    .collect(),
                _ => block.literal.clone(),
            };
            (text, "")
        }
        _ => (String::new(), ""),
    };
    out.push_str(&before);
    let block = |id: NodeId| {
        !matches!(ast.kind(id), NodeKind::TableCell | NodeKind::FrontMatter(_))
            && ast.kind(id).is_block()
    };
    for (i, &child) in ast.children(id).iter().enumerate() {
        if i > 0 && block(child) {
            out.push('\n');
        }
        write(doc, child, out);
    }
    out.push_str(after);
    out.push_str(&close);
}

fn show(old: &str, new: &str) -> String {
    let doc = annotate(old, new).document;
    let mut out = String::new();
    write(&doc, doc.ast().root(), &mut out);
    out
}

#[test]
fn changed_words_are_marked_not_the_paragraph() {
    assert_eq!(
        show(
            "The quick brown fox jumps.\n",
            "The slow red fox jumps high.\n"
        ),
        "The [-quick brown-]{+slow red+} fox jumps{+ high+}."
    );
}

#[test]
fn formatting_that_does_not_show_is_no_change() {
    let old =
        "# T\n\nA long\nline.\n\n* a\n* b\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n[x][r]\n\n[r]: u\n";
    let new = "T\n=\n\nA long line.\n\n- a\n- b\n\n| a   | b   |\n|-----|-----|\n| 1   | 2   |\n\n[x](u)\n";
    let out = annotate(old, new);
    assert!(!out.document.has_changes(), "{}", show(old, new));
    assert_eq!(out.hidden, Vec::<Hidden>::new());
}

#[test]
fn markup_changes_replace_the_words_they_are_on() {
    assert_eq!(
        show("Keep this word here.\n", "Keep **this** word here.\n"),
        "Keep [-this-]**{+this+}** word here."
    );
}

#[test]
fn deleted_words_stay_inside_their_markup() {
    assert_eq!(
        show(
            "See **the old big rule** now.\n",
            "See **the new big rule** now.\n"
        ),
        "See **the [-old-]{+new+} big rule** now."
    );
}

#[test]
fn a_changed_link_destination_is_noted() {
    assert_eq!(
        show(
            "Read [the docs](a.md) now.\n",
            "Read [the docs](b.md) now.\n"
        ),
        "Read (the docs)<was a.md> now."
    );
    // Also when only the definition of a reference changed.
    assert_eq!(
        show(
            "Read [docs][d].\n\n[d]: a.md\n",
            "Read [docs][d].\n\n[d]: b.md\n"
        ),
        "Read (docs)<was a.md>."
    );
}

#[test]
fn list_items_are_compared_one_by_one() {
    assert_eq!(
        show(
            "- buy some milk\n- call Bob\n- sleep well\n",
            "- buy some oat milk\n- sleep well\n- write a letter\n"
        ),
        "* buy some {+oat +}milk\n[-* call Bob-]\n* sleep well\n{+* write a letter+}"
    );
}

#[test]
fn nested_items_and_quotes() {
    assert_eq!(
        show(
            "- top\n  - one two three\n  - gone\n\n> a quoted old line\n",
            "- top\n  - one 2 three\n\n> a quoted new line\n"
        ),
        "* top\n* one [-two-]{+2+} three\n[-* gone-]\n> a quoted [-old-]{+new+} line"
    );
}

#[test]
fn a_task_state_is_noted() {
    assert_eq!(
        show("- [ ] write it\n", "- [x] write it\n"),
        "* write it<was open>"
    );
}

#[test]
fn table_cells_rows_and_columns() {
    assert_eq!(
        show(
            "| k | v |\n|---|---|\n| a | 1 |\n| b | 2 |\n",
            "| k | v |\n|---|---|\n| a | 9 |\n| c | 3 |\n"
        ),
        "|k|v\n|a|[-1-]{+9+}\n|[-b-]|[-2-]\n|{+c+}|{+3+}"
    );
    assert_eq!(
        show(
            "| k | v |\n|---|---|\n| a | 1 |\n",
            "| k | new | v |\n|---|---|---|\n| a | x | 1 |\n"
        ),
        "|k|{+new+}|v\n|a|{+x+}|1"
    );
    assert_eq!(
        show(
            "| k | old | v |\n|---|---|---|\n| a | x | 1 |\n",
            "| k | v |\n|---|---|\n| a | 1 |\n"
        ),
        "|k|[-old-]|v\n|a|[-x-]|1"
    );
}

#[test]
fn code_is_compared_line_by_line() {
    assert_eq!(
        show(
            "```sh\nset -e\nmake all\nmake test\n```\n",
            "```sh\nset -e\nmake check\nmake test\n```\n"
        ),
        " set -e\n-make all\n+make check\n make test\n"
    );
}

#[test]
fn code_sides_give_both_versions_back() {
    use LineChange::{Deleted, Equal, Inserted};
    assert_eq!(
        diff::code_sides("a\nb\nc\n", &[Equal, Deleted, Inserted]),
        ("a\nb\n".to_owned(), "a\nc\n".to_owned())
    );
}

#[test]
fn unlike_blocks_are_deleted_and_inserted() {
    assert_eq!(
        show(
            "Same.\n\nNothing in common whatsoever.\n",
            "Same.\n\nTotally different words, right?\n\n---\n"
        ),
        "Same.\n[-Nothing in common whatsoever.-]\n{+Totally different words, right?+}\n{+---+}"
    );
}

#[test]
fn moved_and_renamed_sections() {
    assert_eq!(
        show(
            "# Guide\n\n## Usage\n\nCall it like this.\n\n# Reference\n\nAll of it.\n",
            "# Guide\n\n# Reference\n\nAll of it.\n\n## Usage\n\nCall it like that.\n"
        ),
        "# Guide\n# Reference\nAll of it.\n## Usage<moved from Guide>\nCall it like [-this-]{+that+}."
    );
    assert_eq!(
        show(
            "# Setup guide\n\nRun it now.\n",
            "## Install guide\n\nRun it now.\n"
        ),
        "## [-Setup-]{+Install+} guide<was level 1>\nRun it now."
    );
}

#[test]
fn removed_sections_stay_where_they_were() {
    assert_eq!(
        show(
            "# A\n\nx\n\n# B\n\ny\n\n# C\n\nz\n",
            "# A\n\nx\n\n# C\n\nz\n"
        ),
        "# A\nx\n[-# B-]\n[-y-]\n# C\nz"
    );
}

#[test]
fn anchors_are_those_of_the_new_document() {
    let new = Document::parse("# Same\n\nnew\n\n# Other\n\nb\n");
    let old = Document::parse("# Gone\n\n1\n\n# Same\n\nold\n\n# Same\n\nmore\n\n# Other\n\nb\n");
    let merged = diff::annotate(&old, &new).document;
    let anchors = |doc: &Document| -> Vec<String> {
        doc.anchors().iter().map(|(_, a)| a.to_owned()).collect()
    };
    assert_eq!(anchors(&merged), anchors(&new));
    for (heading, _) in merged.anchors().iter() {
        assert_ne!(merged.change(heading), Some(&Change::Deleted));
    }
}

#[test]
fn current_text_leaves_deletions_out() {
    let merged = annotate("# The old title\n", "# The new title\n").document;
    let heading = merged.ast().children(merged.ast().root())[0];
    assert_eq!(merged.ast().text(heading), "The oldnew title");
    assert_eq!(merged.current_text(heading), "The new title");
    assert_eq!(merged.toc()[0].text, "The new title");
}

#[test]
fn what_cannot_be_marked_is_reported() {
    let hidden = |old: &str, new: &str| annotate(old, new).hidden;
    assert_eq!(
        hidden("---\ntitle: a\n---\nx\n", "---\ntitle: b\n---\nx\n"),
        [Hidden::Frontmatter]
    );
    assert_eq!(
        hidden("<p>a</p>\n\nx\n", "<p>b</p>\n\nx\n"),
        [Hidden::RawHtml]
    );
    // Tags are never marked, the text between them is.
    assert_eq!(
        show("a <b>bold</b> word\n", "a <i>bold</i> word\n"),
        "a <i>bold</i> word"
    );
}

#[test]
fn text_without_spaces_is_compared_by_character() {
    assert_eq!(
        show("今日は天気がいい。\n", "今日は気分がいい。\n"),
        "今日は[-天-]気{+分+}がいい。"
    );
}

#[test]
fn footnotes_pair_up_by_label() {
    assert_eq!(
        show(
            "A[^1].\n\n[^1]: old\n",
            "A[^1].\n\n[^1]: entirely new text\n"
        ),
        "A[^1].\n[-old-]\n{+entirely new text+}"
    );
}

/// Definitions usually end the document, so a new last section takes them over.
#[test]
fn a_footnote_in_another_section_is_the_same() {
    assert_eq!(
        show(
            "# A\n\nx[^1]\n\n[^1]: the note\n\n[^2]: gone\n",
            "# A\n\nx[^1]\n\n# B\n\ny\n\n[^1]: the note\n"
        ),
        "# A\nx[^1]\n[-[-gone-]-]\n{+# B+}\n{+y+}\nthe note"
    );
}

#[test]
fn new_and_emptied_documents() {
    assert_eq!(show("", "# A\n\nb\n"), "{+# A+}\n{+b+}");
    assert_eq!(show("# A\n\nb\n", ""), "[-# A-]\n[-b-]");
    assert!(!annotate("", "").document.has_changes());
}

/// Dropping the deletions gives the new document's text back, whatever changed.
#[test]
fn the_new_text_is_kept() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let options = DocumentOptions::new();
    for name in [
        "move",
        "rename",
        "insert",
        "delete",
        "edit",
        "move-edit",
        "rename-edit",
    ] {
        let load = |side: &str| {
            options
                .load(dir.join(format!("tests/fixtures/diff/{name}.{side}.md")))
                .unwrap()
        };
        let (old, new) = (load("old"), load("new"));
        for (old, new) in [(&old, &new), (&new, &old)] {
            let merged = diff::annotate(old, new).document;
            assert!(merged.has_changes(), "{name}");
            assert_eq!(
                merged.current_text(merged.ast().root()),
                new.ast().text(new.ast().root()),
                "{name}"
            );
        }
        assert!(!diff::annotate(&new, &new).document.has_changes(), "{name}");
    }
}
