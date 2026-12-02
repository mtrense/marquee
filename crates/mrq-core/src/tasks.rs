//! Task list items (`- [ ]`, `- [x]`, custom markers such as `- [-]`) counted by
//! status: a [`Tally`] of one document ([`tally`]), the same per heading section
//! ([`outline`]), and a [`TaskReport`] over several documents as printed by
//! `mrq tasks stats` (JSON via serde, text via [`TaskReport::text`] or, with ANSI colors,
//! [`TaskReport::text_colored`]).
//!
//! ```
//! use mrq_core::Document;
//! use mrq_core::tasks::{self, TaskOptions, TaskStatus};
//!
//! let doc = Document::parse("- [ ] write\n- [x] plan\n- [X] think\n- [-] skip\n");
//! let tally = tasks::tally(&doc, &TaskOptions::new());
//! assert_eq!((tally.get(TaskStatus::Open), tally.get(TaskStatus::Done)), (1, 2));
//! assert_eq!(tally.get(TaskStatus::Other('-')), 1);
//!
//! let tally = tasks::tally(&doc, &TaskOptions::new().case_sensitive(true));
//! assert_eq!((tally.get(TaskStatus::Done), tally.get(TaskStatus::Other('X'))), (1, 1));
//! ```
//!
//! # Statuses
//!
//! Every task has one [`TaskStatus`]: `[ ]` is [open](TaskStatus::Open), `[x]` is
//! [done](TaskStatus::Done), and any other marker is a status of its own. Markers are
//! compared ignoring case by default, so `[X]` is done and `[A]` counts with `[a]`;
//! [`TaskOptions::case_sensitive`] keeps them apart (`[X]` is then its own status).
//! Nested tasks count like any other task.
//!
//! # Sections
//!
//! A task belongs to the section of the closest heading before it; tasks before the
//! first heading form the preamble. Sections nest like the [table of
//! contents](crate::toc#nesting), and each [`Section`] carries both its own tasks and
//! the tasks of its whole subtree. With a depth limit, deeper headings do not start a
//! section, so their tasks count towards the enclosing one.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::AddAssign;

use serde::ser::{Serialize, SerializeMap, Serializer};

use crate::Slashed;
use crate::ast::json::{self, Position};
use crate::ast::{Event, NodeId, NodeKind, TaskState};
use crate::document::Document;
use crate::toc::TocEntry;

/// How tasks are grouped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskOptions {
    case_sensitive: bool,
}

impl TaskOptions {
    /// The defaults: markers are compared ignoring case.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether markers that differ only in case (`[x]`/`[X]`) are different statuses.
    #[must_use]
    pub const fn case_sensitive(mut self, case_sensitive: bool) -> Self {
        self.case_sensitive = case_sensitive;
        self
    }
}

/// The status of a task, from its marker. Ordered open, done, then other markers by
/// character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TaskStatus {
    /// `[ ]`
    Open,
    /// `[x]`, and `[X]` unless case-sensitive.
    Done,
    /// Any other marker, lowercased unless case-sensitive.
    Other(char),
}

impl TaskStatus {
    /// The status of the list item `id` of `doc`; `None` if it is not a task. Items the
    /// flavor did not parse as tasks count too when they start with a `[c]` marker
    /// followed by whitespace (`- [-] skipped`), unless the marker is a link.
    pub fn of(doc: &Document, id: NodeId, options: &TaskOptions) -> Option<Self> {
        let NodeKind::ListItem(item) = doc.ast().kind(id) else {
            return None;
        };
        let written = || {
            let span = doc.ast().span(id);
            written_marker(&doc.text()[span.start..span.end])
        };
        let state = match item.task {
            Some(state) => state,
            None if starts_with_bracket(doc, id) => TaskState::from_marker(written()?),
            None => return None,
        };
        Some(match state {
            TaskState::Open => Self::Open,
            TaskState::Done if options.case_sensitive && written() == Some('X') => Self::Other('X'),
            TaskState::Done => Self::Done,
            TaskState::Other(c) if options.case_sensitive => Self::Other(c),
            TaskState::Other(c) => Self::Other(lowercase(c)),
        })
    }

