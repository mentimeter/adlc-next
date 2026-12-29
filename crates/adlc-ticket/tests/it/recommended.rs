use adlc_ticket::{plan, program::Lookup};
use serde_json::{Value, json};

fn check(question: Value) -> Result<plan::Progress, plan::CheckError> {
    let top = adlc_conformance::target_scratch!("recommended");
    let run = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
    let change = top.join(format!(".adlc/changes/{run}"));
    let state = top.join("state");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    let mut ticket: Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    ticket["decisions"] = json!([]);
    std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(
        change.join("spec.md"),
        include_str!("../fixtures/specs/listed.md"),
    )
    .unwrap();
    std::fs::write(change.join("questions.json"), json!([question]).to_string()).unwrap();
    plan::check_step(
        &top,
        (run, run),
        &state,
        &[],
        &Lookup::from_env(&top),
        plan::Stage::Questions,
        &mut |_| Ok(None),
    )
}

fn question() -> Value {
    json!({"id":"D1","text":"Which format?","options":options(&["CSV", "TSV"]),"recommended":"CSV","reason":"Keeps rows portable."})
}

/// Options with labels and distinct effects.
fn options(labels: &[&str]) -> Value {
    labels
        .iter()
        .enumerate()
        .map(|(i, label)| json!({"label": label, "effect": format!("Effect {i} for users.")}))
        .collect()
}

fn refused(value: Value, expected: &str) {
    let Err(plan::CheckError::Problems(problems)) = check(value) else {
        panic!("expected question refusal");
    };
    assert!(
        problems
            .iter()
            .any(|p| p.message.contains("D1") && p.message.contains(expected)),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .all(|p| p.next.contains("D1") && p.next.contains("recommended"))
    );
}

#[test]
fn question_without_recommended_is_refused() {
    let mut q = question();
    q.as_object_mut().unwrap().remove("recommended");
    refused(q, "recommended is missing");
}

#[test]
fn recommended_must_match_exactly_one_option() {
    for (options, recommended, reason) in [
        (
            options(&["CSV", "TSV"]),
            "csv",
            "recommended must match exactly one option, byte for byte.",
        ),
        (
            options(&["CSV", "CSV"]),
            "CSV",
            "recommended must match exactly one option, byte for byte.",
        ),
        (options(&["CSV", "TSV", "TSV"]), "CSV", "options repeat."),
    ] {
        let mut q = question();
        q["options"] = options;
        q["recommended"] = json!(recommended);
        refused(q, reason);
    }
    assert!(matches!(check(question()), Ok(plan::Progress::Ask(_))));
}

#[test]
fn free_text_question_may_omit_recommended() {
    let mut q = question();
    q["options"] = json!([]);
    assert!(matches!(check(q.clone()), Ok(plan::Progress::Ask(_))));
    q.as_object_mut().unwrap().remove("recommended");
    assert!(matches!(check(q.clone()), Ok(plan::Progress::Ask(_))));
    q["recommended"] = json!(null);
    assert!(matches!(check(q.clone()), Ok(plan::Progress::Ask(_))));
    q["recommended"] = json!("");
    refused(q.clone(), "non-empty string");
    q["recommended"] = json!("State the goal.");
    assert!(matches!(check(q), Ok(plan::Progress::Ask(_))));
}

#[test]
fn reason_is_one_non_empty_line() {
    for reason in ["", " ", "first\nsecond", "first\rsecond"] {
        let mut q = question();
        q["reason"] = json!(reason);
        refused(q, "reason");
    }
}

#[test]
fn each_option_says_what_it_does_for_users() {
    let effect = |label: &str, effect: &str| json!({"label": label, "effect": effect});
    let cases = [
        (
            json!(["CSV", "TSV"]),
            "each option needs a non-empty label and effect.",
        ),
        (
            json!([effect("CSV", ""), effect("TSV", "Tabs.")]),
            "each option needs a non-empty label and effect.",
        ),
        (
            json!([{"label": "CSV"}, effect("TSV", "Tabs.")]),
            "each option needs a non-empty label and effect.",
        ),
        (
            json!([{"label": "CSV", "effect": "Commas.", "note": "x"}, effect("TSV", "Tabs.")]),
            "each option needs a non-empty label and effect.",
        ),
        (
            json!([effect("CSV", "Commas.")]),
            "one option is not a choice.",
        ),
        (
            json!([effect("CSV", "Same."), effect("TSV", "Same.")]),
            "two options have the same effect.",
        ),
        (
            json!([effect("CSV", "csv"), effect("TSV", "Tabs.")]),
            "an effect only repeats its label.",
        ),
    ];
    for (options, expected) in cases {
        let mut q = question();
        q["options"] = options;
        let Err(plan::CheckError::Problems(problems)) = check(q) else {
            panic!("expected a refusal: {expected}");
        };
        assert!(
            problems
                .iter()
                .any(|p| p.message == format!("Question D1: {expected}")
                    && p.next.contains("{label, effect}")),
            "{expected}: {problems:?}"
        );
    }
}

