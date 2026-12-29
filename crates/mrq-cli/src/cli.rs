//! The clap command tree of `mrq`.
//!
//! Every subcommand documented in the README is declared here with its flags, and
//! dispatched in [`crate::run`].

use std::path::PathBuf;

use clap::{ArgAction, Args, CommandFactory, Parser, Subcommand, ValueEnum, ValueHint};

/// A Markdown toolkit for the terminal: verify, lint, format, query,
/// transform, render and display Markdown.
#[derive(Debug, Parser)]
#[command(name = "mrq", bin_name = "mrq", version)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalArgs,

    #[command(subcommand)]
    pub command: Command,
}

/// Flags accepted by every subcommand.
#[derive(Debug, Args)]
#[command(next_help_heading = "Global options")]
pub struct GlobalArgs {
    /// Use this config file instead of discovering `.mrq.yaml`.
    #[arg(long, global = true, value_name = "PATH", value_hint = ValueHint::FilePath)]
    pub config: Option<PathBuf>,

    /// Markdown flavor [default: frontmatter `mrq.flavor`, then config, then gfm].
    #[arg(long, global = true, value_name = "FLAVOR")]
    pub flavor: Option<Flavor>,

    /// When to use colors.
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto")]
    pub color: ColorChoice,

    #[arg(
        long,
        global = true,
        value_name = "FORMAT",
        help = "Diagnostics output format [default: human, or github when GITHUB_ACTIONS=true]"
    )]
    pub format: Option<DiagnosticFormat>,

    /// Print less output; repeat for even less.
    #[arg(short, long, global = true, action = ArgAction::Count, conflicts_with = "verbose")]
    pub quiet: u8,

    /// Print more output; repeat for even more.
    #[arg(short, long, global = true, action = ArgAction::Count)]
    pub verbose: u8,
}

/// A built-in Markdown flavor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Flavor {
    #[value(help = "Strict CommonMark")]
    Commonmark,
    /// GitHub Flavored Markdown.
    Gfm,
    /// Obsidian: gfm + wikilinks, embeds, callouts, tags, math, comments.
    Obsidian,
    #[value(help = "MkDocs: gfm + admonitions, heading attributes, definition lists, math")]
    Mkdocs,
}

/// When to emit ANSI colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ColorChoice {
    #[value(help = "Colors when writing to a terminal and NO_COLOR is unset")]
    Auto,
    /// Always emit colors.
    Always,
    /// Never emit colors.
    Never,
}

/// Output format for diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DiagnosticFormat {
    /// Human-readable, with source snippets.
    Human,
    /// A single JSON array.
    Json,
    /// One JSON object per line.
    Ndjson,
    /// SARIF 2.1.0.
    Sarif,
    /// GitHub Actions workflow annotations.
    Github,
}

/// The `mrq` subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Print the heading outline of each file.
    Toc(TocArgs),
    /// Render files or stdin to HTML, ANSI, PDF, Markdown, JSON or man.
    Render(RenderArgs),
    /// Check links, anchors, assets, footnotes, includes and frontmatter.
    Validate(ValidateArgs),
    /// Apply markdownlint-compatible style rules.
    Lint(LintArgs),
    /// Format Markdown canonically.
    Fmt(FmtArgs),
    /// Select parts of documents.
    Query(QueryArgs),
    /// Combine several files into one document.
    Merge(MergeArgs),
    /// Expand `mrq:include` directives.
    Interpolate(InterpolateArgs),
    /// Split a file into one file per section.
    Split(SplitArgs),
    /// Count words, headings, links, code blocks, tasks and more.
    Stats(StatsArgs),
    /// Work with task list items (`- [ ]`, `- [x]`, `- [-]`, …).
    #[command(subcommand)]
    Tasks(TasksCommand),
    /// Structural, semantic diff of two documents.
    Diff(DiffArgs),
    /// Browse files in an interactive viewer.
    Show(ShowArgs),
    /// Run the language server on stdio.
    Lsp(LspArgs),
    /// Inspect the configuration or create a config file.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Print a shell completion script to stdout.
    Completions {
        /// Target shell.
        shell: CompletionShell,
    },
}

