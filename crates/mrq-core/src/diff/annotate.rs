//! [`annotate`]: two versions of a document merged into one that shows what changed.

use std::collections::{BTreeSet, HashMap, HashSet};

use similar::{Algorithm, DiffTag, capture_diff_slices};

use super::align::{pieces, similarity, tokens};
use super::{BLOCK_MODIFY_THRESHOLD, Block, BlockOp, DiffOptions, SectionSide, diff};
use crate::Document;
use crate::ast::{Alignment, Ast, LinkForm, ListKind, NodeId, NodeKind, Span, TaskState};
use crate::ast::{List, Table};

const ALGORITHM: Algorithm = Algorithm::Patience;

/// How a node of an [annotated](annotate) document changed; see [`Document::change`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The node, with everything in it, is only in the new version.
    Inserted,
    /// The node, with everything in it, is only in the old version. Its span is empty,
    /// at the place in the new source where it was.
    Deleted,
    /// The node is in both, and something its content does not show changed: a short
    /// remark such as `moved from Guide`. On headings, list items, callouts,
    /// admonitions and links.
    Note(String),
    /// A code block with the lines of both versions, and where each line is from.
    Code(Vec<LineChange>),
}

/// Which versions of a code block a line is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineChange {
    Equal,
    Inserted,
    Deleted,
}

/// A change that an annotated document cannot show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hidden {
    /// The frontmatter, which is not rendered.
    Frontmatter,
    /// Raw HTML: only the new version is shown, unmarked, since a tag cannot be marked
    /// without its counterpart.
    RawHtml,
}

/// What [`annotate`] gives.
#[derive(Debug, Clone)]
pub struct Annotated {
    /// The new document with the deleted content put back in and every change marked;
    /// [`Document::change`] gives the marks.
    pub document: Document,
    /// What changed but is not marked in the document.
    pub hidden: Vec<Hidden>,
}

/// The lines of the old and of the new version of a merged code block.
pub fn code_sides(literal: &str, lines: &[LineChange]) -> (String, String) {
    let (mut old, mut new) = (String::new(), String::new());
    for (line, change) in literal.split_inclusive('\n').zip(lines) {
        if *change != LineChange::Inserted {
            old.push_str(line);
        }
        if *change != LineChange::Deleted {
            new.push_str(line);
        }
    }
    (old, new)
}

/// `new` with everything that is only in `old` put back in, and every change marked.
///
/// Sections and blocks are paired up as [`diff`] does. Inside a pair, list items, table
/// rows and columns and nested blocks are paired up the same way, text is compared word
/// by word and code line by line. Formatting that does not show (reflowed text, list
/// markers, table padding) is no change; markup that shows (a word made bold) replaces
/// the text it is on.
///
/// Heading anchors are those of `new`; deleted headings have none.
///
/// ```
/// use mrq_core::Document;
/// use mrq_core::diff::{self, Change};
///
/// let old = Document::parse("The quick fox.\n");
/// let new = Document::parse("The slow\nfox.\n");
/// let doc = diff::annotate(&old, &new).document;
/// let ast = doc.ast();
/// let marked: Vec<_> = ast
///     .descendants(ast.root())
///     .filter_map(|id| Some((doc.change(id)?.clone(), ast.text(id))))
///     .collect();
/// assert_eq!(
///     marked,
///     [(Change::Deleted, "quick".into()), (Change::Inserted, "slow".into())]
/// );
/// ```
pub fn annotate(old: &Document, new: &Document) -> Annotated {
    let diff = diff(old, new, &DiffOptions::default());
    let new_ast = new.ast();
    let mut merger = Merger {
        old: old.ast(),
        new: new_ast,
        out: Ast::new(new_ast.span(new_ast.root())),
        changes: HashMap::new(),
        headings: HashMap::new(),
        at: 0,
        hidden: BTreeSet::new(),
    };
    let old_blocks = top_level(old.ast());
    let new_blocks = top_level(new_ast);
    // Link reference definitions are blocks of the diff but not nodes; the links that
    // use them are compared by their destination.
    let find = |blocks: &HashMap<(usize, usize), NodeId>, block: &Block| {
        blocks.get(&(block.span.start, block.span.end)).copied()
    };
    // Footnotes are shown where they are referenced, so their definitions pair up by
    // label wherever they are.
    let old_notes = footnotes(old.ast());
    let new_notes = footnotes(new_ast);
    let note = |ast: &Ast, id: NodeId| match ast.kind(id) {
        NodeKind::FootnoteDefinition(definition) => Some(label(&definition.label)),
        _ => None,
    };
    let root = merger.out.root();
    for section in &diff.sections {
        for (index, op) in section.blocks.iter().enumerate() {
            let (o, n) = match op {
                BlockOp::Equal { old, new } | BlockOp::Modify { old, new, .. } => {
                    (find(&old_blocks, old), find(&new_blocks, new))
                }
                BlockOp::Insert { new } => (None, find(&new_blocks, new)),
                BlockOp::Delete { old } => (find(&old_blocks, old), None),
            };
            let o = o.filter(|&o| {
                note(old.ast(), o).is_none_or(|label| !new_notes.contains_key(&label))
            });
            let o = match n.and_then(|n| note(new_ast, n)) {
                Some(label) if new_notes.get(&label) == n.as_ref() => {
                    if let Some(o) = o {
                        merger.only(Side::Old, o, root);
                    }
                    old_notes.get(&label).copied()
                }
                _ => o,
            };
            merger.pair(o, n, root);
            if index == 0
                && section.moved
                && let (Some(from), Some(to), Some(n)) = (&section.old, &section.new, n)
                && let Some(&heading) = merger.headings.get(&n)
            {
                merger.note(heading, moved_from(from, to));
            }
        }
    }
    let anchors = new
        .anchors()
        .iter()
        .filter_map(|(id, anchor)| Some((*merger.headings.get(&id)?, anchor.to_owned())))
        .collect();
    Annotated {
        document: new.annotated(merger.out, merger.changes, anchors),
        hidden: merger.hidden.into_iter().collect(),
    }
}

