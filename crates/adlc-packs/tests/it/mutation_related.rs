#[cfg(unix)]
use crate::support;
use adlc_packs::manifest;
#[cfg(unix)]
use {
    adlc_packs::{command, mutation::mutate_reply},
    serde_json::json,
    std::{fs, os::unix::fs::PermissionsExt, path::Path},
};

#[cfg(unix)]
#[test]
fn related_vitest_command_runs_only_after_a_passing_baseline_with_tests() {
    if !support::needs_node(
        "related_vitest_command_runs_only_after_a_passing_baseline_with_tests",
        false,
    ) {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "related").unwrap();
    let top = &scratch.path;
    fs::write(top.join("src.ts"), "export const answer = 42;\n").unwrap();
    fs::create_dir_all(top.join("node_modules/typescript/bin")).unwrap();
    fs::write(top.join("node_modules/typescript/bin/tsc"), "").unwrap();
    let script = "#!/bin/sh\nif [ \"$1\" = related ]; then\n  if grep -q '42;' src.ts; then printf 'baseline\\n' >> baselines; fi\n  case \"$MODE\" in fail) exit 1;; empty) printf 'No test files found\\n'; exit 0;; esac\n  [ \"$2\" = src.ts ] && [ \"$3\" = --run ] && [ \"$4\" = --bail=1 ] || exit 2\n  printf '      Tests  1 passed (1)\\n'\nfi\n";
    for name in ["vitest", "unknown"] {
        fs::write(top.join(name), script).unwrap();
        fs::set_permissions(top.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(
        top.join("pnpm"),
        "#!/bin/sh\n[ \"$1\" = exec ] && [ \"$2\" = -- ] || exit 2\nshift 2\nexec \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(top.join("pnpm"), fs::Permissions::from_mode(0o755)).unwrap();
    for (command, expected, baselines) in [
        (
            "./vitest run",
            "./vitest related src.ts --run --bail=1 --isolate",
            1,
        ),
        ("MODE=fail ./vitest run", "MODE=fail ./vitest run", 2),
        ("MODE=empty ./vitest run", "MODE=empty ./vitest run", 3),
        ("./unknown vitest run", "./unknown vitest run", 3),
        (
            "./vitest run --reporter=dot",
            "./vitest run --reporter=dot",
            3,
        ),
        (
            "./pnpm exec -- ./vitest run",
            "./pnpm exec -- ./vitest related src.ts --run --bail=1 --isolate",
            4,
        ),
    ] {
        let result = mutate_reply(
            &json!({"repo":top,"pack":"typescript","testCommand":command,
            "changed":[{"file":"src.ts","lines":null}]}),
        );
        let mutants = result["mutants"]
            .as_array()
            .unwrap_or_else(|| panic!("{result}"));
        assert!(!mutants.is_empty());
        for m in mutants {
            assert_eq!(m["command"], expected, "{result}");
            assert_eq!(
                m["tests"],
                if expected == command {
                    "selected"
                } else {
                    "related"
                }
            );
        }
        assert_eq!(
            fs::read_to_string(top.join("baselines"))
                .unwrap()
                .lines()
                .count(),
            baselines
        );
    }
}

#[cfg(unix)]
#[test]
fn related_jest_keeps_a_file_with_spaces_in_one_word() {
    if !support::needs_node("related_jest_keeps_a_file_with_spaces_in_one_word", false) {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "related-jest").unwrap();
    let top = &scratch.path;
    let file = "source file.ts";
    fs::write(top.join(file), "export const answer = 42;\n").unwrap();
    fs::create_dir_all(top.join("node_modules/typescript/bin")).unwrap();
    fs::write(top.join("node_modules/typescript/bin/tsc"), "").unwrap();
    let script = top.join("jest");
    fs::write(&script, "#!/bin/sh\nif [ \"$#\" -eq 0 ]; then exit 0; fi\n[ \"$1\" = --findRelatedTests ] && [ \"$2\" = 'source file.ts' ] && [ \"$3\" = --bail ] || exit 1\nprintf 'Tests:       1 passed, 1 total\\n'\n").unwrap();
    fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
    let result = mutate_reply(
        &json!({"repo":top,"pack":"typescript","testCommand":"./jest",
        "changed":[{"file":file,"lines":null}]}),
    );
    let mutants = result["mutants"]
        .as_array()
        .unwrap_or_else(|| panic!("{result}"));
    assert!(!mutants.is_empty());
    for m in mutants {
        let command = m["command"].as_str().unwrap_or_else(|| panic!("{m}"));
        assert_eq!(
            command::words(command),
            ["./jest", "--findRelatedTests", file, "--bail"]
        );
        assert_eq!(m["tests"], "related");
    }
}

#[cfg(unix)]
fn scoped_mutation_run(empty_baseline: bool) {
    if !support::needs_node(
        "scoped_related_runs_in_the_folder_and_falls_back_to_selected_without_tests",
        false,
    ) {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "related-scoped-e2e")
            .unwrap();
    let top = &scratch.path;
    fs::create_dir_all(top.join("packages/web/src")).unwrap();
    fs::write(
        top.join("packages/web/src/rows.ts"),
        "export const answer = 42;\n",
    )
    .unwrap();
    fs::create_dir_all(top.join("node_modules/typescript/bin")).unwrap();
    fs::write(top.join("node_modules/typescript/bin/tsc"), "").unwrap();
    let script = top.join("pnpm");
    fs::write(&script, "#!/bin/sh\n[ \"$1\" = --dir ] && [ \"$2\" = packages/web ] && [ \"$3\" = exec ] && [ \"$4\" = vitest ] || exit 2\ncd \"$2\" || exit 2\nshift 4\nprintf '%s\\n' \"$*\" >> ../../events\nif [ \"$1\" = related ]; then\n  [ \"$2\" = src/rows.ts ] && [ \"$3\" = --run ] && [ \"$4\" = --bail=1 ] || exit 2\n  if [ -f ../../empty ]; then printf 'No test files found\\n'; exit 0; fi\n  if grep -q '42;' src/rows.ts; then printf 'Tests  1 passed (1)\\n'; exit 0; fi\n  exit 1\nfi\n[ \"$1\" = run ] || exit 2\nif grep -q '42;' src/rows.ts; then exit 0; fi\nexit 1\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    if empty_baseline {
        fs::write(top.join("empty"), "").unwrap();
    }
    let selected = "./pnpm --dir packages/web exec vitest run";
    let related =
        "./pnpm --dir packages/web exec vitest related src/rows.ts --run --bail=1 --isolate";
    let result = mutate_reply(
        &json!({"repo":top,"pack":"typescript","testCommand":selected,
        "changed":[{"file":"packages/web/src/rows.ts","lines":null}]}),
    );
    let mutants = result["mutants"]
        .as_array()
        .unwrap_or_else(|| panic!("{result}"));
    assert!(!mutants.is_empty(), "{result}");
    let baseline = &result["relatedBaselines"][related];
    assert_eq!(baseline["passed"], !empty_baseline, "{result}");
    assert!(baseline["baselineMs"].is_u64(), "{result}");
    if !empty_baseline {
        assert_eq!(baseline["command"], related, "{result}");
        assert_eq!(baseline["key"], "", "{result}");
    }
    for mutant in mutants {
        assert_eq!(
            mutant["command"],
            if empty_baseline { selected } else { related },
            "{result}"
        );
        assert_eq!(
            mutant["tests"],
            if empty_baseline {
                "selected"
            } else {
                "related"
            },
            "{result}"
        );
        assert_eq!(mutant["outcome"], "killed", "{result}");
    }
    let events = fs::read_to_string(top.join("events")).unwrap();
    assert!(
        events
            .lines()
            .any(|line| line == "related src/rows.ts --run --bail=1 --isolate"),
        "{events}"
    );
}

#[cfg(unix)]
#[test]
fn scoped_related_runs_in_the_folder_and_falls_back_to_selected_without_tests() {
    scoped_mutation_run(false);
    scoped_mutation_run(true);
}

#[test]
fn built_in_test_patterns_cover_component_tests_and_rust_tests_rs() {
    let packs = manifest::builtin().unwrap();
    for (pack, paths) in [
        (
            "typescript",
            &[
                "a.test.tsx",
                "nested/a.spec.tsx",
                "a.test.jsx",
                "nested/a.spec.jsx",
            ][..],
        ),
        ("rust", &["tests.rs", "src/tests.rs"][..]),
    ] {
        let pack = packs.iter().find(|p| p.id == pack).unwrap();
        let missing: Vec<_> = paths.iter().filter(|p| !pack.is_test(p)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}

/// Writes a small offline workspace where `app` uses `base`. `unified` adds `tool`, which
/// uses neither but turns on a feature of `shared`, a crate that `base` uses.
#[cfg(unix)]
fn cargo_workspace(name: &str, unified: bool) -> adlc_conformance::fixture::Scratch {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), name).unwrap();
    let top = &scratch.path;
    let crates: &[&str] = if unified {
        &["base", "app", "shared", "tool"]
    } else {
        &["base", "app"]
    };
    for dir in crates {
        fs::create_dir_all(top.join(dir).join("src")).unwrap();
    }
    let members = crates
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    fs::write(
        top.join("Cargo.toml"),
        format!("[workspace]\nresolver = \"2\"\nmembers = [{members}]\n"),
    )
    .unwrap();
    let package = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    let base_deps = if unified {
        "\n[dependencies]\nshared = { path = \"../shared\" }\n"
    } else {
        ""
    };
    fs::write(
        top.join("base/Cargo.toml"),
        format!("{}\n[features]\nextra = []\n{base_deps}", package("base")),
    )
    .unwrap();
    fs::write(
        top.join("base/src/lib.rs"),
        "pub fn fee(weight: u32) -> u32 {\n    if weight > 30 {\n        return 9;\n    }\n    4\n}\n\n#[cfg(test)]\nmod checks {\n    #[test]\n    fn heavy() {\n        assert_eq!(super::fee(31), 9);\n        assert_eq!(super::fee(30), 4);\n    }\n}\n",
    )
    .unwrap();
    fs::write(
        top.join("app/Cargo.toml"),
        format!(
            "{}\n[dependencies]\nbase = {{ path = \"../base\" }}\n",
            package("app")
        ),
    )
    .unwrap();
    fs::write(top.join("app/src/lib.rs"), "pub use base::fee;\n").unwrap();
    if unified {
        fs::write(
            top.join("shared/Cargo.toml"),
            format!("{}\n[features]\nextra = []\n", package("shared")),
        )
        .unwrap();
        fs::write(top.join("shared/src/lib.rs"), "").unwrap();
        fs::write(
            top.join("tool/Cargo.toml"),
            format!(
                "{}\n[dependencies]\nshared = {{ path = \"../shared\", features = [\"extra\"] }}\n",
                package("tool")
            ),
        )
        .unwrap();
        fs::write(top.join("tool/src/lib.rs"), "").unwrap();
    }
    scratch
}

#[cfg(unix)]
fn cargo_mutation(top: &Path) -> serde_json::Value {
    cargo_mutation_with(top, "cargo test", "base/src/lib.rs")
}

#[cfg(unix)]
fn cargo_mutation_with(top: &Path, command: &str, file: &str) -> serde_json::Value {
    let result = mutate_reply(&json!({"repo":top,"pack":"rust","testCommand":command,
        "changed":[{"file":file,"lines":null}]}));
    assert!(
        result["mutants"].as_array().is_some_and(|m| !m.is_empty()),
        "{result}"
    );
    result
}

#[cfg(unix)]
#[test]
fn rust_related_falls_back_when_the_workspace_turns_on_other_features() {
    let scratch = cargo_workspace("related-cargo-unified", true);
    let result = cargo_mutation(&scratch.path);
    let baseline = &result["relatedBaselines"]["cargo test -p base -p app"];
    assert_eq!(baseline["sameBuild"], false, "{result}");
    assert_eq!(baseline["passed"], false, "{result}");
    for mutant in result["mutants"].as_array().unwrap() {
        assert_eq!(mutant["command"], "cargo test", "{result}");
        assert_eq!(mutant["tests"], "selected", "{result}");
    }
}

/// Adds a crate `solo` that no other crate uses, with a test of its own.
#[cfg(unix)]
fn add_solo(top: &Path) {
    fs::create_dir_all(top.join("solo/src")).unwrap();
    fs::write(
        top.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"base\", \"app\", \"solo\"]\n",
    )
    .unwrap();
    fs::write(
        top.join("solo/Cargo.toml"),
        "[package]\nname = \"solo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        top.join("solo/src/lib.rs"),
        "pub fn half(n: u32) -> u32 {\n    n / 2\n}\n\n#[cfg(test)]\nmod checks {\n    #[test]\n    fn halves() {\n        assert_eq!(super::half(8), 4);\n    }\n}\n",
    )
    .unwrap();
}

#[cfg(unix)]
fn assert_every_mutant_runs(result: &serde_json::Value, command: &str, tests: &str) {
    let mutants = result["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty(), "{result}");
    for mutant in mutants {
        assert_eq!(mutant["command"], command, "{result}");
        assert_eq!(mutant["tests"], tests, "{result}");
    }
}

#[cfg(unix)]
#[test]
fn rust_related_runs_only_the_tested_crates_that_depend_on_the_mutated_crate() {
    let scratch = cargo_workspace("related-cargo-dependents", false);
    let top = &scratch.path;
    add_solo(top);
    // `app` uses `base`, so its tests can kill a mutant of `base` and run too. `solo` uses
    // neither, so a mutant in `solo` runs only its own tests, and a mutant in `base` never
    // runs the tests of `solo`.
    for (command, file, related) in [
        ("cargo test", "base/src/lib.rs", "cargo test -p base -p app"),
        (
            "cargo test --offline -p solo -p base --package app",
            "solo/src/lib.rs",
            "cargo test -p solo --offline",
        ),
        (
            "cargo test --workspace --offline",
            "base/src/lib.rs",
            "cargo test -p base -p app --offline",
        ),
        (
            "cargo test -p base -p solo",
            "base/src/lib.rs",
            "cargo test -p base",
        ),
        (
            "cargo test -p app -p solo -p base",
            "base/src/lib.rs",
            "cargo test -p base -p app",
        ),
    ] {
        let result = cargo_mutation_with(top, command, file);
        let baseline = &result["relatedBaselines"][related];
        assert_eq!(baseline["passed"], true, "{command}: {result}");
        if command == "cargo test" {
            assert_eq!(baseline["sameBuild"], true, "{command}: {result}");
        }
        if file == "solo/src/lib.rs" {
            assert_eq!(
                result["relatedBaselines"].as_object().unwrap().len(),
                1,
                "{command}: {result}"
            );
        }
        assert_every_mutant_runs(&result, related, "related");
    }
}

#[cfg(unix)]
#[test]
fn rust_related_falls_back_on_a_word_the_options_do_not_name_or_on_every_selected_package() {
    let scratch = cargo_workspace("related-cargo-unknown", false);
    let top = &scratch.path;
    // `app` uses `base`, so a mutant of `base` needs both. The first two commands already
    // run exactly those, and a related baseline would add nothing. The rest have a word
    // that the options do not name.
    for command in [
        "cargo test -p base -p app",
        "cargo test --offline",
        "cargo test --offline --release",
        "cargo test -p base --features extra",
        "cargo test --offline -- --nocapture",
    ] {
        let result = cargo_mutation_with(top, command, "base/src/lib.rs");
        assert_eq!(result["relatedBaselines"], json!({}), "{command}: {result}");
        assert_every_mutant_runs(&result, command, "selected");
        if command == "cargo test -p base -p app" {
            assert_stage_times(&result);
        }
    }
}

#[cfg(unix)]
#[test]
fn rust_mutant_run_stops_at_the_first_failed_test() {
    let scratch = cargo_workspace("related-cargo-stop", false);
    let top = &scratch.path;
    // A test beside the killing one that is slow under a mutant of line 5. The kill must
    // not wait for it. The baselines see no mutant, so they do not wait either.
    let source = fs::read_to_string(top.join("base/src/lib.rs")).unwrap();
    fs::write(
        top.join("base/src/lib.rs"),
        source.replace(
            "mod checks {\n",
            "mod checks {\n    #[test]\n    fn slow() {\n        if super::fee(30) != 4 {\n            std::thread::sleep(std::time::Duration::from_secs(20));\n        }\n    }\n",
        ),
    )
    .unwrap();
    let result = mutate_reply(
        &json!({"repo":top,"pack":"rust","testCommand":"cargo test -p base",
        "changed":[{"file":"base/src/lib.rs","lines":[5]}]}),
    );
    let mutants = result["mutants"]
        .as_array()
        .unwrap_or_else(|| panic!("{result}"));
    assert!(!mutants.is_empty(), "{result}");
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed", "{result}");
        assert_eq!(
            mutant["stoppedAt"], "test checks::heavy ... FAILED",
            "{result}"
        );
        assert_eq!(mutant["syntaxCheck"]["status"], "not-run", "{result}");
        assert!(mutant["ms"].as_u64().unwrap() < 15_000, "{result}");
    }
    // A `--` word can pass options that print test output, so the run goes to its end.
    let result = mutate_reply(
        &json!({"repo":top,"pack":"rust","testCommand":"cargo test -p base -- --test-threads 2",
        "changed":[{"file":"base/src/lib.rs","lines":[5]}]}),
    );
    for mutant in result["mutants"].as_array().unwrap() {
        assert_eq!(mutant["outcome"], "killed", "{result}");
        assert!(mutant.get("stoppedAt").is_none(), "{result}");
        assert!(mutant["ms"].as_u64().unwrap() >= 20_000, "{result}");
    }
}

#[cfg(unix)]
#[test]
fn a_test_that_prints_a_fake_failed_line_cannot_kill_a_mutant() {
    let scratch = cargo_workspace("related-cargo-fake-failure", false);
    let top = &scratch.path;
    // `liar` passes, but writes a failed-test line past libtest's capture when it sees a
    // mutant. `always` writes one in every run, the baseline included.
    for (name, condition) in [("liar", "super::fee(31) != 9"), ("always", "true")] {
        fs::write(
            top.join("base/src/lib.rs"),
            format!("pub fn fee(weight: u32) -> u32 {{\n    if weight > 30 {{\n        return 9;\n    }}\n    4\n}}\n\n#[cfg(test)]\nmod checks {{\n    #[test]\n    fn {name}() {{\n        use std::io::Write;\n        if {condition} {{\n            let mut out = std::fs::OpenOptions::new().write(true).open(\"/dev/stdout\").unwrap();\n            writeln!(out, \"test checks::{name} ... FAILED\").unwrap();\n        }}\n    }}\n}}\n"),
        )
        .unwrap();
        let result = mutate_reply(
            &json!({"repo":top,"pack":"rust","testCommand":"cargo test -p base",
            "changed":[{"file":"base/src/lib.rs","lines":[3]}]}),
        );
        let mutants = result["mutants"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: {result}"));
        assert!(!mutants.is_empty(), "{name}: {result}");
        for mutant in mutants {
            assert_eq!(mutant["outcome"], "survived", "{name}: {result}");
            assert!(mutant.get("stoppedAt").is_none(), "{name}: {result}");
        }
    }
}

/// The reply records the time of each stage.
#[cfg(unix)]
fn assert_stage_times(result: &serde_json::Value) {
    let stages = &result["stages"];
    let ms = |name: &str| {
        stages[name]
            .as_u64()
            .unwrap_or_else(|| panic!("{name}: {result}"))
    };
    let sequential = [
        "syntaxMs",
        "baselineMs",
        "relatedMs",
        "coverageMs",
        "switchedMs",
        "mutantsMs",
        "cleanupMs",
    ];
    assert!(ms("baselineMs") > 0, "{result}");
    // The stages run one after the other inside the reply.
    assert!(
        sequential.iter().map(|name| ms(name)).sum::<u64>() <= ms("totalMs"),
        "{result}"
    );
    // Each mutant's time is a part of the mutant loop, and the recheck proofs are a part of
    // each mutant's time.
    let mutants: u64 = result["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mutant| mutant["ms"].as_u64().unwrap_or(0))
        .sum();
    assert!(mutants <= ms("mutantsMs"), "{result}");
    assert!(ms("recheckMs") <= mutants, "{result}");
}
