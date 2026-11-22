use crate::{
    manifest,
    mutation::{
        builtin,
        related::{Baselines, prepare, verified_kill},
    },
};
use adlc_mutator::Input;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};

#[test]
fn resume_runs_an_unrecorded_related_baseline_when_time_allows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root, "related-baseline-resume").unwrap();
    let top = &scratch.path;
    let runner = top.join("vitest");
    fs::write(&runner, "#!/bin/sh\nprintf 'Tests  1 passed (1)\\n'\n").unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let mutants = builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "src.ts".into(),
            bytes: b"export const answer = 42;\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    let mut records = serde_json::Map::new();
    let key = "this-key";
    let prepare = |records: &mut serde_json::Map<String, Value>, budget| {
        prepare(
            top,
            manifest::builtin().unwrap(),
            "./vitest run",
            &mutants,
            Instant::now() + budget,
            Baselines { key, records },
            || Ok(()),
        )
        .unwrap()
    };
    assert!(prepare(&mut records, Duration::ZERO).is_empty());
    assert!(records.is_empty());
    let command = "./vitest related src.ts --run --bail=1";
    assert_eq!(
        prepare(&mut records, Duration::from_secs(15))
            .get("src.ts")
            .map(String::as_str),
        Some(command)
    );
    let saved = json!({"key":key,"relatedBaselines":records});
    assert!(verified_kill(
        &saved,
        &json!({"outcome":"killed","tests":"related","command":command})
    ));
}

#[test]
fn resumed_related_baseline_must_belong_to_this_key_and_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-baseline").unwrap();
    let top = &scratch.path;
    // A baseline that ran would pass and enable the related command.
    let runner = top.join("vitest");
    fs::write(&runner, "#!/bin/sh\nprintf 'Tests  1 passed (1)\\n'\n").unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let mutants = builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "src.ts".into(),
            bytes: b"export const answer = 42;\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(!mutants.is_empty());
    let packs = manifest::builtin().unwrap();
    let command = "./vitest related src.ts --run --bail=1";
    let key = "this-key";
    let prepare = |results: &mut serde_json::Map<String, Value>| {
        prepare(
            top,
            packs,
            "./vitest run",
            &mutants,
            Instant::now() + Duration::from_secs(15),
            Baselines {
                key,
                records: results,
            },
            || Ok(()),
        )
        .unwrap()
    };
    let valid = json!({"baselineMs":10,"passed":true,"key":key,"command":command});
    assert_eq!(
        prepare(&mut [(command.into(), valid.clone())].into_iter().collect())["src.ts"],
        command
    );
    let mut wrong_key = valid.clone();
    wrong_key["key"] = json!("old-key");
    let mut wrong_command = valid.clone();
    wrong_command["command"] = json!("another command");
    let mut malformed = valid;
    malformed["baselineMs"] = Value::Null;
    let kill = json!({"outcome":"killed","tests":"related","command":command});
    assert!(!verified_kill(
        &json!({"key":key,"relatedBaselines":{}}),
        &kill
    ));
    for record in [wrong_key, wrong_command, malformed] {
        let mut results: serde_json::Map<_, _> = [(command.into(), record)].into_iter().collect();
        assert!(prepare(&mut results).is_empty(), "{results:?}");
        let saved = json!({"key":key,"relatedBaselines":results});
        assert!(!verified_kill(&saved, &kill));
    }
}

fn scoped_candidates(
    top: &Path,
    command: &str,
    file: &str,
) -> (
    std::collections::BTreeMap<String, String>,
    serde_json::Map<String, Value>,
) {
    let mutants = builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: file.into(),
            bytes: b"export const answer = 42;\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(!mutants.is_empty());
    let mut records = serde_json::Map::new();
    let result = prepare(
        top,
        manifest::builtin().unwrap(),
        command,
        &mutants,
        Instant::now() + Duration::from_secs(15),
        Baselines {
            key: "key",
            records: &mut records,
        },
        || Ok(()),
    )
    .unwrap();
    (result, records)
}

