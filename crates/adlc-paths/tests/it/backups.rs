//! Transfer backups are writes, including when their names look like tests.
#![cfg(unix)]

use crate::table::{DENY, Want, expect, next, reason, report};
use adlc_conformance::fixture::Scratch;
use adlc_paths::decide::{StepContext, decide};
use adlc_paths::shell::{ShellTargets, targets};
use serde_json::json;
use std::fs;

fn repo() -> Scratch {
    let scratch = adlc_conformance::target_scratch!("backups");
    for dir in ["repo/src/a", "repo/tests/unit"] {
        fs::create_dir_all(scratch.path.join(dir)).unwrap();
    }
    for file in [
        "src/a.rs",
        "src/lib.rs",
        "src/b.rs",
        "src/a/fee_test",
        "src/-b",
        "tests/unit/fee",
        "tests/unit/fee_test.rs",
    ] {
        fs::write(scratch.path.join("repo").join(file), "").unwrap();
    }
    scratch
}

fn context(scratch: &Scratch) -> StepContext {
    StepContext {
        harness: "opencode".into(),
        root: scratch.path.join("repo").to_str().unwrap().into(),
        step: "build".into(),
        may_write: vec!["src/**".into(), "tests/**".into()],
        protected: vec!["tests/unit/fee_test.rs".into()],
        harness_owned: vec![],
        scratchpad: None,
    }
}

const PROTECTED: Want = reason(&["protected"]);

/// One row: group, mayWrite, protected, command and the expected decision.
type Row = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    String,
    Want,
);

#[test]
fn backup_writes_get_the_right_decision() {
    let fee: &[&str] = &["tests/unit/fee_test.rs"];
    let tilde: &[&str] = &["src/b.rs~"];
    let both: &[&str] = &["src/b.rs~", "src/b.rs.orig"];
    let src_tests: &[&str] = &["src/**", "tests/**"];
    let src: &[&str] = &["src/**"];
    // (group, mayWrite, protected, command, expected)
    let mut rows: Vec<Row> = Vec::new();
    for program in ["cp", "mv", "install"] {
        for suffix in [
            "-S _test.rs",
            "-S_test.rs",
            "--suffix=_test.rs",
            "--suffix _test.rs",
        ] {
            rows.push((
                "an explicit suffix cannot write a protected backup",
                src_tests,
                fee,
                format!("{program} {suffix} src/a.rs tests/unit/fee"),
                PROTECTED,
            ));
        }
        for args in [
            "-S .rs -t tests/unit src/a/fee_test",
            "-S .rs -ttests/unit src/a/fee_test",
            "-S .rs --target-directory=tests/unit src/a/fee_test",
            "-S .rs src/a/fee_test tests/unit/",
            "-S .rs src/a/fee_test tests/unit",
        ] {
            rows.push((
                "backup paths follow folder and ambiguous destination forms",
                src_tests,
                fee,
                format!("{program} {args}"),
                PROTECTED,
            ));
        }
        for flag in ["-b", "--backup", "--backup=simple", "--backup=never"] {
            rows.push((
                "the default simple backup suffix is checked",
                src_tests,
                tilde,
                format!("{program} {flag} src/a.rs src/b.rs"),
                PROTECTED,
            ));
        }
        for control in ["numbered", "t", "existing", "nil"] {
            rows.push((
                "numbered and existing backup names are denied",
                src_tests,
                fee,
                format!("{program} --backup={control} src/a.rs src/b.rs"),
                DENY,
            ));
        }
        for may_write in [src_tests, src] {
            for suffix in ["-S .orig", "-S.orig", "--suffix=.orig", "--suffix .orig"] {
                rows.push((
                    "a safe known backup suffix stays allowed",
                    may_write,
                    fee,
                    format!("{program} {suffix} src/a.rs src/b.rs"),
                    Want::Allow,
                ));
            }
        }
        for flags in [
            "--backup=none",
            "--backup=off",
            "--backup=none -S .orig",
            "-S .orig --backup=off",
        ] {
            rows.push((
                "disabled backup controls do not add backup writes",
                src_tests,
                both,
                format!("{program} {flags} src/a.rs src/b.rs"),
                Want::Allow,
            ));
        }
    }
    rows.push((
        "a slash in the suffix uses the default backup name or is unknown",
        src_tests,
        tilde,
        "cp -S nested/suffix src/a.rs src/b.rs".into(),
        DENY,
    ));
    for command in [
        "echo 'SIMPLE_BACKUP_SUFFIX=.rs' && cp src/a.rs src/b.rs",
        "echo 'VERSION_CONTROL=numbered' && cp src/a.rs src/b.rs",
        "cp -- src/-b src/b.rs",
    ] {
        rows.push((
            "backup names in content and flags after the option end are not options",
            src_tests,
            tilde,
            command.into(),
            Want::Allow,
        ));
    }
    for flag in ["-C", "-Cv", "-cC", "--compare", "--debug"] {
        rows.push((
            "a compare install does not move its destination parent",
            src_tests,
            fee,
            format!("mkdir -p src/d && ln -s ../lib.rs src/d/l && install {flag} src/a.rs src/d/"),
            Want::Allow,
        ));
    }
    rows.push((
        "a backup write cannot go through another new link",
        src_tests,
        fee,
        "ln -s lib.rs src/b.rs.orig && cp -S .orig src/a.rs src/b.rs".into(),
        next(&["separately"]),
    ));
    rows.push((
        "backing up a folder cannot carry a new link",
        src_tests,
        fee,
        "mkdir -p src/b && ln -s ../lib.rs src/b/l && mv -T -S .orig src/a src/b".into(),
        next(&["Make the link after the move or copy"]),
    ));

    let scratch = repo();
    let base = context(&scratch);
    let mut failures = Vec::new();
    for (group, may_write, protected, command, want) in rows {
        let mut ctx = base.clone();
        ctx.may_write = may_write.iter().map(|p| p.to_string()).collect();
        ctx.protected = protected.iter().map(|p| p.to_string()).collect();
        let got = decide(&ctx, "bash", &json!({ "command": command }));
        expect(&mut failures, format!("{group}: {command}"), got, want);
    }
    report(failures);
}

