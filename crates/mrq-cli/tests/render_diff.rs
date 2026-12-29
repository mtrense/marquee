//! `mrq render --diff` in fresh git repositories: which versions are compared, several
//! inputs, `--out-dir`, remarks on stderr and the exit codes. Skipped without git.

use std::fs;
use std::path::Path;
use std::process::Output;

use assert_cmd::Command;

struct Repo {
    user: tempfile::TempDir,
    dir: tempfile::TempDir,
}

impl Repo {
    /// A repository with `files` committed; `None` if git is not installed.
    fn new(files: &[(&str, &str)]) -> Option<Self> {
        std::process::Command::new("git")
            .arg("--version")
            .output()
            .ok()?;
        let repo = Self {
            user: tempfile::tempdir().unwrap(),
            dir: tempfile::tempdir().unwrap(),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit(files);
        Some(repo)
    }

    fn git(&self, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.org"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit(&self, files: &[(&str, &str)]) {
        for (name, text) in files {
            self.write(name, text);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", "x"]);
    }

    fn run_in(&self, dir: &Path, args: &[&str]) -> Output {
        Command::cargo_bin("mrq")
            .unwrap()
            .current_dir(dir)
            .env("MRQ_CONFIG_HOME", self.user.path())
            .env_remove("GITHUB_ACTIONS")
            .env_remove("NO_COLOR")
            .arg("render")
            .args(args)
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_in(self.dir.path(), args)
    }

    /// Plain text output with `{+…+}` and `[-…-]`, asserting success and no remarks.
    fn ansi(&self, args: &[&str]) -> String {
        let out = self.run(&[&["-o", "ansi", "--color", "never"], args].concat());
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(stderr(&out), "");
        String::from_utf8(out.stdout).unwrap()
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn uncommitted_changes_are_the_default() {
    let Some(repo) = Repo::new(&[("a.md", "one two three\n")]) else {
        return;
    };
    repo.write("a.md", "one 2 three\n");
    assert_eq!(repo.ansi(&["--diff", "a.md"]), "one [-two-]{+2+} three\n");
    // Staged changes are uncommitted, too.
    repo.git(&["add", "a.md"]);
    assert_eq!(repo.ansi(&["--diff", "a.md"]), "one [-two-]{+2+} three\n");
    let html = repo.run(&["--fragment", "--diff", "a.md"]);
    assert_eq!(
        String::from_utf8(html.stdout).unwrap(),
        "<p>one <del class=\"diff\">two</del><ins class=\"diff\">2</ins> three</p>\n"
    );
}

#[test]
fn revisions_and_ranges() {
    let Some(repo) = Repo::new(&[("docs/a.md", "word one\n")]) else {
        return;
    };
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.commit(&[("docs/a.md", "word two\n")]);
    repo.git(&["checkout", "-q", "main"]);
    repo.commit(&[("docs/a.md", "word three\n")]);
    repo.write("docs/a.md", "word four\n");
    assert_eq!(
        repo.ansi(&["--diff", "docs/a.md"]),
        "word [-three-]{+four+}\n"
    );
    for (compare, expected) in [
        ("HEAD", "word [-three-]{+four+}\n"),
        ("HEAD~1", "word [-one-]{+four+}\n"),
        ("HEAD~1..HEAD", "word [-one-]{+three+}\n"),
        ("HEAD~1..", "word [-one-]{+three+}\n"),
        ("main..side", "word [-three-]{+two+}\n"),
        ("main...side", "word [-one-]{+two+}\n"),
    ] {
        let args = ["--diff", "--compare", compare, "docs/a.md"];
        assert_eq!(repo.ansi(&args), expected, "{compare}");
    }
    // The path is relative to the current directory, not the repository.
    let out = repo.run_in(
        &repo.dir.path().join("docs"),
        &["-o", "ansi", "--color", "never", "--diff", "a.md"],
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "word [-three-]{+four+}\n"
    );
}

#[test]
fn files_only_in_one_version() {
    let Some(repo) = Repo::new(&[("a.md", "first text\n")]) else {
        return;
    };
    repo.write("new.md", "all new\n");
    assert_eq!(repo.ansi(&["--diff", "new.md"]), "+ all new\n");
    repo.commit(&[]);
    assert_eq!(
        repo.ansi(&["--diff", "--compare=HEAD~1..HEAD", "new.md"]),
        "+ all new\n"
    );
    assert_eq!(
        repo.ansi(&["--diff", "--compare=HEAD..HEAD~1", "new.md"]),
        "- all new\n"
    );
}

#[test]
fn several_inputs() {
    let Some(repo) = Repo::new(&[("a.md", "# A\n\nold a\n"), ("b.md", "# B\n\n[a](a.md)\n")])
    else {
        return;
    };
    repo.write("a.md", "# A\n\nnew a\n");
    assert_eq!(
        repo.ansi(&["--diff", "a.md", "b.md"]).replace('─', ""),
        "# A\n\n\n[-old-]{+new+} a\n\n# B\n\n\na (#a)\n"
    );
    repo.write("c.md", "# C\n");
    let out = repo.run(&["--fragment", "--diff", "--out-dir", "site", "a.md", "c.md"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let read = |name: &str| fs::read_to_string(repo.dir.path().join("site").join(name)).unwrap();
    assert!(read("a.html").contains("<del class=\"diff\">old</del>"));
    assert!(read("c.html").contains("<ins class=\"diff-block\">"));
}

#[test]
fn remarks_go_to_stderr() {
    let Some(repo) = Repo::new(&[("a.md", "---\ntitle: x\n---\n\ntext\n")]) else {
        return;
    };
    let out = repo.run(&["--fragment", "--diff", "a.md"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "<p>text</p>\n");
    assert_eq!(stderr(&out), "mrq: a.md: no changes (HEAD)\n");
    repo.write("a.md", "---\ntitle: y\n---\n\ntext\n");
    let out = repo.run(&["--fragment", "--diff", "a.md"]);
    assert_eq!(stderr(&out), "mrq: a.md: the frontmatter changed, too\n");
    let out = repo.run(&["--quiet", "--fragment", "--diff", "a.md"]);
    assert_eq!(stderr(&out), "");
}

#[test]
fn errors_exit_with_2() {
    let Some(repo) = Repo::new(&[("a.md", "text\n")]) else {
        return;
    };
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("o.md"), "x\n").unwrap();
    let outside = outside.path().join("o.md");
    for (args, message) in [
        (
            vec!["--diff", "--compare=nope", "a.md"],
            "git does not know the revision `nope`",
        ),
        (
            vec!["--diff", "--compare=--all", "a.md"],
            "git does not know the revision `--all`",
        ),
        (vec!["--compare", "HEAD", "a.md"], "--diff"),
        (vec!["--diff", "-"], "stdin has no version in git"),
        (
            vec!["--diff", outside.to_str().unwrap()],
            "not a git repository",
        ),
        (vec!["-o", "md", "--diff", "a.md"], "--diff only works with"),
        (
            vec!["-o", "json", "--diff", "a.md"],
            "--diff only works with",
        ),
        (
            vec!["-o", "man", "--diff", "a.md"],
            "--diff only works with",
        ),
    ] {
        let out = repo.run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(stderr(&out).contains(message), "{args:?}: {}", stderr(&out));
    }
}