/// A shell `mrq completions` can generate a script for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompletionShell {
    #[value(help = "Bourne Again SHell")]
    Bash,
    /// A carapace spec (YAML), for every shell carapace supports.
    Carapace,
    /// Elvish.
    Elvish,
    #[value(help = "Friendly Interactive SHell")]
    Fish,
    /// Nushell (`extern` definitions).
    Nushell,
    #[value(help = "PowerShell")]
    Powershell,
    #[value(help = "Z SHell")]
    Zsh,
}

impl CompletionShell {
    /// Writes the completion script for `cmd`, invoked as `bin_name`, to `buf`.
    pub fn generate(self, cmd: &mut clap::Command, bin_name: &str, buf: &mut dyn std::io::Write) {
        use clap_complete::{Shell, generate};
        match self {
            Self::Bash => generate(Shell::Bash, cmd, bin_name, buf),
            Self::Elvish => generate(Shell::Elvish, cmd, bin_name, buf),
            Self::Fish => generate(Shell::Fish, cmd, bin_name, buf),
            Self::Powershell => generate(Shell::PowerShell, cmd, bin_name, buf),
            Self::Zsh => generate(Shell::Zsh, cmd, bin_name, buf),
            Self::Nushell => generate(clap_complete_nushell::Nushell, cmd, bin_name, buf),
            Self::Carapace => crate::carapace::generate(cmd, bin_name, buf),
        }
    }
}

impl Command {
    /// The subcommand name as typed on the command line.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Toc(_) => "toc",
            Self::Render(_) => "render",
            Self::Validate(_) => "validate",
            Self::Lint(_) => "lint",
            Self::Fmt(_) => "fmt",
            Self::Query(_) => "query",
            Self::Merge(_) => "merge",
            Self::Interpolate(_) => "interpolate",
            Self::Split(_) => "split",
            Self::Stats(_) => "stats",
            Self::Tasks(TasksCommand::Stats(_)) => "tasks stats",
            Self::Diff(_) => "diff",
            Self::Show(_) => "show",
            Self::Lsp(_) => "lsp",
            Self::Config(ConfigCommand::Show { .. }) => "config show",
            Self::Config(ConfigCommand::Schema) => "config schema",
            Self::Config(ConfigCommand::Init(_)) => "config init",
            Self::Completions { .. } => "completions",
        }
    }
}

/// Input files, directories, globs or `-` for stdin.
#[derive(Debug, Args)]
pub struct Inputs {
    /// Files, directories, globs, or `-` for stdin.
    #[arg(value_name = "PATH", value_hint = ValueHint::AnyPath)]
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools, reason = "independent clap flags")]
pub struct TocArgs {
    /// Emit level, text, slug and source position per heading as JSON.
    #[arg(long)]
    pub json: bool,
    /// Only include headings up to this level.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(1..=6))]
    pub depth: Option<u8>,
    /// Print a nested Markdown list with anchor links.
    #[arg(long, conflicts_with = "json")]
    pub links: bool,
    /// Refresh a `<!-- mrq:toc -->` … `<!-- mrq:end -->` block in place.
    #[arg(long, conflicts_with = "json")]
    pub insert: bool,
    /// With --insert: write nothing, list out-of-date files and exit 1 if there are any.
    #[arg(long, requires = "insert")]
    pub check: bool,
    #[command(flatten)]
    pub inputs: Inputs,
}

