//! `mrq render`: documents to HTML, ANSI, PDF, Markdown, JSON or man with the mrq-render
//! backends, written to stdout, to `--out` or one file per input into `--out-dir`.

use std::collections::HashMap;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use mrq_core::Document;
use mrq_core::Slashed;
use mrq_core::config::{LoadedConfig, Origin};
use mrq_core::diag::Diagnostic;
use mrq_core::diff::{self, Hidden};
use mrq_core::document::DocumentOptions;
use mrq_core::input::Input;
use mrq_core::source::SourceFile;
use mrq_core::transform::{MergeOptions, merge};
use mrq_core::watch::{Changes, FileWatcher, Watch as _};
use mrq_render::Theme;
use mrq_render::ansi::{self, AnsiOptions, AnsiRenderer, Capabilities};
use mrq_render::diagram::{DiagramCache, DiagramHook, Registry};
use mrq_render::html::{HtmlOptions, HtmlRenderer};
use mrq_render::man::{ManOptions, ManRenderer};
use mrq_render::md::MdRenderer;
use serde_json::json;

use crate::cli::{ColorChoice, GlobalArgs, RenderArgs, RenderFormat};
use crate::git::{NewVersion, Revisions};
use crate::serve::{self, Server};

/// One output file (`None`: stdout or `--out`) and its bytes.
type Output = (Option<PathBuf>, Vec<u8>);

/// How often `--watch` looks for changed files.
const POLL: Duration = Duration::from_millis(50);

/// `mrq render`: loads the configuration and the inputs, then [`run`]s. With `-o md`,
/// `--flavor` is the target flavor, so it is not the input flavor.
pub fn command(args: &RenderArgs, global: &GlobalArgs) -> ExitCode {
    if args.diff
        && matches!(
            args.output,
            RenderFormat::Md | RenderFormat::Json | RenderFormat::Man
        )
    {
        report("--diff only works with `-o html`, `-o ansi` and `-o pdf`");
        return usage();
    }
    if args.toc && args.output != RenderFormat::Html {
        report("--toc only works with `-o html`");
        return usage();
    }
    let input_flavor = match args.output {
        RenderFormat::Md => None,
        _ => global.flavor,
    };
    match crate::prepare_with(global, input_flavor, &args.inputs, false) {
        Some((loaded, options, inputs)) if args.serve => {
            serve(args, &inputs, &options, &loaded, global)
        }
        Some((loaded, options, inputs)) => run(args, &inputs, &options, &loaded, global),
        None => usage(),
    }
}

/// Renders the inputs and writes the result.
///
/// One input is rendered as it is. Several are concatenated into one document as
/// `mrq merge --no-wrap` would (anchors made unique, links between them redirected,
/// other links rebased to the output), except for `-o json`, which gives a list of
/// `{file, ast}` objects. With `--out-dir`, each input is rendered on its own into
/// `DIR/<stem>.<ext>` (`html`, `ansi`, `pdf`, `md`, `json`; man pages keep a section
/// extension such as `tool.1.md` → `tool.1`, else get `.man`).
///
/// With `--open`, the written files are opened in the default app; without `--out` or
/// `--out-dir`, the output is a new file in the temp directory named after the inputs,
/// with its links rebased to work from there (also for a single input).
///
/// With `--watch`, it then keeps running and renders to the same files again, without
/// opening them, whenever an input changes; see [`Watcher`]. Only a failure of the first
/// render ends it.
///
/// Each file written is reported on stderr as `INPUT -> OUTPUT`, one line per input that
/// went into it, unless `--quiet`; nothing is reported for stdout.
///
/// Warnings (diagrams shown as code, fonts, …) go to stderr in the `--format` and never
/// change the exit code. The exit code is 2, and nothing is written, if an input cannot be
/// read, the theme cannot be loaded, a PDF does not compile, `-o pdf` was left out of the
/// build, or a PDF would go to a terminal; also if an output cannot be written or opened.
fn run(
    args: &RenderArgs,
    inputs: &[Input],
    options: &DocumentOptions,
    loaded: &LoadedConfig,
    global: &GlobalArgs,
) -> ExitCode {
    // Before the first render, so that no change after it is missed.
    let watcher = if args.watch {
        match Watcher::new(args, inputs) {
            Ok(watcher) => Some(watcher),
            Err(message) => {
                report(&message);
                return usage();
            }
        }
    } else {
        None
    };
    // `--open` without a destination writes to a temporary file, which is kept for the
    // app to read; it is removed again if nothing gets written to it.
    let temp = if args.open && args.out.is_none() && args.out_dir.is_none() {
        match temp_file(inputs, args.output) {
            Ok(path) => Some(path),
            Err(err) => {
                report(&format!("cannot create a temporary file: {err}"));
                return usage();
            }
        }
    } else {
        None
    };
    let render = |open| render_to(args, inputs, options, loaded, global, temp.as_deref(), open);
    let code = render(args.open);
    if let Some(temp) = &temp
        && code != ExitCode::SUCCESS
        && fs::metadata(temp).is_ok_and(|meta| meta.len() == 0)
    {
        let _ = fs::remove_file(temp);
    }
    if let Some(mut watcher) = watcher
        && code == ExitCode::SUCCESS
    {
        if global.quiet == 0 {
            let _ = writeln!(
                io::stderr().lock(),
                "watching for changes, press Ctrl-C to stop"
            );
        }
        loop {
            watcher.wait();
            // A failure is reported; the next change may fix it.
            render(false);
        }
    }
    code
}

