//! `git worktree add` into a folder outside the open worktree (contract section 8,
//! "A separate worktree").
//!
//! The line must be exactly one literal command. Any other form stays refused, so this
//! reader never has to guess what git writes. [`separate_place`] proves that the new folder
//! shares no place with this worktree or with the git folder.

use super::*;
use std::path::{Path, PathBuf};

/// The words of a `git worktree add` command that the guard reads.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NewWorktree {
    /// The folder of the new worktree, as written.
    pub(crate) path: String,
    /// `-B`: git resets the branch when it exists.
    pub(crate) forced: bool,
}

/// Reads `command` as `git worktree add [-q] [--detach] [-b|-B <branch>] <path> [<commit-ish>]`.
/// The options and the operands may come in any order, as git reads them.
pub(crate) fn worktree_add(command: &str) -> Lone<NewWorktree> {
    match lone_args(command, &["worktree", "add"]) {
        Ok(None) => Lone::Other,
        Ok(Some(args)) => match read_form(&args) {
            Ok(form) => Lone::Form(form),
            Err(why) => Lone::Refused(why),
        },
        Err(why) => Lone::Refused(why),
    }
}

fn read_form(args: &[Word]) -> Result<NewWorktree, String> {
    let mut forced = false;
    let mut named_branch = false;
    let mut options_end = false;
    let mut operands: Vec<&str> = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let text = literal_word(word)?;
        if !options_end && text == "--" {
            options_end = true;
        } else if !options_end && text.starts_with('-') {
            match text {
                "-q" | "--quiet" | "--detach" => {}
                "-b" | "-B" => {
                    if named_branch {
                        return Err("it names a branch twice".into());
                    }
                    named_branch = true;
                    forced = text == "-B";
                    let name = words
                        .next()
                        .ok_or_else(|| format!("`{text}` has no branch name"))?;
                    let name = literal_word(name)?;
                    if name.is_empty() || name.starts_with('-') {
                        return Err(format!("`{text}` needs a branch name, not `{name}`"));
                    }
                }
                _ => {
                    return Err(format!(
                        "the option `{text}` is not one of -b, -B, --detach and -q"
                    ));
                }
            }
        } else {
            operands.push(text);
        }
    }
    match operands.as_slice() {
        [path] | [path, _] if !path.is_empty() => Ok(NewWorktree {
            path: (*path).into(),
            forced,
        }),
        [] => Err("it names no folder".into()),
        [_] | [_, _] => Err("its folder is empty".into()),
        _ => Err("it has more than a folder and a commit".into()),
    }
}

/// Whether `workdir`, a folder of the worktree `root`, is one where a lone git command acts
/// on this repository: a literal folder inside the worktree that is not a nested repository.
pub(crate) fn checked_workdir(root: &str, workdir: Option<&str>) -> Result<(), String> {
    let Some(dir) = workdir.filter(|dir| !dir.is_empty()) else {
        return Ok(());
    };
    if dir.starts_with('~') || dir.contains(['$', '%']) {
        return Err(format!("the working folder `{dir}` is not literal"));
    }
    crate::resolve::resolve(root, None, dir).map_err(|_| {
        format!("the working folder `{dir}` is not known to be inside this worktree")
    })?;
    check_git_folder(root, Some(dir)).map_err(|error| match error {
        ReadError::Directory(why)
        | ReadError::Unknown(why)
        | ReadError::LogicalDirectory(why)
        | ReadError::Link(why) => why,
        ReadError::GitEnvironment => "git environment variables are set".to_string(),
    })
}

/// Whether the new worktree at `raw`, made from the folder `workdir` of the worktree `root`,
/// has no place in common with that worktree or with the git folder. The reason when it has,
/// or when the guard cannot prove it.
///
/// - The folder must not be this worktree, inside it, or a parent of it. Git writes
///   the new worktree's files, and those writes are not judged by `mayWrite`.
/// - It must not be the git folder, inside it, or a parent of it. That folder holds the run's
///   state and the signing records.
/// - A link in the path counts: the check reads the folder that git writes, not the text.
/// - The command runs in a folder of this worktree that is not a nested repository. In another
///   repository, git would write elsewhere.
pub(crate) fn separate_place(root: &str, workdir: Option<&str>, raw: &str) -> Result<(), String> {
    if cfg!(windows) || root.starts_with("\\\\") || has_drive(root) {
        return Err("the guard reads this form only for a Unix path".into());
    }
    let workdir = workdir.filter(|dir| !dir.is_empty());
    checked_workdir(root, workdir)?;
    let folder = Path::new(root).join(workdir.unwrap_or(""));
    let target = folder.join(raw);
    let target = target
        .to_str()
        .ok_or("the folder is not valid UTF-8".to_string())?;
    let spellings = |path: &str| -> Result<Vec<String>, String> {
        let paths = crate::resolve::resolve("/", None, path)
            .map_err(|_| format!("cannot find where `{path}` leads on disk"))?;
        Ok(paths.text.into_iter().chain(paths.written).collect())
    };
    let target = spellings(target)?;
    if let Some(part) = target.iter().flat_map(|path| path.split('/')).find(|part| {
        part.trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(".git")
    }) {
        return Err(format!("`{raw}` has a `{part}` folder in its path"));
    }
    let root_path = Path::new(root);
    let mut kept = vec![("this worktree", spellings(root)?)];
    if let Some(common) = common_dir(root_path)? {
        let common = common
            .to_str()
            .ok_or("the git folder is not valid UTF-8".to_string())?
            .to_string();
        kept.push(("the git folder", spellings(&common)?));
    }
    for (name, places) in &kept {
        for place in places {
            if target.iter().any(|path| inside(path, place)) {
                return Err(format!("`{raw}` is {name}, or inside it"));
            }
            if target.iter().any(|path| inside(place, path)) {
                return Err(format!("`{raw}` holds {name}"));
            }
        }
    }
    Ok(())
}