/// The top-level footnote definitions by label, the first one with each.
fn footnotes(ast: &Ast) -> HashMap<String, NodeId> {
    let mut notes = HashMap::new();
    for &id in ast.children(ast.root()) {
        if let NodeKind::FootnoteDefinition(definition) = ast.kind(id) {
            notes.entry(label(&definition.label)).or_insert(id);
        }
    }
    notes
}

/// The remark on a moved section's heading.
fn moved_from(old: &SectionSide, new: &SectionSide) -> String {
    let parent = |side: &SectionSide| side.path[..side.path.len().saturating_sub(1)].to_vec();
    let (from, to) = (parent(old), parent(new));
    if from == to {
        "moved".to_owned()
    } else if from.is_empty() {
        "moved from the top level".to_owned()
    } else {
        format!("moved from {}", from.join(" › "))
    }
}

/// The blocks of a document by their span.
fn top_level(ast: &Ast) -> HashMap<(usize, usize), NodeId> {
    ast.children(ast.root())
        .iter()
        .map(|&id| ((ast.span(id).start, ast.span(id).end), id))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Side {
    Old,
    New,
}

/// Where a piece of content is from: both versions or one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Both,
    Only(Side),
}

struct Merger<'a> {
    old: &'a Ast,
    new: &'a Ast,
    out: Ast,
    changes: HashMap<NodeId, Change>,
    /// Heading in `new` → its copy in `out`.
    headings: HashMap<NodeId, NodeId>,
    /// The end of the last content from `new`: where deleted content goes.
    at: usize,
    hidden: BTreeSet<Hidden>,
}

