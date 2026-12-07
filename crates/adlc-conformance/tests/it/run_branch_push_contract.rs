//! The contract states when and how the core pushes the run branch after `done`.
use adlc_conformance::vectors;
use std::fs;

/// The text of a `####` section of the contract, with whitespace joined.
fn section(contract: &str, heading: &str) -> String {
    let from = contract
        .find(&format!("#### {heading}\n"))
        .unwrap_or_else(|| panic!("contract has #### {heading}"));
    let body = &contract[from + 5..];
    let to = body
        .find("\n#### ")
        .into_iter()
        .chain(body.find("\n### "))
        .min()
        .unwrap_or(body.len());
    body[..to].split_whitespace().collect::<Vec<_>>().join(" ")
}

fn assert_says(contract: &str, heading: &str, texts: &[&str]) {
    let body = section(contract, heading);
    for text in texts {
        assert!(body.contains(text), "{heading} must say: {text}");
    }
}

#[test]
fn contract_states_the_run_branch_push() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    assert_says(
        &contract,
        "The run branch at done",
        &[
            "The agent never pushes (§8). So the core pushes the run branch after `done`",
            "After each `done` reply of an open run, whatever its result: a pass, a refusal or a wait. Eval runs do not push.",
            "`\"cloud\"`, the default, pushes only in a Claude Code cloud session (§8). `true` pushes in every session. `false` never pushes.",
            "The core finds a cloud session from environment values, which any process can set. So the check only decides whether the core pushes. No check, statement or gate treats it as proof of where the run took place.",
            "HEAD differs from the last head that the core pushed.",
            "One spec, `<HEAD>:refs/heads/<run branch>`, to every push URL of origin, in either publication namespace. No other ref, no `+` spec and no force.",
            "When origin's run branch is not in HEAD's history, the core pushes nothing. It never replaces origin's branch.",
            "The core never pushes origin's default branch.",
            "A push never changes the reply's result. A failure adds `branchPush: {ok: false, message, next}` to the reply, and the next `done` tries again.",
            "A push adds `branchPush: {ok: true, head}`. A `done` that pushes nothing adds no field.",
        ],
    );
    assert_says(
        &contract,
        "Repository `publication.pushRunBranch`",
        &[
            "| `\"cloud\"`, or absent | Only in a Claude Code cloud session |",
            "| `true` | In every session |",
            "| `false` | Never |",
            "Any other value adds `branchPush` with `ok: false` and the fix to each `done` reply, and pushes nothing.",
        ],
    );
    assert_says(
        &contract,
        "Repository `publication.branchMirror`",
        &[
            "a key under `publication` other than `branchMirror` and `pushRunBranch`, refuses `start` with `config`.",
        ],
    );
    for test in [
        "crates/adlc-core/tests/it/run_branch_push.rs",
        "crates/adlc-evidence/tests/it/publication_probe.rs",
    ] {
        assert!(root.join(test).is_file(), "missing {test}");
    }
    let configuration = fs::read_to_string(root.join("docs/configuration.md")).unwrap();
    assert!(configuration.contains("| `publication.pushRunBranch` |"));
}

#[test]
fn contract_refuses_a_run_branch_inside_the_branch_mirror() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    assert_says(
        &contract,
        "The run branch",
        &[
            "`start` refuses with `publication-refused` for the owner on a branch named `adlc` or under `adlc/`, whatever namespace origin accepts.",
        ],
    );
}