#[test]
fn a_question_keeps_its_effects_and_scope_flag() {
    let mut q = question();
    q["scopeOnly"] = json!(true);
    let Ok(plan::Progress::Ask(asked)) = check(q.clone()) else {
        panic!("expected the question");
    };
    assert_eq!(
        asked[0].effects,
        ["Effect 0 for users.", "Effect 1 for users."]
    );
    assert!(asked[0].scope_only);
    for flag in [json!("yes"), json!(1)] {
        q["scopeOnly"] = flag;
        assert!(matches!(
            check(q.clone()),
            Err(plan::CheckError::Problems(_))
        ));
    }
    let mut free = question();
    free["options"] = json!([]);
    free["scopeOnly"] = json!(true);
    assert!(matches!(check(free), Err(plan::CheckError::Problems(_))));
    // A question that the agent asked before keeps its flag, with or without options.
    for (name, options, flag, kept) in [
        (
            "with options",
            options(&["CSV", "TSV"]),
            json!(true),
            Some(true),
        ),
        ("free text", json!([]), json!(true), Some(true)),
        ("false", options(&["CSV", "TSV"]), json!(false), Some(false)),
        (
            "not a boolean",
            options(&["CSV", "TSV"]),
            json!("yes"),
            None,
        ),
    ] {
        let mut q = question();
        q["options"] = options;
        q["askedByAgent"] = flag;
        match (check(q), kept) {
            (Ok(plan::Progress::Ask(asked)), Some(kept)) => {
                assert_eq!(asked[0].asked_by_agent, kept, "{name}");
            }
            (Err(plan::CheckError::Problems(problems)), None) => assert!(
                problems
                    .iter()
                    .any(|p| p.message == "Question D1: askedByAgent must be true or false."),
                "{name}: {problems:?}"
            ),
            _ => panic!("{name}: unexpected result"),
        }
    }
    // A separate earlier answer belongs only to an explicitly marked question.
    for (name, flag, earlier, valid) in [
        // The owner's choice is one label; own words become an option first.
        (
            "custom answer",
            Some(true),
            json!("CSV, with a header\nOnly for new rows."),
            false,
        ),
        ("same as option", Some(true), json!("CSV"), true),
        ("other option", Some(true), json!("TSV"), true),
        (
            "list without multiple",
            Some(true),
            json!(["CSV", "TSV"]),
            false,
        ),
        ("unmarked", None, json!("CSV, with a header"), false),
        (
            "false flag",
            Some(false),
            json!("CSV, with a header"),
            false,
        ),
        ("empty", Some(true), json!(" \n "), false),
        ("null", Some(true), Value::Null, false),
        ("wrong type", Some(true), json!(["CSV"]), false),
    ] {
        let mut q = question();
        if let Some(flag) = flag {
            q["askedByAgent"] = json!(flag);
        }
        q["earlierAnswer"] = earlier.clone();
        match check(q) {
            Ok(plan::Progress::Ask(asked)) if valid => {
                assert_eq!(
                    asked[0].earlier_answer.as_deref(),
                    earlier.as_str(),
                    "{name}"
                );
                assert_eq!(asked[0].options, ["CSV", "TSV"], "{name}");
                assert_eq!(asked[0].recommended.as_deref(), Some("CSV"), "{name}");
            }
            Err(plan::CheckError::Problems(problems)) if !valid => assert!(
                problems
                    .iter()
                    .any(|p| p.message.contains("earlierAnswer") && p.next.contains("D1")),
                "{name}: {problems:?}"
            ),
            _ => panic!("{name}: unexpected result"),
        }
    }
    let mut q = question();
    q["askedByAgent"] = json!(true);
    q["earlierAnswer"] = json!("TSV");
    q["recommended"] = json!("not an option");
    refused(q, "recommended must match exactly one option");
}

/// What ADLC reads from a question after its label, marker, list and limit rules.
#[derive(Debug, PartialEq)]
struct Read {
    options: Vec<String>,
    recommended: Option<String>,
    earlier: Option<String>,
    multiple: bool,
    in_chat: bool,
}

