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
