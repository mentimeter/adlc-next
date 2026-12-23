use adlc_signals::{Diff, FileChange, RepoRules, SignalId, Status, diff_rules};

fn deterministic_behavior(path: &str, old: &str, new: &str) {
    let outcome = diff_rules(
        &Diff {
            base_links: vec![],
            base_rule_imports: vec![],
            base_paths: None,
            generated_rename_sources: Default::default(),
            files: vec![FileChange {
                path: path.into(),
                status: Status::Modified,
                old: Some(old.into()),
                new: Some(new.into()),
                binary: false,
                mode_changed: false,
                symlink_changed: false,
                old_link: false,
                new_link: false,
                generated: false,
                same_bytes: false,
            }],
        },
        &RepoRules::default(),
    );
    assert!(
        outcome.undecided.is_empty(),
        "{path}: {:?}",
        outcome.undecided
    );
    assert!(
        outcome
            .raised
            .iter()
            .any(|s| s.id == SignalId::BehaviorChange),
        "{path}"
    );
}

#[test]
fn token_rewraps_preserve_newline_significant_languages_and_line_comments() {
    for ext in [
        "sh", "bash", "zsh", "js", "mjs", "cjs", "jsx", "ts", "tsx", "rb", "go", "swift", "kt",
        "scala", "lua", "r",
    ] {
        deterministic_behavior(&format!("x.{ext}"), "first\nsecond", "first second");
    }
    for marker in ["//", "#", "--", ";;"] {
        deterministic_behavior(
            "x.rs",
            &format!("{marker} note\nexecute()"),
            &format!("{marker} note execute()"),
        );
    }
    deterministic_behavior(
        "deploy",
        "#!/bin/sh\nfirst\nsecond",
        "#!/bin/sh\nfirst second",
    );
}
#[test]
fn executable_doc_names_dependency_lists_and_fixture_text_are_code() {
    for path in [
        "src/CHANGELOG_writer.py",
        "LICENSE_check.sh",
        "CMakeLists.txt",
        "requirements.txt",
        "requirements-dev.txt",
        "constraints.txt",
        "constraints-build.txt",
        "tests/golden/expected.txt",
        "test/example.md",
        "testdata/input.rst",
        "fixtures/page.adoc",
        "golden/expected.markdown",
    ] {
        deterministic_behavior(path, "before", "after");
    }
    deterministic_behavior("fixtures/expected.txt", "a\nb", " a\nb ");
    for path in [
        "LICENSE",
        "LICENSE-MIT",
        "LICENSE.md",
        "CHANGELOG",
        "CHANGELOG-2026",
        "CHANGELOG.rst",
        "README.txt",
    ] {
        let reply = adlc_signals::conformance::rules_reply(
            &serde_json::json!({"phase":"diff","files":[{"path":path,"status":"M","old":"before","new":"after"}]}),
        );
        assert_eq!(reply["signals"], serde_json::json!([]), "{path}");
    }
}
#[test]
fn significant_indentation_and_trailing_whitespace_are_changes() {
    for path in ["makefile", "GNUmakefile"] {
        deterministic_behavior(path, "all:\n\trun", "all:\n    run");
    }
    for path in [
        "BUILD",
        "BUILD.bazel",
        "workspace",
        "x.bzl",
        "x.star",
        "a.coffee",
        "a.pyw",
    ] {
        deterministic_behavior(path, "x:\n    run", "x:\n  run");
    }
    for path in ["Makefile", "GNUmakefile", "rules.mk"] {
        deterministic_behavior(path, "X = a", "X = a ");
    }
    deterministic_behavior("deploy.sh", "deploy \\\nnext", "deploy \\ \nnext");
    deterministic_behavior("x.rs", "deploy \\\nnext", "deploy \\ \nnext");
    deterministic_behavior(
        "deploy.sh",
        "cat <<EOF\nhello\nEOF",
        "cat <<EOF\nhello\n EOF",
    );
}
#[test]
fn blank_lines_do_not_hide_significant_trailing_space_changes() {
    deterministic_behavior("Makefile", "X = a\nY = b", "\nX = a \nY = b");
    deterministic_behavior("deploy.sh", "deploy \\\nnext", "\ndeploy \\ \nnext");
    deterministic_behavior("x.rs", "deploy \\\nnext", "\ndeploy \\ \nnext");
}
#[test]
fn only_known_newline_insensitive_types_allow_token_rewraps() {
    for path in [
        "Dockerfile",
        ".env",
        "app.properties",
        "x.ini",
        "x.bat",
        "x.ps1",
        "x.fish",
        ".bashrc",
        "x.erl",
        "x.tex",
        "x.el",
        "x.f90",
        "build.gradle.kts",
        "x.groovy",
        "x.ex",
        "x.jl",
        "x.dart",
        "x.toml",
    ] {
        deterministic_behavior(path, "first\nsecond", "first second");
    }
    for shebang in ["#!/usr/bin/env node", "#!/bin/ksh", "#!/bin/sh"] {
        for path in ["bin/tool", "bin/tool.cmdx", "README.md"] {
            deterministic_behavior(
                path,
                &format!("{shebang}\nfirst"),
                &format!("{shebang}\n first"),
            );
        }
    }
    deterministic_behavior("x.c", "/* note\nexecute()", "/* note execute()");
}
#[test]
fn significant_carriage_return_positions_are_not_formatting() {
    for (path, old, new) in [
        ("x.sh", "echo a\n", "echo a\r\n"),
        ("Makefile", "all:\n\trun\n", "all:\r\n\trun\r\n"),
        ("x.c", "a \\\n", "a \\\r\n"),
    ] {
        deterministic_behavior(path, old, new);
        deterministic_behavior(path, new, old);
    }
}
#[test]
fn blank_line_edits_next_to_continuations_are_not_formatting() {
    for path in ["x.sh", ".bashrc"] {
        for (old, new) in [
            ("a \\\nb\n", "a \\\n\nb\n"),
            ("a\nb \\\nc\n", "a\n\nb \\\nc\n"),
        ] {
            deterministic_behavior(path, old, new);
            deterministic_behavior(path, new, old);
        }
    }
}
