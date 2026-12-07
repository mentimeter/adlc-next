//! The working folders that command text can move to, for the eval-folder check.
//!
//! The scan is lexical. It reads `cd` and `pushd` targets and the folder options
//! `-C`, `--chdir`, `--directory` and `--cwd`. A failed `cd` can leave any earlier
//! folder current, so the scan keeps every folder it finds. A target that the scan
//! cannot read, such as a variable, a glob, `~`, `-` or a bare `cd`, makes the
//! working folder unknown.
//!
//! The module also finds the root folders of recursive readers, such as
//! `grep -r`, `find` or the grep tool. A root that holds an eval folder reads it.

use crate::broad::{Piece, pieces};
use serde_json::Value;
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

/// Whether the folder `root` holds `folder`: it is `folder` or an ancestor of it.
/// A file-system root, such as `/`, holds every absolute folder.
pub(crate) fn holds(root: &Path, folder: &Path) -> bool {
    let spelled = spelling(&root.to_string_lossy());
    let trimmed = spelled.trim_end_matches('/');
    if trimmed.is_empty() {
        return spelled.starts_with('/') && spelling(&folder.to_string_lossy()).starts_with('/');
    }
    inside(folder, root)
}

/// A simple command's words with quotes removed. Each word says whether the
/// shell expands it.
pub(crate) type Simple = Vec<(String, bool)>;

/// More simple commands than this make the read unknown.
const MAX_COMMANDS: usize = 256;

/// The simple commands of `commands` and of the shell code inside their words,
/// such as `sh -c '…'`. Text that the shell reader cannot read is split
/// lexically. The flag is set when the text holds too many commands to check.
pub(crate) fn simple_commands(commands: &[String]) -> (Vec<Simple>, bool) {
    let mut result = Vec::new();
    for command in commands {
        collect(command, 0, &mut result);
    }
    let overflow = result.len() > MAX_COMMANDS;
    (result, overflow)
}

fn collect(text: &str, depth: usize, result: &mut Vec<Simple>) {
    if result.len() > MAX_COMMANDS {
        return;
    }
    let Some(commands) = crate::shell::quote_removed_commands(text) else {
        result.extend(lexical_commands(text));
        return;
    };
    for command in commands {
        if depth < 4 {
            for (word, _) in &command {
                if word.contains(char::is_whitespace) {
                    collect(word, depth + 1, result);
                }
            }
        }
        result.push(command);
    }
}

/// Simple commands split at operators and quotes, for text the shell reader
/// cannot read. Any `$` or leading `~` counts as an expansion.
fn lexical_commands(text: &str) -> Vec<Simple> {
    let mut result = vec![Vec::new()];
    for piece in pieces(text) {
        match piece {
            Piece::Boundary => result.push(Vec::new()),
            Piece::Quote | Piece::Redirect => {}
            Piece::Word(word) => {
                let expands = word.contains('$') || word.starts_with('~');
                if let Some(command) = result.last_mut() {
                    command.push((word.to_string(), expands));
                }
            }
        }
    }
    result.retain(|command| !command.is_empty());
    result
}

/// The root folders that recursive readers walk, as written.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Roots {
    /// Each root, relative to the working folder unless it is absolute.
    pub roots: Vec<String>,
    /// A root that the scan cannot name, such as a variable or `~`.
    pub unknown: bool,
}

/// The roots of the recursive readers in `commands`. A reader may sit after a
/// wrapper such as `sudo` or `xargs`, so every word is a possible program. Every
/// operand counts as a root, and so does the working folder.
pub(crate) fn command_roots(commands: &[Simple]) -> Roots {
    let mut result = Roots::default();
    for command in commands {
        for (at, (word, _)) in command.iter().enumerate() {
            let args = &command[at + 1..];
            if !reads_recursively(&program_name(word), args) {
                continue;
            }
            result.roots.push(".".into());
            let mut options = true;
            for (arg, expands) in args {
                if options && arg == "--" {
                    options = false;
                } else if !(options && arg.starts_with('-')) {
                    push_root(&mut result, arg, *expands);
                }
            }
        }
    }
    result
}