    /// The key in JSON: `open`, `done`, or the marker itself.
    pub fn key(self) -> String {
        match self {
            Self::Open => "open".to_owned(),
            Self::Done => "done".to_owned(),
            Self::Other(c) => c.to_string(),
        }
    }

    /// The label in text output: `open`, `done`, or the marker in brackets (`[-]`).
    pub fn label(self) -> String {
        match self {
            Self::Open => "open".to_owned(),
            Self::Done => "done".to_owned(),
            Self::Other(c) => format!("[{c}]"),
        }
    }
}

/// `c` lowercased, if that is a single character.
fn lowercase(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// The character between the brackets of a task item's source (`- [X] …`, `1. [x] …`):
/// after the list marker and its spaces.
fn written_marker(item: &str) -> Option<char> {
    let rest = item.trim_start();
    let rest = match rest.strip_prefix(['-', '*', '+']) {
        Some(rest) => rest,
        None => rest
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .strip_prefix(['.', ')'])?,
    };
    let mut chars = rest.trim_start().strip_prefix('[')?.chars();
    let marker = chars.next()?;
    let closed = chars.next() == Some(']') && chars.next().is_none_or(char::is_whitespace);
    (closed && marker != '\n' && marker != '\r').then_some(marker)
}

/// Whether the list item's first block is a paragraph that starts with literal `[`
/// text (and not, say, a link).
fn starts_with_bracket(doc: &Document, id: NodeId) -> bool {
    let ast = doc.ast();
    let Some(&para) = ast.children(id).first() else {
        return false;
    };
    if !matches!(ast.kind(para), NodeKind::Paragraph) {
        return false;
    }
    ast.children(para).first().is_some_and(
        |&first| matches!(ast.kind(first), NodeKind::Text(text) if text.starts_with('[')),
    )
}

/// Number of tasks per [`TaskStatus`]. In JSON, an object from [`TaskStatus::key`] to
/// count, in status order: `open` and `done` always, other markers when present.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally(BTreeMap<TaskStatus, u64>);

impl Tally {
    /// An empty tally.
    pub fn new() -> Self {
        Self::default()
    }

    /// Counts one task of `status`.
    pub fn add(&mut self, status: TaskStatus) {
        *self.0.entry(status).or_default() += 1;
    }

    /// The tasks of `status`.
    pub fn get(&self, status: TaskStatus) -> u64 {
        self.0.get(&status).copied().unwrap_or(0)
    }

    /// Tasks of any status.
    pub fn total(&self) -> u64 {
        self.0.values().sum()
    }

    /// Whether there are no tasks.
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// The statuses with at least one task and their counts, in status order.
    pub fn iter(&self) -> impl Iterator<Item = (TaskStatus, u64)> + '_ {
        self.0.iter().map(|(&status, &n)| (status, n))
    }

    /// The statuses with at least one task, in status order.
    pub fn statuses(&self) -> impl Iterator<Item = TaskStatus> + '_ {
        self.0.keys().copied()
    }
}

impl AddAssign<&Self> for Tally {
    fn add_assign(&mut self, other: &Self) {
        for (status, n) in other.iter() {
            *self.0.entry(status).or_default() += n;
        }
    }
}

impl Serialize for Tally {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let others: Vec<_> = self
            .iter()
            .filter(|(status, _)| matches!(status, TaskStatus::Other(_)))
            .collect();
        let mut map = serializer.serialize_map(Some(2 + others.len()))?;
        map.serialize_entry("open", &self.get(TaskStatus::Open))?;
        map.serialize_entry("done", &self.get(TaskStatus::Done))?;
        for (status, n) in others {
            map.serialize_entry(&status.key(), &n)?;
        }
        map.end()
    }
}

