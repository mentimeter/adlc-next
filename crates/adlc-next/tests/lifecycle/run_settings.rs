use crate::support;
use adlc_conformance::fixture::Scratch;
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
/// given by the parts it holds. Settings are best effort, so every call succeeds. A row can
/// start an eval run, or name an issue whose body ADLC reads, and can count the changes
/// that the run log records as dropped.
#[test]
fn owner_words_change_settings_for_one_run() {
    type Lines = &'static [&'static [&'static str]];
    #[derive(Default)]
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
        eval: bool,
        /// The body of issue #17, which the request names.
        issue: Option<&'static str>,
        /// The `run-override` events with status `dropped` at the end of the row.
        dropped: Option<usize>,
        /// Before `next`, the run finished with its pull request on hold.
        held: bool,
        /// The refusal code of `next`, when it refuses.
        refused: Option<&'static str>,
        /// The `mode` of the run base's config, and of the personal settings, in `section`.
        repository: Option<&'static str>,
        personal: Option<&'static str>,
        /// The run's mode at the end of the row, when the row checks it.
        mode: Value,
        /// The section of `repository`, `personal` and `mode`: `mutation` when unset.
        section: Option<&'static str>,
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
            ..Default::default()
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
            ..Default::default()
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
            ..Default::default()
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
            ..Default::default()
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
            ..Default::default()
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
            ..Default::default()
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
            ..Default::default()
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
            ..Default::default()
        },
        Row {
            name: "the owner's words turn test-first off for one run, and normal turns it back on",
            request: "Export rows without test-first",
            start: json!([{"key":"testFirst.mode","value":"off","quote":"without test-first"}]),
            start_values: json!({"testFirst.mode":"off"}),
            start_lines: &[&["This run: testFirst.mode", "from on", "to off"]],
            open: None,
            next: Some(
                json!([{"key":"testFirst.mode","value":"normal","quote":"with test-first"}]),
            ),
            next_values: json!({}),
            next_lines: &[&["This run: testFirst.mode", "went back from off", "to on"]],
            ..Default::default()
        },
        Row {
            name: "a repository on keeps test-first on over a personal off",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            next_values: json!({}),
            repository: Some("on"),
            personal: Some("off"),
            section: Some("testFirst"),
            mode: json!({"mode":"on","source":"repository"}),
            ..Default::default()
        },
        Row {
            name: "a personal on wins over a repository off",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            next_values: json!({}),
            repository: Some("off"),
            personal: Some("on"),
            section: Some("testFirst"),
            mode: json!({"mode":"on","source":"personal"}),
            ..Default::default()
        },
        Row {
            name: "the owner's words cannot turn off a repository on",
            request: "Export rows without test-first",
            start: json!([{"key":"testFirst.mode","value":"off","quote":"without test-first"}]),
            start_values: json!({}),
            start_lines: &[&["This run: testFirst.mode stays on", "sets it to on"]],
            next_values: json!({}),
            repository: Some("on"),
            section: Some("testFirst"),
            mode: json!({"mode":"on","source":"repository"}),
            ..Default::default()
        },
        Row {
            name: "an eval run keeps its settings and logs each change as dropped",
            request: "Grill me while you export rows",
            start: json!([{"key":"questions.level","value":"every-choice","quote":"grill me"}]),
            start_values: json!({}),
            next: Some(json!([{"key":"review.autofix","value":"low","quote":"fix every finding"}])),
            next_values: json!({}),
            eval: true,
            dropped: Some(2),
            ..Default::default()
        },
        Row {
            name: "the words of a named issue never change a setting",
            request: "Do #17",
            start: json!([{"key":"pullRequest.hold","value":"true","quote":"hold the pull request"}]),
            start_values: json!({}),
            next_values: json!({}),
            issue: Some("Export rows, and hold the pull request."),
            dropped: Some(1),
            ..Default::default()
        },
        Row {
            name: "an eval run keeps a held pull request held",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            held: true,
            next: Some(
                json!([{"key":"pullRequest.hold","value":"false","quote":"open the pull request"}]),
            ),
            next_values: json!({}),
            eval: true,
            dropped: Some(1),
            ..Default::default()
        },
        Row {
            name: "a finished run with no certificate cannot release its held pull request",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            held: true,
            next: Some(
                json!([{"key":"pullRequest.hold","value":"false","quote":"open the pull request"}]),
            ),
            next_values: json!({}),
            refused: Some("pull-request-release"),
            ..Default::default()
        },
        Row {
            name: "mutation is off by default",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            next_values: json!({}),
            mode: json!({"mode":"off","source":"default"}),
            ..Default::default()
        },
        Row {
            name: "the owner's words cannot turn mutation on for one run",
            request: "Export rows and run mutation",
            start: json!([{"key":"mutation.mode","value":"on","quote":"run mutation"}]),
            start_values: json!({}),
            next_values: json!({}),
            dropped: Some(1),
            mode: json!({"mode":"off","source":"default"}),
            ..Default::default()
        },
        Row {
            name: "the repository turns mutation on",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            next_values: json!({}),
            repository: Some("on"),
            mode: json!({"mode":"on","source":"repository"}),
            ..Default::default()
        },
        Row {
            name: "a personal off wins over the repository",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            next_values: json!({}),
            repository: Some("on"),
            personal: Some("off"),
            mode: json!({"mode":"off","source":"personal"}),
            ..Default::default()
        },
        Row {
            name: "the owner's words cannot turn on a personal off",
            request: "Run mutation on this one",
            start: json!([{"key":"mutation.mode","value":"on","quote":"run mutation"}]),
            start_values: json!({}),
            next_values: json!({}),
            personal: Some("off"),
            dropped: Some(1),
            mode: json!({"mode":"off","source":"personal"}),
            ..Default::default()
        },
        Row {
            name: "the owner's words turn off repository mutation",
            request: "Export rows without mutation",
            start: json!([{"key":"mutation.mode","value":"off","quote":"without mutation"}]),
            start_values: json!({"mutation.mode":"off"}),
            start_lines: &[&["This run: mutation.mode", "from on", "to off"]],
            next_values: json!({"mutation.mode":"off"}),
            repository: Some("on"),
            mode: json!({"mode":"off","source":"run"}),
            ..Default::default()
        },
        Row {
            name: "personal settings turn mutation on",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            next_values: json!({}),
            personal: Some("on"),
            mode: json!({"mode":"on","source":"personal"}),
            ..Default::default()
        },
        Row {
            name: "a later on cannot undo the run's off",
            request: "Export rows without mutation",
            start: json!([{"key":"mutation.mode","value":"off","quote":"without mutation"}]),
            start_values: json!({"mutation.mode":"off"}),
            start_lines: &[&["This run: mutation.mode", "from on", "to off"]],
            next: Some(json!([{"key":"mutation.mode","value":"on","quote":"run mutation"}])),
            next_values: json!({"mutation.mode":"off"}),
            repository: Some("on"),
            dropped: Some(1),
            mode: json!({"mode":"off","source":"run"}),
            ..Default::default()
        },
        Row {
            name: "normal restores the repository mutation mode",
            request: "Export rows without mutation",
            start: json!([{"key":"mutation.mode","value":"off","quote":"without mutation"}]),
            start_values: json!({"mutation.mode":"off"}),
            start_lines: &[&["This run: mutation.mode", "from on", "to off"]],
            next: Some(json!([{"key":"mutation.mode","value":"normal","quote":"back to normal"}])),
            next_values: json!({}),
            next_lines: &[&["This run: mutation.mode", "went back from off", "to on"]],
            repository: Some("on"),
            mode: json!({"mode":"on","source":"repository"}),
            ..Default::default()
        },
        Row {
            name: "past the plan approval, mutation keeps its mode",
            request: "Export rows",
            start: json!([]),
            start_values: json!({}),
            open: Some(3),
            next: Some(json!([{"key":"mutation.mode","value":"off","quote":"without mutation"}])),
            next_values: json!({}),
            next_lines: &[&[
                "This run: mutation.mode keeps its value",
                "after the plan approval",
            ]],
            repository: Some("on"),
            dropped: Some(1),
            mode: json!({"mode":"on","source":"repository"}),
            ..Default::default()
        },
        Row {
            name: "an eval run takes its mutation policy over the owner's words",
            request: "Export rows without mutation",
            start: json!([{"key":"mutation.mode","value":"off","quote":"without mutation"}]),
            start_values: json!({}),
            next_values: json!({}),
            eval: true,
            dropped: Some(1),
            mode: json!({"mode":"on","source":"eval"}),
            ..Default::default()
        },
    ];
    for row in rows {
        let mut model = Model::builtin("run-settings");
        // Each folder stays until the end of the row.
        let scratch = Scratch::under(model.repo.parent().unwrap(), "run-settings");
        let folder = scratch.canonicalize().unwrap();
        let mut env = Vec::new();
        if row.eval {
            let config = folder.join("eval.json");
            std::fs::write(&config, json!({"schema":"adlc.eval/1"}).to_string()).unwrap();
            env.push(("ADLC_NEXT_EVAL", config.to_str().unwrap().to_string()));
        }
        if let Some(body) = row.issue {
            if cfg!(windows) {
                eprintln!(
                    "Skipping {}: the stand-in gh is a shell script, so it runs only on Linux and macOS.",
                    row.name
                );
                continue;
            }
            let issue = folder.join("issue.json");
            let issue_json = json!({
                "number": 17,
                "title": "Export rows",
                "html_url": "https://github.com/example/widgets/issues/17",
                "body": body,
                "user": {"login": "someone"},
                "author_association": "NONE",
            });
            std::fs::write(&issue, issue_json.to_string()).unwrap();
            let gh = folder.join("gh");
            std::fs::write(
                &gh,
                format!(
                    "#!/bin/sh\ncase \"$2\" in\n*/comments*) echo '[]' ;;\n*) /bin/cat '{}' ;;\nesac\n",
                    issue.display()
                ),
            )
            .unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            let status = adlc_conformance::test_env::git()
                .args([
                    "remote",
                    "add",
                    "origin",
                    "git@github.com:example/widgets.git",
                ])
                .current_dir(&model.repo)
                .status()
                .unwrap();
            assert!(status.success());
            env.push(("ADLC_NEXT_GH", gh.to_str().unwrap().to_string()));
            // A synthetic token, built at run time.
            env.push(("GH_TOKEN", ["synthetic", "token"].join("-")));
        }
        if !env.is_empty() {
            model = model.with_env(env);
        }
        if let Some(mode) = row.repository {
            let config = model.repo.join(".adlc/config.json");
            let mut value: Value =
                serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
            value[row.section.unwrap_or("mutation")] = json!({"mode": mode});
            std::fs::write(&config, value.to_string()).unwrap();
            for args in [
                vec!["add", ".adlc/config.json"],
                vec!["commit", "--no-gpg-sign", "-m", "mutation mode"],
            ] {
                let status = adlc_conformance::test_env::git()
                    .args(args)
                    .current_dir(&model.repo)
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .status()
                    .unwrap();
                assert!(status.success(), "{}", row.name);
            }
        }
        if let Some(mode) = row.personal {
            let settings = model.repo.join(".git/personal/settings.json");
            std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
            let mut personal = json!({});
            personal[row.section.unwrap_or("mutation")] = json!({"mode": mode});
            std::fs::write(&settings, personal.to_string()).unwrap();
            model = model.with_personal_settings();
        }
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
        let path = model
            .repo
            .join(format!(".git/adlc-next/runs/{run}/state.json"));
        let state =
            || -> Value { serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap() };
        if let Some(open) = row.open {
            let mut state = state();
            state["open"] = json!(open);
            std::fs::write(&path, state.to_string()).unwrap();
        }
        if row.held {
            let mut state = state();
            state["status"] = json!("finished");
            state["pullRequestHeld"] = json!(true);
            std::fs::write(&path, state.to_string()).unwrap();
        }
        if let Some(next) = row.next {
            let reply = model.one(Call::send_with("next", json!({"overrides":next})));
            match row.refused {
                Some(code) => {
                    assert_eq!(reply["refusal"]["code"], code, "{}: {reply}", row.name);
                    assert_eq!(&overrides(&model, &run), &row.next_values, "{}", row.name);
                }
                None => check(&reply, &row.next_values, row.next_lines, &model),
            }
        }
        if row.held {
            // Without a release, the run stays finished and held.
            assert_eq!(state()["status"], "finished", "{}", row.name);
            assert_eq!(state()["pullRequestHeld"], true, "{}", row.name);
        }
        if let Some(body) = row.issue {
            let read = std::fs::read_to_string(
                model
                    .repo
                    .join(format!(".git/adlc-next/runs/{run}/issue.md")),
            )
            .unwrap();
            assert!(read.contains(body), "{}: {read}", row.name);
        }
        if !row.mode.is_null() {
            let key = match row.section {
                Some("testFirst") => "testFirstMode",
                _ => "mutationMode",
            };
            assert_eq!(state()[key], row.mode, "{}", row.name);
        }
        if let Some(dropped) = row.dropped {
            let log = model.log(&run);
            let count = log
                .iter()
                .filter(|e| e["event"] == "run-override" && e["status"] == "dropped")
                .count();
            assert_eq!(count, dropped, "{}: {log:?}", row.name);
        }
    }
}
