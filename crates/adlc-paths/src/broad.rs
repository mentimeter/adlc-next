//! Visible risks in shell commands whose write targets are unknown.

use crate::normalise::normalise;
use crate::resolve::resolve;
use crate::shell::{DISCARDS, has_drive};

/// Scan text, including quoted code, without running or expanding it.
pub(crate) fn risk(command: &str, workdir: Option<&str>, root: &str) -> Option<String> {
    if let Some(workdir) = workdir.filter(|dir| !dir.is_empty())
        && (variable_path(workdir) || resolve(root, Some(workdir), ".").is_err())
    {
        return Some(format!(
            "has a workdir `{workdir}` not known to be inside the worktree"
        ));
    }

    // Keep both spellings: backslashes may hide command names as escapes,
    // or separate path segments in text meant for another interpreter.
    let unescaped = command.replace('\\', "");
    for text in [command, unescaped.as_str()] {
        let words: Vec<_> = text
            .split(|c: char| c.is_whitespace() || ";&|()<>`=,\"'".contains(c))
            .filter(|word| !word.is_empty())
            .collect();
        for (at, word) in words.iter().enumerate() {
            let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
            let call = name.rsplit(['.', ':']).next().unwrap_or(name);
            if matches!(name, "ln" | "link" | "mklink")
                || matches!(
                    call,
                    "symlink" | "symlinkat" | "symlinkSync" | "symlink_sync" | "symlink_to"
                )
                || (name == "cp" && words[at + 1..].iter().any(|word| copy_link_option(word)))
            {
                return Some(format!("contains a link command `{word}`"));
            }
            if word.split(['/', '\\']).any(|part| part == "..") {
                return Some(format!("contains a `..` path segment in `{word}`"));
            }
            if variable_path(word) {
                return Some(format!(
                    "contains a path starting with a variable in `{word}`"
                ));
            }
            if word.starts_with('~') {
                return Some(format!("contains a path starting with `~` in `{word}`"));
            }
            if DISCARDS.contains(word) {
                continue;
            }
            let path = if has_drive(word) {
                word.replace('\\', "/")
            } else {
                word.to_string()
            };
            if (path.starts_with('/') || has_drive(&path)) && normalise(root, None, &path).is_err()
            {
                return Some(format!(
                    "contains an absolute path `{word}` outside the worktree"
                ));
            }
            // A glob's literal prefix can already cross an existing link.
            let prefix = path.split(['*', '?', '[', '{']).next().unwrap_or("");
            if resolve(root, workdir, prefix).is_err() {
                return Some(format!(
                    "contains a path `{word}` not known to be inside the worktree"
                ));
            }
        }
    }
    None
}

fn variable_path(word: &str) -> bool {
    if word.starts_with("$HOME") || word.starts_with("${HOME}") {
        return true;
    }
    let Some(rest) = word.strip_prefix('$') else {
        return false;
    };
    let (name, suffix) = if let Some(rest) = rest.strip_prefix('{') {
        let Some(parts) = rest.split_once('}') else {
            return false;
        };
        parts
    } else {
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        rest.split_at(end)
    };
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && suffix.starts_with(['/', '\\'])
}

fn copy_link_option(word: &str) -> bool {
    if word.starts_with("--") {
        // The parser also treats these long-option abbreviations as links.
        (word.starts_with("--s") && "--symbolic-link".starts_with(word))
            || (word.starts_with("--l") && "--link".starts_with(word))
    } else {
        word.strip_prefix('-')
            .is_some_and(|flags| flags.contains(['s', 'l']))
    }
}

#[cfg(test)]
mod tests {
    use super::risk;

    #[test]
    fn option_values_and_brace_paths_are_checked() {
        for command in [
            "python3 gen.py -o../x",
            "python3 gen.py -o/outside/x",
            "python3 gen.py -o~/x",
            "python3 gen.py -o$HOME/x",
            "python3 gen.py --out:../x",
            "python3 gen.py ${HOME:-/tmp}/x",
            "python3 gen.py ${OUT:-x}/y",
            "python3 gen.py {/outside,x}/y",
            "python3 gen.py {.,.}./x",
        ] {
            assert!(risk(command, None, "/work/repo").is_some(), "{command}");
        }
    }