/// Every task item of `doc` with its status, in document order.
fn items(doc: &Document, options: &TaskOptions) -> Vec<(NodeId, TaskStatus)> {
    let ast = doc.ast();
    let mut found = Vec::new();
    for event in ast.traverse(ast.root()) {
        if let Event::Enter(id) = event
            && let Some(status) = TaskStatus::of(doc, id, options)
        {
            found.push((id, status));
        }
    }
    found
}

/// The tasks of `doc` by status.
pub fn tally(doc: &Document, options: &TaskOptions) -> Tally {
    let mut tally = Tally::new();
    for (_, status) in items(doc, options) {
        tally.add(status);
    }
    tally
}

/// One heading section in an [`Outline`]. In JSON: `level`, `text`, `slug`,
/// `position`, `tasks` (the subtree), `total`, `own` and the nested `sections`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct Section {
    /// 1–6.
    pub level: u8,
    /// The heading's plain text.
    pub text: String,
    /// The heading's anchor.
    pub slug: String,
    /// The heading's source range.
    pub position: Position,
    /// The tasks of the section and all its subsections.
    pub tasks: Tally,
    /// [`Tally::total`] of [`tasks`](Self::tasks).
    pub total: u64,
    /// The tasks directly in the section, before its first subsection.
    pub own: Tally,
    /// The subsections.
    pub sections: Vec<Section>,
}

/// The tasks of one document by section; see [sections](self#sections).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct Outline {
    /// Tasks before the first heading.
    pub preamble: Tally,
    /// The top-level sections, every heading included.
    pub sections: Vec<Section>,
}

/// The tasks of `doc` per section, with sections started only by headings up to level
/// `depth`.
pub fn outline(doc: &Document, options: &TaskOptions, depth: Option<u8>) -> Outline {
    let mut headings = doc.toc();
    if let Some(depth) = depth {
        headings.retain(|entry| entry.level <= depth);
    }
    let mut own = vec![Tally::new(); headings.len()];
    let mut preamble = Tally::new();
    for (id, status) in items(doc, options) {
        let start = doc.ast().span(id).start;
        match headings.partition_point(|entry| entry.span.start <= start) {
            0 => preamble.add(status),
            n => own[n - 1].add(status),
        }
    }
    let mut entries = headings.into_iter().zip(own).peekable();
    let mut sections = Vec::new();
    while entries.peek().is_some() {
        sections.push(section(doc, &mut entries));
    }
    Outline { preamble, sections }
}

/// The section of the next entry, with the following entries nested under it.
fn section(
    doc: &Document,
    entries: &mut std::iter::Peekable<impl Iterator<Item = (TocEntry, Tally)>>,
) -> Section {
    let (entry, own) = entries.next().expect("called with an entry left");
    let mut sections = Vec::new();
    while entries
        .peek()
        .is_some_and(|(next, _)| next.level > entry.level)
    {
        sections.push(section(doc, entries));
    }
    let mut tasks = own.clone();
    for sub in &sections {
        tasks += &sub.tasks;
    }
    Section {
        level: entry.level,
        text: entry.text,
        slug: entry.slug,
        position: json::position(doc.source(), entry.span),
        total: tasks.total(),
        tasks,
        own,
        sections,
    }
}

/// The task counts of several documents and their total, as printed by
/// `mrq tasks stats` (`--json` serializes this; [`text`](Self::text) is the human form).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct TaskReport {
    /// One entry per document, in the order pushed.
    pub files: Vec<FileTasks>,
    /// The sum over all documents.
    pub total: TotalTasks,
}

/// One document in a [`TaskReport`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct FileTasks {
    /// The document's path as given; `null` for stdin and in-memory text.
    pub file: Option<String>,
    /// Shown for the document in text output: its path, or `<stdin>`.
    #[serde(skip)]
    pub name: String,
    /// The document's tasks.
    pub tasks: Tally,
    /// [`Tally::total`] of [`tasks`](Self::tasks).
    pub total: u64,
    /// The tasks by section, if requested.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub outline: Option<Outline>,
}

