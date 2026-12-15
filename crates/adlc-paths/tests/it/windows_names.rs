//! Check private spelling helpers without exposing them as public API.
#[path = "../../src/normalise.rs"]
mod normalise;
#[path = "../../src/resolve.rs"]
mod resolve;

use adlc_paths::decide::{Decision, StepContext, decide};
use normalise::{PathError, fold_windows_names};
use serde_json::json;

fn case_context(root: &str) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: root.into(),
        step: "build".into(),
        may_write: vec!["**".into()],
        protected: vec!["tests/unit/fee_test.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

#[test]
fn windows_protected_match_ignores_ascii_case() {
    for root in [r"C:\work\repo", r"\\host\share\repo"] {
        let mut ctx = case_context(root);
        for pattern in ["tests/unit/fee_test.rs", "TESTS/UNIT/FEE_TEST.RS"] {
            ctx.protected = vec![pattern.into()];
            for command in ["echo hi > TESTS/unit/fee_test.rs", "rm -r TESTS"] {
                assert!(
                    matches!(decide(&ctx, "bash", &json!({"command":command})), Decision::Deny { reason, .. } if reason.contains("protected")),
                    "{root}: {pattern}: {command}"
                );
            }
            assert!(matches!(
                decide(&ctx, "write", &json!({"filePath":"TESTS/unit/fee_test.rs"})),
                Decision::Deny { .. }
            ));
        }
        assert_eq!(
            decide(&ctx, "write", &json!({"filePath":"Tests/other.rs"})),
            Decision::Allow
        );
    }
}

#[test]
fn may_write_keeps_case_on_windows() {
    let mut ctx = case_context(r"C:\work\repo");
    ctx.may_write = vec!["src/**".into()];
    assert!(matches!(
        decide(&ctx, "write", &json!({"filePath":"SRC/a.rs"})),
        Decision::Deny { .. }
    ));
    assert_eq!(
        decide(&ctx, "write", &json!({"filePath":"src/a.rs"})),
        Decision::Allow
    );
}

#[test]
fn unix_root_keeps_case() {
    assert_eq!(
        decide(
            &case_context("/work/repo"),
            "write",
            &json!({"filePath":"TESTS/unit/fee_test.rs"})
        ),
        Decision::Allow
    );
}

#[test]
fn tokenise_errors_without_backslashes_keep_the_cdpath_reason_on_windows() {
    let mut ctx = case_context(r"C:\work\repo");
    for (may_write, protected) in [
        (vec!["src/**".into()], vec!["tests/**".into()]),
        (vec!["**".into()], vec!["tests/**".into()]),
        (vec!["**".into()], vec![]),
    ] {
        ctx.may_write = may_write;
        ctx.protected = protected;
        for command in [
            "printf -v \"$(cat name)\" sub; cd src && echo hi > f",
            "printf -v$(cat name) sub; cd src && echo hi > f",
            "printf -v `cat name` sub; cd src && echo hi > f",
        ] {
            for tool in ["bash", "shell"] {
                let Decision::Deny { reason, next } =
                    decide(&ctx, tool, &json!({"command":command}))
                else {
                    panic!("allowed {command}");
                };
                assert!(reason.contains("CDPATH"), "{command}: {reason}");
                assert!(
                    next.contains("./") && next.contains("separately"),
                    "{command}: {next}"
                );
            }
        }
    }
}

#[test]
fn substitutions_with_reserved_text_keep_the_rewrite_reason_on_windows() {
    let ctx = case_context(r"C:\work\repo");
    for command in [
        "rg 'commit-tree|update-ref' $(git ls-files)",
        "bash -c 'rg commit-tree $(git ls-files)'",
    ] {
        let Decision::Deny { next, .. } = decide(&ctx, "bash", &json!({"command":command})) else {
            panic!("allowed {command}");
        };
        assert!(
            next.contains("Rewrite") && next.contains("$("),
            "{command}: {next}"
        );
    }
}

#[test]
fn unquoted_backslash_is_seen_but_quoted_and_continuations_are_not() {
    let mut ctx = case_context(r"C:\work\repo");
    ctx.protected.clear();
    for tool in ["bash", "shell"] {
        for command in [
            r"echo hi > tests\unit\fee_test.rs",
            r"echo hi > ..\x",
            r"mklink /D tests\l unit",
            r"cat src\a.rs",
        ] {
            let Decision::Deny { reason, next } = decide(&ctx, tool, &json!({"command":command}))
            else {
                panic!("allowed {command}");
            };
            assert_eq!(
                reason,
                "This command has an unquoted `\\`, which bash reads as an escape and cmd reads as a folder separator."
            );
            assert_eq!(
                next,
                "Quote the word that holds `\\`, such as `';'`, or write paths with `/`."
            );
        }
        for command in [
            r#"echo hi > "src\a.rs""#,
            r"echo hi > 'src\a.rs'",
            "echo hi > \\\nsrc/a.rs",
            r#"cat "src\a.rs""#,
        ] {
            assert_eq!(
                decide(&ctx, tool, &json!({"command":command})),
                Decision::Allow,
                "{command}"
            );
        }
    }
    ctx.root = "/work/repo".into();
    assert_eq!(
        decide(&ctx, "bash", &json!({"command":r"echo hi > a\ b"})),
        Decision::Allow
    );
}

#[test]
fn review_windows_unquoted_escapes_are_denied_even_for_shell_syntax() {
    let mut ctx = case_context(r"C:\work\repo");
    ctx.protected.clear();
    for tool in ["bash", "shell"] {
        for command in [
            r"find . -name '*.rs' -exec grep -l x {} \;",
            r"grep -E a\|b src",
            r"cargo test a\ b",
            "echo hi > \\\r\nsrc/a.rs",
        ] {
            assert_eq!(
                decide(&ctx, tool, &json!({"command":command})),
                // known limit: any unquoted `\` is denied on a Windows root; quote the word.
                Decision::Deny {
                    reason: "This command has an unquoted `\\`, which bash reads as an escape and cmd reads as a folder separator.".into(),
                    next: "Quote the word that holds `\\`, such as `';'`, or write paths with `/`.".into(),
                },
                "{command}"
            );
        }
        for escaped in [';', '|', '&', '<', '>', '(', ')', '"', '\'', '$', ' ', '\t'] {
            let command = format!("grep a\\{escaped}b src");
            assert_eq!(
                decide(&ctx, tool, &json!({"command":command})),
                Decision::Deny {
                    reason: "This command has an unquoted `\\`, which bash reads as an escape and cmd reads as a folder separator.".into(),
                    next: "Quote the word that holds `\\`, such as `';'`, or write paths with `/`.".into(),
                },
                "{command}"
            );
        }
        for command in [r"find . -name \*.rs", r"grep a\nb src"] {
            assert!(
                matches!(
                    decide(&ctx, tool, &json!({"command":command})),
                    Decision::Deny { .. }
                ),
                "{command}"
            );
        }
    }
}

#[test]
fn every_spelling_needs_may_write_and_protected_patterns_also_fold() {
    let mut ctx = StepContext {
        harness: "opencode".into(),
        root: "C:\\work\\repo".into(),
        step: "build".into(),
        may_write: vec!["src/a.".into()],
        protected: vec![],
        harness_owned: vec![],
        scratchpad: None,
    };
    for (patterns, path) in [(vec!["src/a."], "src/a."), (vec!["src/a"], "src/a.")] {
        ctx.may_write = patterns.into_iter().map(str::to_string).collect();
        assert!(matches!(
            decide(&ctx, "write", &json!({"filePath": path})),
            Decision::Deny { .. }
        ));
    }
    ctx.may_write = vec!["src/**".into()];
    ctx.protected = vec!["src/*.".into()];
    assert!(
        matches!(decide(&ctx, "write", &json!({"filePath": "src/a"})), Decision::Deny { reason, .. } if reason.contains("protected"))
    );
    ctx.protected.clear();
    for path in ["src/.../a", "src/ /a", "src/.. /a"] {
        assert!(
            matches!(decide(&ctx, "write", &json!({"filePath": path})), Decision::Deny { next, .. } if next == "Name the path without a part made only of dots and spaces.")
        );
    }
}

#[test]
fn windows_fold_preserves_the_written_name_and_pattern_stars() {
    for (raw, folded) in [
        ("a./b ", Some("a/b")),
        ("a.b", None),
        ("a.", Some("a")),
        ("a. .", Some("a")),
        ("tests/*.", Some("tests/*")),
        ("a.*", None),
    ] {
        assert_eq!(fold_windows_names(raw).unwrap().as_deref(), folded);
    }
    for raw in ["...", " ", ".. "] {
        assert_eq!(
            fold_windows_names(raw),
            Err(PathError::DotsOnly { raw: raw.into() })
        );
    }
    for raw in [".", "..", ""] {
        assert_eq!(fold_windows_names(raw).unwrap(), None);
    }
}

fn resolved(root: &str, raw: &str) -> resolve::Paths {
    match resolve::resolve(root, None, raw) {
        Ok(paths) => paths,
        Err(resolve::ResolveError::Path(error)) => panic!("{error}"),
        #[cfg(unix)]
        Err(resolve::ResolveError::Disk(reason) | resolve::ResolveError::NotDirectory(reason)) => {
            panic!("{reason}")
        }
    }
}

fn check_spellings(root: &str) {
    let paths = resolved(root, "src/x./a ");
    assert_eq!(paths.text.as_deref(), Some("src/x./a "));
    for spelling in ["src/x./a ", "src/x/a"] {
        assert!(paths.written.iter().any(|path| path == spelling));
        assert!(paths.visited.iter().any(|path| path == spelling));
    }
    assert!(paths.visited.iter().any(|path| path == "src/x"));

    // The folded prefix still matters after a later parent segment removes it.
    let paths = resolved(root, "src/x./../a");
    assert!(paths.visited.iter().any(|path| path == "src/x"));
}

#[test]
fn text_resolution_adds_folded_written_and_visited_spellings() {
    check_spellings("C:\\work\\repo");
    let paths = resolve::resolve("C:\\work\\repo", None, "src/.../../a");
    assert!(matches!(
        paths,
        Err(resolve::ResolveError::Path(PathError::DotsOnly { .. }))
    ));
}

#[cfg(unix)]
#[test]
fn physical_resolution_keeps_a_real_trailing_dot_file() {
    use std::fs;

    let scratch = adlc_conformance::target_scratch!("windows-names");
    let root = scratch.path.canonicalize().unwrap().join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src").join("a."), "").unwrap();
    check_spellings(root.to_str().unwrap());
    let paths = resolved(root.to_str().unwrap(), "src/a.");
    for spelling in ["src/a.", "src/a"] {
        assert!(paths.written.iter().any(|path| path == spelling));
    }
    assert!(root.join("src").join("a.").is_file());
}

/// On a Windows host, a short 8.3 spelling of the root reaches the same files as its long
/// spelling. Both spellings get the same decisions, in both directions.
#[cfg(windows)]
#[test]
fn windows_short_folder_names_get_the_long_name_decision() {
    let scratch = adlc_conformance::fixture::Scratch::temp("short-names");
    let base = scratch.path.clone();
    let long = base.join("a-repository-with-a-long-name");
    std::fs::create_dir_all(long.join("tests")).unwrap();
    std::fs::create_dir_all(long.join("src")).unwrap();
    let short = base.join("A-REPO~1");
    if !short.is_dir() {
        normalise::short_names::skip_without_short_names(&base);
        return;
    }
    let (long, short) = (long.to_string_lossy(), short.to_string_lossy());
    for (root, written) in [(&long, &short), (&short, &long)] {
        let mut ctx = case_context(root);
        ctx.protected = vec!["tests/**".into()];
        for (path, expected) in [("tests/a.rs", false), ("src/a.rs", true)] {
            let file = format!(r"{written}\{path}");
            let decision = decide(&ctx, "write", &json!({"filePath": file, "content": "x"}));
            assert_eq!(
                decision == Decision::Allow,
                expected,
                "{root} {file}: {decision:?}"
            );
        }
    }
}

/// The protected-file scan counts a written path that the core cannot place, on a Windows host.
#[cfg(windows)]
#[test]
fn protected_files_count_paths_that_cannot_be_placed() {
    use adlc_paths::decide::{ProtectedWrite, protected_file_write};
    use adlc_paths::normalise::short_names::{Lookup, with_model_disk};
    let root = std::path::Path::new(r"C:\work\repo");
    let protected = std::path::Path::new(r"C:\Users\x\.claude\settings.json");
    let write = |path: &str| {
        protected_file_write(
            root,
            protected,
            "write",
            &json!({"filePath": path, "content": "x"}),
        )
    };
    let failed = with_model_disk(|_| Lookup::Failed, || write(r"C:\Users\LOCKED~1\x.json"));
    assert_eq!(failed, Some(ProtectedWrite::Named));
    assert_eq!(
        write(r"\\localhost\C$\Users\x\.claude\settings.json"),
        Some(ProtectedWrite::Named)
    );
    assert_eq!(
        write(r"C:\USERS\X\.claude\settings.json"),
        Some(ProtectedWrite::Named)
    );
    assert_eq!(write(r"C:\work\repo\notes.txt"), None);
}

/// On a Windows host, the protected-file scan reads a Git Bash drive path in a shell line as
/// the drive path, and a `\\?\` path inside a folder as that folder's path.
#[cfg(windows)]
#[test]
fn protected_files_read_git_bash_and_verbatim_spellings() {
    use adlc_paths::decide::{ProtectedWrite, protected_file_write};
    let root = std::path::Path::new(r"C:\work\repo");
    let protected = std::path::Path::new(r"C:\Users\x\.claude\settings.json");
    let shell = |command: &str, workdir: Option<&str>| {
        let mut args = json!({ "command": command });
        if let Some(workdir) = workdir {
            args["workdir"] = json!(workdir);
        }
        protected_file_write(root, protected, "bash", &args)
    };
    for command in [
        "echo x > /c/Users/x/.claude/settings.json",
        "echo x > /C/users/X/.claude/settings.json",
        "echo x > /cygdrive/c/Users/x/.claude/settings.json",
        "echo x > /proc/cygdrive/c/Users/x/.claude/settings.json",
        "echo x > /mnt/c/Users/x/.claude/settings.json",
    ] {
        assert_eq!(
            shell(command, None),
            Some(ProtectedWrite::Named),
            "{command}"
        );
    }
    assert_eq!(
        shell("echo x > settings.json", Some("/c/Users/x/.claude")),
        Some(ProtectedWrite::Named)
    );
    assert_eq!(shell("echo x > /c/work/repo/notes.txt", None), None);
    assert_eq!(
        shell("echo x > /d/Users/x/.claude/settings.json", None),
        None
    );
    let write = |path: &str| {
        protected_file_write(
            root,
            protected,
            "write",
            &json!({"filePath": path, "content": "x"}),
        )
    };
    assert_eq!(
        write(r"\\?\C:\Users\x\.claude\settings.json"),
        Some(ProtectedWrite::Named)
    );
    assert_eq!(write(r"\\?\C:\work\repo\notes.txt"), None);
    // A `\\?\` path on another drive is placed by its plain spelling, so it is no match.
    assert_eq!(write(r"\\?\D:\x\settings.json"), None);
}

/// On a Windows host, a Git Bash path in a shell line whose drive reading cannot be placed
/// counts as a protected write, even when its `Path::join` reading is placed.
#[cfg(windows)]
#[test]
fn protected_files_count_git_bash_paths_that_cannot_be_placed() {
    use adlc_paths::decide::{ProtectedWrite, protected_file_write};
    use adlc_paths::normalise::short_names::{Lookup, with_model_disk};
    let root = std::path::Path::new(r"C:\work\repo");
    let protected = std::path::Path::new(r"C:\Users\x\.claude\settings.json");
    let shell = |command: &str| {
        protected_file_write(root, protected, "bash", &json!({ "command": command }))
    };
    let model = |path: &str| {
        if path.to_ascii_lowercase().ends_with("/locked~1") {
            Lookup::Failed
        } else {
            Lookup::Missing
        }
    };
    for command in [
        "echo x > /c/Users/LOCKED~1/.claude/settings.json",
        "echo x > /cygdrive/c/Users/LOCKED~1/x.txt",
        "echo x > C:/Users/LOCKED~1/.claude/settings.json",
    ] {
        assert_eq!(
            with_model_disk(model, || shell(command)),
            Some(ProtectedWrite::Named),
            "{command}"
        );
    }
    // A path that every reading places stays no match.
    assert_eq!(
        with_model_disk(model, || shell("echo x > /c/work/repo/NEW~1.txt")),
        None
    );
}
