//! Old versions of files for `mrq render --diff`, read with the `git` command.

use std::fmt;
use std::path::Path;
use std::process::{Command, Stdio};

use mrq_core::Slashed as _;

/// The versions `--diff` compares, as given with `--compare`: `REV` (with the files on disk), `A..B` or
/// `A...B` (`B` with its merge base with `A`). A side left out is `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Revisions {
    WorkingTree {
        old: String,
    },
    Range {
        old: String,
        new: String,
        merge_base: bool,
    },
}

impl Revisions {
    pub fn parse(text: &str) -> Self {
        let side = |rev: &str| if rev.is_empty() { "HEAD" } else { rev }.to_owned();
        let range = |(old, new), merge_base| Self::Range {
            old: side(old),
            new: side(new),
            merge_base,
        };
        if let Some(sides) = text.split_once("...") {
            range(sides, true)
        } else if let Some(sides) = text.split_once("..") {
            range(sides, false)
        } else {
            Self::WorkingTree { old: side(text) }
        }
    }

    /// The versions of the file at `path`. An error message if git cannot tell:
    /// it is not installed, the file is in no repository or a revision does not exist.
    pub fn read(&self, path: &Path) -> Result<Versions, String> {
        let file = GitFile::new(path)?;
        match self {
            Self::WorkingTree { old } => Ok(Versions {
                old: file.at(&file.commit(old)?)?,
                new: NewVersion::OnDisk,
            }),
            Self::Range {
                old,
                new,
                merge_base,
            } => {
                let (mut old, new) = (file.commit(old)?, file.commit(new)?);
                if *merge_base {
                    old = file.text(&["merge-base", &old, &new])?;
                }
                let versions = (file.at(&old)?, file.at(&new)?);
                if versions == (None, None) {
                    return Err(format!("{} is in neither side of {self}", path.slashed()));
                }
                Ok(Versions {
                    old: versions.0,
                    new: NewVersion::Committed(versions.1),
                })
            }
        }
    }
}

impl fmt::Display for Revisions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WorkingTree { old } => f.write_str(old),
            Self::Range {
                old,
                new,
                merge_base,
            } => write!(f, "{old}{}{new}", if *merge_base { "..." } else { ".." }),
        }
    }
}

/// The text of the versions of one file.
#[derive(Debug, PartialEq, Eq)]
pub struct Versions {
    /// `None` if the old revision does not have the file.
    pub old: Option<String>,
    pub new: NewVersion,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NewVersion {
    OnDisk,
    /// `None` if the new revision does not have the file.
    Committed(Option<String>),
}

/// A file as git finds it: by its name in its real directory, so that symlinks and the
/// current directory do not matter.
struct GitFile<'a> {
    path: &'a Path,
    dir: std::path::PathBuf,
    name: String,
}

impl<'a> GitFile<'a> {
    fn new(path: &'a Path) -> Result<Self, String> {
        let real = path
            .canonicalize()
            .map_err(|err| format!("{}: {err}", path.slashed()))?;
        let name = real.file_name().and_then(|name| name.to_str());
        match (real.parent(), name) {
            (Some(dir), Some(name)) => Ok(Self {
                path,
                dir: dir.to_path_buf(),
                name: name.to_owned(),
            }),
            _ => Err(format!("{}: not a file git can name", path.slashed())),
        }
    }

    /// The full id of the commit `rev`.
    fn commit(&self, rev: &str) -> Result<String, String> {
        self.text(&["rev-parse", "--show-toplevel"])?;
        self.text(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ])
        .map_err(|_| format!("git does not know the revision `{rev}`"))
    }

    /// The file's text in `commit`, line endings and filters applied as in a checkout;
    /// `None` if it is not in there.
    fn at(&self, commit: &str) -> Result<Option<String>, String> {
        if self
            .run(&["ls-tree", "-z", commit, "--", &self.name])?
            .is_empty()
        {
            return Ok(None);
        }
        let bytes = self.run(&[
            "cat-file",
            "--filters",
            &format!("{commit}:./{}", self.name),
        ])?;
        String::from_utf8(bytes).map(Some).map_err(|_| {
            let short = commit.get(..8).unwrap_or(commit);
            format!("{} is not UTF-8 in {short}", self.path.slashed())
        })
    }

    /// The first line of what git prints.
    fn text(&self, args: &[&str]) -> Result<String, String> {
        let out = self.run(args)?;
        let out = String::from_utf8_lossy(&out);
        Ok(out.lines().next().unwrap_or_default().to_owned())
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|err| format!("--diff needs git: {err}"))?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let reason = stderr.lines().next().unwrap_or("git failed");
        Err(format!("{}: {reason}", self.path.slashed()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_parse_as_git_diff_reads_them() {
        let tree = |old: &str| Revisions::WorkingTree { old: old.into() };
        let range = |old: &str, new: &str, merge_base| Revisions::Range {
            old: old.into(),
            new: new.into(),
            merge_base,
        };
        for (text, expected, shown) in [
            ("HEAD", tree("HEAD"), "HEAD"),
            ("v1.0", tree("v1.0"), "v1.0"),
            ("a..b", range("a", "b", false), "a..b"),
            ("a..", range("a", "HEAD", false), "a..HEAD"),
            ("main...", range("main", "HEAD", true), "main...HEAD"),
        ] {
            assert_eq!(Revisions::parse(text), expected);
            assert_eq!(expected.to_string(), shown);
        }
    }
}