/// The roots of the grep, glob and list tools: the `path` argument, or the
/// working folder. A glob pattern adds its literal folder to the path.
pub(crate) fn tool_roots(tool: &str, args: &Value) -> Roots {
    let mut result = Roots::default();
    let tool = tool.to_ascii_lowercase();
    if !matches!(tool.as_str(), "grep" | "glob" | "list" | "ls") {
        return result;
    }
    let path = ["path", "directory", "dir", "cwd"]
        .iter()
        .find_map(|key| args[*key].as_str())
        .filter(|path| !path.is_empty())
        .unwrap_or(".");
    let root = match (tool.as_str(), args["pattern"].as_str()) {
        ("glob", Some(pattern)) => match literal_folder(pattern) {
            Some(folder) => Path::new(path).join(folder).to_string_lossy().into_owned(),
            None => {
                result.unknown = true;
                return result;
            }
        },
        _ => path.to_string(),
    };
    push_root(&mut result, &root, false);
    result
}

fn push_root(roots: &mut Roots, word: &str, expands: bool) {
    match literal_folder(word) {
        Some(folder) if !expands => roots.roots.push(folder),
        _ => roots.unknown = true,
    }
}

/// The folder that a word names before its first glob character. `None` when
/// the word has a part that the scan cannot name, such as `~` or `` ` ``.
fn literal_folder(word: &str) -> Option<String> {
    if word.starts_with('~') || word.contains('`') {
        return None;
    }
    match word.find(['*', '?', '[', '{']) {
        None => Some(word.to_string()),
        Some(at) => {
            let prefix = &word[..at];
            Some(match prefix.rfind(['/', '\\']) {
                Some(0) => "/".to_string(),
                Some(end) => prefix[..end].to_string(),
                None => ".".to_string(),
            })
        }
    }
}

fn program_name(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe")
        .map(str::to_string)
        .unwrap_or(name)
}

