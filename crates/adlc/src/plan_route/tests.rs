use super::*;
use serde_json::Value;

fn need_of(text: &str) -> PlanNeed {
    if text == "plan-edited" {
        return PlanNeed::PlanEdited;
    }
    if text == "appendix-failed" {
        return PlanNeed::AppendixFailed;
    }
    if let Some(path) = text.strip_prefix("test-first-changed:") {
        return PlanNeed::TestFirstChanged(path.to_owned());
    }
    if let Some(id) = text.strip_prefix("signal:") {
        return PlanNeed::Signal(id.to_owned());
    }
    panic!("unknown need {text}");
}

/// The plan-route vectors (contract §6, "Plan revision in a feedback round").
#[test]
fn the_plan_route_follows_its_vectors() {
    let text = include_str!("../../../../conformance/vectors/run-state/plan-route.jsonl");
    let mut count = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).unwrap();
        let id = v["id"].as_str().unwrap();
        if v["kind"] != "route" {
            continue;
        }
        let needs: Vec<PlanNeed> = v["needs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|need| need_of(need.as_str().unwrap()))
            .collect();
        let picked: Vec<Value> = v["picked"].as_array().cloned().unwrap_or_default();
        let report_item = v["reportItem"].as_str();
        let verdict = v["verdict"].as_str();
        let facts = Facts {
            needs: &needs,
            picked: &picked,
            report_item,
            verdict,
            retries: v["retries"].as_u64().unwrap_or(0) as u32,
            revisions: v["revisions"].as_u64().unwrap_or(0) as u32,
            repeated: v["repeated"] == true,
        };
        let got = route(&facts);
        assert_eq!(
            got.route.as_str(),
            v["expect"]["route"].as_str().unwrap(),
            "{id}"
        );
        assert_eq!(got.row, v["expect"]["row"].as_str().unwrap(), "{id}");
        count += 1;
    }
    assert!(count >= 8, "{count}");
}

/// With no judge, or with no usable verdict, the owner gets today's question.
#[test]
fn the_plan_route_asks_without_a_usable_verdict() {
    let picked = vec![serde_json::json!({"id":"review-comment-61","path":"other/file.rs"})];
    let needs = vec![PlanNeed::TestFirstChanged("tests/totals.rs".into())];
    for (name, verdict, retries, repeated) in [
        ("no judge", None, 0, false),
        ("no usable verdict", Some("complete"), 0, false),
        ("empty verdict", Some(""), 0, false),
        // Changed files do not turn an unusable verdict into a retry or a revision.
        ("no judge after an automatic round", None, 1, false),
        (
            "no usable verdict on a changed checkout",
            Some("complete"),
            1,
            false,
        ),
        // A repeated `done` does not turn an unusable verdict into a revision: row 6 wins.
        ("repeated without verdict", None, 0, true),
    ] {
        let facts = Facts {
            needs: &needs,
            picked: &picked,
            report_item: Some("review-comment-61"),
            verdict,
            retries,
            revisions: 0,
            repeated,
        };
        let decision = route(&facts);
        assert_eq!(decision.route, Route::Ask, "{name}");
        assert_eq!(decision.row, "no-usable-verdict", "{name}");
    }
    // With a usable verdict, the judge decides.
    for (verdict, route_wanted, row) in [
        ("owner-needed", Route::Revise, "judge-owner-needed"),
        ("agent-fix", Route::Retry, "judge-agent-fix"),
    ] {
        let facts = Facts {
            needs: &needs,
            picked: &picked,
            report_item: Some("review-comment-61"),
            verdict: Some(verdict),
            retries: 0,
            revisions: 0,
            repeated: false,
        };
        let decision = route(&facts);
        assert_eq!(decision.route, route_wanted, "{verdict}");
        assert_eq!(decision.row, row, "{verdict}");
    }
}

/// The plan-route bounds follow their vectors (contract §6, "Plan revision in a feedback
/// round").
#[test]
fn the_plan_route_bounds_follow_their_vectors() {
    let text = include_str!("../../../../conformance/vectors/run-state/plan-route.jsonl");
    let mut count = 0;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).unwrap();
        let id = v["id"].as_str().unwrap();
        if v["kind"] != "bounds" {
            continue;
        }
        let limits = v["limits"]
            .as_array()
            .map(|pair| RoundLimits {
                per_cause: pair[0].as_u64().unwrap() as u32,
                per_run: pair[1].as_u64().unwrap() as u32,
                max_cost_usd: v["maxCostUsd"].as_f64(),
            })
            .unwrap_or_default();
        let cost = v["cost"].as_object().map(|cost| Cost {
            value: cost["value"].as_f64().unwrap(),
            complete: cost["complete"] == true,
        });
        let input = Bound {
            retries: v["retries"].as_u64().unwrap_or(0) as u32,
            revisions: v["revisions"].as_u64().unwrap_or(0) as u32,
            cause_rounds: v["causeRounds"].as_u64().unwrap_or(0) as u32,
            run_rounds: v["runRounds"].as_u64().unwrap_or(0) as u32,
            limits,
            cost,
        };
        let got = bound(&input);
        match &got {
            Some(got) => {
                assert_eq!(
                    got.route.as_str(),
                    v["expect"]["route"].as_str().unwrap(),
                    "{id}"
                );
                assert_eq!(got.row, v["expect"]["row"].as_str().unwrap(), "{id}");
            }
            None => assert!(v["expect"].is_null(), "{id}: {got:?}"),
        }
        count += 1;
    }
    assert!(count >= 4, "{count}");
}

/// A failed Appendix check clears its plan need once the check passes again.
#[test]
fn a_passing_appendix_check_clears_its_plan_need() {
    let dir = crate::testutil::Scratch::temp("appendix-need-clears");
    let log = dir.join("log.jsonl");
    let write = |lines: &[Value]| {
        let text: String = lines
            .iter()
            .map(|line| line.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&log, text).unwrap();
    };
    let round = serde_json::json!({"event":"feedback-round","round":1});
    let failed = serde_json::json!({"event":"check-failed","cause":"check-failed"});
    let passed_build =
        serde_json::json!({"event": crate::round_scope::BUILD_PASSED_EVENT, "round": 1});
    write(&[round.clone(), failed.clone()]);
    assert!(crate::round_scope::appendix_failed_this_round(&dir, 1));
    // A passing build of the round clears the need.
    write(&[round.clone(), failed.clone(), passed_build.clone()]);
    assert!(!crate::round_scope::appendix_failed_this_round(&dir, 1));
    // A failure after that passing build opens it again.
    write(&[round.clone(), failed.clone(), passed_build, failed]);
    assert!(crate::round_scope::appendix_failed_this_round(&dir, 1));
}
