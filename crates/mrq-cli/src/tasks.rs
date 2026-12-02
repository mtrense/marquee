//! `mrq tasks`: task list items. `stats` counts them per status, per file and in
//! total, optionally per heading section (`--toc`), as text or `--json`.

use std::io::{self, Write};
use std::process::ExitCode;

use mrq_core::document::DocumentOptions;
use mrq_core::input::Input;
use mrq_core::tasks::{self, TaskOptions, TaskReport};

use crate::cli::TasksStatsArgs;

/// Exit code of `--check` when an open task remains.
const EXIT_OPEN: u8 = 1;

/// Prints the [`TaskReport`] of every input ([`TaskReport::text_colored`] with `color`,
/// or with `--json` an object with `files` and `total`).
///
/// Inputs that cannot be read are reported on stderr and skipped, and make the exit
/// code 2; the others are still counted and printed. Otherwise `--check` exits 1 if any
/// input has an open task.
pub fn stats(
    args: &TasksStatsArgs,
    inputs: &[Input],
    options: &DocumentOptions,
    color: bool,
) -> ExitCode {
    let task_options = TaskOptions::new().case_sensitive(args.case_sensitive);
    let mut report = TaskReport::new();
    let mut failed = false;
    for input in inputs {
        match options.read(input) {
            Ok(doc) => {
                let tally = tasks::tally(&doc, &task_options);
                let outline = args
                    .toc
                    .then(|| tasks::outline(&doc, &task_options, args.depth));
                report.push(&doc, tally, outline);
            }
            Err(err) => {
                let _ = writeln!(io::stderr().lock(), "mrq: {err}");
                failed = true;
            }
        }
    }
    let text = if args.json {
        let mut json = serde_json::to_string_pretty(&report).expect("a report serializes");
        json.push('\n');
        json
    } else {
        report.text_colored(color)
    };
    let _ = io::stdout().lock().write_all(text.as_bytes());
    if failed {
        ExitCode::from(crate::EXIT_USAGE)
    } else if args.check && report.has_open() {
        ExitCode::from(EXIT_OPEN)
    } else {
        ExitCode::SUCCESS
    }
}