/// Output format of `mrq render`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RenderFormat {
    /// Standalone HTML page (or body only with --fragment).
    Html,
    /// Terminal output with colors and highlighting.
    Ansi,
    /// PDF via embedded Typst.
    Pdf,
    /// Normalized Markdown, optionally in another flavor.
    Md,
    /// Stable mdast-like AST with source positions.
    Json,
    /// roff, for man pages.
    Man,
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools, reason = "independent clap flags")]
#[command(
    group = clap::ArgGroup::new("viewer").args(["open", "serve"]).multiple(true),
    after_long_help = "With `-o md`, `--flavor` is the flavor to convert to; the input \
    flavor then comes from frontmatter `mrq.flavor`, then the config, then gfm.\n\n\
    Several inputs are concatenated into one document, as `mrq merge --no-wrap` would \
    (`-o json`: a list of {file, ast} objects), unless --out-dir is given. A PDF is never \
    written to a terminal.\n\n\
    --open uses `open` (macOS), `start` (Windows) or `xdg-open`, unless $MRQ_OPENER names \
    another command (split at whitespace; the file is appended).\n\n\
    --watch keeps running after opening the result and writes it again whenever an input \
    file changes, until interrupted (Ctrl-C). The app is not opened again; reload the file \
    there if it does not do so itself. The input files and the configuration are \
    determined once, at the start.\n\n\
    --serve does the same without a file: a web server on 127.0.0.1 and a free port shows \
    the page, which reloads itself after every change. It also serves the files in the \
    directory of the inputs (for several, the deepest one they share), so that images \
    and links work; files outside of it are not found.\n\n\
    --diff compares the files on disk with their version in the last commit, or in REV \
    with --compare REV. --compare A..B compares two revisions, and --compare A...B compares \
    B with where it branched off from A. Changed words, list items, table cells and lines \
    of code are marked, deleted ones shown struck out, and moved sections labeled. A file \
    that is not in the old revision is all new. It needs git."
)]
pub struct RenderArgs {
    /// Output format.
    #[arg(short, long = "output", value_name = "FORMAT", default_value = "html")]
    pub output: RenderFormat,
    /// Built-in theme (light, dark, github, paper) or a theme file [default: config
    /// `render.style`, then light].
    #[arg(short, long, value_name = "STYLE")]
    pub style: Option<String>,
    /// HTML body only, without the `<html>` wrapper and the stylesheet.
    #[arg(long)]
    pub fragment: bool,
    /// Add a sidebar with the table of contents that highlights the current section (html).
    #[arg(long, conflicts_with = "fragment")]
    pub toc: bool,
    /// Terminal width for `-o ansi` [default: the terminal's, then $COLUMNS, then 80].
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u16).range(1..))]
    pub width: Option<u16>,
    /// Write to this file instead of stdout.
    #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath, conflicts_with = "out_dir")]
    pub out: Option<PathBuf>,
    /// Write one file per input into this directory, named after the input
    /// (`guide.md` → `guide.html`).
    #[arg(long, value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub out_dir: Option<PathBuf>,
    /// Open the result in the default app; without --out or --out-dir, it is written to
    /// a temporary file named after the input(s).
    #[arg(long)]
    pub open: bool,
    /// With --open, keep running and render again whenever an input file changes.
    #[arg(long, requires = "viewer")]
    pub watch: bool,
    /// Show the HTML page in the browser from a local web server instead of a file, and
    /// reload it whenever an input file changes (implies --open and --watch).
    #[arg(long, conflicts_with_all = ["out", "out_dir", "fragment"])]
    pub serve: bool,
    /// Mark what changed since the last git commit, or since --compare (html, ansi and
    /// pdf).
    #[arg(long)]
    pub diff: bool,
    /// With --diff, the git revision to compare with, or a range A..B of two to compare
    /// [default: HEAD].
    #[arg(long, value_name = "REV", requires = "diff")]
    pub compare: Option<String>,
    #[command(flatten)]
    pub inputs: Inputs,
}

#[derive(Debug, Args)]
pub struct ValidateArgs {
    /// Also check external http(s) links.
    #[arg(long)]
    pub external: bool,
    /// Exit 1 on warnings too, not only on errors.
    #[arg(long)]
    pub strict: bool,
    #[command(flatten)]
    pub inputs: Inputs,
}

