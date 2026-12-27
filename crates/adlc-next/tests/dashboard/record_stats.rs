//! `adlc-next stats --records`: the run stats of the committed run records (contract §7.1).
use crate::support::{git, scratch_repo};
use serde_json::{Value, json};
use std::path::Path;

/// A step as ADLC wrote it before it left out defaults, `slim` with them left out, or
/// `legacy` with the field name that older run records hold.
fn step(slim: bool, legacy: bool, name: &str, phase: u8, wall: u64, entries: Value) -> Value {
    let adlc = if legacy { "coreMs" } else { "adlcMs" };
    if slim {
        return json!({"step": name, "phase": phase, "startedAt": 1, "wallMs": wall, "ownerWaitMs": 100,
            adlc: 50, "refusals": {"plan-rules": 1}, "usage": entries});
    }
    json!({"step": name, "phase": phase, "wallMs": wall, "ownerWaitMs": 100, "agentMs": 0, adlc: 50,
        "refusals": {"plan-rules": 1}, "rounds": [{"startedAt": 1, "wallMs": wall}], "usage": entries})
}

fn usage(slim: bool, alias: &str, input: u64, cost: Option<f64>) -> Value {
    if slim {
        let cost = cost.map_or_else(
            || json!({"value": null, "complete": false}),
            |cost| json!(cost),
        );
        return json!({"role": "builder", "model": alias, "costUsd": cost,
            "tokens": {"input": input, "output": 10, "reasoning": 3, "cacheRead": 90, "cacheWrite": 5}});
    }
    json!({"role": "builder", "source": "harness", "model": {"alias": alias, "resolved": null},
        "tokens": {"input": input, "output": 10, "reasoning": 3, "cacheRead": 90, "cacheWrite": 5},
        "tokensComplete": true, "costUsd": {"value": cost, "complete": cost.is_some()}})
}

/// Commits a record for `run` on the current branch at `date`, with the `reviewLevel` that
/// `review` holds and the `level` that `level` holds.
fn commit_record(
    dir: &Path,
    run: &str,
    stats: Option<Value>,
    review: Option<Value>,
    level: Option<Value>,
    date: &str,
) {
    let folder = dir.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&folder).unwrap();
    let mut record = json!({"schema": "adlc.run-record/1", "run": run, "decisions": []});
    if let Some(stats) = stats {
        record["stats"] = stats;
    }
    if let Some(review) = review {
        record["reviewLevel"] = review;
    }
    if let Some(level) = level {
        record["level"] = level;
    }
    std::fs::write(folder.join("run-record.json"), record.to_string()).unwrap();
    git(dir, &["add", "-A"]);
    let committed = adlc_conformance::test_env::git()
        .args(["commit", "--quiet", "-m", "Record"])
        .env("GIT_COMMITTER_DATE", date)
        .env("GIT_AUTHOR_DATE", date)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(committed.success());
}

