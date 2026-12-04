//! The guard's early form of the `existing-test-change` refusal (contract section 8).
//!
//! `done` refuses a commit that changes an existing test file without an approved reason
//! under `## Changed tests`. The core lists those files here, with the words of that
//! refusal. The guard then denies a tool call that would make the same change, so the
//! agent does not spend a try on it.

use crate::decide::Decision;
use crate::resolve::resolve;
use crate::tools::Target;
use serde_json::Value;

/// The text that `done` adds to its refusal when an appended line holds a focus or
/// skip marker.
pub const MARKER_NEXT: &str = " If a match is not a focus or skip marker, reword the line. Otherwise, list the file with a reason under ## Changed tests.";

/// Existing test files that `done` would refuse to see changed, and that refusal's words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExistingTests {
    /// Test files of the run's base that the approved `## Changed tests` does not list.
    pub files: Vec<ExistingTest>,
    /// The refusal's message. `{paths}` stands for the file the call changes.
    pub reason: String,
    /// The refusal's next action. `{paths}` stands for the file the call changes.
    pub next: String,
    /// The run's base commit, as a full object id. The guard reads each file's base
    /// text from it, and a shell restore may name it as its source.
    pub base: Option<String>,
    /// Whether git writes a restore's committed bytes unchanged: no replace refs, no
    /// `filter`, `ident` or `working-tree-encoding` attribute on the paths, and no
    /// hooks. Without it, the guard asks git.
    pub plain_restore: Option<bool>,
}

/// One existing test file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExistingTest {
    /// The path from the repository root.
    pub path: String,
    /// The focus and skip markers of the packs whose test globs match the path.
    pub markers: Vec<String>,
    /// The file's text at the run's base. Without it, the guard reads it from `base`.
    pub text: Option<String>,
    /// The file's text at `HEAD`. Without it, the guard reads it from git.
    pub head: Option<String>,
    /// The file's text in the worktree, which `edit` and `multiedit` change. Without
    /// it, the guard reads the file, or uses the base text when it cannot.
    pub current: Option<String>,
    /// Whether an append counts as a change too. Test data sets it: an appended data
    /// line can override or disable an earlier case.
    pub exact: bool,
}

/// The denial for a call that changes an existing test the way `done` refuses.
/// Through the file tools, a write passes when its result keeps the base text as a
/// prefix and appends no focus or skip marker, or equals the base or `HEAD` text.
/// Through the shell, only an exact restore from `HEAD` or the base passes.
pub fn check(root: &str, tests: &ExistingTests, tool: &str, args: &Value) -> Option<Decision> {
    if tests.files.is_empty() {
        return None;
    }
    let name = tool.to_ascii_lowercase();
    if matches!(name.as_str(), "bash" | "shell") {
        let command = args["command"].as_str()?;
        if restores_committed_text(root, tests, command, args) {
            return None;
        }
        let line = crate::shell::known_writes(command, args["workdir"].as_str(), root)?;
        for cmd in &line.commands {
            // A hard link leaves its source writable under the new name.
            let exact = cmd
                .targets
                .iter()
                .chain(&cmd.redirects)
                .chain(cmd.links.iter().flat_map(|link| {
                    link.places.iter().flat_map(move |place| {
                        std::iter::once(&place.path)
                            .chain((!link.symbolic).then_some(&place.target))
                    })
                }));
            for target in exact {
                if let Some(test) = named(root, tests, target, false) {
                    return Some(denial(tests, test, None));
                }
            }
            let below = cmd
                .subtrees
                .iter()
                .chain(&cmd.bsd_subtrees)
                .chain(&cmd.removed)
                .chain(&cmd.hard_link_sources);
            for target in below {
                if let Some(test) = named(root, tests, target, true) {
                    return Some(denial(tests, test, None));
                }
            }
        }
        return None;
    }
    let access = crate::tools::classify("opencode", tool, args);
    let crate::tools::Access::Write(targets) = access else {
        return None;
    };
    for target in &targets {
        let Some(test) = named(root, tests, target, false) else {
            continue;
        };
        if let Err(marker) = file_write(root, tests, test, &name, args) {
            return Some(denial(tests, test, marker));
        }
    }
    None
}