/// `--serve`: shows the inputs as one HTML page from a local web server, and renders it
/// again whenever an input changes, until interrupted; see [`Server`].
///
/// Links are rebased to the directory that is served. The exit code is 2 if the first
/// render fails or the server cannot start; a browser that cannot be opened is only
/// reported, as the address can be opened by hand.
fn serve(
    args: &RenderArgs,
    inputs: &[Input],
    options: &DocumentOptions,
    loaded: &LoadedConfig,
    global: &GlobalArgs,
) -> ExitCode {
    let start = || {
        if args.output != RenderFormat::Html {
            return Err("--serve only works with `-o html`".to_owned());
        }
        // Before the first render, so that no change after it is missed.
        let watcher = Watcher::new(args, inputs)?;
        let root = serve::common_dir(inputs.iter().filter_map(Input::path))
            .map_err(|err| format!("cannot serve the inputs: {err}"))?
            .ok_or("cannot serve the inputs: they share no directory but the root")?;
        Ok((watcher, root))
    };
    let (mut watcher, root) = match start() {
        Ok(started) => started,
        Err(message) => {
            report(&message);
            return usage();
        }
    };
    let index = root.join("index.html");
    let render = || render_page(args, inputs, options, loaded, global, &index);
    let Ok(page) = render() else {
        return usage();
    };
    let server = match Server::start(page, &root) {
        Ok(server) => server,
        Err(err) => {
            report(&format!("cannot start the web server: {err}"));
            return usage();
        }
    };
    let url = server.url();
    if global.quiet == 0 {
        let _ = writeln!(io::stderr().lock(), "serving {url}, press Ctrl-C to stop");
    }
    if let Err(message) = open(&url) {
        report(&format!("cannot open {url}: {message}"));
    }
    loop {
        watcher.wait();
        // A failure is reported and the last page kept; the next change may fix it.
        if let Ok(page) = render() {
            server.update(page);
        }
    }
}

/// The inputs as one HTML page with links that work from `index`; `Err` once reported.
fn render_page(
    args: &RenderArgs,
    inputs: &[Input],
    options: &DocumentOptions,
    loaded: &LoadedConfig,
    global: &GlobalArgs,
    index: &Path,
) -> Result<String, ()> {
    let docs = Docs::read(args, inputs, options)?;
    let backend = Backend::new(args, loaded, global, false).map_err(|message| report(&message))?;
    let mut warnings = Warnings::new(global);
    let page = render_all(&backend, &docs, Some(index), true, options, &mut warnings);
    warnings.emit(global);
    Ok(String::from_utf8(page?).expect("HTML is rendered as a string"))
}

