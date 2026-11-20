use adlc_packs::manifest;
#[cfg(unix)]
mod support;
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
        ("./vitest run", "./vitest related src.ts --run --bail=1", 1),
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
            "./pnpm exec -- ./vitest related src.ts --run --bail=1",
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