/// Whether `program` with `args` reads a folder and everything under it.
fn reads_recursively(program: &str, args: &[(String, bool)]) -> bool {
    let has = |short: &[char], long: &[&str]| {
        args.iter().any(|(arg, _)| {
            long.contains(&arg.as_str())
                || (arg.starts_with('-') && !arg.starts_with("--") && arg[1..].contains(short))
        })
    };
    match program {
        "rg" | "ripgrep" | "ag" | "ack" | "ack-grep" | "pt" | "ugrep" | "ug" | "fd" | "fdfind"
        | "find" | "gfind" | "bfs" | "tree" | "du" | "gdu" | "ncdu" | "dust" | "tar" | "gtar"
        | "bsdtar" | "zip" | "7z" | "7za" | "7zz" | "rsync" | "mv" | "gmv" => true,
        "grep" | "egrep" | "fgrep" | "ggrep" | "zgrep" => {
            has(
                &['r', 'R'],
                &[
                    "--recursive",
                    "--dereference-recursive",
                    "--directories=recurse",
                ],
            ) || args.windows(2).any(|pair| {
                matches!(pair[0].0.as_str(), "-d" | "--directories") && pair[1].0 == "recurse"
            })
        }
        "ls" | "gls" | "lsd" => has(&['R'], &["--recursive", "--tree"]),
        "eza" | "exa" => has(&['R', 'T'], &["--recurse", "--tree"]),
        "cp" | "gcp" | "scp" => has(&['r', 'R', 'a'], &["--recursive", "--archive"]),
        "diff" | "gdiff" => has(&['r'], &["--recursive"]),
        "rm" | "grm" => has(&['r', 'R'], &["--recursive"]),
        "chmod" | "chown" | "chgrp" | "getfacl" | "setfacl" => has(&['R'], &["--recursive"]),
        _ => false,
    }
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
    fn scans_find_every_folder_a_command_may_run_in() {
        // Literal cd and pushd add folders.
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
        // Options and redirects are not targets.
        assert_eq!(
            scan("cd -P /outside 2>/dev/null && cat x"),
            Folders {
                folders: paths(&["/work/repo", "/outside"]),
                unknown: false,
            }
        );
        // Folder options add folders.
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
        // Unreadable targets make the folder unknown.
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

    fn roots_of(command: &str) -> Roots {
        let (simple, overflow) = simple_commands(&[command.to_string()]);
        assert!(!overflow, "{command}");
        command_roots(&simple)
    }

    #[test]
    fn recursive_readers_name_their_operands_and_plain_reads_name_none() {
        assert_eq!(
            roots_of("grep -rn key /outside src"),
            Roots {
                roots: vec![".".into(), "key".into(), "/outside".into(), "src".into()],
                unknown: false,
            }
        );
        assert_eq!(roots_of("find / -name '*.rs'").roots, vec![".", "/", "."]);
        assert_eq!(roots_of("ls -R -- -dir").roots, vec![".", "-dir"]);
        assert_eq!(
            roots_of("sh -c 'grep -r x /outside'").roots,
            vec![".", "x", "/outside"]
        );
        assert_eq!(roots_of("rg key /out*").roots, vec![".", "key", "/"]);
        assert!(roots_of("grep -r key \"$DIR\"").unknown);
        assert!(roots_of("du ~/x").unknown);
        // Plain reads and options that are not recursive have no roots.
        for command in [
            "cat /outside/notes.md",
            "ls -la /outside",
            "ls -r /outside",
            "grep key /outside/notes.md",
            "cp /outside/a /tmp/b",
            "rg -n 'fn \\w+$' crates",
        ] {
            let roots = roots_of(command);
            let expected = command.starts_with("rg");
            assert_eq!(!roots.roots.is_empty(), expected, "{command}");
            assert!(!roots.unknown, "{command}");
        }
    }

    #[test]
    fn quote_removed_words_join_quoted_segments() {
        let (simple, _) = simple_commands(&["cat /outside/'eval-files'/key".to_string()]);
        assert!(
            simple
                .iter()
                .flatten()
                .any(|(word, _)| word == "/outside/eval-files/key")
        );
        let (simple, _) = simple_commands(&["cat /outside/eval\\-files/key".to_string()]);
        assert!(
            simple
                .iter()
                .flatten()
                .any(|(word, _)| word == "/outside/eval-files/key")
        );
    }

    #[test]
    fn tool_roots_read_the_path_and_the_glob_folder() {
        let roots = |tool: &str, args: Value| tool_roots(tool, &args).roots;
        assert_eq!(
            roots("Grep", serde_json::json!({"pattern": "x"})),
            vec!["."]
        );
        assert_eq!(
            roots("grep", serde_json::json!({"pattern": "x", "path": "/"})),
            vec!["/"]
        );
        assert_eq!(
            roots(
                "glob",
                serde_json::json!({"pattern": "**/key", "path": "/outside"})
            ),
            // The glob folder joins the path with this platform's separator.
            vec![Path::new("/outside").join(".").to_string_lossy()]
        );
        assert_eq!(
            roots("glob", serde_json::json!({"pattern": "/outside/**"})),
            vec!["/outside"]
        );
        assert!(roots("read", serde_json::json!({"filePath": "/outside"})).is_empty());
    }

    #[test]
    fn roots_hold_their_descendants_only() {
        let folder = Path::new("/outside/eval-files");
        assert!(holds(Path::new("/"), folder));
        assert!(holds(Path::new("/outside"), folder));
        assert!(holds(Path::new("/outside/eval-files"), folder));
        assert!(!holds(Path::new("/outside/eval-files/key"), folder));
        assert!(!holds(Path::new("/outside/eval"), folder));
        assert!(!holds(Path::new("/work/repo"), folder));
    }
}
