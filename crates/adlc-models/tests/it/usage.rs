use adlc_models::spend::{SpendSummary, Totals};
use adlc_models::usage::{self, Attribution, IssuedBrief, Record, StepWindow, UsageLog};
use serde_json::{Value, json};

fn message(session: &str, id: &str, fields: Value) -> Record {
    let mut raw = json!({
        "id":id, "time":{"created":20,"completed":40}, "agent":"general", "model":{"providerID":"pool","id":"example"},
        "tokens":{"input":10,"output":2,"reasoning":1,"cache":{"read":0,"write":0}}, "cost":1.5
    });
    for (field, value) in fields.as_object().unwrap() {
        let target = match field.as_str() {
            "created" | "completed" => &mut raw["time"][field],
            "input" | "output" | "reasoning" => &mut raw["tokens"][field],
            "cacheRead" => &mut raw["tokens"]["cache"]["read"],
            "cacheWrite" => &mut raw["tokens"]["cache"]["write"],
            "costUsd" => &mut raw["cost"],
            _ => &mut raw[field],
        };
        *target = value.clone();
    }
    usage::normalize(
        &json!({
            "source":"opencode", "semantics":"opencode-v2", "session":session,
            "parentSession":(session != "holder").then_some("holder"), "messages":[raw]
        }),
        50,
    )
    .unwrap()
    .pop()
    .unwrap()
}

fn dispatch(session: &str, call: &str, digest: &str) -> Record {
    usage::normalize(&json!({
        "source":"opencode", "semantics":"opencode-v2", "session":session, "parentSession":"holder",
        "dispatch":{"call":call,"agent":"general","model":"pool/example","briefSha256":digest},
        "messages":[]
    }), 10).unwrap().pop().unwrap()
}