fn stats_cmd(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = adlc_conformance::core::clean_command(env!("CARGO_BIN_EXE_adlc-next"))
        .arg("stats")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn stats(dir: &Path, args: &[&str]) -> (i32, String, String) {
    stats_cmd(dir, args)
}

#[test]
fn stats_over_two_commits_groups_by_step_model_and_month() {
    // Records with every field, slim records and records from before the rename give the same totals.
    let full = records_by_step_model_and_month(false, false);
    let slim = records_by_step_model_and_month(true, false);
    let legacy = records_by_step_model_and_month(false, true);
    assert_eq!(full, slim);
    assert_eq!(full, legacy);
}

/// The `--by step`, `--by model`, `--by month` and `--by version` replies over the same runs,
/// in one form.
fn records_by_step_model_and_month(slim: bool, legacy: bool) -> [Value; 4] {
    let dir = scratch_repo("record-stats");
    let dir = &dir.path;
    std::fs::write(dir.join("README.md"), "Synthetic\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "--quiet", "-m", "Base"]);
    // The build that took each section: 0.9.0 sorts before 0.10.0 by semantic version.
    let section = |build_wall, cost, version: &str| {
        let steps = json!([
            step(
                slim,
                legacy,
                "plan",
                1,
                1000,
                json!([usage(slim, "team/frontier", 6160, Some(1.5))])
            ),
            step(
                slim,
                legacy,
                "build",
                4,
                build_wall,
                json!([usage(slim, "team/mid", 100, cost)])
            ),
        ]);
        let builds = json!([{"version": version, "build": format!("{version}+commit.0")}]);
        let builds_key = if legacy { "cores" } else { "adlcBuilds" };
        if slim {
            json!({"steps": steps, builds_key: builds})
        } else {
            json!({"coveredUntil": "finish", "usageStatus": "recorded", "reapprovals": [], "steps": steps, builds_key: builds})
        }
    };
    commit_record(
        dir,
        "T-1",
        Some(section(2000, Some(0.5), "0.10.0")),
        None,
        None,
        "2026-11-20T10:00:00Z",
    );
    // A record without stats and a run without a record add nothing.
    // T-2 was a light run that review did not raise.
    let light = |to: &str, raised: bool| Some(json!({"from": "light", "to": to, "raised": raised}));
    commit_record(
        dir,
        "T-2",
        None,
        light("light", false),
        None,
        "2026-11-25T10:00:00Z",
    );
    // The same run again: the newest record with stats counts, once.
    commit_record(
        dir,
        "T-3",
        Some(section(4000, None, "0.9.0")),
        light("light", false),
        None,
        "2026-12-02T10:00:00Z",
    );
    let level = json!({
        "start": "light",
        "final": "deep",
        "changes": [
            {"from":"light","to":"full","at":"build","origin":"light line limit","lines":63,"files":2,"modules":1,"lightLines":50},
            {"from":"full","to":"deep","at":"review","signal":"sensitive-code","origin":"R1-correctness-2","tag":"hard-to-undo"}
        ],
        "diff": {"lines":63,"files":2,"modules":1,"lightLines":50},
        "gates": {"person":1,"policy":0}
    });
    commit_record(
        dir,
        "T-3",
        Some(section(4500, None, "0.9.0")),
        light("deep", true),
        Some(level),
        "2026-12-03T10:00:00Z",
    );

    let rows = |args: &[&str]| -> Value {
        let (code, out, err) = stats(dir, args);
        assert_eq!(code, 0, "{err}");
        serde_json::from_str(&out).unwrap()
    };
    let by_step = rows(&["--records", "--json"]);
    assert_eq!(by_step["by"], "step");
    // The newest record of each run counts: T-3 was raised, T-2 was not, T-1 has no field.
    assert_eq!(
        by_step["reviewRaises"],
        json!({"lightRuns": 2, "raised": 1, "proposal": null})
    );
    assert_eq!(
        (&by_step["runs"], &by_step["records"]),
        (&json!(2), &json!(3))
    );
    assert_eq!(
        &by_step["levels"],
        &json!({
            "runs": 1,
            "final": {"quick": 0, "light": 0, "full": 0, "deep": 1},
            "raises": [
                {"from":"light","to":"full","changes":1,"runs":1,"cause":"light line limit","causeChanges":1},
                {"from":"full","to":"deep","changes":1,"runs":1,"cause":"sensitive-code (hard-to-undo)","causeChanges":1}
            ],
            "lightMisses": {"lightStarts":1,"lines":0,"modules":0,"both":0}
        })
    );
    let plan = &by_step["rows"][0];
    assert_eq!(plan["key"], "plan");
    assert_eq!(
        (&plan["runs"], &plan["rounds"], &plan["wallMs"]),
        (&json!(2), &json!(2), &json!(2000))
    );
    assert_eq!(plan["inputTokens"], 12_510);
    assert_eq!(plan["outputTokens"], 26);
    assert_eq!(plan["costComplete"], true);
    // T-3 has the newest section, with 4500 ms, and no price for the build call.
    let build = &by_step["rows"][1];
    assert_eq!(
        (&build["key"], &build["wallMs"], &build["costUsd"]),
        (&json!("build"), &json!(6500), &json!(0.5))
    );
    assert_eq!(
        (
            &build["costComplete"],
            &build["ownerWaitMs"],
            &build["refusals"]
        ),
        (&json!(false), &json!(200), &json!(2))
    );

    let by_model = rows(&["--records", "--by", "model", "--json"]);
    let keys: Vec<&str> = by_model["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["team/frontier", "team/mid"]);
    assert!(by_model["rows"][0]["wallMs"].is_null());

    let by_month = rows(&["--records", "--by", "month", "--json"]);
    let months: Vec<&str> = by_month["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["key"].as_str().unwrap())
        .collect();
    assert_eq!(months, ["2026-11", "2026-12"]);
    assert_eq!(by_month["rows"][1]["runs"], 1);

    let by_version = rows(&["--records", "--by", "version", "--json"]);
    let versions: Vec<&str> = by_version["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["key"].as_str().unwrap())
        .collect();
    assert_eq!(versions, ["0.9.0", "0.10.0"]);
    assert_eq!(by_version["rows"][0]["wallMs"], 5500);

    let (code, text, _) = stats(dir, &["--records"]);
    assert_eq!(code, 0);
    assert!(text.starts_with("step"), "{text}");
    assert!(text.contains("12.5k"), "{text}");
    assert!(
        text.contains("2 runs with stats, of 3 runs with a record."),
        "{text}"
    );
    assert!(
        text.contains("review raises: 1 of 2 light runs (50%)"),
        "{text}"
    );
    assert!(
        text.contains(
            "levels: 1 runs, quick 0 (0%), light 0 (0%), full 0 (0%), deep 1 (100%)\n\
raise light to full: 1 in 1 runs, most often light line limit (1)\n\
raise full to deep: 1 in 1 runs, most often sensitive-code (hard-to-undo) (1)\n\
missed light only by the line limit: 0 of 1 runs (0%); only by the module limit: 0 of 1 runs (0%); by both: 0 of 1 runs (0%)\n"
        ),
        "{text}"
    );
    assert!(text.contains("+ Some values are unknown."), "{text}");
    [by_step, by_model, by_month, by_version]
}

#[test]
fn stats_records_add_build_and_test_sums_without_changing_usage_or_cost() {
    // Each row: whether the record holds the additive buildMs and testMs fields.
    let mut texts = Vec::new();
    for with_fields in [false, true] {
        let dir = scratch_repo("record-stats-additive");
        let dir = &dir.path;
        std::fs::write(dir.join("README.md"), "Synthetic\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "--quiet", "-m", "Base"]);
        let mut build = json!({
            "step":"build","phase":4,"wallMs":2000,"adlcMs":5,
            "usage":[{"role":"builder","model":"team/mid","costUsd":0.5,
                "tokens":{"input":100,"output":10}}]
        });
        if with_fields {
            build["buildMs"] = json!(120);
            build["testMs"] = json!(380);
        }
        let stats = json!({
            "steps":[build],
            "repeats":[{"run":"T-1","kind":"test","key":"aaaaaaaaaaaa","tree":"tree-a","count":2,"steps":["build","static-checks"]}]
        });
        commit_record(dir, "T-1", Some(stats), None, None, "2026-12-01T10:00:00Z");
        let (code, out, err) = stats_cmd(dir, &["--records", "--json"]);
        assert_eq!(code, 0, "{err}");
        let reply: Value = serde_json::from_str(&out).unwrap();
        let row = &reply["rows"][0];
        assert_eq!(row["key"], "build");
        assert_eq!(row["inputTokens"], 100);
        assert_eq!(row["outputTokens"], 10);
        assert_eq!(row["costUsd"], 0.5);
        assert_eq!(row["costComplete"], true);
        assert_eq!(
            (&row["buildMs"], &row["testMs"]),
            (
                &json!(if with_fields { 120 } else { 0 }),
                &json!(if with_fields { 380 } else { 0 }),
            )
        );
        let (code, model_out, err) = stats_cmd(dir, &["--records", "--by", "model", "--json"]);
        assert_eq!(code, 0, "{err}");
        let model: Value = serde_json::from_str(&model_out).unwrap();
        let model_row = &model["rows"][0];
        assert_eq!(model_row["key"], "team/mid");
        assert_eq!(model_row["inputTokens"], 100);
        assert_eq!(model_row["costUsd"], 0.5);
        assert!(model_row["buildMs"].is_null());
        assert!(model_row["testMs"].is_null());
        let (code, text, err) = stats_cmd(dir, &["--records"]);
        assert_eq!(code, 0, "{err}");
        assert!(text.starts_with("step"), "{text}");
        assert!(text.contains("0.50"), "{text}");
        texts.push(text);
    }
    assert_eq!(
        texts[0], texts[1],
        "the additive fields change no text output"
    );
    // The classic counts are additive to the totals too, and leave tokens and cost as they are.
    let dir = scratch_repo("record-stats-classic-additive");
    let dir = &dir.path;
    std::fs::write(dir.join("README.md"), "Synthetic\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "--quiet", "-m", "Base"]);
    let stats = json!({
        "steps":[{
            "step":"build","phase":4,"wallMs":2000,"adlcMs":5,
            "usage":[{"role":"builder","model":"team/mid","costUsd":0.5,
                "tokens":{"input":100,"output":10}}]
        }],
        "classic":{"mutants":4,"classic":2,"reasons":{"verdict-undecided":2}}
    });
    commit_record(dir, "T-1", Some(stats), None, None, "2026-12-01T10:00:00Z");
    let (code, out, err) = stats_cmd(dir, &["--records", "--json"]);
    assert_eq!(code, 0, "{err}");
    let reply: Value = serde_json::from_str(&out).unwrap();
    let row = &reply["rows"][0];
    assert_eq!(
        (
            &row["inputTokens"],
            &row["outputTokens"],
            &row["costUsd"],
            &row["costComplete"]
        ),
        (&json!(100), &json!(10), &json!(0.5), &json!(true))
    );
    assert_eq!(
        reply["totals"]["classicPath"],
        json!({"mutants":4,"classic":2,"reasons":{"verdict-undecided":2}})
    );
    let (code, text, err) = stats_cmd(dir, &["--records"]);
    assert_eq!(code, 0, "{err}");
    assert!(text.starts_with("step"), "{text}");
    assert!(text.contains("0.50"), "{text}");
    assert!(
        text.contains(
            "\nclassic path: 2 of 4 mutants used the classic path (verdict-undecided: 2)\n"
        ),
        "{text}"
    );
}

#[test]
fn stats_records_reads_nothing_and_refuses_bad_flags() {
    let dir = scratch_repo("record-stats-empty");
    let dir = &dir.path;
    std::fs::write(dir.join("README.md"), "Synthetic\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "--quiet", "-m", "Base"]);
    let (code, text, _) = stats(dir, &["--records"]);
    assert_eq!(
        (code, text.as_str()),
        (
            0,
            "no record has stats\nreview raises: no light run has passed review\n"
        )
    );
    for args in [
        &["--by", "step"][..],
        &["--records", "--by"],
        &["--records", "--by", "week"],
        &["--records", "--records"],
    ] {
        assert_eq!(stats(dir, args).0, 2, "{args:?}");
    }
}