#[derive(Debug, Args)]
pub struct LintArgs {
    /// Apply automatic fixes in place (stdin: print the fixed text), then report what is left.
    #[arg(long)]
    pub fix: bool,
    /// Like --fix, but report nothing and exit 0 even if findings without a fix remain.
    #[arg(long)]
    pub fix_only: bool,
    /// Do not write; print the fixes as a unified diff and exit 1 if there are any.
    #[arg(long, conflicts_with_all = ["fix", "fix_only"])]
    pub diff: bool,
    /// Only run this rule, alias or tag (repeatable), even if the config turns it off.
    #[arg(long, value_name = "RULE")]
    pub rule: Vec<String>,
    #[command(flatten)]
    pub inputs: Inputs,
}

#[derive(Debug, Args)]
pub struct FmtArgs {
    /// Do not write; exit 1 and show a diff if anything would change.
    #[arg(long)]
    pub check: bool,
    #[command(flatten)]
    pub inputs: Inputs,
}

/// Output format of `mrq query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum QueryOutput {
    /// Markdown.
    Md,
    /// Nodes with source positions.
    Json,
    /// Plain text content.
    Text,
}

#[derive(Debug, Args)]
pub struct QueryArgs {
    /// Interpret QUERY as a CSS-style selector.
    #[arg(long, conflicts_with = "jq")]
    pub css: bool,
    /// Interpret QUERY as a jq program over the JSON AST.
    #[arg(long)]
    pub jq: bool,
    /// Output format.
    #[arg(short, long = "output", value_name = "FORMAT", default_value = "md")]
    pub output: QueryOutput,
    /// Exit 1 if nothing matches in any input.
    #[arg(short, long)]
    pub exit_status: bool,
    /// The query (Markdown selector by default).
    #[arg(allow_hyphen_values = true)]
    pub query: String,
    #[command(flatten)]
    pub inputs: Inputs,
}

/// How `mrq merge` combines frontmatter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FrontmatterMode {
    /// Keep the first file's frontmatter only.
    KeepFirst,
    /// Merge all frontmatter; the first file wins on conflicts.
    Merge,
    /// Drop all frontmatter.
    Strip,
}

#[derive(Debug, Args)]
pub struct MergeArgs {
    /// Push each file's headings down by N levels (default: one per heading level above
    /// them, the section headings and the title).
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=5))]
    pub shift: Option<u8>,
    /// Title of the merged document.
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,
    /// Concatenate without wrapping each file in a section heading.
    #[arg(long)]
    pub no_wrap: bool,
    /// How to combine frontmatter.
    #[arg(long, value_name = "MODE", default_value = "merge")]
    pub frontmatter: FrontmatterMode,
    /// Write to this file instead of stdout.
    #[arg(short, long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub output: Option<PathBuf>,
    #[command(flatten)]
    pub inputs: Inputs,
}

#[derive(Debug, Args)]
pub struct InterpolateArgs {
    /// Refresh the content between the markers in place (stdin: print the result).
    #[arg(long, conflicts_with = "check")]
    pub in_place: bool,
    /// Do not write; exit 1 and show a diff if --in-place would change anything.
    #[arg(long)]
    pub check: bool,
    /// Print the content between the markers instead of replacing the markers with it.
    #[arg(long, conflicts_with_all = ["in_place", "check"])]
    pub keep_directives: bool,
    #[command(flatten)]
    pub inputs: Inputs,
}

#[derive(Debug, Args)]
pub struct SplitArgs {
    /// Heading level to split at.
    #[arg(short, long, value_name = "LEVEL", default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=6))]
    pub depth: u8,
    /// Directory to write the files to [default: the file's path without its extension].
    #[arg(short, long, value_name = "DIR", value_hint = ValueHint::DirPath)]
    pub out: Option<PathBuf>,
    /// Do not write; list the files that would be written.
    #[arg(long)]
    pub dry_run: bool,
    /// The file to split, or `-` for stdin (needs --out).
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct StatsArgs {
    /// Emit per-file and total counts as JSON.
    #[arg(long)]
    pub json: bool,
    /// Reading speed for the reading-time estimate, in words per minute.
    #[arg(long, value_name = "N", default_value_t = 200,
          value_parser = clap::value_parser!(u32).range(1..))]
    pub wpm: u32,
    /// Count words and characters in code blocks and math too.
    #[arg(long)]
    pub include_code: bool,
    #[command(flatten)]
    pub inputs: Inputs,
}

