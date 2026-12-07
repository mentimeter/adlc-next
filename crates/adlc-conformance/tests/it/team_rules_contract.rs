//! Contract: team rules come from the run base only, for every role, and
//! imports keep their limits (contract 11.2, "Team rules").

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
fn contract_states_the_team_rules() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let rules = section(&contract, "#### Team rules");
    for text in [
        "The core reads them from the run's base\ncommit only.",
        "A change never changes the rules that plan, build or review it.",
        "| Reviewers | The `REVIEW.md` in each ancestor folder of a changed path |",
        "| Planner and builder | Every `REVIEW.md` in the base | `team-rules.md` in the run's state folder |",
        "it refuses the dispatch with `state-io`. It never falls back to the working tree.",
        "A word `@<path>.md` outside code spans and fenced code blocks imports that file.",
        "The core reads each import from the base commit",
        "at most 8 files and at most 150 KB of imported text",
        "A path must stay inside the repository.",
        "The core never follows a symlink.",
        "The core never imports a path that the read rules block",
        "A skip never blocks a review.",
        "`ruleNotices`",
    ] {
        assert!(rules.contains(text), "Team rules must say {text}");
    }
    for (path, test) in [
        (
            "crates/adlc-review/tests/it/team_rules.rs",
            "fn team_rule_vectors_pass()",
        ),
        (
            "crates/adlc-review/tests/it/team_rules.rs",
            "fn imports_over_the_byte_limit_are_skipped_with_a_notice()",
        ),
        (
            "crates/adlc-review/tests/it/team_rules.rs",
            "fn roles_get_every_base_rule_file_and_never_the_working_tree()",
        ),
        (
            "crates/adlc-core/tests/it/team_rules.rs",
            "fn planner_gets_base_rules_and_never_branch_or_uncommitted_edits()",
        ),
        (
            "crates/adlc-core/tests/it/team_rules.rs",
            "fn builder_gets_base_rules_and_never_branch_or_uncommitted_edits()",
        ),
        (
            "crates/adlc-packs/src/team_rules.rs",
            "fn blocked_reads_hold_every_secret_file_name_glob()",
        ),
        (
            "crates/adlc-review/tests/it/team_rules.rs",
            "fn rule_control_vectors_pass()",
        ),
        (
            "crates/adlc-review/src/controls.rs",
            "fn no_control_lowers_or_drops_a_floor_finding()",
        ),
        (
            "crates/adlc-review/tests/it/team_rules.rs",
            "fn newer_rules_on_the_default_branch_add_a_notice_and_never_apply()",
        ),
    ] {
        let text = fs::read_to_string(root.join(path)).unwrap();
        assert!(text.contains(test), "{path} must keep {test}");
    }
}

#[test]
fn team_rule_vectors_cover_each_way_around_the_base() {
    let root = vectors::repo_root();
    let text =
        fs::read_to_string(root.join("conformance/vectors/review/team-rules.jsonl")).unwrap();
    for id in [
        "team-rules.branch-only-rules",
        "team-rules.uncommitted-rules",
        "team-rules.imported-from-branch",
        "team-rules.symlinked-import",
        "team-rules.symlinked-rule-file",
        "team-rules.symlinked-directory",
        "team-rules.outside",
        "team-rules.blocked",
        "team-rules.file-limit",
    ] {
        assert!(
            text.contains(&format!("\"id\":\"{id}\"")),
            "team-rules.jsonl must keep {id}"
        );
    }
}

#[test]
fn contract_states_rule_controls_and_freshness() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let controls = section(&contract, "#### Rule controls");
    for text in [
        "info string\n`adlc-review`",
        "| `severity` |",
        "| `exclude` |",
        "| `maxLow` |",
        "No control changes the severity of, excludes or caps a finding that the `security` or `contract` reviewer raised.",
        "an excluded path never hides a security finding.",
        "`ruleControls`",
        "applies nothing. It gets a notice in `ruleNotices`.",
    ] {
        assert!(controls.contains(text), "Rule controls must say {text}");
    }
    let freshness = section(&contract, "#### Rule freshness");
    for text in [
        "`rulesFrom`",
        "never fetches",
        "`Rules changed on <branch> since this run's base; rebase to use\n  them.`",
        "The core never switches to the newer rules.",
    ] {
        assert!(freshness.contains(text), "Rule freshness must say {text}");
    }
    let vectors =
        fs::read_to_string(root.join("conformance/vectors/review/rule-controls.jsonl")).unwrap();
    for id in [
        "rule-controls.floor-security",
        "rule-controls.floor-merged",
        "rule-controls.invalid",
    ] {
        assert!(
            vectors.contains(&format!("\"id\":\"{id}\"")),
            "rule-controls.jsonl must keep {id}"
        );
    }
}

