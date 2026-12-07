//! The read forms that planning steps allow beyond the listed read-only programs
//! (contract section 8, "Planning steps"), and the read forms of `xargs` and
//! `adlc-next` that every step allows.
//!
//! Each function answers for one simple command. The path checks of the normal
//! reader still run on the command after these accept its shape.

use super::*;

/// Environment names that a read may set: the locale, colors and the terminal. Their
/// values are plain words, so they cannot name a program, a library or a folder.
fn safe_environment_name(name: &str) -> bool {
    name.starts_with("LC_") && name[3..].bytes().all(|b| b.is_ascii_uppercase())
        || matches!(
            name,
            "LANG"
                | "LANGUAGE"
                | "NO_COLOR"
                | "TERM"
                | "COLUMNS"
                | "LINES"
                | "CLICOLOR"
                | "FORCE_COLOR"
                | "TZ"
        )
}

/// `NAME=value` with a name from [`safe_environment_name`] and a value of letters, digits
/// and `_.@-` only (it may be empty).
pub(super) fn safe_environment_assignment(word: &Word) -> bool {
    word.assignment
        && !word.ansi_escape
        && word.literal().is_ok()
        && word.text.split_once('=').is_some_and(|(name, value)| {
            safe_environment_name(name)
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.@-".contains(&b))
        })
}

/// The read verbs of `adlc-next`: `runs`, `status [--json]`, and the help and version
/// forms. `doctor` installs and repairs, so only its `--help` passes.
pub(super) fn adlc_next_reads(args: &[Word]) -> bool {
    adlc_help_or_version(args)
        || (args
            .iter()
            .all(|word| word.literal().is_ok() && !word.ansi_escape)
            && matches!(
                args.iter()
                    .map(|word| word.text.as_str())
                    .collect::<Vec<_>>()
                    .as_slice(),
                ["runs"] | ["status"] | ["status", "--json"]
            ))
}

/// The programs that `xargs` may run: they only read, and a name that arrives on standard
/// input and starts with `-` cannot make them write or run anything.
const XARGS_READERS: &[&str] = &["cat", "grep", "egrep", "fgrep", "head", "tail", "wc", "ls"];

/// The words of the command that `xargs` runs, when `args` (the words after `xargs`) hold
/// only options from a short list, then a reader. `rg` is accepted when its own words hold
/// `--`, so the names from standard input are operands and not options such as `--pre`.
/// Any other option, such as `-I`, and any other program give `None`.
pub(super) fn xargs_inner(args: &[Word]) -> Option<&[Word]> {
    let mut at = 0;
    while let Some(word) = args.get(at) {
        let text = word.literal().ok()?;
        if word.ansi_escape || !text.starts_with('-') || text == "-" {
            break;
        }
        match text {
            "-0" | "--null" | "-r" | "--no-run-if-empty" => at += 1,
            "-n" | "-P" | "--max-args" | "--max-procs" => {
                let number = args.get(at + 1)?.literal().ok()?;
                if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                at += 2;
            }
            _ => {
                let attached = text
                    .strip_prefix("-n")
                    .or_else(|| text.strip_prefix("-P"))?;
                if attached.is_empty() || !attached.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                at += 1;
            }
        }
    }
    let inner = &args[at..];
    let program = inner.first()?;
    if program.ansi_escape
        || inner
            .iter()
            .any(|word| word.literal().is_err() || word.ansi_escape)
    {
        return None;
    }
    let name = program_name(program).ok()?;
    let allowed = XARGS_READERS.contains(&name)
        || (name == "rg"
            && inner.iter().any(|word| word.text == "--")
            && literal_texts(&inner[1..]).is_some_and(|texts| reads_only("rg", &texts)));
    allowed.then_some(inner)
}

/// Whether `folder`, a relative path, is a folder inside the repository `root` that no other
/// repository holds: it exists, a link in it does not lead out of `root`, and no folder from
/// it up to `root` has a `.git` or looks like a bare repository. A repository of its own
/// could set `core.fsmonitor` or a diff driver in its own config, which git then runs.
/// A folder that is not on disk, or a root that is not, gives `true` when `root` itself is
/// not a real folder: synthetic roots in vectors have no disk to check.
pub(super) fn folder_in_repository(root: &str, folder: &str) -> bool {
    let root = std::path::Path::new(root);
    let Ok(real_root) = std::fs::canonicalize(root) else {
        return true;
    };
    let Ok(real) = std::fs::canonicalize(root.join(folder)) else {
        return false;
    };
    if !real.starts_with(&real_root) || !real.is_dir() {
        return false;
    }
    real.ancestors()
        .take_while(|dir| *dir != real_root)
        .all(|dir| {
            std::fs::symlink_metadata(dir.join(".git")).is_err()
                && !(dir.join("HEAD").is_file()
                    && dir.join("objects").is_dir()
                    && dir.join("refs").is_dir())
        })
}

/// A first command that is exactly `cd FOLDER`, joined to the next by `&&`, where FOLDER is
/// a literal relative folder inside the repository, other than `.`.
pub(super) fn cd_inside(cmd: &Command, root: Option<&str>) -> bool {
    let [program, folder] = cmd.words.as_slice() else {
        return false;
    };
    cmd.redirects.is_empty()
        && cmd.before.is_none()
        && cmd.after == Some(Sep::And)
        && program.plain
        && program.text == "cd"
        && !folder.assignment
        && !matches!(folder.text.trim_end_matches('/'), "" | ".")
        && inside_folder(folder, root)
}