/// `mrq tasks` subcommands.
#[derive(Debug, Subcommand)]
pub enum TasksCommand {
    /// Count tasks per status: open, done and every other marker.
    #[command(
        after_long_help = "`[ ]` is open and `[x]` done; every other marker (`[-]`, \
    `[?]`, …) is a status of its own. List items starting with such a marker count as tasks \
    in every flavor. Markers are compared ignoring case unless --case-sensitive, which also \
    counts `[X]` apart from done.\n\n\
    With --toc, a task belongs to the section of the closest heading before it, and each \
    section counts its subsections too; sections without tasks are left out, and tasks \
    before the first heading show as `(preamble)`. In JSON, every section also has `own`, \
    its tasks outside subsections."
    )]
    Stats(TasksStatsArgs),
}

#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools, reason = "independent clap flags")]
pub struct TasksStatsArgs {
    /// Also count the tasks of each heading section.
    #[arg(long)]
    pub toc: bool,
    /// With --toc: only headings up to this level start a section.
    #[arg(long, value_name = "N", requires = "toc",
          value_parser = clap::value_parser!(u8).range(1..=6))]
    pub depth: Option<u8>,
    /// Emit per-file and total counts as JSON.
    #[arg(long)]
    pub json: bool,
    /// Treat markers that differ only in case (`[x]`/`[X]`) as different statuses.
    #[arg(long)]
    pub case_sensitive: bool,
    /// Exit 1 if any open task (`[ ]`) remains.
    #[arg(long)]
    pub check: bool,
    #[command(flatten)]
    pub inputs: Inputs,
}

#[derive(Debug, Args)]
pub struct DiffArgs {
    /// Emit the diff as JSON.
    #[arg(long)]
    pub json: bool,
    /// Show word-level changes inside modified paragraphs.
    #[arg(long)]
    pub word: bool,
    /// The old document.
    #[arg(value_name = "OLD", value_hint = ValueHint::FilePath)]
    pub old: PathBuf,
    /// The new document.
    #[arg(value_name = "NEW", value_hint = ValueHint::FilePath)]
    pub new: PathBuf,
}

#[derive(Debug, Args)]
pub struct ShowArgs {
    #[command(flatten)]
    pub inputs: Inputs,
}

#[derive(Debug, Args)]
pub struct LspArgs {
    /// Talk over stdin and stdout, the only transport; for clients that pass it.
    #[arg(long)]
    pub stdio: bool,
}

/// `mrq config` subcommands.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the effective configuration.
    Show {
        /// Show where each value came from.
        #[arg(long)]
        origin: bool,
    },
    /// Print the JSON Schema of `.mrq.yaml`.
    Schema,
    /// Write a reference config listing every setting at its default, commented out.
    ///
    /// The file goes to the global `--config` path if given, else to the user config
    /// with `--user`, else to `.mrq.yaml` in the current directory.
    Init(ConfigInitArgs),
}

#[derive(Debug, Args)]
#[command(group = clap::ArgGroup::new("target").args(["user", "project"]))]
pub struct ConfigInitArgs {
    /// Write the user config (`~/.config/mrq/config.yaml`; see `MRQ_CONFIG_HOME` and
    /// `XDG_CONFIG_HOME`).
    #[arg(long)]
    pub user: bool,
    /// Write `.mrq.yaml` in the current directory (the default).
    #[arg(long)]
    pub project: bool,
    /// Overwrite an existing config file.
    #[arg(long)]
    pub force: bool,
}

/// The clap `Command` for `mrq`, e.g. for man pages and completions.
pub fn command() -> clap::Command {
    Cli::command()
}

#[cfg(test)]
mod tests {
    #[test]
    fn command_tree_is_consistent() {
        super::command().debug_assert();
    }
}
