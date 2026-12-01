//! The working folders that command text can move to, for the eval-folder check.
//!
//! The scan is lexical. It reads `cd` and `pushd` targets and the folder options
//! `-C`, `--chdir`, `--directory` and `--cwd`. A failed `cd` can leave any earlier
//! folder current, so the scan keeps every folder it finds. A target that the scan
//! cannot read, such as a variable, a glob, `~`, `-` or a bare `cd`, makes the
//! working folder unknown.

use crate::broad::{Piece, pieces};
use std::path::{Component, Path, PathBuf};

/// More folders than this make the working folder unknown.
const MAX_FOLDERS: usize = 16;

/// The folders that command text may run from.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Folders {
    /// Every folder the text may run from, the start folder first.
    pub folders: Vec<PathBuf>,
    /// The text may run from a folder that the scan cannot name.
    pub unknown: bool,
}

/// The folders that `commands` may run from, starting in `start`.
pub(crate) fn folders(start: PathBuf, commands: &[String]) -> Folders {
    let mut result = Folders {
        folders: vec![fold(&start)],
        unknown: false,
    };
    for command in commands {
        let (targets, unknown) = folder_changes(command);
        result.unknown |= unknown;
        for target in targets {
            let more: Vec<PathBuf> = result
                .folders
                .iter()
                .map(|folder| fold(&folder.join(&target)))
                .collect();
            for folder in more {
                if !result.folders.contains(&folder) {
                    result.folders.push(folder);
                }
            }
            if result.folders.len() > MAX_FOLDERS {
                result.folders.truncate(MAX_FOLDERS);
                result.unknown = true;
            }
        }
    }
    result
}

/// A start folder from a tool's `workdir`. `None` when the scan cannot read it.
pub(crate) fn start_folder(root: &Path, workdir: Option<&str>) -> Option<PathBuf> {
    match workdir {
        None => Some(root.to_path_buf()),
        Some(workdir) if unreadable_folder(workdir) => None,
        Some(workdir) => Some(fold(&root.join(workdir))),
    }
}

/// Fold `.` and `..` without reading the disk.
pub(crate) fn fold(path: &Path) -> PathBuf {
    let mut parts: Vec<Component> = Vec::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => parts.push(part),
            },
            _ => parts.push(part),
        }
    }
    parts.iter().collect()
}