#[test]
fn backup_names_the_reader_cannot_know_are_unknown() {
    let mut commands = vec![
        // Backup variables make the whole line unknown.
        "SIMPLE_BACKUP_SUFFIX=.rs cp -b src/a.rs src/b.rs".to_string(),
        "VERSION_CONTROL=numbered cp -b src/a.rs src/b.rs".into(),
        "SIMPLE_BACKUP_SUFFIX=.rs; cp -b src/a.rs src/b.rs".into(),
        "cp -b src/a.rs src/b.rs; VERSION_CONTROL=numbered".into(),
        "export VERSION_CONTROL=numbered; cp -b src/a.rs src/b.rs".into(),
        "SIMPLE_BACKUP_SUFFIX='.rs' cp -b src/a.rs src/b.rs".into(),
        // Uncertain options.
        "cp -y -S .orig src/a.rs src/b.rs".into(),
        "mv --targ=src -b src/a.rs".into(),
        "install -y --suffix=.orig src/a.rs src/b.rs".into(),
        "cp --back=simple src/a.rs src/b.rs".into(),
        "cp --suff=.orig src/a.rs src/b.rs".into(),
    ];
    for program in ["cp", "mv", "install"] {
        for control in ["numbered", "t", "existing", "nil"] {
            commands.push(format!("{program} --backup={control} src/a.rs src/b.rs"));
        }
    }
    for command in &commands {
        assert!(
            matches!(targets(command, None), ShellTargets::Unknown { why } if !why.is_empty()),
            "{command}"
        );
    }
    match targets("cp -S .rs src/a/fee_test tests/unit", None) {
        ShellTargets::Known(paths) => {
            assert!(paths.iter().any(|path| path.raw == "tests/unit.rs"));
            assert!(
                paths
                    .iter()
                    .any(|path| path.raw == "tests/unit/fee_test.rs")
            );
        }
        ShellTargets::Unknown { why } => panic!("the backup paths are known: {why}"),
    }
}