/// `Ok` when a file-tool write to `test` leaves only tests that `done` accepts.
/// The guard compares with the base text, so lines appended earlier in the run are
/// new tests and may change. Without the base text, it cannot prove an append.
fn file_write(
    root: &str,
    tests: &ExistingTests,
    test: &ExistingTest,
    tool: &str,
    args: &Value,
) -> Result<(), Option<String>> {
    let Some(base) = test
        .text
        .clone()
        .or_else(|| git_blob(root, tests.base.as_deref()?, &test.path))
    else {
        return Err(None);
    };
    let current = test
        .current
        .clone()
        .or_else(|| std::fs::read_to_string(std::path::Path::new(root).join(&test.path)).ok())
        .unwrap_or_else(|| base.clone());
    let Some(new) = written_text(tool, args, &current) else {
        return Err(None);
    };
    // A write that changes nothing, or puts back the base text, adds no change.
    if new == current || new == base {
        return Ok(());
    }
    let verdict = if test.exact {
        Err(None)
    } else {
        appended(&base, &new, &test.markers)
    };
    if verdict.is_err()
        && test
            .head
            .clone()
            .or_else(|| git_blob(root, "HEAD", &test.path))
            .is_some_and(|head| head == new)
    {
        // A restore to the committed text drops only uncommitted changes. `done`
        // still checks what `HEAD` holds.
        return Ok(());
    }
    verdict
}