/// The total of a [`TaskReport`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct TotalTasks {
    /// Number of documents.
    pub files: u64,
    /// The tasks of all documents.
    pub tasks: Tally,
    /// [`Tally::total`] of [`tasks`](Self::tasks).
    pub total: u64,
}

/// Name of a document without a path in [`TaskReport::text`].
const STDIN_NAME: &str = "<stdin>";

impl TaskReport {
    /// An empty report.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the tasks of `doc`, per section too if `outline` is given.
    pub fn push(&mut self, doc: &Document, tasks: Tally, outline: Option<Outline>) {
        self.total.files += 1;
        self.total.tasks += &tasks;
        self.total.total = self.total.tasks.total();
        self.files.push(FileTasks {
            file: doc.path().map(Slashed::slashed),
            name: doc
                .path()
                .map_or_else(|| STDIN_NAME.to_owned(), Slashed::slashed),
            total: tasks.total(),
            tasks,
            outline,
        });
    }

    /// Whether any document has an open task.
    pub fn has_open(&self) -> bool {
        self.total.tasks.get(TaskStatus::Open) > 0
    }

    /// The human form. For one document: a `status count` line per status (open and
    /// done always, other markers when present) and a `total` line, or with an
    /// [`Outline`] a table with one row per section that has tasks (indented by nesting,
    /// a `(preamble)` row first if needed), one column per status and a `total` row;
    /// section rows count their whole subtree. For several documents: a block per
    /// document that has tasks, under a `==> name <==` header, and a `==> total <==`
    /// block of status lines.
    pub fn text(&self) -> String {
        self.text_colored(false)
    }

    /// [`text`](Self::text), with ANSI colors if `color`: headers bold, nonzero counts
    /// (and status labels) yellow for open, green for done and cyan for other markers,
    /// in bright variants for counts that are not sums, and lines that sum up other lines dimmed (`total` lines, section rows with
    /// subsection rows, the `==> total <==` block).
    pub fn text_colored(&self, color: bool) -> String {
        if let [file] = &self.files[..] {
            return render_table(&file_rows(file), color);
        }
        let mut blocks: Vec<String> = self
            .files
            .iter()
            .filter(|file| file.total > 0)
            .map(|file| {
                let mut rows = vec![Row::header(format!("==> {} <==", file.name))];
                rows.extend(file_rows(file));
                render_table(&rows, color)
            })
            .collect();
        let mut rows = vec![Row::header("==> total <==".to_owned()).dim()];
        rows.extend(status_rows(&self.total.tasks).into_iter().map(Row::dim));
        blocks.push(render_table(&rows, color));
        blocks.join("\n")
    }
}

/// Bold, dim and the status colors of [`TaskReport::text_colored`], with resets that
/// undo only their own attribute (so a colored cell in a dimmed line stays dimmed).
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const INTENSITY_RESET: &str = "\x1b[22m";
const YELLOW: &str = "\x1b[33m";
const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";
const FG_RESET: &str = "\x1b[39m";

/// The bright variant of a status color, for counts that are not sums.
fn bright(fg: &'static str) -> &'static str {
    match fg {
        YELLOW => "\x1b[93m",
        GREEN => "\x1b[92m",
        CYAN => "\x1b[96m",
        other => other,
    }
}

/// The color of `status` in [`TaskReport::text_colored`].
fn status_color(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Open => YELLOW,
        TaskStatus::Done => GREEN,
        TaskStatus::Other(_) => CYAN,
    }
}

/// One cell of a text table, with an optional foreground color.
struct Cell {
    text: String,
    color: Option<&'static str>,
    /// A count, shown in the [`bright`] color unless its row is dimmed (a sum).
    count: bool,
}

impl Cell {
    fn plain(text: String) -> Self {
        Self {
            text,
            color: None,
            count: false,
        }
    }

    /// `count` in the color of `status`, unless it is 0.
    fn count(count: u64, status: TaskStatus) -> Self {
        Self {
            text: count.to_string(),
            color: (count > 0).then(|| status_color(status)),
            count: true,
        }
    }
}

