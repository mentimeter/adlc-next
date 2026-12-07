//! A lone `git fetch` (contract section 8, "`git fetch`").
//!
//! A fetch writes only refs and the objects below `.git`. The guard allows it when no refspec
//! can move a ref that the run depends on: the refs below `refs/adlc/`, and the branch that
//! the worktree has checked out. The refspecs come from the line and from the repository's
//! config, because a plain `git fetch` reads the config's.

use super::*;
use std::path::Path;

/// The words of a `git fetch` command that the guard reads.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Fetch {
    /// The remote's name. `None` for a plain `git fetch`.
    pub(crate) remote: Option<String>,
    /// The refspecs of the line, as written.
    pub(crate) refspecs: Vec<String>,
}

/// Reads `command` as `git fetch [--prune] [--tags] [--no-tags] [--dry-run] [-q] [<remote> [<refspec>...]]`.
pub(crate) fn git_fetch(command: &str) -> Lone<Fetch> {
    match lone_args(command, &["fetch"]) {
        Ok(None) => Lone::Other,
        Ok(Some(args)) => match read_form(&args) {
            Ok(form) => Lone::Form(form),
            Err(why) => Lone::Refused(why),
        },
        Err(why) => Lone::Refused(why),
    }
}

fn read_form(args: &[Word]) -> Result<Fetch, String> {
    let mut operands: Vec<&str> = Vec::new();
    for word in args {
        let text = literal_word(word)?;
        if text.starts_with('-') {
            if !matches!(
                text,
                "--prune" | "-p" | "--tags" | "-t" | "--no-tags" | "--dry-run" | "--quiet" | "-q"
            ) {
                return Err(format!(
                    "the option `{text}` is not one of --prune, --tags, --no-tags, --dry-run and -q"
                ));
            }
        } else {
            operands.push(text);
        }
    }
    let mut operands = operands.into_iter();
    let remote = operands.next().map(str::to_string);
    if let Some(remote) = &remote
        && (remote.starts_with('.')
            || !remote
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')))
    {
        return Err(format!(
            "`{remote}` is not the name of a remote; a URL or a folder is not read"
        ));
    }
    let refspecs: Vec<String> = operands.map(str::to_string).collect();
    for refspec in &refspecs {
        if refspec.is_empty() || refspec.starts_with('^') || refspec.matches(':').count() > 1 {
            return Err(format!(
                "the refspec `{refspec}` is not one that the guard reads"
            ));
        }
    }
    Ok(Fetch { remote, refspecs })
}

/// The branch that a worktree has checked out.
#[derive(Debug, PartialEq, Eq)]
enum Checked {
    Branch(String),
    /// A detached `HEAD`: no branch is checked out.
    Detached,
    /// The guard cannot read `HEAD`, so any local branch may be the checked-out one.
    Unknown,
}

/// The reason to refuse `fetch` in the worktree `root`, or `Ok` when no refspec can move
/// a ref below `refs/adlc/` or the branch that `root` has checked out.
pub(crate) fn fetch_refusal(root: &str, fetch: &Fetch) -> Result<(), String> {
    let checked = checked_out(Path::new(root));
    for refspec in &fetch.refspecs {
        refspec_refusal(refspec, &checked)
            .map_err(|why| format!("the refspec `{refspec}` {why}"))?;
    }
    for refspec in config_refspecs(Path::new(root), fetch.remote.as_deref())? {
        refspec_refusal(&refspec, &checked)
            .map_err(|why| format!("the repository config fetches `{refspec}`, which {why}"))?;
    }
    Ok(())
}

/// Why the destination of `refspec` may be a ref that the guard keeps out of a fetch.
fn refspec_refusal(refspec: &str, checked: &Checked) -> Result<(), String> {
    let refspec = refspec.strip_prefix('+').unwrap_or(refspec);
    let Some((src, dst)) = refspec.split_once(':') else {
        return Ok(());
    };
    if src.is_empty() {
        return Err("has no source".into());
    }
    let (full, rest) = match dst.strip_prefix("refs/") {
        Some(rest) => (true, rest),
        None => (false, dst),
    };
    let first = rest.split('/').next().unwrap_or_default();
    if first.eq_ignore_ascii_case("adlc") {
        return Err("writes below `refs/adlc/`".into());
    }
    let glob = |text: &str| text.contains(['*', '?', '[']);
    let branch = if full || rest.contains('/') {
        match first {
            "remotes" | "tags" => return Ok(()),
            "heads" => {
                let branch = &rest["heads/".len().min(rest.len())..];
                // The mirror of `refs/adlc/`: certificate and evidence refs are published
                // below `refs/heads/adlc/` too.
                if branch
                    .split('/')
                    .next()
                    .is_some_and(|part| part.eq_ignore_ascii_case("adlc"))
                {
                    return Err(
                        "writes below `refs/heads/adlc/`, the mirror of `refs/adlc/`".into(),
                    );
                }
                branch
            }
            _ => {
                return Err(
                    "has a destination that is not below `refs/remotes/`, `refs/tags/` or `refs/heads/`; write it in full"
                        .into(),
                );
            }
        }
    } else {
        rest
    };
    if branch.is_empty() || glob(branch) || branch.eq_ignore_ascii_case("HEAD") {
        return Err("may write the branch that this worktree has checked out".into());
    }
    match checked {
        Checked::Branch(name) if name.eq_ignore_ascii_case(branch) => {
            Err("writes the branch that this worktree has checked out".into())
        }
        Checked::Unknown => Err(
            "writes a local branch, and the guard cannot read which branch this worktree has checked out"
                .into(),
        ),
        _ => Ok(()),
    }
}

/// The git folder of the worktree `root`, for `HEAD`: `.git` itself, or the folder that a
/// `.git` file names.
fn git_folder(root: &Path) -> Option<std::path::PathBuf> {
    let dot_git = root.join(".git");
    if std::fs::symlink_metadata(&dot_git).ok()?.is_dir() {
        return Some(dot_git);
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let line = text.lines().next()?.strip_prefix("gitdir:")?;
    Some(root.join(line.trim()))
}

fn checked_out(root: &Path) -> Checked {
    let Some(head) =
        git_folder(root).and_then(|dir| std::fs::read_to_string(dir.join("HEAD")).ok())
    else {
        return Checked::Unknown;
    };
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(name) if !name.is_empty() => Checked::Branch(name.into()),
        Some(_) => Checked::Unknown,
        None if head.len() >= 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            Checked::Detached
        }
        None => Checked::Unknown,
    }
}

