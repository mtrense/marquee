//! `mrq tasks stats` over a file, a directory and stdin, as text and JSON, with
//! `--toc`, `--depth`, `--case-sensitive` and `--check`.
//!
//! Every test runs `mrq` in `tests/fixtures/tasks` with `MRQ_CONFIG_HOME` pointing at an
//! empty temp directory, so no user config leaks in.

use std::path::PathBuf;

use assert_cmd::Command;
use predicates::prelude::*;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks")
}

struct Mrq {
    user: tempfile::TempDir,
}

impl Mrq {
    fn new() -> Self {
        Self {
            user: tempfile::tempdir().unwrap(),
        }
    }

    fn cmd(&self) -> Command {
        let mut cmd = Command::cargo_bin("mrq").unwrap();
        cmd.current_dir(fixtures())
            .env("MRQ_CONFIG_HOME", self.user.path())
            .env_remove("NO_COLOR")
            .env_remove("CLICOLOR_FORCE")
            .env_remove("GITHUB_ACTIONS");
        cmd
    }

    /// Stdout of a run that exits with `code`, with Windows path separators turned
    /// into `/`.
    fn stdout_code(&self, args: &[&str], stdin: Option<&str>, code: i32) -> String {
        let mut cmd = self.cmd();
        cmd.arg("tasks").arg("stats").args(args);
        if let Some(stdin) = stdin {
            cmd.write_stdin(stdin);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(code), "mrq {args:?}: {out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        if cfg!(windows) {
            text.replace("\\\\", "/").replace('\\', "/")
        } else {
            text
        }
    }

    fn stdout(&self, args: &[&str], stdin: Option<&str>) -> String {
        self.stdout_code(args, stdin, 0)
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut args = args.to_vec();
        args.insert(0, "--json");
        serde_json::from_str(&self.stdout(&args, None)).unwrap()
    }
}

#[test]
fn file_text() {
    insta::assert_snapshot!("file_text", Mrq::new().stdout(&["plan.md"], None));
}

#[test]
fn color_always_dims_sums() {
    let out = Mrq::new().stdout(&["--color", "always", "--toc", "plan.md"], None);
    insta::assert_snapshot!("file_toc_color", out);
}

#[test]
fn file_toc() {
    insta::assert_snapshot!("file_toc", Mrq::new().stdout(&["--toc", "plan.md"], None));
}

#[test]
fn depth_folds_deeper_sections() {
    insta::assert_snapshot!(
        "file_toc_depth_1",
        Mrq::new().stdout(&["--toc", "--depth", "1", "plan.md"], None)
    );
}

#[test]
fn file_json() {
    let mrq = Mrq::new();
    let json = mrq.json(&["plan.md"]);
    assert_eq!(json["files"][0]["file"], "plan.md");
    assert_eq!(json["files"][0]["tasks"]["open"], 2);
    assert_eq!(json["files"][0]["tasks"]["done"], 3);
    assert_eq!(json["files"][0]["tasks"]["-"], 1);
    assert_eq!(json["files"][0]["total"], 8);
    assert!(json["files"][0].get("sections").is_none());
    insta::assert_snapshot!(
        "file_toc_json",
        mrq.stdout(&["--json", "--toc", "plan.md"], None)
    );
}

#[test]
fn toc_json_has_own_and_subtree_counts() {
    let json = Mrq::new().json(&["--toc", "plan.md"]);
    let plan = &json["files"][0]["sections"][0];
    assert_eq!(plan["text"], "Plan");
    assert_eq!(plan["total"], 7);
    assert_eq!(plan["own"]["open"], 1);
    let m1 = &plan["sections"][0];
    assert_eq!(
        (m1["total"].as_u64(), m1["own"]["done"].as_u64()),
        (Some(6), Some(2))
    );
    assert_eq!(json["files"][0]["preamble"]["open"], 0);
}

#[test]
fn case_sensitive_splits_markers() {
    let mrq = Mrq::new();
    let folded = mrq.json(&["docs/done.md"]);
    assert_eq!(folded["total"]["tasks"]["a"], 2);
    let exact = mrq.json(&["--case-sensitive", "plan.md", "docs/done.md"]);
    assert_eq!(exact["total"]["tasks"]["A"], 1);
    assert_eq!(exact["total"]["tasks"]["a"], 1);
    assert_eq!(exact["total"]["tasks"]["X"], 1);
    assert_eq!(exact["total"]["tasks"]["done"], 3);
}

#[test]
fn directory_skips_files_without_tasks_and_ends_with_a_total() {
    let out = Mrq::new().stdout(&["."], None);
    assert!(!out.contains("empty.md"), "{out}");
    insta::assert_snapshot!("directory_text", out);
    insta::assert_snapshot!("directory_toc", Mrq::new().stdout(&["--toc", "docs"], None));
}

#[test]
fn no_path_means_the_current_directory() {
    let json = Mrq::new().json(&[]);
    assert_eq!(json["total"]["files"], 3);
    assert_eq!(json["total"]["total"], 11);
}

#[test]
fn stdin() {
    let out = Mrq::new().stdout(&["-"], Some("- [ ] a\n- [x] b\n"));
    assert_eq!(out, "open   1\ndone   1\ntotal  2\n");
}

#[test]
fn check_exits_1_with_open_tasks() {
    let mrq = Mrq::new();
    mrq.stdout_code(&["--check", "plan.md"], None, 1);
    mrq.stdout_code(&["--check", "-"], Some("- [x] a\n- [-] b\n"), 0);
    mrq.stdout_code(&["--check", "docs"], None, 0);
}

#[test]
fn depth_needs_toc() {
    Mrq::new()
        .cmd()
        .args(["tasks", "stats", "--depth", "2", "plan.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--toc"));
}

#[test]
fn missing_path_is_a_usage_error() {
    Mrq::new()
        .cmd()
        .args(["tasks", "stats", "nope.md"])
        .assert()
        .code(2)
        .stdout(predicate::str::is_empty())
        .stderr(predicate::str::contains("nope.md"));
}