impl<'a> Merger<'a> {
    const fn ast(&self, side: Side) -> &'a Ast {
        match side {
            Side::Old => self.old,
            Side::New => self.new,
        }
    }

    /// Appends a copy of node `id` alone, without its children, to `parent`.
    fn shallow(&mut self, side: Side, id: NodeId, parent: NodeId) -> NodeId {
        let ast = self.ast(side);
        let mut kind = ast.kind(id).clone();
        let span = match side {
            Side::New => {
                self.at = self.at.max(ast.span(id).start);
                ast.span(id)
            }
            Side::Old => {
                let at = Span::empty(self.at);
                kind.map_spans(|_| at);
                at
            }
        };
        let copy = self.add(kind, span, parent);
        if side == Side::New && matches!(ast.kind(id), NodeKind::Heading(_)) {
            self.headings.insert(id, copy);
        }
        copy
    }

    fn add(&mut self, kind: NodeKind, span: Span, parent: NodeId) -> NodeId {
        let id = self.out.create(kind, span);
        self.out
            .append_child(parent, id)
            .expect("a new node can be appended");
        id
    }

    /// Appends a copy of the subtree at `id` to `parent`.
    fn copy(&mut self, side: Side, id: NodeId, parent: NodeId) -> NodeId {
        let ast = self.ast(side);
        let copy = self.shallow(side, id, parent);
        for &child in ast.children(id) {
            self.copy(side, child, copy);
        }
        if side == Side::New {
            self.at = self.at.max(ast.span(id).end);
        }
        copy
    }

    fn mark(&mut self, id: NodeId, side: Side) {
        let change = match side {
            Side::Old => Change::Deleted,
            Side::New => Change::Inserted,
        };
        self.changes.insert(id, change);
    }

    /// Adds a remark to a node that has none or another remark.
    fn note(&mut self, id: NodeId, text: String) {
        match self.changes.get_mut(&id) {
            None => {
                self.changes.insert(id, Change::Note(text));
            }
            Some(Change::Note(note)) => {
                note.push_str(", ");
                note.push_str(&text);
            }
            Some(_) => {}
        }
    }

    /// Appends what is only on one `side`, marked. Marks go on the outermost node that
    /// is rendered as a unit: inside table rows, definitions and footnotes, on their
    /// content.
    fn only(&mut self, side: Side, id: NodeId, parent: NodeId) {
        let ast = self.ast(side);
        match ast.kind(id) {
            // Nothing to show, or (new) nothing to mark.
            NodeKind::FrontMatter(_)
            | NodeKind::LinkDefinition(_)
            | NodeKind::AbbreviationDefinition(_)
            | NodeKind::IncludeDirective(_)
            | NodeKind::TocDirective(_)
            | NodeKind::DirectiveEnd
            | NodeKind::Comment(_) => {
                if side == Side::New {
                    self.copy(side, id, parent);
                }
                if matches!(ast.kind(id), NodeKind::FrontMatter(_)) {
                    self.hidden.insert(Hidden::Frontmatter);
                }
            }
            NodeKind::HtmlBlock(_) => {
                self.hidden.insert(Hidden::RawHtml);
                if side == Side::New {
                    self.copy(side, id, parent);
                }
            }
            NodeKind::TableRow(_)
            | NodeKind::TableCell
            | NodeKind::DefinitionList
            | NodeKind::DefinitionItem
            | NodeKind::DefinitionTerm
            | NodeKind::DefinitionDetails
            | NodeKind::FootnoteDefinition(_) => {
                let copy = self.shallow(side, id, parent);
                if matches!(ast.kind(id), NodeKind::FootnoteDefinition(_)) {
                    self.mark(copy, side);
                }
                for &child in ast.children(id) {
                    self.only(side, child, copy);
                }
            }
            // A lone tag cannot be marked; it stays around the marked content.
            NodeKind::HtmlInline(_) => {
                self.copy(side, id, parent);
            }
            _ => {
                let copy = self.copy(side, id, parent);
                self.mark(copy, side);
            }
        }
    }

    /// Appends an old and a new node that belong together, or the one there is.
    fn pair(&mut self, old: Option<NodeId>, new: Option<NodeId>, parent: NodeId) {
        match (old, new) {
            (Some(o), Some(n)) if self.compatible(o, n) => self.merge(o, n, parent),
            _ => {
                if let Some(o) = old {
                    self.only(Side::Old, o, parent);
                }
                if let Some(n) = new {
                    self.only(Side::New, n, parent);
                }
            }
        }
    }

    /// Whether two nodes can be merged into one that shows both.
    fn compatible(&self, o: NodeId, n: NodeId) -> bool {
        match (self.old.kind(o), self.new.kind(n)) {
            (NodeKind::List(a), NodeKind::List(b)) => {
                matches!(a.kind, ListKind::Bullet { .. })
                    == matches!(b.kind, ListKind::Bullet { .. })
            }
            (NodeKind::CodeBlock(a), NodeKind::CodeBlock(b)) => a.lang() == b.lang(),
            (NodeKind::FootnoteDefinition(a), NodeKind::FootnoteDefinition(b)) => {
                label(&a.label) == label(&b.label)
            }
            (
                NodeKind::Paragraph
                | NodeKind::Heading(_)
                | NodeKind::BlockQuote
                | NodeKind::ListItem(_)
                | NodeKind::Table(_)
                | NodeKind::TableRow(_)
                | NodeKind::DefinitionList
                | NodeKind::DefinitionItem
                | NodeKind::DefinitionTerm
                | NodeKind::DefinitionDetails
                | NodeKind::Admonition(_)
                | NodeKind::Callout(_),
                b,
            ) => self.old.kind(o).node_type() == b.node_type(),
            _ => signature(self.old, o) == signature(self.new, n),
        }
    }

    /// Appends the [`compatible`](Self::compatible) nodes `o` and `n` as one.
    fn merge(&mut self, o: NodeId, n: NodeId, parent: NodeId) {
        if signature(self.old, o) == signature(self.new, n) {
            self.copy(Side::New, n, parent);
            return;
        }
        let (old, new) = (self.old, self.new);
        match (old.kind(o), new.kind(n)) {
            (NodeKind::CodeBlock(a), NodeKind::CodeBlock(b)) => {
                self.code(&a.literal, &b.literal, n, parent);
            }
            (NodeKind::Table(a), NodeKind::Table(b)) => self.table(o, n, a, b, parent),
            (NodeKind::Paragraph, _) => {
                let copy = self.shallow(Side::New, n, parent);
                self.inlines(o, n, copy);
            }
            (NodeKind::Heading(a), NodeKind::Heading(b)) => {
                let copy = self.shallow(Side::New, n, parent);
                self.inlines(o, n, copy);
                if a.level != b.level {
                    self.note(copy, format!("was level {}", a.level));
                }
            }
            (a, b) => {
                let copy = self.shallow(Side::New, n, parent);
                if let Some(note) = payload_note(a, b) {
                    self.note(copy, note);
                }
                self.sequence(old.children(o), new.children(n), copy);
            }
        }
        self.at = self.at.max(new.span(n).end);
    }

    /// Appends two sequences of blocks, paired up by [`align`](Self::align).
    fn sequence(&mut self, old: &[NodeId], new: &[NodeId], parent: NodeId) {
        for (o, n) in self.align(old, new) {
            self.pair(o, n, parent);
        }
    }

    /// Pairs up two sequences of siblings: equal ones by a patience diff, then in the
    /// gaps those that are [`alike`](Self::alike), in order.
    fn align(&self, old: &[NodeId], new: &[NodeId]) -> Vec<(Option<NodeId>, Option<NodeId>)> {
        let signatures = |ast: &Ast, ids: &[NodeId]| -> Vec<String> {
            ids.iter().map(|&id| signature(ast, id)).collect()
        };
        let (a, b) = (signatures(self.old, old), signatures(self.new, new));
        let mut pairs = Vec::new();
        for (equal, o, n) in hunks(&a, &b, |_| false) {
            let (o, n) = (&old[o], &new[n]);
            if equal {
                pairs.extend(o.iter().zip(n).map(|(&o, &n)| (Some(o), Some(n))));
                continue;
            }
            let mut next = 0;
            for &o in o {
                if let Some(at) = n[next..].iter().position(|&n| self.alike(o, n)) {
                    pairs.extend(n[next..next + at].iter().map(|&n| (None, Some(n))));
                    pairs.push((Some(o), Some(n[next + at])));
                    next += at + 1;
                } else {
                    pairs.push((Some(o), None));
                }
            }
            pairs.extend(n[next..].iter().map(|&n| (None, Some(n))));
        }
        pairs
    }

    /// Whether two different nodes are versions of the same one: footnotes by label,
    /// table rows also by their first cell, others by the similarity of their text.
    fn alike(&self, o: NodeId, n: NodeId) -> bool {
        if !self.compatible(o, n) {
            return false;
        }
        match self.old.kind(o) {
            NodeKind::FootnoteDefinition(_) => return true,
            NodeKind::TableRow(_) => {
                if let (Some(&a), Some(&b)) =
                    (self.old.children(o).first(), self.new.children(n).first())
                    && !self.old.children(a).is_empty()
                    && signature(self.old, a) == signature(self.new, b)
                {
                    return true;
                }
            }
            _ => {}
        }
        text_similarity(&self.old.text(o), &self.new.text(n)) >= BLOCK_MODIFY_THRESHOLD
    }

    /// Appends new code block `n` with the deleted lines put back in.
    fn code(&mut self, old: &str, new: &str, n: NodeId, parent: NodeId) {
        let copy = self.shallow(Side::New, n, parent);
        let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
        let mut literal = String::new();
        let mut changes = Vec::new();
        let mut push = |lines: &[&str], change: LineChange| {
            for line in lines {
                literal.push_str(line);
                literal.push('\n');
                changes.push(change);
            }
        };
        for (equal, o, n) in hunks(&old, &new, |_| false) {
            if equal {
                push(&new[n], LineChange::Equal);
            } else {
                push(&old[o], LineChange::Deleted);
                push(&new[n], LineChange::Inserted);
            }
        }
        if changes.iter().all(|&change| change == LineChange::Equal) {
            return;
        }
        if let NodeKind::CodeBlock(block) = self.out.kind_mut(copy) {
            block.literal = literal;
        }
        self.changes.insert(copy, Change::Code(changes));
    }

    /// Appends a table with the rows and columns of both versions.
    fn table(&mut self, o: NodeId, n: NodeId, a: &Table, b: &Table, parent: NodeId) {
        let (old, new) = (self.old, self.new);
        let copy = self.shallow(Side::New, n, parent);
        let (old_rows, new_rows) = (old.children(o), new.children(n));
        let header = |ast: &Ast, rows: &[NodeId]| -> Vec<NodeId> {
            rows.first()
                .map_or_else(Vec::new, |&row| ast.children(row).to_vec())
        };
        let columns = self.columns(&header(old, old_rows), &header(new, new_rows));
        let alignment = |table: &Table, i: usize| table.alignments.get(i).copied();
        let alignments: Vec<Alignment> = columns
            .iter()
            .map(|&(o, n)| {
                n.and_then(|n| alignment(b, n))
                    .or_else(|| o.and_then(|o| alignment(a, o)))
                    .unwrap_or_default()
            })
            .collect();
        *self.out.kind_mut(copy) = NodeKind::Table(Table { alignments });

        // The header rows always belong together.
        let split = |rows: &'a [NodeId]| rows.split_at(rows.len().min(1));
        let ((old_head, old_body), (new_head, new_body)) = (split(old_rows), split(new_rows));
        let mut rows = vec![(old_head.first().copied(), new_head.first().copied())];
        rows.extend(self.align(old_body, new_body));
        for (o, n) in rows {
            let (side, id) = match (o, n) {
                (_, Some(n)) => (Side::New, n),
                (Some(o), None) => (Side::Old, o),
                (None, None) => continue,
            };
            let row = self.shallow(side, id, copy);
            for &(oc, nc) in &columns {
                let cell_of = |ast: &Ast, row: Option<NodeId>, column: Option<usize>| {
                    ast.children(row?).get(column?).copied()
                };
                let (oc, nc) = (cell_of(old, o, oc), cell_of(new, n, nc));
                let cell = self.add(NodeKind::TableCell, Span::empty(self.at), row);
                match (oc, nc) {
                    (Some(oc), Some(nc)) => self.inlines(oc, nc, cell),
                    (Some(oc), None) => self.only_children(Side::Old, oc, cell),
                    (None, Some(nc)) => self.only_children(Side::New, nc, cell),
                    (None, None) => {}
                }
            }
        }
    }

    fn only_children(&mut self, side: Side, id: NodeId, parent: NodeId) {
        for &child in self.ast(side).children(id) {
            self.only(side, child, parent);
        }
    }

    /// Pairs up table columns by their header cells: equal ones, then between those as
    /// many old as new ones in order (renamed), or else similar ones.
    fn columns(&self, old: &[NodeId], new: &[NodeId]) -> Vec<(Option<usize>, Option<usize>)> {
        let a: Vec<String> = old.iter().map(|&id| signature(self.old, id)).collect();
        let b: Vec<String> = new.iter().map(|&id| signature(self.new, id)).collect();
        let mut columns = Vec::new();
        for (equal, o, n) in hunks(&a, &b, |_| false) {
            if equal || o.len() == n.len() {
                columns.extend(o.zip(n).map(|(o, n)| (Some(o), Some(n))));
                continue;
            }
            let mut next = n.start;
            for o in o {
                let text = self.old.text(old[o]);
                let partner = (next..n.end).find(|&n| {
                    text_similarity(&text, &self.new.text(new[n])) >= BLOCK_MODIFY_THRESHOLD
                });
                if let Some(at) = partner {
                    columns.extend((next..at).map(|n| (None, Some(n))));
                    columns.push((Some(o), Some(at)));
                    next = at + 1;
                } else {
                    columns.push((Some(o), None));
                }
            }
            columns.extend((next..n.end).map(|n| (None, Some(n))));
        }
        columns
    }

    /// Appends the inline content of `o` and `n`, compared word by word, to `parent`.
    fn inlines(&mut self, o: NodeId, n: NodeId, parent: NodeId) {
        let old = inline_tokens(self.old, o);
        let new = inline_tokens(self.new, n);
        let key = |tokens: &[Token<'_>]| -> Vec<String> {
            tokens.iter().map(|token| token.key.clone()).collect()
        };
        let hunks = hunks(&key(&old), &key(&new), |i| new[i].is_space());

        // Which old emphasis, link, … is which new one, from the words they share, so
        // that deleted words stay inside of it.
        let mut partners: HashMap<NodeId, NodeId> = HashMap::new();
        for (equal, o, n) in &hunks {
            if *equal {
                for (o, n) in old[o.clone()].iter().zip(&new[n.clone()]) {
                    for (&o, &n) in o.path.iter().zip(&n.path) {
                        partners.entry(o).or_insert(n);
                    }
                }
            }
        }

        let mut writer = InlineWriter {
            parent,
            partners: &partners,
            open: Vec::new(),
            last_text: None,
            links: HashMap::new(),
        };
        for (equal, o, n) in hunks {
            if equal {
                for token in &new[n] {
                    writer.token(self, Origin::Both, token);
                }
                continue;
            }
            for token in &old[o] {
                writer.token(self, Origin::Only(Side::Old), token);
            }
            for token in &new[n] {
                writer.token(self, Origin::Only(Side::New), token);
            }
        }

        let links = writer.links;
        let mut noted = HashSet::new();
        for (&o, &n) in &partners {
            let (NodeKind::Link(a), NodeKind::Link(b)) = (self.old.kind(o), self.new.kind(n))
            else {
                continue;
            };
            // The text of an autolink is its destination.
            let plain = |form: &LinkForm| matches!(form, LinkForm::Autolink | LinkForm::Bare);
            if a.url != b.url
                && !(plain(&a.form) && plain(&b.form))
                && let Some(&copy) = links.get(&n)
                && noted.insert(n)
            {
                self.note(copy, format!("was {}", a.url));
            }
        }
    }
}