/// The refspecs that git itself reads for `remote`, or for every remote when `remote` is
/// `None`: the values of `remote.<name>.fetch` from every config that git reads, such as the
/// local, per-worktree, included, global and system config. The guard asks git, because a
/// partial reading of the files would miss continued values and includes. When git cannot
/// answer, the fetch is refused. A folder with no `.git` entry has no repository to ask.
fn config_refspecs(root: &Path, remote: Option<&str>) -> Result<Vec<String>, String> {
    if std::fs::symlink_metadata(root.join(".git")).is_err() {
        return Ok(Vec::new());
    }
    let mut command = std::process::Command::new("git");
    command.arg("-C").arg(root).args(["config", "-z"]);
    match remote {
        Some(name) => command.args(["--get-all", &format!("remote.{name}.fetch")]),
        None => command.args(["--get-regexp", r"^remote\..*\.fetch$"]),
    };
    let unreadable = |why: &dyn std::fmt::Display| {
        format!("git cannot list the fetch refspecs of the repository config: {why}")
    };
    let output = command.output().map_err(|error| unreadable(&error))?;
    // Exit code 1 means that no `fetch` key is set.
    match output.status.code() {
        Some(0) => {}
        Some(1) => return Ok(Vec::new()),
        _ => {
            return Err(unreadable(&format!(
                "git config exited with {}",
                output.status
            )));
        }
    }
    let text = String::from_utf8(output.stdout).map_err(|error| unreadable(&error))?;
    Ok(text
        .split('\0')
        .filter(|record| !record.is_empty())
        .map(|record| match (remote, record.split_once('\n')) {
            // `--get-regexp -z` prints `<key>\n<value>`; `--get-all -z` prints the value.
            (None, Some((_, value))) => value,
            _ => record,
        })
        .map(str::to_string)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch(command: &str) -> Fetch {
        match git_fetch(command) {
            Lone::Form(form) => form,
            other => panic!("{command}: {other:?}"),
        }
    }

    #[test]
    fn the_listed_forms_are_read() {
        assert_eq!(fetch("git fetch").remote, None);
        assert_eq!(fetch("git fetch origin").remote.as_deref(), Some("origin"));
        assert_eq!(
            fetch("git fetch --prune --tags origin main").refspecs,
            ["main"]
        );
        assert_eq!(
            fetch("git fetch -q origin '+refs/heads/*:refs/remotes/origin/*'").refspecs,
            ["+refs/heads/*:refs/remotes/origin/*"]
        );
    }

    #[test]
    fn other_lines_and_unread_forms() {
        for command in [
            "git status",
            "git fetch origin && ls",
            "ls; git fetch",
            "X=1 git fetch",
        ] {
            assert_eq!(git_fetch(command), Lone::Other, "{command}");
        }
        for command in [
            "git fetch --force origin",
            "git fetch --all",
            "git fetch --upload-pack=x origin",
            "git fetch https://example.invalid/x.git",
            "git fetch ../other",
            "git fetch . main",
            "git fetch $REMOTE",
            "git fetch origin main:a:b",
            "git fetch origin ^main",
            "git fetch origin ''",
            "git fetch origin > out",
            "git fetch origin &",
        ] {
            assert!(matches!(git_fetch(command), Lone::Refused(_)), "{command}");
        }
    }

    #[test]
    fn a_destination_may_not_reach_adlc_refs_or_the_checked_out_branch() {
        let on = Checked::Branch("feat/x".into());
        for ok in [
            "main",
            "+main",
            "main:refs/remotes/origin/main",
            "+refs/heads/*:refs/remotes/origin/*",
            "refs/tags/*:refs/tags/*",
            "main:refs/heads/other",
            "main:refs/heads/adlcx",
            "main:other",
            "refs/adlc/x",
        ] {
            assert!(refspec_refusal(ok, &on).is_ok(), "{ok}");
        }
        for bad in [
            "main:refs/adlc/x",
            "+refs/heads/main:refs/heads/adlc/cert/x",
            "main:refs/heads/ADLC/evidence/x",
            "main:heads/adlc/cert/x",
            "main:refs/heads/adlc",
            "+x:refs/ADLC/x",
            "+x:adlc/x",
            "refs/heads/*:refs/adlc/*",
            "main:refs/heads/feat/x",
            "+main:feat/x",
            "main:FEAT/X",
            "main:HEAD",
            "main:refs/heads/*",
            "main:refs/notes/x",
            "main:refs/stash",
            "main:a/b",
            ":refs/remotes/o/x",
        ] {
            assert!(refspec_refusal(bad, &on).is_err(), "{bad}");
        }
        assert!(refspec_refusal("main:other", &Checked::Detached).is_ok());
        assert!(refspec_refusal("main:other", &Checked::Unknown).is_err());
        assert!(refspec_refusal("main:refs/remotes/o/main", &Checked::Unknown).is_ok());
    }
}