/// Reads all inputs; `Err` once every one that cannot be read is reported.
fn read_docs(inputs: &[Input], options: &DocumentOptions) -> Result<Vec<Document>, ()> {
    let mut docs = Vec::new();
    let mut failed = false;
    for input in inputs {
        match options.read(input) {
            Ok(doc) => docs.push(doc),
            Err(err) => {
                report(&err.to_string());
                failed = true;
            }
        }
    }
    if failed { Err(()) } else { Ok(docs) }
}

/// The inputs to render.
struct Docs {
    docs: Vec<Document>,
    /// With `--diff`, what to compare them with.
    old: Option<Old>,
}

/// The old versions of the inputs.
struct Old {
    revisions: Revisions,
    /// `None` for a file that is not in the old revision.
    docs: Vec<Option<Document>>,
}

impl Docs {
    /// Reads all inputs, and with `--diff` their versions from git; `Err` once reported.
    fn read(args: &RenderArgs, inputs: &[Input], options: &DocumentOptions) -> Result<Self, ()> {
        if !args.diff {
            let docs = read_docs(inputs, options)?;
            return Ok(Self { docs, old: None });
        }
        let revisions = Revisions::parse(args.compare.as_deref().unwrap_or("HEAD"));
        let mut docs = Vec::new();
        let mut old = Vec::new();
        let mut failed = false;
        for input in inputs {
            match read_versions(input, &revisions, options) {
                Ok((old_doc, doc)) => {
                    docs.push(doc);
                    old.push(old_doc);
                }
                Err(message) => {
                    report(&message);
                    failed = true;
                }
            }
        }
        if failed {
            return Err(());
        }
        let old = Some(Old {
            revisions,
            docs: old,
        });
        Ok(Self { docs, old })
    }
}

/// The old (if there is one) and the new version of `input`; an error message if one
/// cannot be read.
fn read_versions(
    input: &Input,
    revisions: &Revisions,
    options: &DocumentOptions,
) -> Result<(Option<Document>, Document), String> {
    let path = input
        .path()
        .ok_or("stdin has no version in git; pass files with --diff")?;
    let parse = |text: String| {
        options
            .parse_source(SourceFile::new(Some(path.to_path_buf()), text))
            .map_err(|err| err.to_string())
    };
    let versions = revisions.read(path)?;
    let new = match versions.new {
        NewVersion::Committed(text) => parse(text.unwrap_or_default())?,
        NewVersion::OnDisk => options.read(input).map_err(|err| err.to_string())?,
    };
    Ok((versions.old.map(parse).transpose()?, new))
}

/// `new` with the changes since `old` marked, reporting what the marks cannot show.
fn annotate(
    old: Option<&Document>,
    new: &Document,
    revisions: &Revisions,
    options: &DocumentOptions,
    warnings: &Warnings,
) -> Result<Document, ()> {
    let empty;
    let old = if let Some(old) = old {
        old
    } else {
        empty = options.parse("").map_err(|err| report(&err.to_string()))?;
        &empty
    };
    let annotated = diff::annotate(old, new);
    if !warnings.quiet {
        let name = new.name().slashed();
        for hidden in &annotated.hidden {
            report(&match hidden {
                Hidden::Frontmatter => format!("{name}: the frontmatter changed, too"),
                Hidden::RawHtml => {
                    format!("{name}: raw HTML changed, too; only the new version is shown")
                }
            });
        }
        if !annotated.document.has_changes() && annotated.hidden.is_empty() {
            report(&format!("{name}: no changes ({revisions})"));
        }
    }
    Ok(annotated.document)
}

/// The inputs of `--watch` and their text when they were last rendered.
struct Watcher {
    paths: Vec<PathBuf>,
    /// `None` for a file that could not be read.
    texts: Vec<Option<Vec<u8>>>,
    changes: Changes,
    /// Keeps the changes coming.
    _files: FileWatcher,
}