/// The text of `path` at `rev`, read without replace refs, or `None`.
fn git_blob(root: &str, rev: &str, path: &str) -> Option<String> {
    if !(rev == "HEAD" || object_id(rev)) {
        return None;
    }
    let output = std::process::Command::new("git")
        .args(["--no-replace-objects", "-C", root, "cat-file", "blob"])
        .arg(format!("{rev}:{path}"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// A full Git object id in lowercase hex.
fn object_id(rev: &str) -> bool {
    matches!(rev.len(), 40 | 64)
        && rev
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `true` when `command` is one exact restore from `HEAD` or the run's base, run in
/// the root, and git writes the committed bytes unchanged. Such a restore puts back
/// committed text, so it adds no change that `done` does not already see at `HEAD`.
/// The forms are:
///
/// - `git checkout <rev> -- <path>...`
/// - `git restore --source=<rev> [--staged] [--worktree] [--] <path>...`
///
/// `<rev>` is `HEAD` or the base's full object id. Each path is plain: no option,
/// glob, quote, variable, `.` or `..` segment. Git replaces a symlink at the path
/// instead of writing through it. A redirect such as `git show <rev>:<path> > <path>`
/// is not a restore: the shell writes through links before git runs. Any other
/// spelling gets the normal check.
fn restores_committed_text(root: &str, tests: &ExistingTests, command: &str, args: &Value) -> bool {
    if !crate::decide::root_workdir(root, args) {
        return false;
    }
    let source = |rev: &str| rev == "HEAD" || object_id(rev) && tests.base.as_deref() == Some(rev);
    let words: Vec<&str> = command
        .split([' ', '\t'])
        .filter(|word| !word.is_empty())
        .collect();
    let operands: Vec<&str> = match words.as_slice() {
        ["git", "checkout", rev, "--", rest @ ..] if source(rev) => rest.to_vec(),
        ["git", "restore", rest @ ..] => {
            let mut rev = None;
            let mut operands = Vec::new();
            let mut words = rest.iter();
            let mut options = true;
            while let Some(word) = words.next() {
                match *word {
                    "--" if options => options = false,
                    "--staged" | "--worktree" | "-S" | "-W" if options => {}
                    "--source" | "-s" if options && rev.is_none() => match words.next() {
                        Some(value) => rev = Some(*value),
                        None => return false,
                    },
                    word if options && word.starts_with("--source=") && rev.is_none() => {
                        rev = word.strip_prefix("--source=");
                    }
                    word if options && word.starts_with('-') => return false,
                    word => operands.push(word),
                }
            }
            if !rev.is_some_and(source) {
                return false;
            }
            operands
        }
        _ => return false,
    };
    !operands.is_empty()
        && operands.len() <= crate::restore::MAX_PATHS
        && operands.iter().all(|path| crate::restore::safe_path(path))
        && tests
            .plain_restore
            .unwrap_or_else(|| plain_restore(root, &operands))
}

/// `true` when git would write the committed bytes of `paths` unchanged: no replace
/// ref, no `filter`, `ident` or `working-tree-encoding` attribute, and no hook. Any
/// error counts as `false`.
fn plain_restore(root: &str, paths: &[&str]) -> bool {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(["--no-replace-objects", "-C", root])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
    };
    let no_replace = git(&["for-each-ref", "--format=%(refname)", "refs/replace/"])
        .is_some_and(|refs| refs.trim().is_empty());
    let mut check = vec![
        "check-attr",
        "-z",
        "filter",
        "ident",
        "working-tree-encoding",
        "--",
    ];
    check.extend_from_slice(paths);
    // `-z` gives path, attribute and value, each ended by NUL.
    let no_attributes = git(&check).is_some_and(|out| {
        let fields: Vec<&str> = out.split('\0').collect();
        fields
            .chunks(3)
            .filter(|chunk| chunk.len() == 3)
            .all(|chunk| chunk[2] == "unspecified")
    });
    no_replace
        && no_attributes
        && crate::hooks::hooks_would_run(root) == Ok(false)
        && crate::hooks::config_hooks_would_run(root) == Ok(false)
}

/// The listed test that `target` names, or holds when `below` is set.
fn named<'a>(
    root: &str,
    tests: &'a ExistingTests,
    target: &Target,
    below: bool,
) -> Option<&'a ExistingTest> {
    let paths = resolve(root, target.cwd.as_deref(), &target.raw).ok()?;
    let written: Vec<&String> = paths.text.iter().chain(&paths.written).collect();
    tests.files.iter().find(|test| {
        written.iter().any(|path| {
            path.eq_ignore_ascii_case(&test.path)
                || (below
                    && (path.is_empty()
                        || test.path.len() > path.len()
                            && test.path[..path.len()].eq_ignore_ascii_case(path)
                            && test.path.as_bytes()[path.len()] == b'/'))
        })
    })
}

fn text<'a>(args: &'a Value, keys: [&str; 2]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| args.get(*key).and_then(Value::as_str))
}

