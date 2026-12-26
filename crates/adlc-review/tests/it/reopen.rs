//! The reopen vectors: smaller reopened rounds, the reopen cap and its final follow-ups, and
//! the fallback reviewer time limit (contract §6).
use crate::support;
use adlc_models::{ModelReply, ModelRequest, ModelsConfig, Provider, ProviderError, Usage};
use adlc_review::step::{self, Action, Context, Kind};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Duration;
use support::{RUN, Repo, StandIn};

const VECTORS: &str = include_str!("../../../../conformance/vectors/review/reopen.jsonl");

fn context<'a>(
    repo: &'a Repo,
    config: &'a ModelsConfig,
    provider: Option<&'a dyn Provider>,
    reviewers: Vec<String>,
    signals: Vec<String>,
) -> Context<'a> {
    Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        folder: RUN,
        base: &repo.base,
        reviewers,
        may_write: vec!["**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals,
        config,
        provider,
        autofix: Default::default(),
        covered: None,
        production: None,
    }
}

fn minimal() -> adlc_review::fix_review::FixDelta {
    adlc_review::fix_review::FixDelta {
        size: "quick".into(),
        carried: vec![],
        full: None,
    }
}

fn reopen_reviewers() -> Value {
    let config = ModelsConfig::builtin();
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    repo.write("src/b.rs", "older file\n");
    repo.write("src/view.tsx", "<button>Save</button>\n");
    repo.write("api/openapi.yaml", "openapi: 3.0.0\n");
    let provider = StandIn::default();
    let listed = vec!["accessibility".to_string()];
    let signals = vec!["behavior-change".to_string(), "sensitive-code".to_string()];
    let ctx = context(&repo, &config, Some(&provider), listed, signals);
    let advance = || step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap();
    assert_eq!(advance(), Action::Pass);
    repo.write("tests/a.rs", "#[test]\nfn new_case() {}\n");
    assert_eq!(advance(), Action::Pass);
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    json!({"reviewers": state.reviewers})
}

fn reopen_packet() -> Value {
    let repo = Repo::default();
    repo.write("src/a.rs", "first change\n");
    repo.write("src/b.rs", "unchanged in round two\n");
    let config = ModelsConfig::builtin();
    let listed = vec!["correctness".to_string(), "tests".to_string()];
    let signals = vec!["behavior-change".to_string()];
    let first = StandIn::default();
    let ctx1 = context(
        &repo,
        &config,
        Some(&first),
        listed.clone(),
        signals.clone(),
    );
    assert_eq!(
        step::advance_with_tests(&ctx1, Kind::Review, true, &|_, _| Ok(())).unwrap(),
        Action::Pass
    );
    repo.write(
        &format!(".adlc/changes/{RUN}/run-record.json"),
        &json!({"schema": "adlc.run-record/2", "followUps": [{"text": "EARLIER VERDICT TEXT"}]})
            .to_string(),
    );
    repo.write(
        &format!(".adlc/changes/{RUN}/review-verdicts.json"),
        &json!({"verdicts": [{"id": "R1", "verdict": "dismissed", "reason": "EARLIER VERDICT TEXT"}]})
            .to_string(),
    );
    repo.write(
        &format!(".adlc/changes/{RUN}/review-r1-correctness.json"),
        r#"{"findings":[],"complete":true,"note":"EARLIER ANSWER TEXT"}"#,
    );
    repo.write(
        &format!(".adlc/changes/{RUN}/review-fixes.json"),
        r#"{"notFixed":[{"id":"R1","reason":"needs-owner","detail":"EARLIER FIX TEXT"}]}"#,
    );
    repo.write(".adlc/specs/auth.md", "# Auth\n");
    support::git(&repo.top, &["add", "."]);
    support::git(
        &repo.top,
        &["commit", "--no-gpg-sign", "-qm", "Record and answers"],
    );
    repo.write("src/a.rs", "second change\n");
    let second = StandIn {
        finding: true,
        ..Default::default()
    };
    let ctx = context(&repo, &config, Some(&second), listed, signals);
    assert_eq!(
        step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap(),
        Action::Continue
    );
    let requests = second.requests.lock().unwrap();
    let round_packet = requests
        .iter()
        .find(|request| request.system.contains("reviewer.correctness"))
        .unwrap();
    assert!(!round_packet.packet.contains("EARLIER VERDICT TEXT"));
    assert!(!round_packet.packet.contains("EARLIER ANSWER TEXT"));
    assert!(!round_packet.packet.contains("EARLIER FIX TEXT"));
    let data: Value =
        serde_json::from_str(round_packet.packet.split_once('\n').unwrap().1).unwrap();
    let files = data["files"].as_array().unwrap();
    let run_data_in_diff = files.iter().any(|file| {
        let path = file["path"].as_str().unwrap();
        path.starts_with(".adlc/") && !path.starts_with(".adlc/specs/")
    });
    let living_spec_in_diff = files
        .iter()
        .any(|file| file["path"] == ".adlc/specs/auth.md");
    let changed: Vec<&str> = files
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect();
    let earlier_diff_for_unchanged =
        data["earlier"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| {
                let path = entry["path"].as_str().unwrap();
                !changed.contains(&path) && entry.get("diff").and_then(Value::as_str).is_some()
            });
    let findings = std::fs::read_to_string(repo.dir.join("review-findings.json")).unwrap();
    let verifier_gets_finding = findings.contains("Synthetic bug");
    drop(requests);
    support::confirm(&repo, "dismissed");
    assert_eq!(
        step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap(),
        Action::Pass
    );
    let dismissal = second
        .requests
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|request| request.system.contains("reviewer.dismissal"))
        .cloned();
    let dismissal_gets_reason = dismissal.is_some_and(|request| {
        request.packet.contains("Checked the synthetic behavior.")
            && request.packet.contains("Synthetic bug")
    });
    json!({
        "runDataInDiff": run_data_in_diff,
        "livingSpecInDiff": living_spec_in_diff,
        "earlierDiffForUnchanged": earlier_diff_for_unchanged,
        "verifierGetsFinding": verifier_gets_finding,
        "dismissalGetsReason": dismissal_gets_reason,
    })
}