impl Watcher {
    /// Watches `inputs` from now on; an error message if one is stdin, would be
    /// overwritten by the output (each render would cause the next), or cannot be watched.
    fn new(args: &RenderArgs, inputs: &[Input]) -> Result<Self, String> {
        let paths = inputs
            .iter()
            .map(|input| input.path().map(Path::to_path_buf))
            .collect::<Option<Vec<_>>>()
            .ok_or("stdin cannot be watched; pass files with --watch or --serve")?;
        let outputs = match &args.out_dir {
            Some(dir) => output_names(inputs, dir, args.output)?,
            None => args.out.iter().cloned().collect(),
        };
        let outputs: Vec<PathBuf> = outputs
            .iter()
            .filter_map(|path| path.canonicalize().ok())
            .collect();
        let cannot_watch = |err: &dyn std::fmt::Display| format!("cannot watch for changes: {err}");
        let (mut files, changes) = FileWatcher::new().map_err(|err| cannot_watch(&err))?;
        for path in &paths {
            if path.canonicalize().is_ok_and(|p| outputs.contains(&p)) {
                return Err(format!(
                    "{} is both an input and an output, which --watch cannot render",
                    path.slashed()
                ));
            }
            files.watch(path).map_err(|err| cannot_watch(&err))?;
        }
        Ok(Self {
            texts: read_all(&paths),
            paths,
            changes,
            _files: files,
        })
    }

    /// Waits until the text of an input differs from the last time; a `touch` or a save
    /// without a change does not count.
    fn wait(&mut self) {
        loop {
            thread::sleep(POLL);
            // All files that changed together are rendered once.
            let mut changed = false;
            while self.changes.next(Instant::now()).is_some() {
                changed = true;
            }
            if !changed {
                continue;
            }
            let texts = read_all(&self.paths);
            if texts != self.texts {
                self.texts = texts;
                return;
            }
        }
    }
}

/// The contents of `paths`, `None` for a file that cannot be read.
fn read_all(paths: &[PathBuf]) -> Vec<Option<Vec<u8>>> {
    paths.iter().map(|path| fs::read(path).ok()).collect()
}

/// [`run`] once, with `temp` as the `--out` file if there is one, opening the written
/// files if `open_files`.
fn render_to(
    args: &RenderArgs,
    inputs: &[Input],
    options: &DocumentOptions,
    loaded: &LoadedConfig,
    global: &GlobalArgs,
    temp: Option<&Path>,
    open_files: bool,
) -> ExitCode {
    let out = args.out.as_deref().or(temp);
    let to_stdout = out.is_none() && args.out_dir.is_none();
    if args.output == RenderFormat::Pdf {
        if !cfg!(feature = "pdf") {
            report("`-o pdf` needs mrq built with the `pdf` feature");
            return usage();
        }
        if to_stdout && io::stdout().is_terminal() {
            report("refusing to write a PDF to the terminal; redirect stdout or use --out");
            return usage();
        }
    }
    let names = match &args.out_dir {
        Some(dir) => match output_names(inputs, dir, args.output) {
            Ok(names) => Some(names),
            Err(message) => {
                report(&message);
                return usage();
            }
        },
        None => None,
    };

    let Ok(docs) = Docs::read(args, inputs, options) else {
        return usage();
    };
    let backend = match Backend::new(args, loaded, global, to_stdout) {
        Ok(backend) => backend,
        Err(message) => {
            report(&message);
            return usage();
        }
    };

    let mut warnings = Warnings::new(global);
    let rendered = match names {
        Some(names) => render_each(&backend, &docs, names, options, &mut warnings),
        // A temporary file is elsewhere, so even a single input has its links rebased.
        None => render_all(&backend, &docs, out, temp.is_some(), options, &mut warnings)
            .map(|bytes| vec![(None, bytes)]),
    };
    warnings.emit(global);
    let Ok(outputs) = rendered else {
        return usage();
    };

    let mut written_files = Vec::new();
    for (index, (path, bytes)) in outputs.into_iter().enumerate() {
        let path = path.or_else(|| out.map(Path::to_path_buf));
        let written = match &path {
            Some(path) => write_file(path, &bytes),
            None => io::stdout().lock().write_all(&bytes),
        };
        if let Err(err) = written {
            let name = path.map_or_else(|| "<stdout>".to_owned(), |p| p.slashed());
            report(&format!("{name}: {err}"));
            return usage();
        }
        if let Some(path) = &path
            && global.quiet == 0
        {
            // With `--out-dir`, output `index` is input `index`'s; else all go to one.
            let sources = if args.out_dir.is_some() {
                &inputs[index..=index]
            } else {
                inputs
            };
            announce(sources, path);
        }
        written_files.extend(path);
    }
    if open_files {
        for path in &written_files {
            if let Err(message) = open(path) {
                report(&format!("cannot open {}: {message}", path.slashed()));
                return usage();
            }
        }
    }
    ExitCode::SUCCESS
}