fn summarize(entries: Vec<Record>, briefs: &[IssuedBrief<'_>]) -> Value {
    let log = UsageLog::from_records(entries);
    usage::summarize(
        Some(&log),
        &[StepWindow {
            step: "build",
            since: 10,
            until: Some(90),
        }],
        &Attribution {
            holders: &["holder"],
            started: 10,
            finished: Some(90),
            briefs,
        },
        100,
    )
}

#[test]
fn missing_fields_zero_cost_and_failed_messages() {
    let r = message(
        "holder",
        "m",
        json!({"output":null,"completed":null,"error":true,"costUsd":0}),
    );
    let v = r.to_json();
    assert_eq!(v["unknown"]["output"], "not-exposed");
    assert_eq!(v["unknown"]["costUsd"], "zero-cost-reported");
    assert_eq!(v["reportedCostUsd"], 0.0);
    assert_eq!(v["model"], "pool/example");
    assert_eq!(v["costUsd"], Value::Null);
    assert_eq!(v["complete"], true);
    assert_eq!(v["failed"], true);
    let zero = message(
        "holder",
        "zero",
        json!({
            "input":0,"output":0,"reasoning":0,"cacheRead":0,"cacheWrite":0,"costUsd":0
        }),
    )
    .to_json();
    assert_eq!(zero["costUsd"], 0.0);
    assert_eq!(zero["unknown"], json!({}));
    let r = message(
        "holder",
        "in-progress",
        json!({"input":null,"completed":null,"costUsd":null}),
    );
    let v = summarize(
        vec![r.clone(), r.clone(), message("holder", "m", json!({}))],
        &[],
    );
    assert_eq!(r.to_json()["unknown"]["input"], "message-incomplete");
    assert_eq!(v["run"]["input"], json!({"value":10,"complete":false}));
    assert_eq!(v["run"]["output"], json!({"value":4,"complete":false}));
    assert_eq!(
        v["byStep"]["build"]["modelMs"],
        json!({"value":20,"complete":false})
    );
    assert_eq!(
        v["byStep"]["build"]["otherMs"],
        json!({"value":null,"reason":"model-time-partial"})
    );
}

#[test]
fn updates_win_and_old_runs_have_no_harness_record() {
    let dir = adlc_conformance::fixture::Scratch::temp("adlc-usage-test");
    let path = dir.join("usage.jsonl");
    let missing = usage::read(&path).unwrap();
    assert!(missing.is_none());
    let old = usage::summarize(
        missing.as_ref(),
        &[],
        &Attribution {
            holders: &[],
            started: 0,
            finished: None,
            briefs: &[],
        },
        0,
    );
    assert_eq!(old, json!({"status":"not-recorded"}));
    let first = message("holder", "m", json!({}));
    usage::append(
        &path,
        &[
            first.clone(),
            first.clone(),
            first,
            dispatch("child", "call", "old"),
        ],
    )
    .unwrap();
    usage::append(
        &path,
        &[
            message("holder", "m", json!({"input":15})),
            dispatch("child", "call", "new"),
        ],
    )
    .unwrap();
    let log = usage::read(&path).unwrap().unwrap();
    assert_eq!(log.records.len(), 1);
    assert_eq!(log.records[0].to_json()["input"], 15);
    assert_eq!(log.dispatches.len(), 1);
    assert_eq!(log.dispatches[0].brief_sha256.as_deref(), Some("new"));
    std::fs::write(&path, "{}\n").unwrap();
    let err = usage::read(&path).unwrap_err();
    std::fs::remove_file(path).unwrap();
    assert!(err.to_string().contains("Restore usage.jsonl"));
}

#[test]
fn context_is_a_single_complete_message_and_thresholds_are_strict() {
    let entries = [100_000, 100_001, 200_000, 200_001]
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            message(
                "holder",
                &i.to_string(),
                json!({"input":n-7,"cacheRead":5,"cacheWrite":2}),
            )
        })
        .chain([message("holder", "missing", json!({"cacheRead":null}))])
        .collect();
    let v = summarize(entries, &[]);
    assert_eq!(
        v["byRole"]["main"]["context"],
        json!({
            "peak":200001,"over100k":3,"over200k":1,"missing":1,"complete":false,"reason":null
        })
    );
    let v = summarize(
        vec![message("holder", "m", json!({"cacheWrite":null}))],
        &[],
    );
    assert_eq!(v["byRole"]["main"]["context"]["peak"], Value::Null);
    assert_eq!(
        v["byRole"]["main"]["context"]["reason"],
        "no-context-reported"
    );
}

#[test]
fn model_time_is_clipped_and_unioned_across_sessions() {
    let v = summarize(
        vec![
            message("holder", "a", json!({"created":10,"completed":50})),
            message("child", "b", json!({"created":30,"completed":100})),
            message("holder", "outside-before", json!({"created":9})),
            message("holder", "outside-after", json!({"created":91})),
        ],
        &[],
    );
    assert_eq!(v["outsideRun"], 2);
    assert_eq!(v["byStep"]["build"]["wallMs"], 80);
    assert_eq!(
        v["byStep"]["build"]["modelMs"],
        json!({"value":80,"complete":true})
    );
    assert_eq!(
        v["byStep"]["build"]["otherMs"],
        json!({"value":0,"reason":null})
    );
    assert_eq!(v["run"]["input"]["value"], 20);
}