#[test]
fn labels_markers_lists_and_limits() {
    let labels = |labels: &[&str]| labels.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let read = |options: &[&str], recommended: &str, earlier: Option<&str>, multiple, in_chat| {
        Ok(Read {
            options: labels(options),
            recommended: Some(recommended.into()),
            earlier: earlier.map(String::from),
            multiple,
            in_chat,
        })
    };
    let six = "Keep the old export for now";
    let cases: Vec<(&str, Value, Result<Read, &str>)> = vec![
        (
            "planner label with a marker",
            json!({"options": options(&["CSV (Recommended)", "TSV"])}),
            Err("holds a recommendation marker"),
        ),
        (
            "planner label with a bracket marker",
            json!({"options": options(&["CSV", "TSV [recommended]"])}),
            Err("holds a recommendation marker"),
        ),
        (
            "agent labels lose markers; the marked option is the advice",
            json!({"askedByAgent": true, "options": options(&["CSV", "TSV (Recommended)"]), "recommended": null}),
            read(&["CSV", "TSV"], "TSV", None, false, false),
        ),
        (
            "agent advice and earlier answer lose markers",
            json!({"askedByAgent": true, "options": options(&["CSV (recommended)", "TSV"]),
                "recommended": "CSV (recommended)", "earlierAnswer": "TSV (Recommended)"}),
            read(&["CSV", "TSV"], "CSV", Some("TSV"), false, false),
        ),
        (
            "a config key as a label",
            json!({"options": options(&["reviewer.contract", "verifier"]), "recommended": "verifier"}),
            Err("is a key or code, not plain words"),
        ),
        (
            "a snake_case label",
            json!({"options": options(&["CSV", "tab_separated"])}),
            Err("is a key or code, not plain words"),
        ),
        (
            "a label in backticks",
            json!({"options": options(&["CSV", "`tsv`"])}),
            Err("is a key or code, not plain words"),
        ),
        (
            "a product name with a dot",
            json!({"options": options(&["CSV", "Node.js stream"])}),
            read(&["CSV", "Node.js stream"], "CSV", None, false, false),
        ),
        (
            "a label with a line break",
            json!({"options": options(&["CSV", "TSV\nfiles"])}),
            Err("a label holds a line break"),
        ),
        (
            "multiple answers",
            json!({"multiple": true, "options": options(&["CSV", "TSV", "JSON"])}),
            read(&["CSV", "TSV", "JSON"], "CSV", None, true, false),
        ),
        (
            "multiple on a free-text question",
            json!({"multiple": true, "options": []}),
            Err("multiple must be true or false, and only a question with options can set it."),
        ),
        (
            "multiple that is not a boolean",
            json!({"multiple": "yes"}),
            Err("multiple must be true or false, and only a question with options can set it."),
        ),
        (
            "an earlier list in option order",
            json!({"askedByAgent": true, "multiple": true, "options": options(&["CSV", "TSV", "JSON"]),
                "earlierAnswer": ["JSON", "CSV (recommended)"]}),
            read(
                &["CSV", "TSV", "JSON"],
                "CSV",
                Some("CSV\nJSON"),
                true,
                false,
            ),
        ),
        (
            "an earlier list with another word",
            json!({"askedByAgent": true, "multiple": true, "options": options(&["CSV", "TSV"]),
                "earlierAnswer": ["CSV", "XML"]}),
            Err("earlierAnswer needs askedByAgent: true"),
        ),
        (
            "an earlier list that repeats a label",
            json!({"askedByAgent": true, "multiple": true, "options": options(&["CSV", "TSV"]),
                "earlierAnswer": ["CSV", "CSV"]}),
            Err("earlierAnswer needs askedByAgent: true"),
        ),
        (
            "an empty earlier list",
            json!({"askedByAgent": true, "multiple": true, "options": options(&["CSV", "TSV"]),
                "earlierAnswer": []}),
            Err("earlierAnswer needs askedByAgent: true"),
        ),
        (
            "free text keeps the owner's words",
            json!({"askedByAgent": true, "options": [], "earlierAnswer": "rows.csv, please"}),
            read(&[], "CSV", Some("rows.csv, please"), false, false),
        ),
        (
            "four options of five words fit every form",
            json!({"options": options(&["CSV", "TSV", "JSON", "Keep the old export format"])}),
            read(
                &["CSV", "TSV", "JSON", "Keep the old export format"],
                "CSV",
                None,
                false,
                false,
            ),
        ),
        (
            "five options go to chat",
            json!({"options": options(&["CSV", "TSV", "JSON", "XML", "YAML"])}),
            read(
                &["CSV", "TSV", "JSON", "XML", "YAML"],
                "CSV",
                None,
                false,
                true,
            ),
        ),
        (
            "a six-word label stays in the form",
            json!({"options": options(&["CSV", six])}),
            read(&["CSV", six], "CSV", None, false, false),
        ),
    ];
    for (name, fields, expected) in cases {
        let mut q = question();
        for (key, value) in fields.as_object().unwrap() {
            q[key] = value.clone();
        }
        if q["recommended"].is_null() {
            q.as_object_mut().unwrap().remove("recommended");
        }
        let got = match check(q) {
            Ok(plan::Progress::Ask(asked)) => Ok(Read {
                options: asked[0].options.clone(),
                recommended: asked[0].recommended.clone(),
                earlier: asked[0].earlier_answer.clone(),
                multiple: asked[0].multiple,
                in_chat: asked[0].in_chat,
            }),
            Err(plan::CheckError::Problems(problems)) => Err(problems),
            _ => panic!("{name}: unexpected result"),
        };
        match (got, expected) {
            (Ok(got), Ok(expected)) => assert_eq!(got, expected, "{name}"),
            (Err(problems), Err(expected)) => assert!(
                problems
                    .iter()
                    .any(|p| p.message.starts_with("Question D1: ")
                        && p.message.contains(expected)
                        && p.next.contains("D1")),
                "{name}: {problems:?}"
            ),
            (got, expected) => panic!("{name}: got {got:?}, expected {expected:?}"),
        }
    }
}