/// Writes [`Token`]s as nodes, inside copies of the emphasis, links, … around them.
struct InlineWriter<'p> {
    parent: NodeId,
    partners: &'p HashMap<NodeId, NodeId>,
    /// The open containers, outermost first, and their copies.
    open: Vec<((Side, NodeId), NodeId)>,
    /// The text node written last and its origin, for the next word to go to.
    last_text: Option<(NodeId, Origin)>,
    /// Container in the new tree → its last copy.
    links: HashMap<NodeId, NodeId>,
}

impl InlineWriter<'_> {
    fn token(&mut self, merger: &mut Merger<'_>, origin: Origin, token: &Token<'_>) {
        let side = match origin {
            Origin::Only(Side::Old) => Side::Old,
            _ => Side::New,
        };
        match (merger.ast(side).kind(token.node), origin) {
            // Marking a tag without its counterpart would break the HTML.
            (NodeKind::HtmlInline(_), Origin::Only(side)) => {
                merger.hidden.insert(Hidden::RawHtml);
                if side == Side::Old {
                    return;
                }
            }
            (NodeKind::Comment(_) | NodeKind::LineBreak, Origin::Only(Side::Old)) => return,
            _ => {}
        }
        let parent = self.enter(merger, side, &token.path);
        let text = match (merger.ast(side).kind(token.node), origin) {
            (NodeKind::SoftBreak, Origin::Both) => None,
            _ => token.text,
        };
        let Some(text) = text else {
            let copy = merger.copy(side, token.node, parent);
            let unmarked = matches!(
                merger.out.kind(copy),
                NodeKind::HtmlInline(_) | NodeKind::Comment(_) | NodeKind::LineBreak
            );
            if let Origin::Only(side) = origin
                && !unmarked
            {
                merger.mark(copy, side);
            }
            self.last_text = None;
            return;
        };
        if let Some((last, last_origin)) = self.last_text
            && last_origin == origin
            && let NodeKind::Text(run) = merger.out.kind_mut(last)
        {
            run.push_str(text);
            return;
        }
        let span = match side {
            Side::New => merger.new.span(token.node),
            Side::Old => Span::empty(merger.at),
        };
        let id = merger.add(NodeKind::Text(text.to_owned()), span, parent);
        if let Origin::Only(side) = origin {
            merger.mark(id, side);
        }
        self.last_text = Some((id, origin));
    }

    /// Closes and opens containers until those of `path` are open; the innermost one.
    fn enter(&mut self, merger: &mut Merger<'_>, side: Side, path: &[NodeId]) -> NodeId {
        let path: Vec<(Side, NodeId)> = path
            .iter()
            .map(|&id| match (side, self.partners.get(&id)) {
                (Side::Old, Some(&partner)) => (Side::New, partner),
                _ => (side, id),
            })
            .collect();
        let shared = self
            .open
            .iter()
            .zip(&path)
            .take_while(|((open, _), id)| open == *id)
            .count();
        if shared < self.open.len() || shared < path.len() {
            self.last_text = None;
        }
        self.open.truncate(shared);
        for &(side, id) in &path[shared..] {
            let parent = self.open.last().map_or(self.parent, |&(_, copy)| copy);
            let copy = merger.shallow(side, id, parent);
            if side == Side::New {
                self.links.insert(id, copy);
            }
            self.open.push(((side, id), copy));
        }
        self.open.last().map_or(self.parent, |&(_, copy)| copy)
    }
}

