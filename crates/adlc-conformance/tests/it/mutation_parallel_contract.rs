use adlc_conformance::vectors;
use serde_json::Value;
use std::fs;

fn pack(id: &str) -> Value {
    let root = vectors::repo_root();
    serde_json::from_slice(&fs::read(root.join("packs").join(id).join("pack.json")).unwrap())
        .unwrap()
}

#[test]
fn only_the_typescript_pack_allows_parallel_workers() {
    let shared = &pack("typescript")["mutation"]["parallel"]["shared"];
    assert_eq!(shared["dir"], "node_modules");
    assert_eq!(shared["nextTo"], "package.json");
    assert_eq!(
        shared["ownDirs"],
        serde_json::json!([".cache", ".vite", ".vitest"])
    );
    assert!(pack("rust")["mutation"].get("parallel").is_none());
}

#[test]
fn only_the_rust_switch_form_allows_workers_of_the_switched_build() {
    let rust = &pack("rust")["mutation"]["related"];
    assert_eq!(
        rust[0]["switch"]["workers"],
        serde_json::json!({"threads": "RUST_TEST_THREADS"})
    );
    let typescript = pack("typescript");
    let forms = typescript["mutation"]["related"].as_array().unwrap();
    assert!(
        forms
            .iter()
            .all(|form| form["switch"].get("workers").is_none())
    );
}

#[test]
fn parallel_workers_contract_names_its_rules_and_pinning_tests() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let section = contract
        .split("#### Mutation: parallel workers")
        .nth(1)
        .expect("contract has a parallel workers section")
        .split("\n#### ")
        .next()
        .unwrap();
    for text in [
        "`mutation.workers`",
        "an integer from 2 to 8, or `auto`. Absent means 1, and 1 turns workers off.",
        "`auto` is half of the cores that the core's process may use, from 1 to 8.",
        "the CPU quota of its cgroup",
        "The pack that owns the mutant's file has `mutation.parallel`.",
        "The TypeScript pack names `node_modules`\n  next to `package.json`",
        "no recheck plan and no covering tests",
        "system temporary folder",
        "`.cache`, `.vite` and `.vitest`",
        "its own restore journal",
        "never writes a mutant into the builder's tree",
        "runs that command once on its unmutated copy",
        "It keeps only a `killed`, `survived` or `unviable` outcome.",
        "none starts when the time left is shorter than the longest finished time",
        "keeps none of the workers' outcomes",
        "at the start of each mutation call",
        "`.adlc/config.json` at the run base",
        "as `mkdtemp` does",
        "`workers.json`",
        "never reuses",
        "after each mutant, the core compares the copy",
        "`adlc-next-mutants-`",
        "counts only when the worker runs the mutant again while no\nother worker runs a test",
        "a worker keeps a\n`survived` outcome as it is",
        "It does not see a write deeper inside\nan installed package.",
        "only when its target stays inside the tree",
        "These workers share the one copy and the one build, so nothing builds again.",
        "in the variable that `workers.threads`\n  names. The Rust pack names `RUST_TEST_THREADS`.",
        "While the workers run, the active file holds `workers`.",
        "the variable with the switch name and `_ON`",
        "It then sets the active file as the sequential loop\n  does, without the cap on threads",
        "It keeps only a `killed` or `survived`\n  outcome.",
        "A `killed` outcome counts only when the worker runs the mutant again alone\n  and gets `killed` again.",
        "A run among the others counts only when the file `stray` did not grow while it ran.",
        "The core compares every file of the copy, with its bytes and mode, before and after the workers.",
    ] {
        assert!(
            section.contains(text),
            "parallel workers section must say: {text}"
        );
    }
    let tests =
        fs::read_to_string(root.join("crates/adlc-packs/src/mutation/parallel_tests.rs")).unwrap();
    for name in [
        "workers_decide_the_same_verdicts_as_the_sequential_loop_and_never_write_the_builders_tree",
        "a_cut_batch_leaves_no_mutated_file_and_the_next_call_finishes_with_the_same_verdicts",
        "a_crashed_worker_leaves_its_mutant_to_the_others_and_the_sequential_loop",
        "a_copy_that_does_not_pass_unmutated_decides_nothing",
        "a_write_into_the_shared_modules_folder_discards_the_workers_verdicts",
        "a_test_that_changes_its_worker_copy_voids_that_verdict",
        "a_parent_folder_that_others_can_enter_is_refused_not_reused",
        "a_kill_under_load_counts_only_when_it_fails_again_alone",
        "a_tracked_link_that_leaves_the_tree_keeps_every_mutant_on_the_sequential_path",
    ] {
        assert!(section.contains(name), "contract must name {name}");
        assert!(
            tests.contains(&format!("fn {name}()")),
            "missing test {name}"
        );
    }
    let switched =
        fs::read_to_string(root.join("crates/adlc-packs/src/mutation/switched_tests.rs")).unwrap();
    for name in [
        "switched_workers_decide_the_same_verdicts_as_one_worker",
        "a_switched_kill_under_load_counts_only_when_it_fails_again_alone",
        "a_process_without_its_workers_value_makes_each_mutant_run_alone",
        "a_test_that_writes_into_the_shared_copy_discards_the_workers_verdicts",
        "workers_share_the_cores_and_need_two_mutants",
    ] {
        assert!(section.contains(name), "contract must name {name}");
        assert!(
            switched.contains(&format!("fn {name}()")),
            "missing test {name}"
        );
    }
    let real =
        fs::read_to_string(root.join("crates/adlc-packs/tests/it/mutation_switched.rs")).unwrap();
    assert!(section.contains("rust_workers_decide_the_same_verdicts_as_one_worker"));
    assert!(real.contains("fn rust_workers_decide_the_same_verdicts_as_one_worker()"));
    let settings = fs::read_to_string(root.join("crates/adlc-packs/tests/it/config.rs")).unwrap();
    assert!(section.contains("mutation_workers_can_follow_the_cores"));
    assert!(settings.contains("fn mutation_workers_can_follow_the_cores()"));
    let config = fs::read_to_string(root.join("docs/configuration.md")).unwrap();
    assert!(config.contains("| `mutation.workers` |"));
    assert!(config.contains("contract.md#mutation-parallel-workers"));
}

#[test]
fn guard_vectors_deny_writes_to_mutant_worker_copies() {
    let root = vectors::repo_root();
    let text =
        fs::read_to_string(root.join("conformance/vectors/path-rules/tool-before.jsonl")).unwrap();
    let vectors = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|vector| {
            vector["id"]
                .as_str()
                .unwrap()
                .starts_with("tool-before.mutant-worker-copy-")
        })
        .collect::<Vec<_>>();
    assert_eq!(vectors.len(), 3);
    assert!(vectors.iter().all(|v| v["expect"]["decision"] == "deny"));
    assert!(
        vectors
            .iter()
            .filter(|v| v["context"]["scratchpad"].is_string())
            .count()
            >= 2
    );
}
