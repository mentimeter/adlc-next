//! The one restore that a pending review refusal asks for (contract section 8,
//! "Restores that a review refusal asks for").
//!
//! In a reviewer answer phase, `done` refuses a tree that changes files outside
//! the reviewer answers. The guard then allows exactly one command line: it
//! stages the new files that Git does not know yet, restores every listed file
//! from the reviewed tree, and commits the files that the commit can name. Any
//! other spelling, path, source or step gets the normal decision.

use crate::decide::{Decision, StepContext};
use serde_json::Value;

/// The commit message in the allowed command line.
pub const MESSAGE: &str = "chore(adlc): restore files outside the reviewer answers";

/// The most paths that one restore names. A longer list gets no grant.
pub const MAX_PATHS: usize = 64;

/// A restore that the open review refusal asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingRestore {
    /// The reviewed tree.
    pub source: String,
    /// The changed paths outside the reviewer answers.
    pub paths: Vec<String>,
    /// The listed paths that are only in the working tree. `git restore` names
    /// only paths that the source or the index holds, so these are staged first.
    pub add: Vec<String>,
    /// The listed paths in `HEAD` or in the source. `git commit` names only these.
    pub commit: Vec<String>,
}

impl PendingRestore {
    /// The exact command line, or `None` when the source or a path cannot be
    /// written without quotes, globs or options, or `add` or `commit` names a
    /// path that is not listed.
    pub fn command(&self) -> Option<String> {
        self.command_with_message(MESSAGE)
    }

    /// The same command line as [`Self::command`], with `message` as the commit message.
    /// `message` must hold no quote, backslash, dollar sign or backtick.
    pub fn command_with_message(&self, message: &str) -> Option<String> {
        let paths = &self.paths;
        if message.is_empty()
            || message
                .chars()
                .any(|ch| matches!(ch, '"' | '\\' | '$' | '`') || ch.is_control())
        {
            return None;
        }
        if !crate::object_id::object_id(&self.source) || paths.is_empty() || paths.len() > MAX_PATHS
        {
            return None;
        }
        let mut seen = std::collections::BTreeSet::new();
        if !paths
            .iter()
            .all(|path| safe_path(path) && seen.insert(path.as_str()))
            || !self
                .add
                .iter()
                .chain(&self.commit)
                .all(|p| seen.contains(p.as_str()))
        {
            return None;
        }
        // Keep the listed order, so one restore has one spelling.
        let words = |names: &[String]| {
            paths
                .iter()
                .filter(|path| names.contains(path))
                .cloned()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut line = Vec::new();
        if !self.add.is_empty() {
            line.push(format!("git add -- {}", words(&self.add)));
        }
        line.push(format!(
            "git restore --source={} --staged --worktree -- {}",
            self.source,
            paths.join(" ")
        ));
        if !self.commit.is_empty() {
            line.push(format!(
                "git commit -m \"{message}\" -- {}",
                words(&self.commit)
            ));
        }
        Some(line.join(" && "))
    }
}

/// A plain relative path: no option, glob, pathspec magic, quote, space,
/// `.` or `..` segment, and nothing under `.git`.
pub(crate) fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('-')
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && !crate::broad::is_git_dir(path)
}