#[test]
fn role_uses_brief_before_unique_dispatch_model_and_lists_unreported_dispatches() {
    let briefs = [
        IssuedBrief {
            step: "build",
            sha256: "one",
            role: "builder",
            model: "pool/example",
            charged: false,
        },
        IssuedBrief {
            step: "build",
            sha256: "two",
            role: "reviewer",
            model: "pool/example",
            charged: false,
        },
    ];
    let v = summarize(
        vec![
            dispatch("child", "with-brief", "one"),
            dispatch("other", "ambiguous", "unknown"),
            dispatch("silent", "without-usage", "two"),
            message("child", "m", json!({"error":true})),
            message("other", "m", json!({})),
        ],
        &briefs,
    );
    let s = &v["byStep"]["build"];
    assert_eq!(s["complete"], false);
    assert_eq!(s["otherMs"]["reason"], "model-time-partial");
    assert_eq!(v["byRole"]["builder"]["attribution"]["brief"], 1);
    assert_eq!(v["byRole"]["builder"]["failed"], 1);
    assert_eq!(
        v["byRole"]["unknown"]["attribution"]["ambiguous-dispatch"],
        1
    );
    assert_eq!(
        v["byRole"]["reviewer"]["costUsd"],
        json!({"value":null,"complete":false})
    );
    let missing = s["dispatches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["call"] == "without-usage")
        .unwrap();
    assert_eq!(missing["usage"], Value::Null);
    assert_eq!(missing["reason"], "no-usage-reported");
    let v = summarize(
        vec![
            dispatch("child", "call", "unknown"),
            message("child", "m", json!({})),
        ],
        &briefs[..1],
    );
    assert_eq!(v["byRole"]["builder"]["attribution"]["model"], 1);
}

#[test]
fn reused_child_messages_follow_the_latest_prior_dispatch() {
    let at = |call, digest, time| {
        usage::normalize(&json!({
        "source":"opencode", "semantics":"opencode-v2", "session":"child", "parentSession":"holder",
        "dispatch":{"call":call,"agent":"general","model":"pool/example","briefSha256":digest},"messages":[]
    }), time).unwrap().pop().unwrap()
    };
    let briefs = [
        IssuedBrief {
            step: "build",
            sha256: "one",
            role: "builder",
            model: "pool/example",
            charged: false,
        },
        IssuedBrief {
            step: "build",
            sha256: "two",
            role: "reviewer",
            model: "pool/example",
            charged: false,
        },
    ];
    let v = summarize(
        vec![
            at("a", "one", 15),
            at("b", "two", 50),
            message("child", "first", json!({"created":20,"completed":30})),
            message("child", "second", json!({"created":60,"completed":70})),
        ],
        &briefs,
    );
    assert_eq!(v["byRole"]["builder"]["messages"], 1);
    assert_eq!(v["byRole"]["reviewer"]["messages"], 1);
    for dispatch in v["byStep"]["build"]["dispatches"].as_array().unwrap() {
        assert_eq!(dispatch["usage"]["messages"], 1);
    }
}

#[test]
fn reused_session_matches_dispatch_start_and_keeps_earlier_messages() {
    let at = |call, digest, started| {
        usage::normalize(&json!({
        "source":"opencode", "semantics":"opencode-v2", "session":"child", "parentSession":"holder",
        "dispatch":{"call":call,"agent":"general","model":"pool/example","briefSha256":digest,"startedAt":started},"messages":[]
    }), 80).unwrap().pop().unwrap()
    };
    let a = at("a", "one", 30);
    let b = at("b", "two", 55);
    assert_eq!(Record::from_json(&a.to_json()).unwrap(), a);
    let briefs = [
        IssuedBrief {
            step: "build",
            sha256: "one",
            role: "builder",
            model: "pool/example",
            charged: false,
        },
        IssuedBrief {
            step: "build",
            sha256: "two",
            role: "reviewer",
            model: "pool/example",
            charged: false,
        },
    ];
    let v = summarize(
        vec![
            a,
            b,
            message("child", "before", json!({"created":20,"completed":25})),
            message("child", "first", json!({"created":35,"completed":40})),
            message("child", "second", json!({"created":60,"completed":70})),
        ],
        &briefs,
    );
    assert_eq!(v["byRole"]["builder"]["messages"], 2);
    assert_eq!(v["byRole"]["reviewer"]["messages"], 1);
}

#[test]
fn unreported_dispatch_uses_start_time_when_reported_after_run() {
    let dispatch = usage::normalize(&json!({
        "source":"opencode", "semantics":"opencode-v2", "session":"child", "parentSession":"holder",
        "dispatch":{"call":"a","agent":"general","model":"pool/example","briefSha256":null,"startedAt":30},"messages":[]
    }), 100).unwrap().pop().unwrap();
    let v = summarize(vec![dispatch], &[]);
    assert_eq!(
        v["byStep"]["build"]["dispatches"][0]["reason"],
        "no-usage-reported"
    );
}

#[test]
fn multiple_dispatches_without_start_times_use_receipt_times() {
    let at = |call, time| {
        usage::normalize(&json!({
        "source":"opencode", "semantics":"opencode-v2", "session":"child", "parentSession":"holder",
        "dispatch":{"call":call,"agent":"general","model":"pool/example","briefSha256":null},"messages":[]
    }), time).unwrap().pop().unwrap()
    };
    let v = summarize(
        vec![
            at("a", 30),
            at("b", 55),
            message("child", "before", json!({"created":20,"completed":25})),
            message("child", "first", json!({"created":35,"completed":40})),
            message("child", "second", json!({"created":60,"completed":70})),
        ],
        &[],
    );
    let dispatches = v["byStep"]["build"]["dispatches"].as_array().unwrap();
    assert_eq!(
        dispatches.iter().find(|d| d["call"] == "a").unwrap()["usage"]["messages"],
        2
    );
    assert_eq!(
        dispatches.iter().find(|d| d["call"] == "b").unwrap()["usage"]["messages"],
        1
    );
}

#[test]
fn single_dispatch_received_after_message_still_claims_it() {
    let mut late = dispatch("child", "late", "one");
    if let Record::Dispatch(d) = &mut late {
        d.reported_at = 50;
    }
    let briefs = [IssuedBrief {
        step: "build",
        sha256: "one",
        role: "builder",
        model: "pool/example",
        charged: false,
    }];
    let v = summarize(vec![late, message("child", "m", json!({}))], &briefs);
    assert_eq!(v["byRole"]["builder"]["messages"], 1);
    assert_eq!(
        v["byStep"]["build"]["dispatches"][0]["usage"]["messages"],
        1
    );
    assert!(v["byStep"]["build"]["dispatches"][0]["reason"].is_null());
}

#[test]
fn direct_and_harness_only_combine_cost() {
    let direct = SpendSummary {
        run: Totals {
            calls: 1,
            tokens_in: 20,
            tokens_out: 2,
            cost_usd: 0.5,
            cost_complete: false,
        },
        ..Default::default()
    };
    let v = usage::combine_spend(
        &direct,
        summarize(vec![message("holder", "m", json!({}))], &[]),
    );
    assert_eq!(v["core"]["run"]["tokens_in"], 20);
    assert_eq!(v["harness"]["run"]["input"]["value"], 10);
    assert_eq!(v["costUsd"], json!({"value":2.0,"complete":false}));
    assert_eq!(v.as_object().unwrap().len(), 3);
}

#[test]
fn session_ancestry_excludes_unrelated_runs() {
    let nested = usage::normalize(
        &json!({
            "source":"opencode","semantics":"opencode-v2","session":"grandchild","parentSession":"child",
            "messages":[{"id":"nested","time":{"created":25,"completed":30},"tokens":{"input":5}}]
        }),
        40,
    ).unwrap().pop().unwrap();
    let unrelated = usage::normalize(
        &json!({
            "source":"opencode","semantics":"opencode-v2","session":"unrelated","parentSession":null,
            "messages":[{"id":"other","time":{"created":25,"completed":30},"tokens":{"input":900}}]
        }),
        40,
    ).unwrap().pop().unwrap();
    let v = summarize(
        vec![dispatch("child", "call", "brief"), nested, unrelated],
        &[],
    );
    assert_eq!(v["run"]["messages"], 1);
    assert_eq!(v["run"]["input"], json!({"value":5,"complete":false}));
    assert_eq!(
        v["byRole"]["unknown"]["attribution"]["no-matching-dispatch"],
        1
    );
}

#[test]
fn speed_counts_each_finished_long_message_once() {
    let long = json!({"output":40,"reasoning":10});
    let with = |extra: Value| {
        let mut fields = long.clone();
        fields
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fields
    };
    for (name, messages, expected) in [
        (
            "one long message",
            vec![message("holder", "m", long.clone())],
            json!({"messages":1,"tokens":50,"ms":20}),
        ),
        (
            "a repeated message counts once",
            vec![
                message("holder", "m", long.clone()),
                message("holder", "m", long.clone()),
            ],
            json!({"messages":1,"tokens":50,"ms":20}),
        ),
        (
            "mixed models sum in the summary",
            vec![
                message("holder", "a", long.clone()),
                message(
                    "holder",
                    "b",
                    with(
                        json!({"model":{"providerID":"pool","id":"other"},"created":50,"completed":80}),
                    ),
                ),
            ],
            json!({"messages":2,"tokens":100,"ms":50}),
        ),
        (
            "too few tokens",
            vec![message("holder", "m", json!({"output":40,"reasoning":9}))],
            Value::Null,
        ),
        (
            "failed",
            vec![message("holder", "m", with(json!({"error":true})))],
            Value::Null,
        ),
        (
            "not finished",
            vec![message("holder", "m", with(json!({"completed":null})))],
            Value::Null,
        ),
        (
            "unknown reasoning",
            vec![message("holder", "m", with(json!({"reasoning":null})))],
            Value::Null,
        ),
    ] {
        let v = summarize(messages, &[]);
        assert_eq!(v["byRole"]["main"]["speed"], expected, "{name}");
        assert_eq!(
            v["byStep"]["build"]["byRole"]["main"]["speed"], expected,
            "{name}"
        );
    }
}

/// A pre-reviewer starts while `mutation` is open. Its brief is charged to `review`, so its
/// usage counts there, also before the review window opens.
#[test]
fn a_charged_brief_counts_under_its_step_across_windows() {
    let two = [
        StepWindow {
            step: "mutation",
            since: 10,
            until: Some(50),
        },
        StepWindow {
            step: "review",
            since: 50,
            until: Some(90),
        },
    ];
    let one = [StepWindow {
        step: "mutation",
        since: 10,
        until: Some(90),
    }];
    // (name, charged, windows, step that holds the usage, the other step)
    type Case<'a> = (
        &'a str,
        bool,
        &'a [StepWindow<'a>],
        &'a str,
        Option<&'a str>,
    );
    let cases: [Case; 3] = [
        (
            "charged to a later window",
            true,
            &two,
            "review",
            Some("mutation"),
        ),
        ("not charged", false, &two, "mutation", Some("review")),
        ("no window of the step", true, &one, "mutation", None),
    ];
    for (name, charged, windows, holds, other) in cases {
        let briefs = [IssuedBrief {
            step: if charged { "review" } else { "mutation" },
            sha256: "pre",
            role: "reviewer.correctness",
            model: "pool/example",
            charged,
        }];
        let log = UsageLog::from_records(vec![
            dispatch("child", "pre-review", "pre"),
            message("child", "m", json!({"created":20,"completed":40})),
        ]);
        let v = usage::summarize(
            Some(&log),
            windows,
            &Attribution {
                holders: &["holder"],
                started: 10,
                finished: Some(90),
                briefs: &briefs,
            },
            100,
        );
        let step = &v["byStep"][holds];
        assert_eq!(step["input"]["value"], 10, "{name}: {v}");
        assert_eq!(
            step["byRole"]["reviewer.correctness"]["attribution"]["brief"], 1,
            "{name}: {v}"
        );
        assert_eq!(step["dispatches"][0]["call"], "pre-review", "{name}: {v}");
        // A message outside the window adds no model time beyond the window's wall.
        assert!(
            step["modelMs"]["value"].as_u64().unwrap() <= step["wallMs"].as_u64().unwrap(),
            "{name}: {v}"
        );
        if let Some(other) = other {
            assert_eq!(v["byStep"][other]["messages"], 0, "{name}: {v}");
        }
    }
}