/// Writes `INPUT -> OUTPUT` to stderr for each of `inputs` written to `path`.
fn announce(inputs: &[Input], path: &Path) {
    let mut stderr = io::stderr().lock();
    for input in inputs {
        let name = input
            .path()
            .map_or_else(|| "<stdin>".to_owned(), Slashed::slashed);
        let _ = writeln!(stderr, "{name} -> {}", path.slashed());
    }
}

/// A new empty file in the temp directory for `--open`, named after the inputs
/// (`guide-a1B2c3.html`, `intro+setup-…`, `stdin-…`).
fn temp_file(inputs: &[Input], format: RenderFormat) -> io::Result<PathBuf> {
    const MAX_PREFIX: usize = 60;
    let stems: Vec<String> = inputs
        .iter()
        .map(|input| {
            input
                .path()
                .and_then(Path::file_stem)
                .map_or_else(|| "stdin".to_owned(), |s| s.to_string_lossy().into_owned())
        })
        .collect();
    let mut prefix = stems.join("+");
    if prefix.len() > MAX_PREFIX {
        let mut end = MAX_PREFIX;
        while !prefix.is_char_boundary(end) {
            end -= 1;
        }
        prefix.truncate(end);
        prefix.push('…');
    }
    if prefix.is_empty() {
        prefix.push_str("mrq");
    }
    let file = tempfile::Builder::new()
        .prefix(&format!("{prefix}-"))
        .suffix(&format!(".{}", extension(format)))
        .tempfile()?;
    let (_, path) = file.keep().map_err(|err| err.error)?;
    // Links are rebased by name, which is only right from the real directory: macOS's
    // `$TMPDIR` is under the `/var` symlink.
    Ok(path.canonicalize().unwrap_or(path))
}

/// Opens `target`, a file or URL, in the default app (`$MRQ_OPENER`, if set, instead); an error message
/// if the opener cannot be run or fails.
fn open(target: impl AsRef<OsStr>) -> Result<(), String> {
    let mut command = match env::var("MRQ_OPENER") {
        Ok(opener) if !opener.trim().is_empty() => {
            let mut words = opener.split_whitespace();
            let mut command = Command::new(words.next().expect("not blank"));
            command.args(words);
            command
        }
        _ => default_opener(),
    };
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .map_err(|err| format!("{program}: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}"))
    }
}

/// The command that opens a file or URL in the default app, without the file or URL.
fn default_opener() -> Command {
    if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        // `start` is built into cmd; its first quoted argument is the window title.
        let mut command = Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    } else {
        Command::new("xdg-open")
    }
}

/// Renders each document on its own, for `--out-dir`.
fn render_each(
    backend: &Backend,
    docs: &Docs,
    names: Vec<PathBuf>,
    options: &DocumentOptions,
    warnings: &mut Warnings,
) -> Result<Vec<Output>, ()> {
    let mut outputs = Vec::new();
    for (index, (doc, name)) in docs.docs.iter().zip(names).enumerate() {
        let bytes = match &docs.old {
            Some(old) => {
                let old_doc = old.docs[index].as_ref();
                let doc = annotate(old_doc, doc, &old.revisions, options, warnings)?;
                backend.render_one(&doc, warnings)?
            }
            None => backend.render_one(doc, warnings)?,
        };
        outputs.push((Some(name), bytes));
    }
    Ok(outputs)
}

