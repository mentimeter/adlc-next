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

/// Each row: the request, the `overrides` of `start`, then the `overrides` of one `next`.
/// The run's values and the chat lines after each call.
#[test]
fn owner_words_change_settings_for_one_run() {
    struct Row {
        name: &'static str,
        request: &'static str,
        start: Value,
        start_values: Value,
        start_lines: &'static [&'static str],
        next: Option<Value>,
        next_values: Value,
        next_lines: &'static [&'static str],
        /// The open step before `next`, as an index in the run's steps.
        open: Option<usize>,
        refusal: Option<&'static str>,
    }
    let rows = [
        Row {
            name: "applied",
            request: "Grill me while you export rows",
            start: json!([{"key":"questions.level","value":"every-choice","quote":"grill me"}]),
            start_values: json!({"questions.level":"every-choice"}),
            start_lines: &[
                "This run: questions.level",
                "from default",
                "to every-choice",
            ],
            next: None,
            next_values: json!({"questions.level":"every-choice"}),
            next_lines: &[],
            open: None,
            refusal: None,
        },
        Row {
            name: "quote not in the request",
            request: "Export rows",
            start: json!([{"key":"pullRequest.hold","value":"true","quote":"hold the pull request"}]),
            start_values: json!({}),
            start_lines: &[],
            next: None,
            next_values: json!({}),
            next_lines: &[],
            open: None,
            refusal: None,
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
            next: None,
            next_values: json!({}),
            next_lines: &[],
            open: None,
            refusal: None,
        },
        Row {
            name: "a later call goes back",
            request: "Export rows and hold the pull request",
            start: json!([{"key":"pullRequest.hold","value":"true","quote":"hold the pull request"}]),
            start_values: json!({"pullRequest.hold":"true"}),
            start_lines: &[
                "This run: pullRequest.hold",
                "changed from false",
                "to true",
            ],
            next: Some(json!([
                {"key":"pullRequest.hold","value":"normal","quote":"open it after all"},
                {"key":"pullRequest.draft","value":"normal","quote":"open it after all"}
            ])),
            next_values: json!({}),
            next_lines: &[
                "This run: pullRequest.hold",
                "went back from true",
                "to false",
            ],
            open: None,
            refusal: None,
        },
        Row {
            name: "a later call changes another key",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            start_lines: &[],
            next: Some(json!([{"key":"review.autofix","value":"low","quote":"fix every finding"}])),
            next_values: json!({"review.autofix":"low"}),
            next_lines: &["This run: review.autofix", "to low"],
            open: None,
            refusal: None,
        },
        Row {
            // The planning table's steps: plan, questions, plan-approval, test-first, ...
            name: "past the plan approval, one late key refuses the whole call",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            start_lines: &[],
            next: Some(json!([
                {"key":"pullRequest.draft","value":"true","quote":"open it as a draft"},
                {"key":"questions.level","value":"every-choice","quote":"grill me"}
            ])),
            next_values: json!({}),
            next_lines: &[],
            open: Some(3),
            refusal: Some("setting-too-late"),
        },
        Row {
            name: "past the plan approval, a key until the end still changes",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            start_lines: &[],
            next: Some(
                json!([{"key":"pullRequest.draft","value":"true","quote":"open it as a draft"}]),
            ),
            next_values: json!({"pullRequest.draft":"true"}),
            next_lines: &["This run: pullRequest.draft", "to true"],
            open: Some(3),
            refusal: None,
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
        let check = |reply: &Value, values: &Value, lines: &[&str], model: &Model| {
            assert_eq!(&overrides(model, &run), values, "{}: {reply}", row.name);
            let posted = reply["settingsChanged"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if lines.is_empty() {
                assert!(posted.is_empty(), "{}: {reply}", row.name);
                return;
            }
            assert_eq!(posted.len(), 1, "{}: {reply}", row.name);
            let line = posted[0].as_str().unwrap();
            for part in lines {
                assert!(line.contains(part), "{}: {part}: {reply}", row.name);
            }
            assert!(
                reply["instruction"]
                    .as_str()
                    .unwrap()
                    .starts_with("Before anything else, post each line of settingsChanged"),
                "{}: {reply}",
                row.name
            );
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
            if let Some(code) = row.refusal {
                assert_eq!(reply["refusal"]["code"], code, "{}: {reply}", row.name);
                assert_eq!(&overrides(&model, &run), &row.next_values, "{}", row.name);
                continue;
            }
            assert_eq!(reply["ok"], true, "{}: {reply}", row.name);
            check(&reply, &row.next_values, row.next_lines, &model);
        }
    }
    // A malformed field refuses, and no run starts.
    for overrides in [
        json!("grill me"),
        json!([{"key":"questions.level","value":"every-choice"}]),
        json!([{"key":"questions.level","value":"every-choice","quote":"grill me","why":"x"}]),
    ] {
        let mut model = Model::builtin("run-settings-malformed");
        let reply = model.one(Call::send_with(
            "start",
            json!({"request":"Grill me","overrides":overrides}),
        ));
        assert_eq!(reply["refusal"]["code"], "bad-request", "{reply}");
        assert!(!model.repo.join(".adlc/changes").exists(), "{reply}");
    }
}
