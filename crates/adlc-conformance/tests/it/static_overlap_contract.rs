//! Contract: build runs the shipped static commands beside its tests, `static-checks`
//! reuses only their passes on the same files and config, and the statement names
//! each reused check with its time.

use adlc_conformance::vectors;
use std::fs;

fn section<'a>(contract: &'a str, heading: &str) -> &'a str {
    let start = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract must have {heading}"));
    let section = &contract[start..];
    &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)]
}

#[test]
fn contract_describes_static_checks_beside_build_tests() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let section = section(&contract, "#### Static checks beside build's tests");
    for text in [
        "A pack marks such a check with `\"besideTests\": true`",
        "The check must run no project code and write nothing",
        "The\n  Rust pack marks `format`",
        "The TypeScript pack marks `typecheck`",
        "Clippy is not marked",
        "Only the shipped command runs beside the tests",
        "A `.adlc/config.json` override and a package script can change\n  files",
        "Lint checks and rule-pack checks also run only there",
        "Only the `build` step runs them",
        "Then no static command runs beside\n  the tests",
        "The core waits for every static command before `build` replies",
        "A failed static command does not refuse `build`",
        "`static-overlap.json`",
        "A failed static command is not kept",
        "A timeout or a stop by a signal counts as a failure",
        "never in the work tree",
        "untracked files that are not ignored included, before the static commands start",
        "It keeps the passes only when the two reads are\n  equal",
        "It never makes a check pass or refuse",
        "A missing file, a link or another file that is not a regular\nfile, bytes that do not parse, an unknown schema",
        "A failed write keeps nothing",
        "The changed files and their contents are the same as when `build` passed",
        "`.adlc/config.json` is the same",
        "The check runs the same command for the same files",
        "Otherwise `static-checks` runs the command as usual",
        "It always runs the other checks, the lint checks and the tree\ncheck",
        "`reused-static-checks`",
        "has no entry, so its bytes stay the same",
        "with kind `static`",
    ] {
        assert!(section.contains(text), "section must describe {text}");
    }
    for field in [
        "| `schema` | `adlc.static-overlap/1` |",
        "| `step` | `build`",
        "| `tree` |",
        "| `configDigest` |",
        "| `checks` | For each reused check: `check`, `command` and `ms`",
    ] {
        assert!(section.contains(field), "section must list {field}");
    }
    assert!(
        contract.contains(
            "a marked shipped check that passed beside build's tests on the same files is reused (§11.1)"
        ),
        "the steps table must name the reuse"
    );
    assert!(
        contract.contains("A command check may set `\"besideTests\": true`. See \"Static checks beside build's tests\"."),
        "the static check fields must list besideTests"
    );
    assert!(
        contract.contains("`static-overlap.json` is a cache of the same kind"),
        "the run state section must name the cache"
    );
}

#[test]
fn the_pinning_tests_named_by_the_contract_exist() {
    let root = vectors::repo_root();
    let packs =
        fs::read_to_string(root.join("crates/adlc-packs/tests/it/static_overlap.rs")).unwrap();
    for name in [
        "fn build_runs_the_shipped_static_check_and_static_checks_reuses_its_pass",
        "fn the_static_check_runs_while_build_checks_run",
        "fn a_static_check_that_failed_beside_build_runs_again_and_refuses",
        "fn changed_files_after_build_run_the_static_check_again",
        "fn a_rebuild_inside_static_checks_runs_no_static_check_beside_it",
        "fn closed_command_starts_run_no_static_check_beside_build",
        "fn a_replaced_static_check_waits_for_static_checks",
        "fn the_pass_is_kept_in_the_run_state_folder_only",
        "fn a_static_check_that_timed_out_beside_build_is_not_kept",
        "fn a_damaged_cache_runs_every_check_and_refuses_nothing",
    ] {
        assert!(packs.contains(name), "missing pack test {name}");
    }
    for (file, name) in [
        (
            "crates/adlc-packs/tests/it/manifest.rs",
            "fn only_checks_that_run_no_project_code_run_beside_tests",
        ),
        (
            "crates/adlc-packs/tests/it/steps.rs",
            "fn static_checks_retest_code_changed_by_a_static_command",
        ),
        (
            "crates/adlc-packs/tests/it/steps.rs",
            "fn build_keeps_a_static_pass_when_the_tree_did_not_change",
        ),
        (
            "crates/adlc-packs/tests/it/steps.rs",
            "fn build_keeps_no_static_pass_when_the_tree_changed_while_it_ran",
        ),
    ] {
        let text = fs::read_to_string(root.join(file)).unwrap();
        assert!(text.contains(name), "missing {name} in {file}");
    }
    let core =
        fs::read_to_string(root.join("crates/adlc-core/tests/it/run_passes_gate.rs")).unwrap();
    assert!(core.contains(
        "fn static_checks_reuse_the_shipped_check_that_ran_beside_build_and_name_its_time"
    ));
}