/// Renders all documents as one output to `out` (`None`: stdout): see [`run`]. With
/// `rebase`, a single document is merged on its own too, for its links to work from
/// `out`.
fn render_all(
    backend: &Backend,
    docs: &Docs,
    out: Option<&Path>,
    rebase: bool,
    options: &DocumentOptions,
    warnings: &mut Warnings,
) -> Result<Vec<u8>, ()> {
    if let Some(old) = &docs.old {
        let new = combine(&docs.docs, out, rebase, options, Some(warnings))?;
        // The old versions are combined the same way, so that only edits differ.
        let old_docs: Vec<Document> = old.docs.iter().flatten().cloned().collect();
        let old_doc = if old_docs.is_empty() {
            None
        } else {
            let rebase = rebase || docs.docs.len() > 1;
            Some(combine(&old_docs, out, rebase, options, None)?)
        };
        let doc = annotate(old_doc.as_ref(), &new, &old.revisions, options, warnings)?;
        return backend.render_one(&doc, warnings);
    }
    let docs = docs.docs.as_slice();
    if let [doc] = docs
        && (!rebase || matches!(backend, Backend::Json))
    {
        return backend.render_one(doc, warnings);
    }
    if let Backend::Json = backend {
        let files: Vec<_> = docs
            .iter()
            .map(|doc| {
                let file = doc.path().map(Slashed::slashed);
                json!({ "file": file, "ast": doc.to_json_ast() })
            })
            .collect();
        let mut json = serde_json::to_string_pretty(&files).expect("JSON values serialize");
        json.push('\n');
        return Ok(json.into_bytes());
    }
    let doc = combine(docs, out, rebase, options, Some(warnings))?;
    backend.render_one(&doc, warnings)
}

/// `docs` as one document with links that work from `out`; a single one as it is unless
/// `rebase`. What merging reports goes to `warnings`. `Err` once reported.
fn combine(
    docs: &[Document],
    out: Option<&Path>,
    rebase: bool,
    options: &DocumentOptions,
    warnings: Option<&mut Warnings>,
) -> Result<Document, ()> {
    if let [doc] = docs
        && !rebase
    {
        return Ok(doc.clone());
    }
    let mut merge_options = MergeOptions::new().wrap(false);
    if let Some(out) = out {
        merge_options = merge_options.output(out);
    }
    let merged = merge(docs, &merge_options);
    if let Some(warnings) = warnings {
        for doc in docs {
            warnings.files.push(doc.source().clone());
        }
        warnings.diagnostics.extend(merged.diagnostics);
    }
    // Named after the output, or the first input in the current directory, which the
    // links were rebased to; images and the title fallback use the name. A temporary
    // output's random name is not a title: the first input's name in its directory is.
    let first = docs
        .first()
        .and_then(Document::path)
        .and_then(Path::file_name);
    let name = match (out, first) {
        (Some(out), Some(first)) if rebase => Some(out.with_file_name(first)),
        (Some(out), _) => Some(out.to_path_buf()),
        (None, first) => first.map(PathBuf::from),
    };
    options
        .parse_source(SourceFile::new(name, merged.text))
        .map_err(|err| report(&err.to_string()))
}

/// The `--out-dir` file of each input; an error for stdin and for two inputs with the
/// same output name.
fn output_names(
    inputs: &[Input],
    dir: &Path,
    format: RenderFormat,
) -> Result<Vec<PathBuf>, String> {
    let mut seen: HashMap<PathBuf, &Path> = HashMap::new();
    let mut names = Vec::new();
    for input in inputs {
        let Some(path) = input.path() else {
            return Err("stdin cannot be rendered with --out-dir; use --out or stdout".to_owned());
        };
        let stem = path.file_stem().unwrap_or(path.as_os_str());
        let stem = Path::new(stem);
        let name = match format {
            RenderFormat::Man if man_section(stem) => stem.to_path_buf(),
            _ => stem.with_extension(extension(format)),
        };
        let name = dir.join(name);
        if let Some(other) = seen.insert(name.clone(), path) {
            return Err(format!(
                "{} and {} would both be written to {}",
                other.slashed(),
                path.slashed(),
                name.slashed()
            ));
        }
        names.push(name);
    }
    Ok(names)
}

/// Whether `stem` ends in a man section extension (`tool.1`, `mrq.1m`).
fn man_section(stem: &Path) -> bool {
    stem.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.starts_with(|c: char| c.is_ascii_digit()))
}