fn scoped_fixture(name: &str) -> adlc_conformance::fixture::Scratch {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = adlc_conformance::fixture::Scratch::new(&root, name).unwrap();
    fs::create_dir_all(scratch.path.join("packages/web/src")).unwrap();
    fs::create_dir_all(scratch.path.join("packages/web app/src")).unwrap();
    for name in ["pnpm", "yarn", "vitest"] {
        let path = scratch.path.join(name);
        fs::write(&path, "#!/bin/sh\nprintf 'Tests  1 passed (1)\\n'\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    scratch
}

#[test]
fn scoped_related_prefixes_rewrite_the_file_and_keep_command_words() {
    let scratch = scoped_fixture("related-scoped-forms");
    for prefix in [
        "./pnpm --dir packages/web exec",
        "./pnpm --dir packages/web exec --",
        "./pnpm -C packages/web exec",
        "./pnpm -C packages/web exec --",
        "./pnpm --dir ./packages/web/ exec",
    ] {
        let command = format!("{prefix} vitest run");
        let expected = format!("{prefix} vitest related src/rows.ts --run --bail=1");
        let (commands, _) = scoped_candidates(&scratch.path, &command, "packages/web/src/rows.ts");
        assert_eq!(
            commands.get("packages/web/src/rows.ts"),
            Some(&expected),
            "{command}"
        );
    }
    let (commands, _) = scoped_candidates(
        &scratch.path,
        "./pnpm --dir 'packages/web app' exec vitest run",
        "packages/web app/src/rows.ts",
    );
    assert_eq!(
        commands["packages/web app/src/rows.ts"],
        "./pnpm --dir 'packages/web app' exec vitest related src/rows.ts --run --bail=1"
    );
    let (commands, _) = scoped_candidates(
        &scratch.path,
        "./pnpm --dir packages/web exec vitest run",
        "packages/web/-entry.ts",
    );
    assert_eq!(
        commands["packages/web/-entry.ts"],
        "./pnpm --dir packages/web exec vitest related ./-entry.ts --run --bail=1"
    );
    let (commands, _) = scoped_candidates(
        &scratch.path,
        "./pnpm --dir 'packages/web' exec vitest run",
        "packages/web/src/file name.ts",
    );
    assert_eq!(
        commands["packages/web/src/file name.ts"],
        "./pnpm --dir packages/web exec vitest related 'src/file name.ts' --run --bail=1"
    );
    let (commands, _) =
        scoped_candidates(&scratch.path, "./vitest run", "packages/web/src/rows.ts");
    assert_eq!(
        commands["packages/web/src/rows.ts"],
        "./vitest related packages/web/src/rows.ts --run --bail=1"
    );
}

#[test]
fn yarn_cwd_falls_back_to_the_selected_command() {
    let scratch = scoped_fixture("related-yarn-cwd-fallback");
    for command in [
        "./yarn --cwd packages/web exec vitest run",
        "./yarn --cwd packages/web exec -- vitest run",
    ] {
        let (commands, records) =
            scoped_candidates(&scratch.path, command, "packages/web/src/rows.ts");
        assert!(
            commands.is_empty() && records.is_empty(),
            "{command}: {commands:?} {records:?}"
        );
    }
}

#[test]
fn scoped_related_falls_back_for_a_regular_file_folder() {
    let scratch = scoped_fixture("related-file-folder");
    fs::write(scratch.path.join("not-a-folder"), "data").unwrap();
    let (commands, records) = scoped_candidates(
        &scratch.path,
        "./pnpm --dir not-a-folder exec vitest run",
        "not-a-folder/rows.ts",
    );
    assert!(
        commands.is_empty() && records.is_empty(),
        "{commands:?} {records:?}"
    );
}

#[test]
fn scoped_related_falls_back_for_a_symlinked_parent() {
    let scratch = scoped_fixture("related-symlink-parent");
    std::os::unix::fs::symlink(scratch.path.join("packages"), scratch.path.join("alias")).unwrap();
    let (commands, records) = scoped_candidates(
        &scratch.path,
        "./pnpm --dir alias/web exec vitest run",
        "alias/web/src/rows.ts",
    );
    assert!(
        commands.is_empty() && records.is_empty(),
        "{commands:?} {records:?}"
    );
}

#[test]
fn scoped_related_rejects_unsafe_folders_and_unmatched_prefixes() {
    let scratch = scoped_fixture("related-scoped-invalid");
    std::os::unix::fs::symlink(
        scratch.path.join("packages/web"),
        scratch.path.join("linked"),
    )
    .unwrap();
    for (command, file) in [
        (
            "./pnpm --dir packages/web exec vitest run",
            "packages/other/src/rows.ts",
        ),
        (
            "./pnpm --dir packages/../web exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --dir packages/./web exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --dir /packages/web exec vitest run",
            "packages/web/src/rows.ts",
        ),
        ("./pnpm --dir -x exec vitest run", "-x/src/rows.ts"),
        ("./pnpm --dir linked exec vitest run", "linked/src/rows.ts"),
        (
            "./pnpm --dir packages/web exec vitest run",
            "packages/web-other/src/rows.ts",
        ),
        ("./pnpm --dir missing exec vitest run", "missing/rows.ts"),
        (
            "./pnpm --dir ././packages/web exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --dir 'packages/web\n' exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --dir 'packages/web\r' exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --dir 'packages/web\0' exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm exec --dir packages/web vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --filter web exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --dir 'packages\\web' exec vitest run",
            "packages/web/src/rows.ts",
        ),
        (
            "./pnpm --dir '' exec vitest run",
            "packages/web/src/rows.ts",
        ),
    ] {
        let (commands, records) = scoped_candidates(&scratch.path, command, file);
        assert!(
            commands.is_empty() && records.is_empty(),
            "{command}: {commands:?} {records:?}"
        );
    }
}