/// Whether `path` is `folder` or below it. Both are relative to `/`, and `""` is `/`.
fn inside(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The git folder that the worktrees share, or `None` when `root` has no `.git` entry.
fn common_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    let dot_git = root.join(".git");
    let unreadable =
        |why: &dyn std::fmt::Display| format!("cannot read `.git` of the worktree: {why}");
    let meta = match std::fs::symlink_metadata(&dot_git) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(&error)),
    };
    let git_dir = if meta.is_dir() {
        dot_git
    } else {
        let text = std::fs::read_to_string(&dot_git).map_err(|error| unreadable(&error))?;
        let line = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("gitdir:"))
            .ok_or_else(|| unreadable(&"its first line is not `gitdir: <folder>`"))?;
        root.join(line.trim())
    };
    Ok(Some(
        match std::fs::read_to_string(git_dir.join("commondir")) {
            Ok(text) => git_dir.join(text.trim()),
            Err(_) => git_dir,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(command: &str) -> NewWorktree {
        match worktree_add(command) {
            Lone::Form(form) => form,
            other => panic!("{command}: {other:?}"),
        }
    }

    fn refused(command: &str) -> bool {
        matches!(worktree_add(command), Lone::Refused(_))
    }

    #[test]
    fn the_listed_forms_are_read() {
        for command in [
            "git worktree add ../x",
            "git worktree add -b feat ../x origin/main",
            "git worktree add ../x -b feat origin/main",
            "git worktree add --detach ../x origin/main",
            "git worktree add -q --detach '../x' HEAD",
            "git worktree add -- ../x origin/main",
        ] {
            assert!(!form(command).forced, "{command}");
        }
        assert!(form("git worktree add -B feat ../x origin/main").forced);
        assert_eq!(form("git worktree add -b feat '../my x'").path, "../my x");
        assert_eq!(form("git worktree add -- -x").path, "-x");
    }

    #[test]
    fn other_lines_are_not_this_form() {
        for command in [
            "git worktree list",
            "git worktree",
            "git status",
            "git -C . worktree add ../x",
            "git worktree add ../x && ls",
            "git worktree add ../x; ls",
            "git worktree add ../x | cat",
            "ls; git worktree add ../x",
            "X=1 git worktree add ../x",
            "/usr/bin/git worktree add ../x",
            "'git' worktree add ../x",
            "echo git worktree add ../x",
            "git worktree add ../x $(git rev-parse HEAD)",
            "",
        ] {
            assert_eq!(worktree_add(command), Lone::Other, "{command}");
        }
    }

    #[test]
    fn unreadable_forms_are_refused() {
        for command in [
            "git worktree add",
            "git worktree add ''",
            "git worktree add ../x origin/main extra",
            "git worktree add --force ../x",
            "git worktree add -f ../x",
            "git worktree add --lock ../x",
            "git worktree add --no-checkout ../x",
            "git worktree add --det ../x",
            "git worktree add -bfeat ../x",
            "git worktree add -b ../x",
            "git worktree add -b",
            "git worktree add -b -x ../x",
            "git worktree add -b a -B b ../x",
            "git worktree add -b a -b b ../x",
            "git worktree add $DIR",
            "git worktree add ../x$SUFFIX",
            "git worktree add ../*",
            "git worktree add ~/x",
            "git worktree add -b $B ../x",
            "git worktree add ../x > out",
            "git worktree add ../x &",
            "git worktree add $'../\\x'",
        ] {
            assert!(refused(command), "{command}: {:?}", worktree_add(command));
        }
    }

    #[test]
    fn inside_reads_whole_parts() {
        assert!(inside("a/b", "a"));
        assert!(inside("a", "a"));
        assert!(inside("a", ""));
        assert!(!inside("ab", "a"));
        assert!(!inside("a", "a/b"));
    }
}
