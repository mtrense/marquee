//! The sidebar of a page with [`HtmlOptions::toc`](super::HtmlOptions::toc): the nested
//! list of the document's headings, and the script that marks the current one.

use mrq_core::Document;
use mrq_core::ast::NodeId;
use mrq_core::diff::Change;
use mrq_core::toc::{TocEntry, encode_destination};

use super::escape::push_escaped;

/// Marks the link of the section at the scroll position with `aria-current`.
pub(super) const SCRIPT: &str = include_str!("toc.js");

/// The `<nav>` with links to the headings of `doc`, nested as [`mrq_core::toc`] does;
/// `None` if there are none. Headings without text and deleted ones are left out.
pub(super) fn sidebar(doc: &Document) -> Option<String> {
    let mut entries = doc.toc();
    entries.retain(|entry| !entry.text.trim().is_empty() && !deleted(doc, entry.node));
    if entries.is_empty() {
        return None;
    }
    let mut out =
        String::from("<nav class=\"toc-sidebar\" aria-label=\"Table of contents\">\n<ul>\n");
    // Levels of the entries whose `<li>` is open.
    let mut open: Vec<u8> = Vec::new();
    for entry in &entries {
        let mut closed = false;
        while open.last().is_some_and(|&level| level >= entry.level) {
            if closed {
                out.push_str("</ul>\n");
            }
            out.push_str("</li>\n");
            open.pop();
            closed = true;
        }
        if !closed && !open.is_empty() {
            out.push_str("\n<ul>\n");
        }
        push_link(&mut out, entry);
        open.push(entry.level);
    }
    for _ in open {
        out.push_str("</li>\n</ul>\n");
    }
    out.push_str("</nav>\n");
    Some(out)
}

/// An open `<li>` with the link to `entry`.
fn push_link(out: &mut String, entry: &TocEntry) {
    out.push_str("<li><a href=\"#");
    push_escaped(out, &encode_destination(&entry.slug));
    out.push_str("\">");
    push_escaped(out, entry.text.trim());
    out.push_str("</a>");
}

/// Whether `node` or something it is in is marked as deleted.
fn deleted(doc: &Document, node: NodeId) -> bool {
    std::iter::successors(Some(node), |&id| doc.ast().parent(id))
        .any(|id| doc.change(id) == Some(&Change::Deleted))
}