struct Findings {
    findings: Vec<Value>,
    calls: Mutex<usize>,
}
impl Provider for Findings {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        *self.calls.lock().unwrap() += 1;
        let answer = if request.system.contains("reviewer.correctness") {
            json!({"findings": self.findings})
        } else {
            json!({"findings": []})
        };
        Ok(ModelReply {
            answer,
            usage: Usage {
                tokens_in: 1,
                tokens_out: 1,
                cost_usd: Some(0.0),
            },
            model: request.model.as_str().into(),
            id: None,
        })
    }
}

fn reopen_cap(max_reopens: u8) -> Value {
    let mut repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"},"review":{"maxReopens":max_reopens}}).to_string(),
    );
    support::git(&repo.top, &["add", ".adlc/config.json"]);
    support::git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Reopen cap"],
    );
    repo.base = support::git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write("src/a.rs", "first change\n");
    let findings = vec![
        json!({"severity":"critical","path":"src/a.rs","line":1,"text":"Critical bug"}),
        json!({"severity":"high","path":"src/a.rs","line":1,"text":"High bug"}),
        json!({"severity":"medium","path":"src/a.rs","line":1,"text":"Medium bug"}),
        json!({"severity":"low","path":"src/a.rs","line":1,"text":"Low bug"}),
    ];
    let provider = Findings {
        findings,
        calls: Mutex::new(0),
    };
    let config = ModelsConfig::builtin();
    let sizer = |_from: &str, _to: &str| minimal();
    let listed = vec!["correctness".to_string(), "tests".to_string()];
    let signals = vec!["behavior-change".to_string()];
    let mut ctx = context(&repo, &config, Some(&provider), listed, signals);
    ctx.fix_size = Some(&sizer);
    ctx.autofix = adlc_review::config::Autofix::Low;
    let advance = || step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap();
    let mut round: u32 = 1;
    loop {
        let action = advance();
        let final_round = round.saturating_sub(1) >= u32::from(max_reopens);
        if final_round {
            assert_eq!(action, Action::Pass, "round {round}");
            break;
        }
        assert_eq!(action, Action::Continue, "round {round}");
        support::confirm(&repo, "confirmed");
        assert_eq!(advance(), Action::Continue, "round {round}: fixer");
        repo.write("src/a.rs", &format!("fixed in round {round}\n"));
        assert_eq!(advance(), Action::Pass, "round {round}: fix");
        repo.write("src/a.rs", &format!("change before round {}\n", round + 1));
        round += 1;
    }
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(u32::from(state.round), round);
    let final_entries: Vec<_> = state
        .unfixed
        .iter()
        .filter(|entry| entry.group == adlc_review::state::Group::FollowUp)
        .collect();
    let mut severities: Vec<String> = final_entries
        .iter()
        .map(|entry| {
            serde_json::to_value(entry.finding.severity)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    severities.sort();
    let found =
        !final_entries.is_empty() && final_entries.iter().all(|entry| entry.found_in_final_round);
    let pr_lists = final_entries.iter().all(|entry| {
        state
            .follow_ups
            .iter()
            .any(|finding| finding.id == entry.finding.id)
    });
    let final_finding_verified = state
        .verdicts
        .iter()
        .any(|verdict| verdict.id == format!("R{round}-correctness-1"));
    let calls = *provider.calls.lock().unwrap();
    repo.write("src/a.rs", "change after the cap\n");
    let capped = advance() == Action::Pass;
    let after = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    let cap_stops =
        capped && u32::from(after.round) == round && *provider.calls.lock().unwrap() == calls;
    json!({
        "finalRound": round,
        "finalFollowUps": severities,
        "foundInFinalRound": found,
        "capStopsReopen": cap_stops,
        "prListsFollowUp": pr_lists,
        "verifierGetsFinding": final_finding_verified,
    })
}

fn fallback_scenario(timeout: u64, with_fallback: bool, limit: bool) -> Value {
    let mut repo = Repo::default();
    let correctness = if with_fallback {
        json!({"model": "acme/correctness", "fallback": "fallback/other"})
    } else {
        json!("acme/correctness")
    };
    let value = json!({
        "signing": {"mode": "unsigned"},
        "review": {"timeoutSeconds": timeout},
        "models": {
            "strengths": {"cheap": "acme/cheap", "mid": "acme/mid", "frontier": "acme/frontier"},
            "roles": {
                "builder": "acme/builder",
                "reviewer.correctness": correctness,
                "reviewer.security": "acme/security",
                "reviewer.tests": "acme/tests",
                "verifier": "acme/verifier",
                "fixer": "acme/fixer"
            },
            "virtualFamilies": ["acme", "fallback"]
        }
    });
    let config = ModelsConfig::from_config_json(Some(&value.to_string())).unwrap();
    repo.write(".adlc/config.json", &value.to_string());
    support::git(&repo.top, &["add", ".adlc/config.json"]);
    support::git(
        &repo.top,
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Reviewer limits",
        ],
    );
    repo.base = support::git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write("src/a.rs", "changed\n");
    let clock = adlc_base::clock::Manual::new();
    let _guard = clock.install();
    let listed = vec![
        "correctness".to_string(),
        "security".to_string(),
        "tests".to_string(),
    ];
    let signals = vec!["behavior-change".to_string()];
    let ctx = context(&repo, &config, None, listed, signals);
    let advance = || step::advance_with_tests(&ctx, Kind::Review, true, &|_, _| Ok(())).unwrap();
    assert_eq!(advance(), Action::Continue);
    clock.advance(Duration::from_secs(timeout + 1));
    let message = match advance() {
        Action::WaitingForReviewers { message, .. } => message,
        other => panic!("expected a wait: {other:?}"),
    };
    let role_times_out = message.contains("reviewer.correctness did not answer in time");
    let timeout_events = |repo: &Repo| -> usize {
        std::fs::read_to_string(repo.dir.join("log.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["event"] == "reviewer-timeout")
            .count()
    };
    let before = timeout_events(&repo);
    clock.advance(Duration::from_secs(365 * 24 * 3600));
    let later = match advance() {
        Action::WaitingForReviewers { message, .. } => message,
        other => panic!("expected a wait: {other:?}"),
    };
    let fallback_times_out = later.contains("reviewer.correctness did not answer in time")
        || timeout_events(&repo) > before;
    for id in ["correctness", "security", "tests"] {
        repo.write(
            &format!(".adlc/changes/{RUN}/review-r1-{id}.json"),
            &support::finished(json!({"findings": []})).to_string(),
        );
    }
    assert_eq!(advance(), Action::Pass);
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    let fallback_answers = state
        .results
        .iter()
        .find(|result| result.id == "correctness")
        .is_some_and(|result| result.model == "fallback/other");
    let _ = limit;
    json!({
        "roleTimesOut": role_times_out,
        "fallbackAnswers": fallback_answers,
        "fallbackTimesOut": fallback_times_out,
    })
}

#[test]
fn reopen_vectors_pass() {
    for line in VECTORS.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let scenario = v["scenario"].as_str().unwrap();
        let actual = match scenario {
            "reopened-reviewers" => reopen_reviewers(),
            "reopened-packet" => reopen_packet(),
            "reopen-cap" => reopen_cap(v["maxReopens"].as_u64().unwrap() as u8),
            "fallback" => fallback_scenario(
                v["timeoutSeconds"].as_u64().unwrap(),
                v["fallback"].as_bool().unwrap(),
                false,
            ),
            "fallback-limit" => fallback_scenario(
                v["timeoutSeconds"].as_u64().unwrap(),
                v["fallback"].as_bool().unwrap(),
                true,
            ),
            other => panic!("unknown scenario {other}"),
        };
        for (key, want) in v["expect"].as_object().unwrap() {
            assert_eq!(&actual[key], want, "{}: {key}: {actual}", v["id"]);
        }
    }
}