/// One line of a text table: cells, or a header spanning the line (not aligned).
struct Row {
    cells: Vec<Cell>,
    /// A `==> name <==` line, kept out of the column widths.
    spanning: bool,
    bold: bool,
    dim: bool,
}

impl Row {
    fn new(cells: Vec<Cell>) -> Self {
        Self {
            cells,
            spanning: false,
            bold: false,
            dim: false,
        }
    }

    fn header(text: String) -> Self {
        Self {
            spanning: true,
            bold: true,
            ..Self::new(vec![Cell::plain(text)])
        }
    }

    /// Dimmed instead of bold.
    fn dim(self) -> Self {
        Self {
            dim: true,
            bold: false,
            ..self
        }
    }

    fn bold(self) -> Self {
        Self { bold: true, ..self }
    }
}

/// The rows of one document: status lines, or the section table with an outline.
fn file_rows(file: &FileTasks) -> Vec<Row> {
    match &file.outline {
        None => status_rows(&file.tasks),
        Some(outline) => section_rows_of(outline, &file.tasks),
    }
}

/// Open and done, then the statuses present in `tallies`.
fn columns<'a>(tallies: impl IntoIterator<Item = &'a Tally>) -> Vec<TaskStatus> {
    let mut statuses = vec![TaskStatus::Open, TaskStatus::Done];
    for tally in tallies {
        statuses.extend(tally.statuses());
    }
    statuses.sort_unstable();
    statuses.dedup();
    statuses
}

/// `label  count` per status and a dimmed `total` line.
fn status_rows(tally: &Tally) -> Vec<Row> {
    let mut rows: Vec<Row> = columns([tally])
        .into_iter()
        .map(|status| {
            let count = tally.get(status);
            Row::new(vec![
                Cell {
                    color: (count > 0).then(|| status_color(status)),
                    ..Cell::plain(status.label())
                },
                Cell::count(count, status),
            ])
        })
        .collect();
    rows.push(
        Row::new(vec![
            Cell::plain("total".to_owned()),
            Cell::plain(tally.total().to_string()),
        ])
        .dim(),
    );
    rows
}

/// The `--toc` table of one document.
fn section_rows_of(outline: &Outline, tasks: &Tally) -> Vec<Row> {
    let statuses = columns([tasks]);
    let row = |name: String, tally: &Tally| {
        let mut cells = vec![Cell::plain(name)];
        cells.extend(
            statuses
                .iter()
                .map(|&status| Cell::count(tally.get(status), status)),
        );
        cells.push(Cell::plain(tally.total().to_string()));
        Row::new(cells)
    };
    let mut header = vec![Cell::plain("section".to_owned())];
    header.extend(statuses.iter().map(|&status| Cell {
        color: Some(status_color(status)),
        ..Cell::plain(status.label())
    }));
    header.push(Cell::plain("total".to_owned()));
    let mut rows = vec![Row::new(header).bold()];
    if !outline.preamble.is_empty() {
        rows.push(row("(preamble)".to_owned(), &outline.preamble));
    }
    section_rows(&outline.sections, 0, &mut rows, &row);
    rows.push(row("total".to_owned(), tasks).dim());
    rows
}

/// Rows of the `sections` that have tasks and their subsections, indented by `depth`;
/// rows followed by subsection rows are sums and dimmed.
fn section_rows(
    sections: &[Section],
    depth: usize,
    rows: &mut Vec<Row>,
    row: &impl Fn(String, &Tally) -> Row,
) {
    for section in sections.iter().filter(|section| section.total > 0) {
        let mut line = row(
            format!("{}{}", "  ".repeat(depth), section.text),
            &section.tasks,
        );
        if section.sections.iter().any(|sub| sub.total > 0) {
            line = line.dim();
        }
        rows.push(line);
        section_rows(&section.sections, depth + 1, rows, row);
    }
}