/// Whether one simple command of a planning step has a read shape: its words, after any
/// environment assignments from [`safe_environment_assignment`], run a read-only program.
/// The redirects of the command are not judged here.
pub(super) fn planning_command_reads(
    words: &[Word],
    scratchpad: Option<&str>,
    root: Option<&str>,
    moved: bool,
) -> bool {
    let assignments = words.iter().take_while(|word| word.assignment).count();
    if !words[..assignments].iter().all(safe_environment_assignment) {
        return false;
    }
    let rest = &words[assignments..];
    let Some(first) = rest.first() else {
        return assignments == 0;
    };
    let Ok(name) = program_name(first) else {
        return false;
    };
    let args = &rest[1..];
    if (READ_ONLY.contains(&name) && !(name == "printf" && printf_may_assign(args)))
        || (READ_ONLY_FORMS.contains(&name)
            && literal_texts(args).is_some_and(|texts| reads_only(name, &texts)))
    {
        return true;
    }
    match name {
        "git" => planning_git_read(rest, root, moved),
        // These keep their own environment: no assignment reaches them.
        "adlc-next" => assignments == 0 && adlc_next_reads(args),
        "gh" => {
            assignments == 0
                && args.iter().all(|word| !word.ansi_escape)
                && gh_targets(args, None).is_ok()
        }
        "xargs" => assignments == 0 && xargs_inner(args).is_some(),
        // `tee` only writes the folder that the harness or the core names as the scratchpad.
        "tee" => {
            assignments == 0
                && scratchpad.is_some_and(|pad| {
                    let prefix = format!("{}/", pad.trim_end_matches('/'));
                    args.iter().all(|word| {
                        word.literal().is_ok()
                            && !word.ansi_escape
                            && (word.text.starts_with('-')
                                || (word.text.starts_with(&prefix)
                                    && !word.text.split('/').any(|part| part == "..")))
                    })
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(command: &str) -> bool {
        read_only_programs_with(command, None, None, true)
    }

    #[test]
    fn search_and_navigation_forms_pass() {
        for command in [
            "rg foo",
            "rg -n foo crates | head",
            "find . -name '*.rs'",
            "tree -L 2",
            "LC_ALL=C rg foo",
            "LANG= NO_COLOR=1 TERM=dumb rg foo",
            "git -C crates log -1",
            "git branch",
            "git branch -a",
            "git branch --list 'feat/*'",
            "git branch --contains abc123",
            "git remote -v",
            "find crates -name '*.rs' | xargs grep -l foo",
            "find . -print0 | xargs -0 rg -l foo --",
            "gh issue view 12",
            "gh pr checks 12",
            "gh run view 123 --log-failed",
            "gh run list --limit 5",
            "gh repo view",
            "gh api 'repos/o/r/actions/runs?per_page=3'",
            "adlc-next runs",
            "adlc-next status --json",
            "adlc-next doctor --help",
            "python3 -I -c 'import json,sys;print(json.load(sys.stdin))'",
            "node -e 'console.log(1)'",
            "cd crates && rg foo",
            "cd ./crates/ && ls | head",
            "cd crates/a && git log -1",
        ] {
            assert!(reads(command), "{command}");
        }
    }

    #[test]
    fn writers_and_launch_variables_stay_out() {
        for command in [
            "rg --pre cat foo",
            "rg --pre-glob '*.x' foo",
            "find . -exec rm {} ;",
            "find . -delete",
            "find . -fprint out.txt",
            "tree -o out.txt",
            "tree -aofile",
            "tree --output=out.txt",
            "PATH=/tmp rg foo",
            "LD_PRELOAD=/tmp/x.so rg foo",
            "DYLD_INSERT_LIBRARIES=/tmp/x rg foo",
            "GIT_DIR=/tmp git log",
            "ADLC_SOMETHING=1 rg foo",
            "LC_ALL=/tmp/evil rg foo",
            "LC_ALL=C gh issue view 1",
            "git branch newname",
            "git branch -D old",
            "git branch -m a b",
            "git remote add x y",
            "git remote set-url x y",
            "git remote -v add x y",
            "git -C ../other log",
            "git -C /abs log",
            "xargs rm",
            "find . | xargs rm",
            "find . | xargs -I{} cp {} /tmp",
            "find . | xargs rg foo",
            "xargs sed -i s/a/b/",
            "xargs sh -c x",
            "gh pr merge 1",
            "gh pr comment 1 -b x",
            "gh pr edit 1",
            "gh pr create",
            "gh run rerun 1",
            "gh run cancel 1",
            "gh run download 1",
            "gh api graphql -f query=x",
            "gh api repos/o/r/issues -X POST",
            "gh api repos/o/r/issues -f title=x",
            "gh api repos/o/r/issues --input f.json",
            "gh api user",
            "gh api repos/o/r/../x",
            "gh api repos/o/r/x#frag",
            "adlc-next doctor",
            "adlc-next approve",
            "adlc-next update",
            "adlc-next start x",
            "cd .. && rg foo",
            "cd /tmp && rg foo",
            "cd . && ls",
            "cd crates; ls",
            "cd crates || ls",
            "cd crates && cd .. && ls",
            "cd crates && rm x",
            "cd crates && git -C nested status",
            "git -C crates -C nested status",
            "ls && cd crates && ls",
            "tee out.txt",
            "python3 -c 'print(1)'",
            "python3 -I -c 'import os'",
            "node -e 'require(\"fs\")'",
        ] {
            assert!(!reads(command), "{command}");
        }
    }
}