/// The file's text after a `write`, `edit` or `multiedit` call, when the guard can read it.
fn written_text(tool: &str, args: &Value, old: &str) -> Option<String> {
    let replace = |current: &str, edit: &Value| -> Option<String> {
        let from = text(edit, ["oldString", "old_string"])?;
        let to = text(edit, ["newString", "new_string"])?;
        let all = edit
            .get("replaceAll")
            .or_else(|| edit.get("replace_all"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if from.is_empty() {
            return None;
        }
        if !current.contains(from) {
            // The tool refuses the edit and writes nothing.
            return Some(current.to_string());
        }
        Some(if all {
            current.replace(from, to)
        } else {
            current.replacen(from, to, 1)
        })
    };
    match tool {
        "write" => args["content"].as_str().map(str::to_string),
        "edit" => replace(old, args),
        "multiedit" => args["edits"]
            .as_array()?
            .iter()
            .try_fold(old.to_string(), |current, edit| replace(&current, edit)),
        _ => None,
    }
}

/// `Ok` when `new` keeps the lines of `old` and appends no marker. This is the rule
/// of `done`: trailing blank lines of `old` do not count.
fn appended(old: &str, new: &str, markers: &[String]) -> Result<(), Option<String>> {
    let mut lines: Vec<&str> = old.split('\n').collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let mut rest = new;
    for line in lines {
        let (next, after) = rest.split_once('\n').unwrap_or((rest, ""));
        if next != line {
            return Err(None);
        }
        rest = after;
    }
    match crate::focus_markers::find(rest, markers) {
        Some((marker, _)) => Err(Some(marker.to_string())),
        None => Ok(()),
    }
}

fn denial(tests: &ExistingTests, test: &ExistingTest, marker: Option<String>) -> Decision {
    let paths = format!("`{}`", test.path);
    let mut reason = tests.reason.replace("{paths}", &paths);
    let mut next = tests.next.replace("{paths}", &paths);
    if let Some(marker) = marker {
        reason.push_str(&format!(" {paths} adds `{marker}`."));
        next.push_str(MARKER_NEXT);
    }
    Decision::Deny { reason, next }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listed() -> ExistingTests {
        ExistingTests {
            files: vec![ExistingTest {
                path: "tests/fee.test.ts".into(),
                markers: vec![".only(".into(), "it.skip".into()],
                text: Some("it('a', () => {});\n\n".into()),
                ..Default::default()
            }],
            reason: "Changes {paths} without a reason.".into(),
            next: "Restore {paths}.".into(),
            ..Default::default()
        }
    }

    fn decide(tool: &str, args: Value) -> Option<Decision> {
        check("/synthetic/repo", &listed(), tool, &args)
    }

    #[test]
    fn appends_through_file_tools_pass() {
        assert_eq!(
            decide(
                "write",
                json!({"filePath":"tests/fee.test.ts","content":"it('a', () => {});\nit('b', () => {});\n"})
            ),
            None
        );
        assert_eq!(
            decide(
                "edit",
                json!({"filePath":"tests/fee.test.ts","oldString":"it('a', () => {});\n","newString":"it('a', () => {});\nit('b', () => {});\n"})
            ),
            None
        );
    }

    #[test]
    fn rewrites_markers_and_shell_writes_deny_with_the_refusal_words() {
        let Some(Decision::Deny { reason, next }) = decide(
            "edit",
            json!({"filePath":"tests/fee.test.ts","oldString":"'a'","newString":"'c'"}),
        ) else {
            panic!("a rewrite must deny");
        };
        assert_eq!(reason, "Changes `tests/fee.test.ts` without a reason.");
        assert_eq!(next, "Restore `tests/fee.test.ts`.");
        let Some(Decision::Deny { reason, next }) = decide(
            "edit",
            json!({"filePath":"tests/fee.test.ts","oldString":"});\n","newString":"});\nit.skip('b', () => {});\n"}),
        ) else {
            panic!("an appended marker must deny");
        };
        assert!(reason.ends_with("adds `it.skip`."), "{reason}");
        assert!(next.ends_with(MARKER_NEXT), "{next}");
        for command in [
            "rm tests/fee.test.ts",
            "echo x > tests/fee.test.ts",
            "rm -r tests",
        ] {
            assert!(
                decide("bash", json!({ "command": command })).is_some(),
                "{command}"
            );
        }
        assert!(decide("apply_patch", json!({"patchText":"*** Begin Patch\n*** Update File: tests/fee.test.ts\n@@\n-x\n+y\n*** End Patch"})).is_some());
    }

    #[test]
    fn other_files_pass() {
        assert_eq!(
            decide(
                "write",
                json!({"filePath":"tests/new.test.ts","content":"x"})
            ),
            None
        );
        assert_eq!(
            decide("bash", json!({"command":"rm tests/new.test.ts"})),
            None
        );
        assert_eq!(
            decide("read", json!({"filePath":"tests/fee.test.ts"})),
            None
        );
    }

    const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

    /// The listed file after a run appended a test to it.
    fn appended_in_worktree() -> ExistingTests {
        let mut tests = listed();
        tests.base = Some(BASE.into());
        tests.plain_restore = Some(true);
        tests.files[0].current = Some("it('a', () => {});\nit('b', () =>   {});\n".into());
        tests.files[0].head = Some("it('a', () => {});\n\nit('c', () => {});\n".into());
        tests
    }

    fn decide_appended(tool: &str, args: Value) -> Option<Decision> {
        check("/synthetic/repo", &appended_in_worktree(), tool, &args)
    }

    #[test]
    fn appended_lines_may_change_because_the_base_text_is_the_reference() {
        for (tool, args) in [
            (
                "edit",
                json!({"filePath":"tests/fee.test.ts","oldString":"() =>   {}","newString":"() => {}"}),
            ),
            (
                "multiedit",
                json!({"filePath":"tests/fee.test.ts","edits":[{"oldString":"'b'","newString":"'d'"}]}),
            ),
            (
                "write",
                json!({"filePath":"tests/fee.test.ts","content":"it('a', () => {});\n\nit('b', () => {\n});\n"}),
            ),
        ] {
            assert_eq!(decide_appended(tool, args.clone()), None, "{tool} {args}");
        }
        // A base line still may not change, and an appended marker still denies.
        for (tool, args) in [
            (
                "edit",
                json!({"filePath":"tests/fee.test.ts","oldString":"'a'","newString":"'z'"}),
            ),
            (
                "edit",
                json!({"filePath":"tests/fee.test.ts","oldString":"it('b'","newString":"it.skip('b'"}),
            ),
        ] {
            assert!(
                decide_appended(tool, args.clone()).is_some(),
                "{tool} {args}"
            );
        }
    }

    #[test]
    fn restoring_the_base_or_head_text_passes_through_the_file_tools() {
        for content in [
            "it('a', () => {});\n\n",
            "it('a', () => {});\n\nit('c', () => {});\n",
        ] {
            assert_eq!(
                decide_appended(
                    "write",
                    json!({"filePath":"tests/fee.test.ts","content":content})
                ),
                None,
                "{content}"
            );
        }
        // HEAD may hold a marker that done refuses; restoring it adds nothing new.
        let mut tests = appended_in_worktree();
        tests.files[0].head = Some("it.skip('a', () => {});\n".into());
        let restore = json!({"filePath":"tests/fee.test.ts","content":"it.skip('a', () => {});\n"});
        assert_eq!(check("/synthetic/repo", &tests, "write", &restore), None);
        tests.files[0].head = None;
        assert!(check("/synthetic/repo", &tests, "write", &restore).is_some());
    }

    #[test]
    fn exact_shell_restores_from_head_or_the_base_pass() {
        for command in [
            "git checkout HEAD -- tests/fee.test.ts".to_string(),
            format!("git checkout {BASE} -- tests/fee.test.ts src/lib.ts"),
            "git restore --source=HEAD tests/fee.test.ts".to_string(),
            format!("git restore -s {BASE} --staged --worktree -- tests/fee.test.ts"),
        ] {
            assert_eq!(
                decide_appended("bash", json!({ "command": command })),
                None,
                "{command}"
            );
        }
    }

    #[test]
    fn other_shell_writes_to_a_listed_test_still_deny() {
        let other = "fedcba9876543210fedcba9876543210fedcba98";
        for command in [
            "git show HEAD:tests/fee.test.ts > tests/fee.test.ts".to_string(),
            "git show HEAD:tests/fee.test.ts >> tests/fee.test.ts".to_string(),
            "git show HEAD:src/lib.ts > tests/fee.test.ts".to_string(),
            "git show HEAD~1:tests/fee.test.ts > tests/fee.test.ts".to_string(),
            format!("git show {other}:tests/fee.test.ts > tests/fee.test.ts"),
            "git checkout -- tests/fee.test.ts".to_string(),
            "git checkout main -- tests/fee.test.ts".to_string(),
            "git restore tests/fee.test.ts".to_string(),
            "git restore --source=HEAD --source=main tests/fee.test.ts".to_string(),
            "git restore --source=HEAD --patch tests/fee.test.ts".to_string(),
            "git checkout HEAD -- tests/fee.test.ts && echo x > tests/fee.test.ts".to_string(),
            "git checkout HEAD -- tests/fee.test.ts; echo x > tests/fee.test.ts".to_string(),
            "git checkout HEAD -- tests/fee.test.ts\necho x > tests/fee.test.ts".to_string(),
        ] {
            assert!(
                decide_appended("bash", json!({ "command": command })).is_some(),
                "{command}"
            );
        }
        // Without a known base, only HEAD is a restore source.
        let mut tests = appended_in_worktree();
        tests.base = None;
        let command = format!("git checkout {BASE} -- tests/fee.test.ts");
        assert!(
            check(
                "/synthetic/repo",
                &tests,
                "bash",
                &json!({ "command": command })
            )
            .is_some()
        );
        // A restore that git may not write as committed gets the normal check.
        let mut filtered = appended_in_worktree();
        filtered.plain_restore = Some(false);
        let args = json!({"command":"git checkout HEAD -- tests/fee.test.ts"});
        assert!(check("/synthetic/repo", &filtered, "bash", &args).is_some());
        // A restore from another folder gets the normal check.
        let args = json!({"command":"git checkout HEAD -- fee.test.ts","workdir":"tests"});
        assert!(check("/synthetic/repo", &tests, "bash", &args).is_some());
    }

    #[test]
    fn without_the_base_text_the_guard_cannot_prove_an_append() {
        let mut tests = appended_in_worktree();
        tests.files[0].text = None;
        tests.base = None;
        let args = json!({"filePath":"tests/fee.test.ts","content":"it('a', () => {});\nit('e', () => {});\n"});
        assert!(check("/synthetic/repo", &tests, "write", &args).is_some());
    }

    #[test]
    fn a_restore_is_plain_only_without_replace_refs_attributes_or_hooks() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let scratch = adlc_conformance::fixture::Scratch::temp("plain-restore");
        let root = scratch.path.clone();
        std::fs::create_dir_all(root.join("tests")).unwrap();
        let git = |args: &[&str]| {
            let status = adlc_conformance::test_env::git()
                .arg("-C")
                .arg(&root)
                .args([
                    "-c",
                    "user.name=Synthetic",
                    "-c",
                    "user.email=synthetic@example.invalid",
                ])
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .output()
                .unwrap();
            assert!(status.status.success(), "{args:?}: {status:?}");
            String::from_utf8(status.stdout).unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("tests/fee.test.ts"), "it('a', () => {});\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "base"]);
        let top = root.to_str().unwrap();
        let paths = ["tests/fee.test.ts"];
        assert!(plain_restore(top, &paths));

        std::fs::write(root.join(".gitattributes"), "*.ts ident\n").unwrap();
        assert!(!plain_restore(top, &paths));
        std::fs::write(root.join(".gitattributes"), "*.ts text\n").unwrap();
        assert!(plain_restore(top, &paths));

        let blob = git(&["rev-parse", "HEAD:tests/fee.test.ts"]);
        std::fs::write(root.join("other.txt"), "it.skip('a', () => {});\n").unwrap();
        let other = git(&["hash-object", "-w", "other.txt"]);
        git(&["replace", blob.trim(), other.trim()]);
        assert!(!plain_restore(top, &paths));
        git(&["replace", "-d", blob.trim()]);
        assert!(plain_restore(top, &paths));

        let hook = root.join(".git/hooks/post-checkout");
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        assert!(!plain_restore(top, &paths));
        std::fs::remove_file(hook).unwrap();
        assert!(plain_restore(top, &paths));
    }
}
