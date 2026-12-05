//! Contract §8 states that a denial of a line the guard cannot read names no verb when no
//! word of the line is an agent verb. A build line whose only `adlc-next` call is
//! `--version` must not be refused as naming `start`. A vector pins that denial, and the
//! nearby forms with a real verb word or an expansion in the `adlc-next` command, which
//! are still denied and still name the verb.

use adlc_conformance::vectors;
use std::fs;

const ID: &str = "claude-code.unread-line-names-no-verb";

#[test]
fn contract_states_that_an_unread_line_names_no_verb_it_lacks() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let text = contract.split_whitespace().collect::<Vec<_>>().join(" ");
    for says in [
        "The denial names no verb in this case: it says \"No word of the line is an adlc-next verb\", and it names why the core cannot prove the folder.",
        "The `claude-code.unread-line-names-no-verb` [vector](../conformance/vectors/adapter/claude-code.jsonl) pins this.",
    ] {
        assert!(text.contains(says), "§8 must say {says}");
    }
}

#[test]
fn the_vector_pins_the_cause_and_keeps_a_real_verb_denied() {
    let case = vectors::load("adapter/claude-code.jsonl")
        .unwrap()
        .into_iter()
        .find(|case| case.value["id"] == ID)
        .unwrap_or_else(|| panic!("vector {ID}"));
    let steps = case.value["steps"].as_array().unwrap();
    let texts = |expect: &serde_json::Value, key: &str| -> Vec<String> {
        expect[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|text| text.as_str().map(str::to_string))
            .collect()
    };
    let mut unread = 0;
    let mut real = 0;
    for step in steps {
        let command = step["input"]["tool_input"]["command"].as_str().unwrap();
        let expect = &step["expect"];
        assert_eq!(expect["output"], "deny", "{command} stays denied");
        let includes = texts(expect, "includes");
        assert!(
            includes
                .iter()
                .any(|t| t == "cannot prove the folder it runs in"),
            "{command} names the unread line as the cause"
        );
        if includes.iter().any(|t| t == "verb `start`") {
            real += 1;
            assert!(
                texts(expect, "excludes")
                    .iter()
                    .any(|t| t == "No word of the line"),
                "{command} names its verb, not the missing one"
            );
        } else {
            unread += 1;
            assert!(!command.contains(" start"), "{command} has no verb word");
            assert!(
                includes
                    .iter()
                    .any(|t| t == "No word of the line is an adlc-next verb"),
                "{command}"
            );
            assert!(
                texts(expect, "excludes").iter().any(|t| t == "`start`"),
                "{command} must not name `start`"
            );
        }
    }
    assert!(
        steps.iter().any(|step| {
            step["input"]["tool_input"]["command"]
                .as_str()
                .is_some_and(|c| c.contains("adlc-next --version") && c.contains("$("))
        }),
        "a step pins the build line with `adlc-next --version`"
    );
    assert!(
        unread >= 2 && real >= 2,
        "steps: {unread} unread, {real} real"
    );
}
