use crate::support;
use serde_json::{Value, json};
use support::model::{Call, Model};

fn overrides(model: &Model, run: &str) -> Value {
    let state: Value = serde_json::from_str(
        &std::fs::read_to_string(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap();
    Value::Object(
        state["overrides"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| (o["key"].as_str().unwrap().to_string(), o["value"].clone()))
            .collect(),
    )
}

/// Each row: the request and the `overrides` of `start`, then, optionally, the open step and
/// the `overrides` of one `next`. After each call: the run's values, and the chat lines, each
/// given by the parts it holds. Settings are best effort, so every call succeeds.
#[test]
fn owner_words_change_settings_for_one_run() {
    type Lines = &'static [&'static [&'static str]];
    struct Row {
        name: &'static str,
        request: &'static str,
        start: Value,
        start_values: Value,
        start_lines: Lines,
        /// The open step before `next`, as an index in the run's steps.
        open: Option<usize>,
        next: Option<Value>,
        next_values: Value,
        next_lines: Lines,
    }
    let rows = [
        Row {
            name: "applied",
            request: "Grill me while you export rows",
            start: json!([{"key":"questions.level","value":"every-choice","quote":"grill me"}]),
            start_values: json!({"questions.level":"every-choice"}),
            start_lines: &[&[
                "This run: questions.level",
                "from default",
                "to every-choice",
            ]],
            open: None,
            next: None,
            next_values: json!({"questions.level":"every-choice"}),
            next_lines: &[],
        },
        Row {
            name: "quote not in the request",
            request: "Export rows",
            start: json!([{"key":"pullRequest.hold","value":"true","quote":"hold the pull request"}]),
            start_values: json!({}),
            start_lines: &[],
            open: None,
            next: None,
            next_values: json!({}),
            next_lines: &[],
        },
        Row {
            name: "unknown key, bad value, unchanged value and normal at start",
            request: "Export rows, keep everything as usual",
            start: json!([
                {"key":"owner.away","value":"10m","quote":"Export rows"},
                {"key":"pullRequest.hold","value":"maybe","quote":"Export rows"},
                {"key":"questions.level","value":"default","quote":"as usual"},
                {"key":"pullRequest.draft","value":"normal","quote":"as usual"}
            ]),
            start_values: json!({}),
            start_lines: &[],
            open: None,
            next: None,
            next_values: json!({}),
            next_lines: &[],
        },
        Row {
            name: "a field that is not a list is dropped, and the run starts",
            request: "Grill me",
            start: json!("grill me"),
            start_values: json!({}),
            start_lines: &[],
            open: None,
            next: None,
            next_values: json!({}),
            next_lines: &[],
        },
        Row {
            name: "an entry without a quote is dropped, and the others apply",
            request: "Grill me and open it as a draft",
            start: json!([
                {"key":"questions.level","value":"every-choice"},
                7,
                {"key":"pullRequest.draft","value":"true","quote":"open it as a draft"}
            ]),
            start_values: json!({"pullRequest.draft":"true"}),
            start_lines: &[&["This run: pullRequest.draft", "to true"]],
            open: None,
            next: None,
            next_values: json!({"pullRequest.draft":"true"}),
            next_lines: &[],
        },
        Row {
            name: "a later call goes back",
            request: "Export rows and hold the pull request",
            start: json!([{"key":"pullRequest.hold","value":"true","quote":"hold the pull request"}]),
            start_values: json!({"pullRequest.hold":"true"}),
            start_lines: &[&[
                "This run: pullRequest.hold",
                "changed from false",
                "to true",
            ]],
            open: None,
            next: Some(json!([
                {"key":"pullRequest.hold","value":"normal","quote":"open it after all"},
                {"key":"pullRequest.draft","value":"normal","quote":"open it after all"}
            ])),
            next_values: json!({}),
            next_lines: &[&[
                "This run: pullRequest.hold",
                "went back from true",
                "to false",
            ]],
        },
        Row {
            name: "a later call changes another key, with words that are not in the request",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            start_lines: &[],
            open: None,
            next: Some(json!([{"key":"review.autofix","value":"low","quote":"fix every finding"}])),
            next_values: json!({"review.autofix":"low"}),
            next_lines: &[&["This run: review.autofix", "to low"]],
        },
        Row {
            // The planning table's steps: plan, questions, plan-approval, test-first, ...
            name: "past the plan approval, a late key keeps its value and the others apply",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            start_lines: &[],
            open: Some(3),
            next: Some(json!([
                {"key":"pullRequest.draft","value":"true","quote":"open it as a draft"},
                {"key":"questions.level","value":"every-choice","quote":"grill me"}
            ])),
            next_values: json!({"pullRequest.draft":"true"}),
            next_lines: &[
                &["This run: pullRequest.draft", "to true"],
                &[
                    "This run: questions.level keeps its value",
                    "after the plan approval",
                ],
            ],
        },
    ];
    for row in rows {
        let mut model = Model::builtin("run-settings");
        let reply = model.one(Call::send_with(
            "start",
            json!({"request":row.request,"overrides":row.start}),
        ));
        assert_eq!(reply["ok"], true, "{}: {reply}", row.name);
        let run = reply["run"].as_str().unwrap().to_string();
        let check = |reply: &Value, values: &Value, lines: Lines, model: &Model| {
            assert_eq!(reply["ok"], true, "{}: {reply}", row.name);
            assert_eq!(&overrides(model, &run), values, "{}: {reply}", row.name);
            let posted = reply["settingsChanged"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(posted.len(), lines.len(), "{}: {reply}", row.name);
            for (line, parts) in posted.iter().zip(lines) {
                for part in *parts {
                    assert!(
                        line.as_str().unwrap().contains(part),
                        "{}: {part}: {reply}",
                        row.name
                    );
                }
            }
            if !lines.is_empty() {
                assert!(
                    reply["instruction"]
                        .as_str()
                        .unwrap()
                        .starts_with("Before anything else, post each line of settingsChanged"),
                    "{}: {reply}",
                    row.name
                );
            }
        };
        check(&reply, &row.start_values, row.start_lines, &model);
        if let Some(open) = row.open {
            let path = model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/state.json"));
            let mut state: Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            state["open"] = json!(open);
            std::fs::write(&path, state.to_string()).unwrap();
        }
        if let Some(next) = row.next {
            let reply = model.one(Call::send_with("next", json!({"overrides":next})));
            check(&reply, &row.next_values, row.next_lines, &model);
        }
    }
}