const fn extension(format: RenderFormat) -> &'static str {
    match format {
        RenderFormat::Html => "html",
        RenderFormat::Ansi => "ansi",
        RenderFormat::Pdf => "pdf",
        RenderFormat::Md => "md",
        RenderFormat::Json => "json",
        RenderFormat::Man => "man",
    }
}

/// The warnings of all renders and the files they are about, emitted once.
struct Warnings {
    /// Whether remarks that are no diagnostics are left out.
    quiet: bool,
    diagnostics: Vec<Diagnostic>,
    files: Vec<SourceFile>,
}

impl Warnings {
    const fn new(global: &GlobalArgs) -> Self {
        Self {
            quiet: global.quiet > 0,
            diagnostics: Vec::new(),
            files: Vec::new(),
        }
    }

    fn add(&mut self, doc: &Document, diagnostics: Vec<Diagnostic>) {
        if !diagnostics.is_empty() {
            self.files.push(doc.source().clone());
            self.diagnostics.extend(diagnostics);
        }
    }

    fn emit(&self, global: &GlobalArgs) {
        if !self.diagnostics.is_empty() {
            crate::emit_diagnostics(&self.diagnostics, &self.files, global);
        }
    }
}

/// A backend set up for the run.
enum Backend {
    Html(HtmlRenderer),
    Ansi(AnsiRenderer, Capabilities),
    Md(MdRenderer),
    Json,
    Man(ManRenderer),
    #[cfg(feature = "pdf")]
    Pdf(mrq_render::pdf::PdfRenderer),
}

impl Backend {
    /// The backend for `-o`, with the theme of `-s` and the diagram renderers of the
    /// configuration; an error message if they cannot be set up.
    fn new(
        args: &RenderArgs,
        loaded: &LoadedConfig,
        global: &GlobalArgs,
        to_stdout: bool,
    ) -> Result<Self, String> {
        Ok(match args.output {
            RenderFormat::Html => {
                let options = HtmlOptions {
                    fragment: args.fragment,
                    toc: args.toc,
                    ..HtmlOptions::default()
                };
                let renderer = HtmlRenderer::new(&theme(args, loaded)?, options)
                    .map_err(|e| e.to_string())?
                    .with_code_hook(DiagramHook::new(diagrams(loaded)));
                Self::Html(renderer)
            }
            RenderFormat::Ansi => {
                let is_terminal = to_stdout && io::stdout().is_terminal();
                let caps = Capabilities::from_env(color_choice(global.color), is_terminal);
                let width = args.width.map_or_else(terminal_width, usize::from);
                let renderer = AnsiRenderer::new(
                    &theme(args, loaded)?,
                    AnsiOptions::for_terminal(&caps, width),
                )
                .map_err(|e| e.to_string())?
                .with_diagrams(diagrams(loaded));
                Self::Ansi(renderer, caps)
            }
            RenderFormat::Md => {
                let mut renderer = MdRenderer::new(loaded.config().fmt.clone());
                if let Some(flavor) = global.flavor {
                    let name = crate::flavor_name(flavor);
                    let target = mrq_core::flavor::Registry::builtin()
                        .get(name.as_str())
                        .ok_or_else(|| format!("unknown flavor `{}`", name.as_str()))?;
                    renderer = renderer.with_target(target);
                }
                Self::Md(renderer)
            }
            RenderFormat::Json => Self::Json,
            RenderFormat::Man => Self::Man(ManRenderer::new(ManOptions {
                source: Some(format!("mrq {}", env!("CARGO_PKG_VERSION"))),
                ..ManOptions::default()
            })),
            #[cfg(feature = "pdf")]
            RenderFormat::Pdf => {
                use mrq_render::pdf::{PdfOptions, PdfRenderer};
                // Typst cannot draw Mermaid's `<foreignObject>` labels.
                #[cfg(feature = "mermaid")]
                let registry = diagrams(loaded).replacing(
                    "builtin:mermaid",
                    mrq_render::diagram::MermaidRenderer::new().with_resvg_safe_svg(true),
                );
                #[cfg(not(feature = "mermaid"))]
                let registry = diagrams(loaded);
                let renderer = PdfRenderer::new(&theme(args, loaded)?, PdfOptions::default())
                    .map_err(|e| e.to_string())?
                    .with_diagrams(registry);
                Self::Pdf(renderer)
            }
            #[cfg(not(feature = "pdf"))]
            RenderFormat::Pdf => unreachable!("checked in `run`"),
        })
    }