/// Lays out `rows` with two spaces between columns: the first left-aligned, the others
/// right-aligned; no trailing whitespace. Spanning rows are written as they are. With
/// `color`, cells get their colors (counts outside dimmed rows bright) and rows their
/// bold or dim.
fn render_table(rows: &[Row], color: bool) -> String {
    let aligned = || rows.iter().filter(|row| !row.spanning);
    let columns = aligned().map(|row| row.cells.len()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|col| {
            aligned()
                .filter_map(|row| row.cells.get(col))
                .map(|cell| cell.text.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in rows {
        let mut line = String::new();
        let last = row.cells.len().saturating_sub(1);
        for (col, cell) in row.cells.iter().enumerate() {
            let width = if row.spanning { 0 } else { widths[col] };
            let pad = width.saturating_sub(cell.text.chars().count());
            let fg = cell.color.filter(|_| color).map(|fg| {
                if cell.count && !row.dim {
                    bright(fg)
                } else {
                    fg
                }
            });
            let paint = |line: &mut String| match fg {
                Some(fg) => {
                    let _ = write!(line, "{fg}{}{FG_RESET}", cell.text);
                }
                None => line.push_str(&cell.text),
            };
            if col == 0 {
                paint(&mut line);
                if col != last {
                    line.extend(std::iter::repeat_n(' ', pad));
                }
            } else {
                line.push_str("  ");
                line.extend(std::iter::repeat_n(' ', pad));
                paint(&mut line);
            }
        }
        let style = if !color {
            None
        } else if row.bold {
            Some(BOLD)
        } else if row.dim {
            Some(DIM)
        } else {
            None
        };
        match style {
            Some(style) => {
                let _ = write!(out, "{style}{line}{INTENSITY_RESET}");
            }
            None => out.push_str(&line),
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_marker_after_list_markers() {
        assert_eq!(written_marker("- [X] a"), Some('X'));
        assert_eq!(written_marker("  * [x] a"), Some('x'));
        assert_eq!(written_marker("12) [X] a"), Some('X'));
        assert_eq!(written_marker("1.  [ ] a"), Some(' '));
        assert_eq!(written_marker("- a"), None);
        assert_eq!(written_marker("- [a](b)"), None);
        assert_eq!(written_marker("- [-]"), Some('-'));
    }

    #[test]
    fn custom_markers_fold_case_unless_case_sensitive() {
        let doc = Document::parse("- [A] a\n- [a] b\n- [X] c\n- [x] d\n");
        let folded = tally(&doc, &TaskOptions::new());
        assert_eq!(folded.get(TaskStatus::Other('a')), 2);
        assert_eq!(folded.get(TaskStatus::Done), 2);
        let exact = tally(&doc, &TaskOptions::new().case_sensitive(true));
        assert_eq!(exact.get(TaskStatus::Other('A')), 1);
        assert_eq!(exact.get(TaskStatus::Other('a')), 1);
        assert_eq!(exact.get(TaskStatus::Other('X')), 1);
        assert_eq!(exact.get(TaskStatus::Done), 1);
    }

    #[test]
    fn links_are_not_markers() {
        let doc =
            Document::parse("[a]: https://example.com\n\n- [a] link\n- [b] text\n- [c](x) link\n");
        let tally = tally(&doc, &TaskOptions::new());
        assert_eq!((tally.get(TaskStatus::Other('b')), tally.total()), (1, 1));
    }

    #[test]
    fn nested_tasks_count_flat() {
        let doc = Document::parse("- [ ] a\n  - [x] b\n    - [ ] c\n");
        let tally = tally(&doc, &TaskOptions::new());
        assert_eq!(
            (tally.get(TaskStatus::Open), tally.get(TaskStatus::Done)),
            (2, 1)
        );
    }

    const PLAN: &str = "- [ ] intro\n\n# Plan\n\n- [x] a\n\n## M1\n\n- [ ] b\n- [-] c\n\n### Deep\n\n- [x] d\n\n## M2\n\nNo tasks.\n\n# Done\n\n- [x] e\n";

    #[test]
    fn outline_rolls_up_and_keeps_own_counts() {
        let doc = Document::parse(PLAN);
        let outline = outline(&doc, &TaskOptions::new(), None);
        assert_eq!(outline.preamble.get(TaskStatus::Open), 1);
        let plan = &outline.sections[0];
        assert_eq!(
            (plan.text.as_str(), plan.total, plan.own.total()),
            ("Plan", 4, 1)
        );
        let m1 = &plan.sections[0];
        assert_eq!((m1.total, m1.own.total(), m1.sections[0].total), (3, 2, 1));
        assert_eq!(plan.sections[1].total, 0);
        assert_eq!(outline.sections[1].total, 1);
    }

    #[test]
    fn depth_folds_deeper_sections_into_their_parent() {
        let doc = Document::parse(PLAN);
        let outline = outline(&doc, &TaskOptions::new(), Some(2));
        let m1 = &outline.sections[0].sections[0];
        assert_eq!(m1.sections, Vec::<Section>::new());
        assert_eq!(m1.own.total(), 3);
    }

    #[test]
    fn text_forms() {
        let doc = Document::parse(PLAN);
        let options = TaskOptions::new();
        let mut report = TaskReport::new();
        report.push(&doc, tally(&doc, &options), None);
        assert_eq!(report.text(), "open   2\ndone   3\n[-]    1\ntotal  6\n");

        let mut report = TaskReport::new();
        report.push(
            &doc,
            tally(&doc, &options),
            Some(outline(&doc, &options, None)),
        );
        assert_eq!(
            report.text(),
            "section     open  done  [-]  total\n\
             (preamble)     1     0    0      1\n\
             Plan           1     2    1      4\n\
             \x20 M1           1     1    1      3\n\
             \x20   Deep       0     1    0      1\n\
             Done           0     1    0      1\n\
             total          2     3    1      6\n"
        );
    }

    #[test]
    fn colored_text_dims_sums() {
        let doc = Document::parse(PLAN);
        let options = TaskOptions::new();
        let mut report = TaskReport::new();
        report.push(&doc, tally(&doc, &options), None);
        assert_eq!(
            report.text_colored(true),
            "\x1b[33mopen\x1b[39m   \x1b[93m2\x1b[39m\n\
             \x1b[32mdone\x1b[39m   \x1b[92m3\x1b[39m\n\
             \x1b[36m[-]\x1b[39m    \x1b[96m1\x1b[39m\n\
             \x1b[2mtotal  6\x1b[22m\n"
        );

        let mut report = TaskReport::new();
        report.push(
            &doc,
            tally(&doc, &options),
            Some(outline(&doc, &options, None)),
        );
        let text = report.text_colored(true);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("\x1b[1msection"));
        assert!(!lines[1].starts_with("\x1b[2m"), "preamble is no sum");
        assert!(lines[2].starts_with("\x1b[2mPlan"));
        assert!(lines[3].starts_with("\x1b[2m  M1"));
        assert!(lines[4].starts_with("    Deep"), "a leaf is no sum");
        assert!(lines[4].contains("\x1b[92m1"), "its counts are bright");
        assert!(lines[2].contains("\x1b[32m2"), "a sum's counts are not");
        assert!(lines[5].starts_with("Done"));
        assert!(lines[6].starts_with("\x1b[2mtotal"));
    }

    #[test]
    fn several_documents_skip_empty_ones_and_end_with_a_total() {
        let options = TaskOptions::new();
        let mut report = TaskReport::new();
        for text in ["- [ ] a\n", "No tasks.\n", "- [x] b\n"] {
            let doc = Document::parse(text);
            report.push(&doc, tally(&doc, &options), None);
        }
        assert_eq!(
            report.text(),
            "==> <stdin> <==\nopen   1\ndone   0\ntotal  1\n\n\
             ==> <stdin> <==\nopen   0\ndone   1\ntotal  1\n\n\
             ==> total <==\nopen   1\ndone   1\ntotal  2\n"
        );
        assert!(report.has_open());
    }
}