#[test]
fn contract_states_team_lint_rules() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let lint = section(&contract, "#### Team lint rules");
    for text in [
        "info string `adlc-lint`",
        "from the run's base commit only",
        "Each rule id gets the prefix `team-`.",
        "A rule never checks a path outside\n  that folder.",
        "stays prose for the reviewers and gets a notice",
        "Team rules only add findings.",
        "`\"review\": {\"lintRules\": false}`",
    ] {
        assert!(lint.contains(text), "Team lint rules must say {text}");
    }
    assert!(contract.contains("the statement also has `pack:team`"));
    for (path, test) in [
        (
            "crates/adlc-packs/tests/it/steps.rs",
            "fn team_lint_vectors_pass()",
        ),
        (
            "crates/adlc-packs/tests/support/team_lint_step.rs",
            "fn a_base_team_rule_fails_static_checks_on_a_changed_line()",
        ),
        (
            "crates/adlc-packs/tests/support/team_lint_step.rs",
            "fn branch_only_and_uncommitted_team_rules_never_apply()",
        ),
        (
            "crates/adlc-packs/tests/support/team_lint_step.rs",
            "fn a_block_that_does_not_load_stays_prose_with_a_notice()",
        ),
    ] {
        let text = fs::read_to_string(root.join(path)).unwrap();
        assert!(text.contains(test), "{path} must keep {test}");
    }
}

#[test]
fn contract_states_the_review_eval() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let eval = section(&contract, "#### Review eval\n");
    for text in [
        "Head rules reach a packet only in this eval,\nnever in a run.",
        "The core reads them from the base commit only.",
        "| `needs-owner` | The change edits `.adlc/review-evals/` together with team rules. It never passes alone. |",
        "| `block` | Security catches drop, a new rule id has no probe that review catches, or a lint example fails. |",
        "`AI_GATEWAY_API_KEY`",
    ] {
        assert!(eval.contains(text), "Review eval must say {text}");
    }
    let verb = section(&contract, "#### Review eval: `adlc-next review-eval`");
    assert!(verb.contains("to 2.00 US dollars without it"));
    for (path, test) in [
        (
            "crates/adlc-review/tests/it/review_eval.rs",
            "fn weakened_rules_that_drop_a_security_catch_block()",
        ),
        (
            "crates/adlc-review/tests/it/review_eval.rs",
            "fn rules_and_examples_changed_together_need_the_owner_and_use_base_examples()",
        ),
        (
            "crates/adlc-review/tests/it/review_eval.rs",
            "fn a_new_rule_without_a_caught_probe_blocks()",
        ),
        (
            ".github/workflows/review-eval.yml",
            "secrets.AI_GATEWAY_API_KEY",
        ),
    ] {
        let text = fs::read_to_string(root.join(path)).unwrap();
        assert!(text.contains(test), "{path} must keep {test}");
    }
}

#[test]
fn contract_states_the_review_eval_in_runs_and_the_gate() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let run = section(&contract, "#### Review eval in a run");
    for text in [
        "Team rules are trust roots (§5)",
        "So a person approves every change to team rules",
        "one `review-eval` evidence entry",
        "`block` and `needs-owner` hand the step to the owner",
        "`partial` refuses the step and records nothing.",
        "`review.evalMaxCost`",
    ] {
        assert!(run.contains(text), "Review eval in a run must say {text}");
    }
    let gate = section(&contract, "#### Team rule changes");
    for text in [
        "`review-eval` evidence passed",
        "its `outcome` is `pass` or `warn`",
    ] {
        assert!(gate.contains(text), "Team rule changes must say {text}");
    }
    assert!(contract.contains("`**/REVIEW.md`"));
    let vectors = fs::read_to_string(root.join("conformance/vectors/signals/rules.jsonl")).unwrap();
    for id in [
        "signals.tr.review-rules",
        "signals.tr.review-import",
        "signals.tr.review-not-imported",
    ] {
        assert!(vectors.contains(&format!("\"id\":\"{id}\"")), "{id}");
    }
    assert!(contract.contains("A file that a base `REVIEW.md` imports"));
    for (path, test) in [
        (
            "crates/adlc-gate/tests/it/gate.rs",
            "fn a_change_to_team_rules_needs_a_passing_review_eval_on_its_review()",
        ),
        (
            "crates/adlc-review/tests/it/review_eval.rs",
            "fn a_blocked_eval_in_a_run_goes_to_the_owner()",
        ),
        (
            "crates/adlc-review/tests/it/review_eval.rs",
            "fn a_run_review_records_the_eval_of_a_rule_change()",
        ),
        (
            "crates/adlc-review/tests/it/review_eval.rs",
            "fn a_capped_eval_in_a_run_refuses_and_names_the_cap_setting()",
        ),
    ] {
        let text = fs::read_to_string(root.join(path)).unwrap();
        assert!(text.contains(test), "{path} must keep {test}");
    }
}