/// Whether `path` is `folder` or inside it. Case and separators do not count.
pub(crate) fn inside(path: &Path, folder: &Path) -> bool {
    let path = spelling(&path.to_string_lossy());
    let folder = spelling(&folder.to_string_lossy());
    let folder = folder.trim_end_matches('/');
    !folder.is_empty()
        && (path == folder
            || path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/')))
}

/// Whether a relative `word`, read from a folder the scan cannot name, may reach
/// `folder`. It may when it climbs with `..`, or when it starts with the last
/// parts of `folder`, such as `eval/key` for the folder `/outside/eval`.
pub(crate) fn may_reach_from_unknown(word: &str, folder: &Path) -> bool {
    // An option may glue its path after `=`, such as `--file=../key`.
    std::iter::once(word)
        .chain(word.split_once('=').map(|(_, value)| value))
        .any(|word| reaches(word, folder))
}

fn reaches(word: &str, folder: &Path) -> bool {
    let word = spelling(word);
    if word.is_empty() || word.starts_with('/') || crate::shell::has_drive(&word) {
        return false;
    }
    let parts: Vec<&str> = word
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.contains(&"..") {
        return true;
    }
    let folder = spelling(&folder.to_string_lossy());
    let names: Vec<&str> = folder
        .split('/')
        .filter(|part| !part.is_empty() && !part.ends_with(':'))
        .collect();
    (0..names.len()).any(|at| {
        let tail = &names[at..];
        tail.len() <= parts.len() && parts[..tail.len()] == *tail
    })
}

fn spelling(text: &str) -> String {
    text.replace('\\', "/").to_lowercase()
}

fn unreadable_folder(word: &str) -> bool {
    word.is_empty()
        || word.contains(['$', '`', '*', '?', '[', '{', '~'])
        || word.starts_with(['-', '+'])
}

/// The literal folder changes in `command`, in order, and whether any change
/// goes to a folder that the scan cannot name.
fn folder_changes(command: &str) -> (Vec<String>, bool) {
    let mut targets = Vec::new();
    let mut unknown = false;
    // The cd or pushd whose operands are being read, with the count of operands.
    let mut change: Option<usize> = None;
    let mut command_position = true;
    let mut folder_option_next = false;
    let mut redirect_next = false;
    let mut previous = "";
    let pieces = pieces(command);
    for (at, piece) in pieces.iter().enumerate() {
        let word = match *piece {
            Piece::Boundary => {
                end_change(&mut change, &mut unknown);
                command_position = true;
                folder_option_next = false;
                redirect_next = false;
                previous = "";
                continue;
            }
            Piece::Quote => {
                // A nested shell's code starts a new command.
                if previous == "-c" {
                    end_change(&mut change, &mut unknown);
                    command_position = true;
                }
                continue;
            }
            Piece::Redirect => {
                redirect_next = true;
                continue;
            }
            Piece::Word(word) => word,
        };
        previous = word;
        if word == "CDPATH" || word.starts_with("CDPATH=") || word.starts_with("CDPATH+=") {
            unknown = true;
        }
        if redirect_next {
            redirect_next = false;
            continue;
        }
        // A file descriptor number before a redirect is not an operand.
        if word.bytes().all(|b| b.is_ascii_digit())
            && matches!(pieces.get(at + 1), Some(Piece::Redirect))
        {
            continue;
        }
        if folder_option_next {
            folder_option_next = false;
            push_target(&mut targets, &mut unknown, word);
            continue;
        }
        if let Some(count) = change.as_mut() {
            if word == "-" || word.starts_with('+') {
                unknown = true;
            } else if word == "--" || word.starts_with('-') {
                continue;
            } else {
                *count += 1;
                // Extra operands may be one quoted folder split at a space.
                if *count > 1 {
                    unknown = true;
                }
                push_target(&mut targets, &mut unknown, word);
            }
            continue;
        }
        if matches!(word, "-C" | "--chdir" | "--directory" | "--cwd") {
            folder_option_next = true;
            continue;
        }
        if let Some(folder) = ["--chdir=", "--directory=", "--cwd="]
            .iter()
            .find_map(|option| word.strip_prefix(option))
        {
            push_target(&mut targets, &mut unknown, folder);
            continue;
        }
        if command_position {
            let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
            if word.contains('=') && !word.starts_with('=') {
                continue;
            }
            if matches!(
                name,
                "command" | "builtin" | "exec" | "then" | "do" | "else" | "!"
            ) {
                continue;
            }
            command_position = false;
            if matches!(name, "cd" | "pushd" | "chdir") {
                change = Some(0);
            }
        }
    }
    end_change(&mut change, &mut unknown);
    (targets, unknown)
}

/// A bare cd or pushd goes home or swaps folders.
fn end_change(change: &mut Option<usize>, unknown: &mut bool) {
    if *change == Some(0) {
        *unknown = true;
    }
    *change = None;
}

fn push_target(targets: &mut Vec<String>, unknown: &mut bool, word: &str) {
    if unreadable_folder(word) {
        *unknown = true;
    } else {
        targets.push(word.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(command: &str) -> Folders {
        folders(PathBuf::from("/work/repo"), &[command.to_string()])
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn literal_cd_and_pushd_add_folders() {
        assert_eq!(
            scan("cd /outside && cat x; pushd sub; cd ../other"),
            Folders {
                folders: paths(&[
                    "/work/repo",
                    "/outside",
                    "/work/repo/sub",
                    "/outside/sub",
                    "/work/other",
                    "/other",
                    "/work/repo/other",
                    "/outside/other",
                ]),
                unknown: false,
            }
        );
    }

    #[test]
    fn folder_options_add_folders() {
        for command in [
            "git -C /outside show x",
            "env --chdir=/outside cat x",
            "tar -C /outside -cf - x",
        ] {
            let found = scan(command);
            assert!(
                found.folders.contains(&PathBuf::from("/outside")),
                "{command}"
            );
            assert!(!found.unknown, "{command}");
        }
    }

    #[test]
    fn unreadable_targets_make_the_folder_unknown() {
        for command in [
            "cd \"$EVAL\"; cat key",
            "cd; cat key",
            "cd -; cat key",
            "pushd +1",
            "cd ~/x && cat key",
            "cd /out* && cat key",
            "cd \"/a b\" && cat key",
            "CDPATH=/outside cd x",
            "sh -c 'cd'",
        ] {
            assert!(scan(command).unknown, "{command}");
        }
    }

    #[test]
    fn options_and_redirects_are_not_targets() {
        let found = scan("cd -P /outside 2>/dev/null && cat x");
        assert_eq!(found.folders, paths(&["/work/repo", "/outside"]));
        assert!(!found.unknown);
    }

    #[test]
    fn fold_keeps_the_root() {
        assert_eq!(fold(Path::new("/a/../../b/./c")), PathBuf::from("/b/c"));
        assert_eq!(fold(Path::new("a/../../b")), PathBuf::from("../b"));
    }

    #[test]
    fn unknown_folders_reach_only_through_climbs_or_folder_names() {
        let folder = Path::new("/outside/eval-files");
        assert!(may_reach_from_unknown("../x", folder));
        assert!(may_reach_from_unknown("eval-files/key", folder));
        assert!(may_reach_from_unknown("outside/eval-files", folder));
        assert!(!may_reach_from_unknown("key", folder));
        assert!(!may_reach_from_unknown("outside/key", folder));
        assert!(!may_reach_from_unknown("/abs/key", folder));
        assert!(may_reach_from_unknown("--file=../key", folder));
    }
}