    /// `doc` rendered, its warnings added to `warnings`; `Err` once reported.
    fn render_one(&self, doc: &Document, warnings: &mut Warnings) -> Result<Vec<u8>, ()> {
        let (bytes, diagnostics) = match self {
            Self::Html(renderer) => {
                let out = renderer.render_with_diagnostics(doc);
                (out.html.into_bytes(), out.diagnostics)
            }
            Self::Ansi(renderer, caps) => {
                let styled = renderer.render(doc);
                (styled.to_ansi(caps).into_bytes(), styled.diagnostics)
            }
            Self::Md(renderer) => {
                let out = renderer.render_with_diagnostics(doc);
                (out.markdown.into_bytes(), out.diagnostics)
            }
            Self::Json => (mrq_render::json::render(doc).into_bytes(), Vec::new()),
            Self::Man(renderer) => {
                let out = renderer.render_with_diagnostics(doc);
                (out.roff.into_bytes(), out.diagnostics)
            }
            #[cfg(feature = "pdf")]
            Self::Pdf(renderer) => match renderer.render_with_diagnostics(doc) {
                Ok(out) => (out.pdf, out.diagnostics),
                Err(err) => {
                    report(&format!("{}: {err}", doc.name().slashed()));
                    return Err(());
                }
            },
        };
        warnings.add(doc, diagnostics);
        Ok(bytes)
    }
}

/// The theme of `-s`, else of `render.style` (relative to its config file), else
/// `light`.
fn theme(args: &RenderArgs, loaded: &LoadedConfig) -> Result<Theme, String> {
    configured_theme(args.style.as_deref(), loaded)
}

/// The theme `style` (relative to the current directory), else of `render.style`
/// (relative to its config file), else `light`.
pub(crate) fn configured_theme(
    style: Option<&str>,
    loaded: &LoadedConfig,
) -> Result<Theme, String> {
    let (style, dir) = if let Some(style) = style {
        (style, PathBuf::from("."))
    } else if let Some(style) = &loaded.config().render.style {
        let dir = match loaded.origin(&["render", "style"]) {
            Some(Origin::File { path, .. }) => {
                path.parent().map_or_else(PathBuf::new, Path::to_path_buf)
            }
            _ => PathBuf::from("."),
        };
        (style.as_str(), dir)
    } else {
        return Ok(Theme::default());
    };
    Theme::resolve(style, &dir).map_err(|err| err.to_string())
}

/// The diagram renderers of `render.diagrams`, cached in the user cache directory when
/// there is one.
pub(crate) fn diagrams(loaded: &LoadedConfig) -> Registry {
    let registry = Registry::from_loaded(loaded);
    match DiagramCache::in_user_cache(|key| env::var(key).ok()) {
        Some(cache) => registry.with_cache(cache),
        None => registry,
    }
}

pub(crate) const fn color_choice(color: ColorChoice) -> ansi::ColorChoice {
    match color {
        ColorChoice::Auto => ansi::ColorChoice::Auto,
        ColorChoice::Always => ansi::ColorChoice::Always,
        ColorChoice::Never => ansi::ColorChoice::Never,
    }
}

/// The width of the terminal on stdout, else `$COLUMNS`, else 80.
fn terminal_width() -> usize {
    terminal_size::terminal_size()
        .map(|(width, _)| usize::from(width.0))
        .or_else(|| env::var("COLUMNS").ok()?.trim().parse().ok())
        .filter(|&width| width > 0)
        .unwrap_or(80)
}

/// Writes `bytes` to `path` atomically, creating its directory.
fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => fs::create_dir_all(dir)?,
        _ => {}
    }
    crate::write_atomic(path, bytes)
}

fn usage() -> ExitCode {
    ExitCode::from(crate::EXIT_USAGE)
}

/// Writes `mrq: {message}` to stderr.
fn report(message: &str) {
    let _ = writeln!(io::stderr().lock(), "mrq: {message}");
}