    #[test]
    fn plain_link_words_copy_boundaries_and_operators_are_allowed() {
        for command in [
            "make link",
            "python3 x.py --mode link",
            "git commit -m \"Fix broken link in docs\"",
            "cp .env.example .env && python3 -m pytest -sv",
            "cp a b; make -s",
            "cp a b && python3 manage.py runserver -l",
            "python3 -c \"print(10 / 2)\"",
            "python3 -c \"x = '/'\"",
            "python3 -c \"print(~5)\"",
        ] {
            assert_eq!(risk(command, None, "/work/repo"), None, "{command}");
        }
    }

    #[test]
    fn visible_risks_are_found_even_inside_quotes() {
        for command in [
            "bash -c 'ln -s a b'",
            "command link a b",
            "bash -c 'mklink a b'",
            "bash -c 'cp -sl a b'",
            "bash -c 'cp --symbolic-link a b'",
            "bash -c 'cp --link a b'",
            "python3 -c \"os.symlink('a', 'b')\"",
            "node -e \"fs.symlinkSync('a', 'b')\"",
            "python3 gen.py ../x",
            r"python3 gen.py ..\x",
            r"python3 gen.py a\..\x",
            r"bash -c 'l\n -s a b'",
            "python3 gen.py /outside/x",
            "python3 gen.py /work/repo2/x",
            "python3 gen.py /work/repo[2]/x",
            "python3 gen.py /work/repo*/x",
            "python3 gen.py /tmp/x",
            "python3 gen.py /dev/null/x",
            "python3 gen.py C:/outside/x",
            r"python3 gen.py C:\outside\x",
            "python3 gen.py ~/x",
            "python3 gen.py ~user/x",
            "python3 gen.py $HOME/x",
            "python3 gen.py $HOME",
            "python3 gen.py ${HOME}",
            "python3 gen.py ${HOME}/x",
            "python3 gen.py $TMPDIR/x",
            r"python3 gen.py $TMPDIR\x",
            r"python3 gen.py ${OUT}\x",
            "python3 gen.py --out=${OUT}/x",
            "python3 gen.py --out=$_OUT/x",
        ] {
            assert!(risk(command, None, "/work/repo").is_some(), "{command}");
        }
    }

    #[test]
    fn plain_paths_and_shell_values_are_not_risks() {
        for command in [
            "python3 -c 1",
            "npm test",
            "cargo build",
            "python3 gen.py /work/repo/src/out.rs",
            "python3 gen.py /work/repo",
            "npm test > /dev/null 2>&1",
            "python3 x.py > /dev/stdout 2> /dev/stderr",
            "git diff HEAD..main | python3 fmt.py",
            "awk '{print $1}' a.txt | python3 x.py",
            "python3 -c \"print('a/b')\"",
            "python3 x.py $?",
            "python3 x.py a..b",
            "eval \"$SCRIPT\"",
            "eval \"${SCRIPT}\"",
            "python3 gen.py $OUT",
            "python3 gen.py ${OUT}",
        ] {
            assert_eq!(risk(command, None, "/work/repo"), None, "{command}");
        }
    }

    #[test]
    fn workdirs_are_resolved_inside_the_worktree() {
        for workdir in [
            "/outside",
            "/work/repo2",
            "../outside",
            "~/work",
            "$HOME",
            "${OUT}/x",
        ] {
            assert!(
                risk("python3 -c 1", Some(workdir), "/work/repo").is_some(),
                "{workdir}"
            );
        }
        for workdir in ["", ".", "src", "/work/repo", "/work/repo/src"] {
            assert_eq!(
                risk("python3 -c 1", Some(workdir), "/work/repo"),
                None,
                "{workdir}"
            );
        }
    }
}
