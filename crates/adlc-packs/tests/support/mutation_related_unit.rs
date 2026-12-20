use crate::{
    manifest,
    mutation::{
        builtin,
        related::{Baselines, planned, prepare, verified_kill},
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
            None,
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
    let command = "./vitest related src.ts --run --bail=1 --isolate";
    assert_eq!(
        prepare(&mut records, Duration::from_secs(15))
            .get("src.ts")
            .map(String::as_str),
        Some(command)
    );
    let saved = json!({"key":key,"baselineMs":5,"relatedBaselines":records});
    assert!(verified_kill(
        &saved,
        &json!({"outcome":"killed","tests":"related","command":command})
    ));
}

#[test]
fn related_baseline_records_the_test_files_its_report_lists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-test-files").unwrap();
    let top = &scratch.path;
    let report = include_str!("../fixtures/vitest-3.2.4-related-pass.txt");
    fs::write(top.join("report.txt"), report).unwrap();
    let mutants = builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "src.ts".into(),
            bytes: b"export const answer = 42;\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    let command = "./vitest related src.ts --run --bail=1 --isolate";
    // A report whose file lines do not add up still passes, but lists no file.
    let partial = report.replace(" ✓ src/b.test.ts (1 test) 0ms\n", "");
    for (name, output, files) in [
        (
            "complete",
            report.to_owned(),
            Some(json!([{"file":"src/a.test.ts"},{"file":"src/b.test.ts"}])),
        ),
        ("partial", partial, None),
        ("summary only", "Tests  1 passed (1)\n".into(), None),
    ] {
        fs::write(top.join("report.txt"), output).unwrap();
        let runner = top.join("vitest");
        fs::write(&runner, "#!/bin/sh\ncat report.txt\n").unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
        let mut records = serde_json::Map::new();
        let related = prepare(
            top,
            None,
            manifest::builtin().unwrap(),
            "./vitest run",
            &mutants,
            Instant::now() + Duration::from_secs(15),
            Baselines {
                key: "this-key",
                records: &mut records,
            },
            || Ok(()),
        )
        .unwrap();
        assert_eq!(related["src.ts"], command, "{name}");
        let record = &records[command];
        assert_eq!(record["passed"], true, "{name}");
        assert_eq!(record.get("testFiles").cloned(), files, "{name}: {record}");
    }
    // A failing baseline vouches for nothing, so it lists no file.
    fs::write(top.join("report.txt"), report).unwrap();
    fs::write(top.join("vitest"), "#!/bin/sh\ncat report.txt\nexit 1\n").unwrap();
    let mut records = serde_json::Map::new();
    assert!(
        prepare(
            top,
            None,
            manifest::builtin().unwrap(),
            "./vitest run",
            &mutants,
            Instant::now() + Duration::from_secs(15),
            Baselines {
                key: "this-key",
                records: &mut records,
            },
            || Ok(()),
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(records[command]["passed"], false);
    assert!(records[command].get("testFiles").is_none());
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
    let command = "./vitest related src.ts --run --bail=1 --isolate";
    let key = "this-key";
    let prepare = |results: &mut serde_json::Map<String, Value>| {
        prepare(
            top,
            None,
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
        None,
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
        let expected = format!("{prefix} vitest related src/rows.ts --run --bail=1 --isolate");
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
        "./pnpm --dir 'packages/web app' exec vitest related src/rows.ts --run --bail=1 --isolate"
    );
    let (commands, _) = scoped_candidates(
        &scratch.path,
        "./pnpm --dir packages/web exec vitest run",
        "packages/web/-entry.ts",
    );
    assert_eq!(
        commands["packages/web/-entry.ts"],
        "./pnpm --dir packages/web exec vitest related ./-entry.ts --run --bail=1 --isolate"
    );
    let (commands, _) = scoped_candidates(
        &scratch.path,
        "./pnpm --dir 'packages/web' exec vitest run",
        "packages/web/src/file name.ts",
    );
    assert_eq!(
        commands["packages/web/src/file name.ts"],
        "./pnpm --dir packages/web exec vitest related 'src/file name.ts' --run --bail=1 --isolate"
    );
    let (commands, _) =
        scoped_candidates(&scratch.path, "./vitest run", "packages/web/src/rows.ts");
    assert_eq!(
        commands["packages/web/src/rows.ts"],
        "./vitest related packages/web/src/rows.ts --run --bail=1 --isolate"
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

const PACKAGE_LINE: &str = "core v0.1.0 (/w/crates/core) ";
const SELECTED_TREE: &str = "core v0.1.0 (/w/crates/core) \nserde v1.0.0 default,derive,std\ncli v0.1.0 (/w/crates/cli) \nserde v1.0.0 default,derive,std (*)\n";
const SELECTED_ROOTS: &str = "core v0.1.0 (/w/crates/core) \n\ncli v0.1.0 (/w/crates/cli) \n";

/// A stand-in program that prints the tree files of the fixture and logs each call.
fn package_fixture(name: &str) -> adlc_conformance::fixture::Scratch {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = adlc_conformance::fixture::Scratch::new(&root, name).unwrap();
    let top = &scratch.path;
    fs::create_dir_all(top.join("crates/core/src/deep")).unwrap();
    fs::write(
        top.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\n",
    )
    .unwrap();
    fs::write(
        top.join("crates/core/Cargo.toml"),
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\n\n[lib]\nname = \"other\"\n",
    )
    .unwrap();
    // The dependents listings read their own files, so the build checks below stay apart.
    let script = "#!/bin/sh\nprintf '%s\\n' \"$*\" >> calls\ncase \"$1\" in\n  tree)\n    case \"$*\" in *' -i '*) cat dependents; exit \"$(cat dependents-exit 2>/dev/null || echo 0)\";; *'{p} {f}'*) ;; *'{p}'*) cat roots-list; exit 0;; esac\n    case \"$*\" in *'--depth 0'*) set -- roots \"$@\";; *) set -- tree \"$@\";; esac\n    case \"$*\" in *' -p '*) cat \"$1-related\";; *) cat \"$1-selected\";; esac\n    exit \"$(cat tree-exit 2>/dev/null || echo 0)\";;\n  test) printf 'test result: ok. 1 passed; 0 failed\\n';;\n  *) exit 2;;\nesac\n";
    fs::write(top.join("cargo"), script).unwrap();
    fs::set_permissions(top.join("cargo"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(top.join("tree-selected"), SELECTED_TREE).unwrap();
    fs::write(top.join("roots-selected"), SELECTED_ROOTS).unwrap();
    fs::write(
        top.join("tree-related"),
        format!(
            "{PACKAGE_LINE}\nserde v1.0.0 default,derive,std\nserde v1.0.0 default,derive,std (*)\n"
        ),
    )
    .unwrap();
    fs::write(top.join("roots-related"), format!("{PACKAGE_LINE}\n")).unwrap();
    fs::write(top.join("dependents"), format!("{PACKAGE_LINE}\n")).unwrap();
    fs::write(top.join("roots-list"), SELECTED_ROOTS).unwrap();
    scratch
}

fn rust_mutants(file: &str) -> Vec<adlc_mutator::Mutant> {
    let mutants = builtin("rust")
        .unwrap()
        .generate(vec![Input {
            file: file.into(),
            bytes: b"pub fn answer() -> i32 {\n    42\n}\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(!mutants.is_empty());
    mutants
}

fn package_candidates(
    top: &Path,
    command: &str,
    files: &[&str],
) -> (
    std::collections::BTreeMap<String, String>,
    serde_json::Map<String, Value>,
) {
    let mutants: Vec<_> = files.iter().flat_map(|file| rust_mutants(file)).collect();
    let mut records = serde_json::Map::new();
    let result = prepare(
        top,
        None,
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

fn calls(top: &Path) -> Vec<String> {
    fs::read_to_string(top.join("calls"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

#[test]
fn package_form_runs_the_nearest_package_after_matching_builds() {
    let scratch = package_fixture("related-package-match");
    let top = &scratch.path;
    let (commands, records) = package_candidates(
        top,
        "./cargo test",
        &["crates/core/src/lib.rs", "crates/core/src/deep/mod.rs"],
    );
    let command = "./cargo test -p core";
    assert_eq!(commands["crates/core/src/lib.rs"], command);
    assert_eq!(commands["crates/core/src/deep/mod.rs"], command);
    assert_eq!(records[command]["sameBuild"], true, "{records:?}");
    let saved = json!({"key":"key","baselineMs":5,"relatedBaselines":records});
    assert!(verified_kill(
        &saved,
        &json!({"outcome":"killed","tests":"related","command":command})
    ));
    // Each selected tree and each related tree runs once, then the baseline runs once.
    assert_eq!(
        calls(top),
        [
            "tree -q --depth 0 --prefix none -f {p}",
            "tree -q -i core -e normal,build,dev --prefix none -f {p}",
            "tree -q --prefix none -f {p} {f}",
            "tree -q --prefix none -f {p} {f} -p core",
            "tree -q --depth 0 --prefix none -f {p} {f}",
            "tree -q --depth 0 --prefix none -f {p} {f} -p core",
            "test -p core",
        ]
    );
}

#[test]
fn package_form_with_other_features_cannot_make_a_related_kill() {
    for (name, file, text) in [
        // The package build turns off a feature that the selected build turns on.
        (
            "related-package-features",
            "tree-related",
            format!("{PACKAGE_LINE}\nserde v1.0.0 default,std\n"),
        ),
        // The package has other features of its own.
        (
            "related-package-own-features",
            "roots-related",
            "core v0.1.0 (/w/crates/core) extra\n".to_owned(),
        ),
        // The selected command does not test the package itself.
        (
            "related-package-not-a-root",
            "roots-selected",
            "cli v0.1.0 (/w/crates/cli) \n".to_owned(),
        ),
        // An empty related output shows nothing.
        ("related-package-empty", "tree-related", "\n".to_owned()),
        // A failed comparison is unclear.
        ("related-package-tree-fails", "tree-exit", "1".to_owned()),
    ] {
        let scratch = package_fixture(name);
        let top = &scratch.path;
        fs::write(top.join(file), text).unwrap();
        let (commands, records) =
            package_candidates(top, "./cargo test", &["crates/core/src/lib.rs"]);
        let command = "./cargo test -p core";
        assert!(commands.is_empty(), "{name}: {commands:?}");
        assert_eq!(
            records[command],
            json!({"baselineMs":records[command]["baselineMs"],"passed":false,"sameBuild":false}),
            "{name}"
        );
        assert!(
            !calls(top).iter().any(|call| call.starts_with("test")),
            "{name}: the related baseline must not run"
        );
        let saved = json!({"key":"key","baselineMs":5,"relatedBaselines":records});
        assert!(
            !verified_kill(
                &saved,
                &json!({"outcome":"killed","tests":"related","command":command})
            ),
            "{name}"
        );
    }
}

#[test]
fn package_form_falls_back_for_flags_and_unclear_manifests() {
    let scratch = package_fixture("related-package-unclear");
    let top = &scratch.path;
    for command in [
        "./cargo test --features extra",
        "./cargo test --all-features",
        "./cargo +stable test",
        "./cargo nextest run",
        // Only the options that the pack names may follow the runner.
        "./cargo test --release",
        "./cargo test --package=core",
        "./cargo test -p",
        "./cargo test -p -core",
        "./cargo test -p 'two words'",
        "./cargo test --offline -- --nocapture",
    ] {
        let (commands, records) = package_candidates(top, command, &["crates/core/src/lib.rs"]);
        assert!(
            commands.is_empty() && records.is_empty(),
            "{command}: {commands:?} {records:?}"
        );
    }
    let packs = manifest::builtin().unwrap();
    let plan = |file: &str| planned(top, None, packs, "./cargo test", &rust_mutants(file));
    let unclear = [
        ("virtual", "[workspace]\nmembers = []\n"),
        ("inherited", "[package]\nname.workspace = true\n"),
        ("twice", "[package]\nname = \"a\"\nname = \"b\"\n"),
        ("quoted", "[package]\nname = 'single'\n"),
        ("option", "[package]\nname = \"-p\"\n"),
        ("spaces", "[package]\nname = \"two words\"\n"),
        ("other-table", "[lib]\nname = \"lib\"\n"),
    ];
    for (folder, text) in unclear {
        fs::create_dir_all(top.join(folder).join("src")).unwrap();
        fs::write(top.join(folder).join("Cargo.toml"), text).unwrap();
        let file = format!("{folder}/src/lib.rs");
        assert!(plan(&file).is_empty(), "{folder}");
    }
    // A manifest in a nearer folder wins, even when it gives no name.
    fs::create_dir_all(top.join("crates/core/src/deep")).unwrap();
    fs::write(top.join("crates/core/src/deep/Cargo.toml"), "[workspace]\n").unwrap();
    assert!(plan("crates/core/src/deep/mod.rs").is_empty());
    assert_eq!(
        plan("crates/core/src/lib.rs")["crates/core/src/lib.rs"].command,
        "./cargo test -p core"
    );
    // A linked manifest or package folder is unclear.
    fs::create_dir_all(top.join("linked/src")).unwrap();
    std::os::unix::fs::symlink(
        top.join("crates/core/Cargo.toml"),
        top.join("linked/Cargo.toml"),
    )
    .unwrap();
    assert!(plan("linked/src/lib.rs").is_empty());
    std::os::unix::fs::symlink(top.join("crates/core"), top.join("alias")).unwrap();
    assert!(plan("alias/src/lib.rs").is_empty());
    // No manifest up to the repository root gives no package.
    fs::remove_file(top.join("Cargo.toml")).unwrap();
    assert!(plan("loose/src/lib.rs").is_empty());
}

#[test]
fn package_form_keeps_variable_assignments_on_every_command() {
    let scratch = package_fixture("related-package-assignments");
    let top = &scratch.path;
    let (commands, _) = package_candidates(
        top,
        "RUSTFLAGS='--cfg extra' ./cargo test",
        &["crates/core/src/lib.rs"],
    );
    assert_eq!(
        commands["crates/core/src/lib.rs"],
        "RUSTFLAGS='--cfg extra' ./cargo test -p core"
    );
    let plan = &planned(
        top,
        None,
        manifest::builtin().unwrap(),
        "RUSTFLAGS='--cfg extra' ./cargo test",
        &rust_mutants("crates/core/src/lib.rs"),
    )["crates/core/src/lib.rs"];
    assert!(
        plan.same_build.iter().all(|same| same
            .selected
            .starts_with("RUSTFLAGS='--cfg extra' ./cargo tree")
            && same
                .related
                .starts_with("RUSTFLAGS='--cfg extra' ./cargo tree")
            && same.related.ends_with(" -p core")),
        "{plan:?}"
    );
}

#[test]
fn package_form_narrows_a_scoped_command_and_keeps_its_options() {
    let scratch = package_fixture("related-package-scoped");
    let top = &scratch.path;
    let selected = "./cargo test --offline -p core --package cli";
    let (commands, records) = package_candidates(top, selected, &["crates/core/src/lib.rs"]);
    let command = "./cargo test -p core --offline";
    assert_eq!(commands["crates/core/src/lib.rs"], command);
    assert_eq!(records[command]["passed"], true, "{records:?}");
    // The listings and the selected trees run as the selected command; the related ones keep
    // only the options that do not pick packages.
    assert_eq!(
        calls(top),
        [
            "tree -q --depth 0 --prefix none -f {p} --offline -p core --package cli",
            "tree -q -i core -e normal,build,dev --prefix none -f {p} --offline -p core --package cli",
            "tree -q --prefix none -f {p} {f} --offline -p core --package cli",
            "tree -q --prefix none -f {p} {f} -p core --offline",
            "tree -q --depth 0 --prefix none -f {p} {f} --offline -p core --package cli",
            "tree -q --depth 0 --prefix none -f {p} {f} -p core --offline",
            "test -p core --offline",
        ]
    );
    let (commands, _) =
        package_candidates(top, "./cargo test --workspace", &["crates/core/src/lib.rs"]);
    assert_eq!(commands["crates/core/src/lib.rs"], "./cargo test -p core");
}

#[test]
fn package_form_adds_each_tested_dependent_and_no_other_package() {
    let scratch = package_fixture("related-package-dependents");
    let top = &scratch.path;
    // `cli` depends on `core` and is tested; `serde` is not tested, so it is no root.
    fs::write(
        top.join("dependents"),
        format!("{PACKAGE_LINE}\ncli v0.1.0 (/w/crates/cli) \nserde v1.0.0\ncli v0.1.0 (/w/crates/cli) (*)\n"),
    )
    .unwrap();
    fs::write(
        top.join("roots-list"),
        format!("{SELECTED_ROOTS}web v0.1.0 (/w/crates/web) \n"),
    )
    .unwrap();
    let (commands, records) = package_candidates(top, "./cargo test", &["crates/core/src/lib.rs"]);
    let command = "./cargo test -p core -p cli";
    assert_eq!(commands["crates/core/src/lib.rs"], command);
    assert_eq!(records[command]["sameBuild"], true, "{records:?}");
    let calls = calls(top);
    assert!(
        calls.contains(&"tree -q --prefix none -f {p} {f} -p core -p cli".to_owned())
            && calls.contains(&"test -p core -p cli".to_owned()),
        "{calls:?}"
    );
}

#[test]
fn package_form_runs_the_selected_command_when_the_dependents_are_unclear() {
    for (name, dependents, exit) in [
        ("related-dependents-fail", format!("{PACKAGE_LINE}\n"), "1"),
        ("related-dependents-empty", String::new(), "0"),
        (
            "related-dependents-without-package",
            "cli v0.1.0\n".into(),
            "0",
        ),
        (
            "related-dependents-odd-line",
            format!("{PACKAGE_LINE}\n-p v0\n"),
            "0",
        ),
    ] {
        let scratch = package_fixture(name);
        let top = &scratch.path;
        fs::write(top.join("dependents"), dependents).unwrap();
        fs::write(top.join("dependents-exit"), exit).unwrap();
        let (commands, records) =
            package_candidates(top, "./cargo test", &["crates/core/src/lib.rs"]);
        assert!(
            commands.is_empty() && records.is_empty(),
            "{name}: {commands:?} {records:?}"
        );
        assert!(
            !calls(top).iter().any(|call| call.starts_with("test")),
            "{name}: no related baseline may run"
        );
    }
    // When the package and its tested dependents are every tested package, the selected
    // command already runs them.
    let scratch = package_fixture("related-dependents-all");
    let top = &scratch.path;
    fs::write(
        top.join("dependents"),
        format!("{PACKAGE_LINE}\ncli v0.1.0 (/w/crates/cli) \n"),
    )
    .unwrap();
    let (commands, records) = package_candidates(top, "./cargo test", &["crates/core/src/lib.rs"]);
    assert!(commands.is_empty() && records.is_empty(), "{commands:?}");
    // A package that the selected command does not test has no related command either.
    let scratch = package_fixture("related-dependents-not-a-root");
    let top = &scratch.path;
    fs::write(top.join("roots-list"), "cli v0.1.0 (/w/crates/cli) \n").unwrap();
    let (commands, records) = package_candidates(top, "./cargo test", &["crates/core/src/lib.rs"]);
    assert!(commands.is_empty() && records.is_empty(), "{commands:?}");
}

/// Each row: the change to the fixture, the changed files, and the package command that
/// `build` selects for them, or a part of the reason that the core asks an agent.
#[test]
fn build_selects_the_packages_of_rust_changes_or_asks_an_agent() {
    type Row<'a> = (&'a str, fn(&Path), &'a [&'a str], Result<&'a str, &'a str>);
    fn append(top: &Path, file: &str, text: &str) {
        let path = top.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let before = fs::read_to_string(&path).unwrap_or_default();
        fs::write(path, format!("{before}{text}")).unwrap();
    }
    // `core` and `cli` are libraries in the fixture folder, and `web` is a third tested package.
    fn roots(top: &Path) {
        let line = |name: &str| {
            format!(
                "{name} v0.1.0 ({}) \n",
                top.join("crates").join(name).display()
            )
        };
        for name in ["cli", "web"] {
            fs::create_dir_all(top.join("crates").join(name)).unwrap();
            fs::write(
                top.join("crates").join(name).join("Cargo.toml"),
                format!("[package]\nname = \"{name}\"\n"),
            )
            .unwrap();
        }
        fs::write(
            top.join("roots-list"),
            format!("{}{}{}", line("core"), line("cli"), line("web")),
        )
        .unwrap();
    }
    let rows: &[Row] = &[
        (
            "a library with no tested dependent",
            |top| roots(top),
            &["crates/core/src/lib.rs", "crates/core/src/deep/mod.rs"],
            Ok("./cargo test -p core --offline"),
        ),
        (
            "a tested dependent",
            |top| {
                roots(top);
                fs::write(
                    top.join("dependents"),
                    format!("{PACKAGE_LINE}\ncli v0.1.0 (/w/crates/cli) \n"),
                )
                .unwrap();
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli --offline"),
        ),
        (
            "a program of the package keeps every tested package",
            |top| {
                roots(top);
                fs::write(top.join("crates/core/src/main.rs"), "fn main() {}\n").unwrap();
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "an example of the package keeps every tested package",
            |top| {
                roots(top);
                let manifest = top.join("crates/core/Cargo.toml");
                let text = fs::read_to_string(&manifest).unwrap();
                fs::write(manifest, format!("{text}\n[[example]]\nname = \"demo\"\n")).unwrap();
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "a bin table with a comment and spaces keeps every tested package",
            |top| {
                roots(top);
                append(
                    top,
                    "crates/core/Cargo.toml",
                    "\n[[ bin ]] # tool\nname = \"tool\"\n",
                );
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "an inline bin key before the first table keeps every tested package",
            |top| {
                roots(top);
                let manifest = top.join("crates/core/Cargo.toml");
                let text = fs::read_to_string(&manifest).unwrap();
                fs::write(manifest, format!("bin = [{{ name = \"tool\" }}]\n{text}")).unwrap();
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "a left-out package that includes a file of another package keeps every tested package",
            |top| {
                roots(top);
                append(
                    top,
                    "crates/web/src/lib.rs",
                    "include!(\"../../core/src/lib.rs\");\n",
                );
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "a left-out package with a module path into another package keeps every tested package",
            |top| {
                roots(top);
                append(
                    top,
                    "crates/web/src/lib.rs",
                    "#[path = \"../../core/src/deep/mod.rs\"]\nmod deep;\n",
                );
            },
            &["crates/core/src/deep/mod.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "a left-out package with a target path into another package keeps every tested package",
            |top| {
                roots(top);
                append(
                    top,
                    "crates/web/Cargo.toml",
                    "\n[[test]]\nname = \"t\"\npath = \"../core/tests/t.rs\"\n",
                );
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "a left-out package with a dependency path and an include of its own stays out",
            |top| {
                roots(top);
                append(
                    top,
                    "crates/web/Cargo.toml",
                    "\n[dependencies]\ncore = { path = \"../core\" }\n",
                );
                append(top, "crates/web/src/lib.rs", "include!(\"inner.rs\");\n");
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core --offline"),
        ),
        (
            "a package folder outside the repository keeps every tested package",
            |top| {
                fs::write(
                    top.join("roots-list"),
                    format!("{SELECTED_ROOTS}web v0.1.0 (/w/crates/web) \n"),
                )
                .unwrap()
            },
            &["crates/core/src/lib.rs"],
            Ok("./cargo test -p core -p cli -p web --offline"),
        ),
        (
            "a related build with other features",
            |top| {
                roots(top);
                fs::write(
                    top.join("tree-related"),
                    format!("{PACKAGE_LINE}\nserde v1.0.0 default,std\n"),
                )
                .unwrap();
            },
            &["crates/core/src/lib.rs"],
            Err("other features"),
        ),
        (
            "a failed dependents listing",
            |top| {
                roots(top);
                fs::write(top.join("dependents-exit"), "1").unwrap();
            },
            &["crates/core/src/lib.rs"],
            Err("package listings"),
        ),
        (
            "a file of no pack",
            |top| roots(top),
            &["crates/core/src/lib.rs", "crates/core/README.md"],
            Err("no pack owns the file"),
        ),
    ];
    for (index, (name, setup, files, expected)) in rows.iter().enumerate() {
        let scratch = package_fixture(&format!("related-build-package-{index}"));
        let top = &scratch.path;
        setup(top);
        let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
        let got = crate::mutation::related::package_command(
            top,
            manifest::builtin().unwrap(),
            "./cargo test --workspace --offline",
            &files,
            Instant::now() + Duration::from_secs(15),
            &crate::module_paths::package_reaches_outside,
        );
        match (expected, &got) {
            (Ok(command), Ok(got)) => assert_eq!(got, command, "{name}"),
            (Err(part), Err(why)) => assert!(why.contains(part), "{name}: {why}"),
            _ => panic!("{name}: {got:?}"),
        }
        // No row runs a test: the core only selects the command here.
        assert!(
            !calls(top).iter().any(|call| call.starts_with("test")),
            "{name}"
        );
        // A selected command passes the check of a later step.
        if let Ok(command) = &got {
            assert!(
                crate::mutation::related::package_subset(
                    top,
                    manifest::builtin().unwrap(),
                    "./cargo test --workspace --offline",
                    command
                ),
                "{name}"
            );
        }
    }
}
