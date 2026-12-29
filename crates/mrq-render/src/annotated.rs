//! What the backends share to show an annotated document (`mrq render --diff`, see
//! [`mrq_core::diff::annotate`]).

use std::collections::HashMap;

use mrq_core::Document;
use mrq_core::ast::{CodeBlock, NodeId, NodeKind};
use mrq_core::diff::{Change, LineChange, code_sides};

use crate::highlight::{Highlighted, Highlighter};
use crate::html::render::footnote_key;

/// A mark on a whole node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Inserted,
    Deleted,
}

/// Whether all of `id` was inserted or deleted. For a footnote definition, which shows
/// nothing where it is, that is marked on its content.
pub(crate) fn mark(doc: &Document, id: NodeId) -> Option<Mark> {
    if matches!(doc.ast().kind(id), NodeKind::FootnoteDefinition(_)) {
        return None;
    }
    match doc.change(id) {
        Some(Change::Inserted) => Some(Mark::Inserted),
        Some(Change::Deleted) => Some(Mark::Deleted),
        _ => None,
    }
}

/// The remark on `id`.
pub(crate) fn note(doc: &Document, id: NodeId) -> Option<&str> {
    match doc.change(id) {
        Some(Change::Note(note)) => Some(note),
        _ => None,
    }
}

/// Footnote definitions by normalized label: the first one with that label, a deleted
/// one only if there is no other.
pub(crate) fn footnote_definitions(doc: &Document) -> HashMap<String, NodeId> {
    let ast = doc.ast();
    let mut definitions: HashMap<String, NodeId> = HashMap::new();
    for deleted in [false, true] {
        for id in ast.descendants(ast.root()) {
            if let NodeKind::FootnoteDefinition(def) = ast.kind(id)
                && (doc.change(id) == Some(&Change::Deleted)) == deleted
            {
                definitions.entry(footnote_key(&def.label)).or_insert(id);
            }
        }
    }
    definitions
}

/// The old and the new version of a merged code block.
pub(crate) fn code_versions(block: &CodeBlock, lines: &[LineChange]) -> (CodeBlock, CodeBlock) {
    let (old, new) = code_sides(&block.literal, lines);
    let with = |literal| CodeBlock {
        literal,
        ..block.clone()
    };
    (with(old), with(new))
}

/// The lines of a merged code block, taken in order from its `old` and `new` lines.
pub(crate) fn interleave<T>(
    old: impl IntoIterator<Item = T>,
    new: impl IntoIterator<Item = T>,
    lines: &[LineChange],
) -> Vec<T> {
    let (mut old, mut new) = (old.into_iter(), new.into_iter());
    lines
        .iter()
        .filter_map(|change| match change {
            LineChange::Equal => {
                old.next();
                new.next()
            }
            LineChange::Inserted => new.next(),
            LineChange::Deleted => old.next(),
        })
        .collect()
}

/// A merged code block with each version highlighted on its own, so that a deleted line
/// does not change how the new ones are read.
pub(crate) fn highlight(
    highlighter: &Highlighter,
    block: &CodeBlock,
    lines: &[LineChange],
    info: &str,
) -> Highlighted {
    let (old, new) = code_versions(block, lines);
    let old = highlighter.highlight(&old.literal, info);
    let new = highlighter.highlight(&new.literal, info);
    Highlighted {
        lines: interleave(old.lines, new.lines, lines),
        ..new
    }
}