/// A word, a run of whitespace, a punctuation character, or an inline node that is
/// compared as a whole (code, math, an image, …).
struct Token<'a> {
    node: NodeId,
    /// The text; `None` for a whole node.
    text: Option<&'a str>,
    /// The emphasis, links, … around it, outermost first.
    path: Vec<NodeId>,
    /// Equal for tokens that look the same (link destinations aside).
    key: String,
}

impl Token<'_> {
    fn is_space(&self) -> bool {
        self.text
            .is_some_and(|text| text.chars().all(char::is_whitespace))
    }
}

/// The inline content of `id` as [`Token`]s.
fn inline_tokens(ast: &Ast, id: NodeId) -> Vec<Token<'_>> {
    fn walk<'a>(
        ast: &'a Ast,
        id: NodeId,
        path: &mut Vec<NodeId>,
        style: &str,
        out: &mut Vec<Token<'a>>,
    ) {
        for &child in ast.children(id) {
            let kind = ast.kind(child);
            let mut push = |text: Option<&'a str>, key: &str| {
                out.push(Token {
                    node: child,
                    text,
                    path: path.clone(),
                    key: format!("{style}\0{key}"),
                });
            };
            match kind {
                NodeKind::Text(text) => {
                    for word in words(text) {
                        let space = word.starts_with(char::is_whitespace);
                        push(Some(word), if space { " " } else { word });
                    }
                }
                NodeKind::SoftBreak => push(Some(" "), " "),
                NodeKind::Image(_) => push(None, &signature(ast, child)),
                _ if ast.children(child).is_empty() => push(None, &signature(ast, child)),
                _ => {
                    let style = format!("{style}/{}", kind.node_type());
                    path.push(child);
                    walk(ast, child, path, &style, out);
                    path.pop();
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(ast, id, &mut Vec::new(), "", &mut out);
    out
}

/// The [`pieces`] of `text`, with each character of a script written without spaces
/// (Chinese, Japanese) as a word of its own.
fn words(text: &str) -> impl Iterator<Item = &str> {
    let unspaced = |c: char| {
        matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
    };
    pieces(text).flat_map(move |piece| {
        let mut rest = piece;
        std::iter::from_fn(move || {
            let first = rest.chars().next()?;
            let len = if unspaced(first) {
                first.len_utf8()
            } else {
                rest.find(unspaced).unwrap_or(rest.len())
            };
            let (word, after) = rest.split_at(len);
            rest = after;
            Some(word)
        })
    })
}

/// A run of equal elements (`true`) or a change, with its old and new range.
type Hunk = (bool, std::ops::Range<usize>, std::ops::Range<usize>);

/// The patience diff of `old` and `new`, alternating between equal runs and changes. An
/// equal run between two changes of which every element (by its index in `new`) is
/// `weak` joins them, so that replacing two words is one change and not two.
fn hunks<T: Eq + std::hash::Hash + Ord>(
    old: &[T],
    new: &[T],
    weak: impl Fn(usize) -> bool,
) -> Vec<Hunk> {
    let ops = capture_diff_slices(ALGORITHM, old, new);
    let mut hunks: Vec<Hunk> = Vec::new();
    for (index, op) in ops.iter().enumerate() {
        let (tag, o, n) = op.as_tag_tuple();
        let inner = index > 0 && index + 1 < ops.len();
        let equal = tag == DiffTag::Equal && !(inner && n.clone().all(&weak));
        match hunks.last_mut() {
            Some((false, last_o, last_n)) if !equal => {
                last_o.end = o.end;
                last_n.end = n.end;
            }
            _ => hunks.push((equal, o, n)),
        }
    }
    hunks
}

/// How alike two texts are, by word and punctuation character, 0 to 1.
fn text_similarity(old: &str, new: &str) -> f32 {
    similarity(
        &tokens(old).collect::<Vec<_>>(),
        &tokens(new).collect::<Vec<_>>(),
    )
}

/// The remark for two nodes whose payloads differ in a way that shows.
fn payload_note(old: &NodeKind, new: &NodeKind) -> Option<String> {
    let titled = |a: (&str, Option<&str>), b: (&str, Option<&str>)| {
        let mut notes = Vec::new();
        if !a.0.eq_ignore_ascii_case(b.0) {
            notes.push(format!("was {}", a.0.to_lowercase()));
        }
        if a.1 != b.1 {
            notes.push(match a.1 {
                Some(title) if !title.is_empty() => format!("was “{title}”"),
                _ => "had no title".to_owned(),
            });
        }
        (!notes.is_empty()).then(|| notes.join(", "))
    };
    match (old, new) {
        (NodeKind::ListItem(a), NodeKind::ListItem(b)) if a.task != b.task => Some(match a.task {
            Some(TaskState::Open) => "was open".to_owned(),
            Some(TaskState::Done) => "was done".to_owned(),
            Some(TaskState::Other(c)) => format!("was [{c}]"),
            None => "was no task".to_owned(),
        }),
        (NodeKind::Admonition(a), NodeKind::Admonition(b)) => {
            titled((&a.kind, a.title.as_deref()), (&b.kind, b.title.as_deref()))
        }
        (NodeKind::Callout(a), NodeKind::Callout(b)) => {
            titled((&a.kind, a.title.as_deref()), (&b.kind, b.title.as_deref()))
        }
        _ => None,
    }
}

/// A footnote label as it is matched.
fn label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The subtree at `id` as text that is equal for subtrees that render the same: without
/// spans, line breaks in paragraphs, list markers, fences and how links are written.
fn signature(ast: &Ast, id: NodeId) -> String {
    fn write(ast: &Ast, id: NodeId, out: &mut String) {
        let kind = ast.kind(id);
        match kind {
            NodeKind::Text(text) => {
                for piece in pieces(text) {
                    let space = piece.starts_with(char::is_whitespace);
                    out.push_str(if space { " " } else { piece });
                }
                return;
            }
            NodeKind::SoftBreak => {
                out.push(' ');
                return;
            }
            _ => {}
        }
        out.push('\u{1}');
        out.push_str(kind.node_type().as_str());
        let payload = match kind {
            NodeKind::Heading(heading) => {
                let attrs = heading.attrs.as_ref();
                format!(
                    "{} {:?}",
                    heading.level,
                    attrs.map(|a| (&a.id, &a.classes, &a.attributes))
                )
            }
            NodeKind::List(List { kind, tight }) => match kind {
                ListKind::Bullet { .. } => format!("bullet {tight}"),
                ListKind::Ordered { start, .. } => format!("{start} {tight}"),
            },
            NodeKind::CodeBlock(block) => {
                format!("{}\n{}", block.info, block.literal.replace("\r\n", "\n"))
            }
            NodeKind::Link(link) | NodeKind::Image(link) => {
                format!("{:?} {:?}", link.url, link.title)
            }
            NodeKind::FootnoteReference(reference) => label(&reference.label),
            NodeKind::FootnoteDefinition(definition) => label(&definition.label),
            NodeKind::IncludeDirective(directive) | NodeKind::TocDirective(directive) => {
                let attributes = directive.attributes.iter();
                format!(
                    "{:?}",
                    attributes.map(|a| (&a.name, &a.value)).collect::<Vec<_>>()
                )
            }
            NodeKind::FrontMatter(front) => front.literal.replace("\r\n", "\n"),
            kind => format!("{kind:?}"),
        };
        out.push_str(&payload);
        out.push('\u{2}');
        for &child in ast.children(id) {
            write(ast, child, out);
        }
        out.push('\u{3}');
    }
    let mut out = String::new();
    write(ast, id, &mut out);
    out
}