/// `Some` when the call is the pending restore: an allow, or a denial when a
/// listed path is protected. `None` leaves the call to the normal decision.
pub(crate) fn check(
    ctx: &StepContext,
    restore: Option<&PendingRestore>,
    tool: &str,
    args: &Value,
) -> Option<Decision> {
    let restore = restore?;
    if !matches!(ctx.step.as_str(), "review" | "second-opinion")
        || !matches!(tool.to_ascii_lowercase().as_str(), "bash" | "shell")
    {
        return None;
    }
    let expected = restore.command()?;
    if args.get("command").and_then(Value::as_str) != Some(expected.as_str())
        || !crate::decide::root_workdir(&ctx.root, args)
    {
        return None;
    }
    let next = "Call done with a short blocker report in reason: these files need restoration to the reviewed tree and a commit. Do not ask the owner directly; the core asks.";
    for path in &restore.paths {
        if let Some(denial) = crate::decide::protected_or_git_denial(ctx, path, next) {
            return Some(denial);
        }
    }
    Some(Decision::Allow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TREE: &str = "0123456789abcdef0123456789abcdef01234567";

    fn ctx(step: &str, protected: &[&str]) -> StepContext {
        StepContext {
            harness: "opencode".into(),
            root: "/work/repo".into(),
            step: step.into(),
            may_write: vec![".adlc/changes/T-x/review-r1-correctness.json".into()],
            protected: protected.iter().map(|p| p.to_string()).collect(),
            harness_owned: vec![],
            scratchpad: None,
        }
    }

    fn list(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    fn pending(paths: &[&str]) -> PendingRestore {
        PendingRestore {
            source: TREE.into(),
            paths: list(paths),
            add: vec![],
            commit: list(paths),
        }
    }

    fn run(ctx: &StepContext, restore: &PendingRestore, command: &str) -> Option<Decision> {
        check(ctx, Some(restore), "bash", &json!({ "command": command }))
    }

    #[test]
    fn the_exact_line_is_allowed_for_the_listed_paths() {
        let restore = pending(&["src/lib.rs", "src/extra.rs"]);
        let line = restore.command().unwrap();
        assert_eq!(
            line,
            format!(
                "git restore --source={TREE} --staged --worktree -- src/lib.rs src/extra.rs && git commit -m \"{MESSAGE}\" -- src/lib.rs src/extra.rs"
            )
        );
        for step in ["review", "second-opinion"] {
            assert_eq!(run(&ctx(step, &[]), &restore, &line), Some(Decision::Allow));
        }
    }

    #[test]
    fn new_files_are_staged_first_and_only_known_paths_are_committed() {
        let restore = PendingRestore {
            add: list(&["src/new.rs"]),
            commit: list(&["src/lib.rs"]),
            ..pending(&["src/new.rs", "src/lib.rs", "src/staged.rs"])
        };
        assert_eq!(
            restore.command().unwrap(),
            format!(
                "git add -- src/new.rs && git restore --source={TREE} --staged --worktree -- src/new.rs src/lib.rs src/staged.rs && git commit -m \"{MESSAGE}\" -- src/lib.rs"
            )
        );
        let nothing_to_commit = PendingRestore {
            commit: vec![],
            ..restore
        };
        assert_eq!(
            nothing_to_commit.command().unwrap(),
            format!(
                "git add -- src/new.rs && git restore --source={TREE} --staged --worktree -- src/new.rs src/lib.rs src/staged.rs"
            )
        );
    }

    #[test]
    fn other_spellings_steps_and_paths_get_the_normal_decision() {
        let restore = pending(&["src/lib.rs"]);
        let line = restore.command().unwrap();
        let review = ctx("review", &[]);
        for other in [
            line.replace("src/lib.rs", "src/main.rs"),
            line.replace(" -- src/lib.rs", " -- src/lib.rs src/main.rs"),
            line.replace(TREE, "HEAD"),
            format!("{line} && rm -rf src"),
            format!(" {line}"),
            format!("git checkout {TREE} -- src/lib.rs"),
            format!("git restore --source={TREE} --staged --worktree -- src/lib.rs"),
        ] {
            assert_eq!(run(&review, &restore, &other), None, "{other}");
        }
        assert_eq!(run(&ctx("build", &[]), &restore, &line), None);
        assert_eq!(
            check(&review, None, "bash", &json!({"command": line})),
            None
        );
        assert_eq!(
            check(&review, Some(&restore), "write", &json!({"command": line})),
            None
        );
        assert_eq!(
            check(
                &review,
                Some(&restore),
                "bash",
                &json!({"command": line, "workdir": "src"})
            ),
            None
        );
    }

    #[test]
    fn a_protected_listed_path_is_denied() {
        let restore = pending(&["src/lib.rs", "tests/fee_test.rs"]);
        let line = restore.command().unwrap();
        let Some(Decision::Deny { reason, next }) =
            run(&ctx("review", &["tests/**"]), &restore, &line)
        else {
            panic!("a protected path must deny");
        };
        assert!(reason.contains("tests/fee_test.rs"), "{reason}");
        assert!(next.contains("blocker report in reason"), "{next}");
        assert!(next.contains("the core asks"), "{next}");
    }

    #[test]
    fn unsafe_sources_and_paths_have_no_command() {
        let with = |source: &str, paths: &[&str]| PendingRestore {
            source: source.into(),
            ..pending(paths)
        };
        assert_eq!(with("HEAD", &["src/lib.rs"]).command(), None);
        assert_eq!(with(&TREE.to_uppercase(), &["src/lib.rs"]).command(), None);
        assert_eq!(with(TREE, &[]).command(), None);
        for bad in [
            "",
            "-p",
            "src/*.rs",
            ":(top)src",
            "src/../x",
            "./src",
            "src//x",
            "a b",
            "a;b",
            "a\"b",
            ".git/config",
            ".GIT/hooks/x",
            "/etc/passwd",
        ] {
            assert_eq!(with(TREE, &[bad]).command(), None, "{bad}");
        }
        assert_eq!(with(TREE, &["a", "a"]).command(), None, "duplicates");
        let many: Vec<String> = (0..=MAX_PATHS).map(|i| format!("f{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(with(TREE, &many).command(), None);
        for (add, commit) in [(list(&["b"]), vec![]), (vec![], list(&["b"]))] {
            let unlisted = PendingRestore {
                add,
                commit,
                ..pending(&["a"])
            };
            assert_eq!(unlisted.command(), None);
        }
    }
}
