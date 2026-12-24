use crate::support;
use adlc_models::{ModelReply, ModelRequest, ModelsConfig, Provider, ProviderError, Usage};
use adlc_review::{
    findings::{Finding, Severity, Source, merge_duplicates},
    step::{self, Action, Context},
};
use serde_json::{Value, json};
use std::sync::Mutex;
use support::{RUN, Repo};

/// The `correctness` and `tests` reviewers raise the same claim, plus claims that only look alike.
#[derive(Default)]
struct TwoReviewers {
    systems: Mutex<Vec<String>>,
    uphold_dismissal: bool,
}
impl Provider for TwoReviewers {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        if let Some(answer) = support::dismissal_checks(request, self.uphold_dismissal) {
            return Ok(ModelReply {
                answer,
                usage: Usage {
                    tokens_in: 1,
                    tokens_out: 1,
                    cost_usd: Some(0.0),
                },
                model: request.model.as_str().into(),
                id: None,
            });
        }
        self.systems.lock().unwrap().push(request.system.clone());
        let round_one = self.systems.lock().unwrap().len() <= 2;
        let answer = if !round_one {
            json!({"findings":[]})
        } else if request.system.contains("reviewer.correctness") {
            json!({"findings":[
                {"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic bug in the parser","tag":"hard-to-undo"},
                {"severity":"medium","path":"src/a.rs","line":2,"text":"Synthetic bug in the parser"},
            ]})
        } else {
            json!({"findings":[
                {"severity":"high","path":"src/a.rs","line":1,"text":"  synthetic BUG in\nthe   parser ","tag":"sensitive"},
                {"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic bug in the parsers","tag":"contract"},
            ]})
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

fn minimal_fix_size(_from: &str, _to: &str) -> adlc_review::fix_review::FixDelta {
    adlc_review::fix_review::FixDelta {
        size: "quick".into(),
        carried: vec![],
        full: None,
    }
}
fn advance(repo: &Repo, provider: &TwoReviewers) -> adlc_review::Result<Action> {
    step::advance(&Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into(), "tests".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: Some(&minimal_fix_size),
        eval: false,
        signals: vec!["behavior-change".into()],
        config: &ModelsConfig::builtin(),
        provider: Some(provider),
        autofix: Default::default(),
        covered: None,
        production: None,
    })
}

fn read(repo: &Repo, name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(repo.dir.join(name)).unwrap()).unwrap()
}

fn verdict(id: &Value, path: &Value) -> Value {
    json!({"id":id,"verdict":"confirmed","reason":"Read the synthetic code.","checked":{"paths":[path],"commands":[]}})
}

fn tagged_verdict(id: &Value, path: &Value) -> Value {
    let mut verdict = verdict(id, path);
    verdict["tagVerdict"] = json!({"verdict":"confirmed","reason":"Confirmed the synthetic tag."});
    verdict
}

fn write_verdicts(repo: &Repo, verdicts: Vec<Value>) {
    repo.write(
        &format!(".adlc/changes/{RUN}/review-verdicts.json"),
        &json!({ "verdicts": verdicts }).to_string(),
    );
}

#[test]
fn identical_findings_from_two_reviewers_merge_and_near_duplicates_stay_apart() {
    for uphold_dismissal in [true, false] {
        let repo = Repo::default();
        repo.write("src/a.rs", "changed one\nchanged two\n");
        let provider = TwoReviewers {
            uphold_dismissal,
            ..Default::default()
        };
        assert_eq!(advance(&repo, &provider).unwrap(), Action::Continue);

        // The verifier sees one item for the shared claim. It keeps both reviewer ids
        // and the higher severity. A different line or different words stay apart.
        let findings = read(&repo, "review-findings.json");
        let findings = findings.as_array().unwrap();
        assert_eq!(findings.len(), 3, "{findings:?}");
        let merged = &findings[0];
        assert_eq!(merged["id"], "R1-correctness-1");
        assert_eq!(merged["reviewer"], "correctness");
        assert_eq!(merged["severity"], "high");
        assert_eq!(merged["tag"], "hard-to-undo");
        assert_eq!(
            merged["merged"],
            json!([{"id":"R1-tests-1","reviewer":"tests"}])
        );
        assert_eq!(findings[1]["id"], "R1-correctness-2");
        assert_eq!(findings[1]["line"], 2);
        assert_eq!(findings[2]["id"], "R1-tests-2");
        assert!(findings[1].get("merged").is_none());
        assert!(findings[2].get("merged").is_none());
        assert!(findings[2].get("tag").is_none());
        assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");

        // The verdict names the merged item. A verdict for a merged source is unknown.
        let path = &merged["path"];
        write_verdicts(
            &repo,
            vec![
                tagged_verdict(&merged["id"], path),
                verdict(&findings[1]["id"], path),
                verdict(&findings[2]["id"], path),
                verdict(&json!("R1-tests-1"), path),
            ],
        );
        assert!(advance(&repo, &provider).is_err());
        // Dismiss the `tests` reviewer's own claim: it stays a merged source of the confirmed finding.
        let mut dismissed = verdict(&findings[2]["id"], path);
        dismissed["verdict"] = json!("dismissed");
        write_verdicts(
            &repo,
            vec![
                tagged_verdict(&merged["id"], path),
                verdict(&findings[1]["id"], path),
                dismissed,
            ],
        );
        assert_eq!(advance(&repo, &provider).unwrap(), Action::Continue);

        // Each source id keeps the verdict, marked with the id the verifier judged.
        let state = read(&repo, "review.json");
        let copy = state["verdicts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "R1-tests-1")
            .expect("the merged source keeps a verdict");
        assert_eq!(copy["verdict"], "confirmed");
        assert_eq!(copy["mergedInto"], "R1-correctness-1");
        assert_eq!(copy["tagVerdict"]["verdict"], "confirmed");

        // The fixer gets the merged item with its sources.
        assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "fixer");
        let confirmed = read(&repo, "review-findings.json");
        assert_eq!(
            confirmed.as_array().unwrap().len(),
            if uphold_dismissal { 2 } else { 3 }
        );
        assert_eq!(confirmed[0]["merged"][0]["id"], "R1-tests-1");
        repo.write("src/a.rs", "fixed one\nfixed two\n");
        assert_eq!(advance(&repo, &provider).unwrap(), Action::Pass);
        let terminal = step::terminal(&repo.dir).unwrap().unwrap();
        let reference = terminal
            .evidence
            .iter()
            .find(|e| e.name == "review-tags")
            .unwrap();
        let bytes = adlc_evidence::read_evidence(&repo.top, RUN, reference)
            .unwrap()
            .unwrap();
        let evidence: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            evidence,
            json!({"schema":"adlc.review-tags/1","findings":[{
                "id":"R1-correctness-1","tag":"hard-to-undo","reason":"Synthetic bug in the parser"
            }]})
        );
        let systems = provider.systems.lock().unwrap();
        assert_eq!(systems.len(), 2, "no reviewer re-reviews the fix");
    }
}

fn finding(id: &str, reviewer: &str, severity: Severity, line: u32, text: &str) -> Finding {
    serde_json::from_value(json!({
        "id": id, "reviewer": reviewer, "severity": severity,
        "path": "src/a.rs", "line": line, "text": text,
    }))
    .unwrap()
}

#[test]
fn merge_keeps_only_findings_with_the_same_path_line_and_normalized_text() {
    let merged = merge_duplicates(vec![
        finding(
            "R1-correctness-1",
            "correctness",
            Severity::Low,
            3,
            "Off by one",
        ),
        finding(
            "R1-security-1",
            "security",
            Severity::Medium,
            3,
            "off  BY\tone",
        ),
        finding("R1-tests-1", "tests", Severity::Medium, 3, "Off by one."),
        finding("R1-tests-2", "tests", Severity::Medium, 4, "Off by one"),
        finding("R1-tests-3", "tests", Severity::Critical, 3, " off by ONE "),
    ]);
    let ids: Vec<_> = merged.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["R1-correctness-1", "R1-tests-1", "R1-tests-2"]);
    assert_eq!(merged[0].severity, Severity::Critical);
    assert_eq!(
        merged[0].merged,
        [
            Source {
                id: "R1-security-1".into(),
                reviewer: "security".into()
            },
            Source {
                id: "R1-tests-3".into(),
                reviewer: "tests".into()
            },
        ]
    );
    assert_eq!(
        merged[0].reviewers().collect::<Vec<_>>(),
        ["correctness", "security", "tests"]
    );
    assert!(merged[1].merged.is_empty() && merged[2].merged.is_empty());

    use adlc_evidence::review_tags::{
        ConfirmedReviewTag, MAX_REVIEW_TAGS_BYTES, REVIEW_TAGS_SCHEMA, ReviewTag,
        ReviewTagsEvidence,
    };
    for (sources, kept) in [
        (
            &[
                ("R1-correctness-1", "correctness", None),
                ("R1-security-1", "security", Some(ReviewTag::Sensitive)),
            ][..],
            Some(ReviewTag::Sensitive),
        ),
        (
            &[
                ("R1-correctness-1", "correctness", Some(ReviewTag::Contract)),
                ("R1-security-1", "security", Some(ReviewTag::HardToUndo)),
            ][..],
            Some(ReviewTag::HardToUndo),
        ),
        (
            &[
                ("R1-security-1", "security", Some(ReviewTag::HardToUndo)),
                ("R1-correctness-1", "correctness", Some(ReviewTag::Contract)),
            ][..],
            Some(ReviewTag::HardToUndo),
        ),
        (
            &[
                (
                    "R1-correctness-1",
                    "correctness",
                    Some(ReviewTag::HardToUndo),
                ),
                ("R1-security-1", "security", Some(ReviewTag::Sensitive)),
            ][..],
            Some(ReviewTag::Sensitive),
        ),
        (
            &[
                ("R1-security-1", "security", Some(ReviewTag::Sensitive)),
                (
                    "R1-correctness-1",
                    "correctness",
                    Some(ReviewTag::HardToUndo),
                ),
            ][..],
            Some(ReviewTag::Sensitive),
        ),
        (
            &[
                (
                    "R1-correctness-1",
                    "correctness",
                    Some(ReviewTag::HardToUndo),
                ),
                ("R1-tests-1", "tests", Some(ReviewTag::Sensitive)),
            ][..],
            Some(ReviewTag::HardToUndo),
        ),
        (
            &[
                ("R1-tests-1", "tests", Some(ReviewTag::Sensitive)),
                (
                    "R1-correctness-1",
                    "correctness",
                    Some(ReviewTag::HardToUndo),
                ),
            ][..],
            Some(ReviewTag::HardToUndo),
        ),
        (
            &[
                ("R1-correctness-1", "correctness", None),
                ("R1-tests-1", "tests", Some(ReviewTag::Sensitive)),
            ][..],
            None,
        ),
        (
            &[
                ("R1-tests-1", "tests", Some(ReviewTag::Sensitive)),
                ("R1-correctness-1", "correctness", None),
            ][..],
            None,
        ),
        (
            &[("R1-tests-1", "tests", Some(ReviewTag::Contract))][..],
            None,
        ),
    ] {
        let findings = sources
            .iter()
            .map(|&(id, reviewer, tag)| {
                let mut finding = finding(id, reviewer, Severity::Low, 3, "Off by one");
                finding.tag = tag;
                finding
            })
            .collect();
        let merged = merge_duplicates(findings);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].tag, kept, "{sources:?}");
    }

    // Old answers omit the tag; the offered schema also leaves it optional.
    let schema = adlc_review::findings::schema();
    let item = &schema["properties"]["findings"]["items"];
    assert!(item["properties"]["tag"].is_object());
    assert!(!item["required"].as_array().unwrap().contains(&json!("tag")));
    assert_eq!(
        item["properties"]["severity"]["description"],
        json!(adlc_review::findings::SEVERITY_RULE)
    );
    // Only the three defined tags are accepted.
    for (tag, valid) in [
        (None, true),
        (Some(json!(null)), true),
        (Some(json!("sensitive")), true),
        (Some(json!("contract")), true),
        (Some(json!("hard-to-undo")), true),
        (Some(json!("other")), false),
    ] {
        let mut claim = json!({"severity":"high","path":"src/a.rs","line":1,"text":"A claim"});
        if let Some(tag) = tag {
            claim["tag"] = tag;
        }
        let answer = json!({"findings":[claim]}).to_string();
        assert_eq!(
            adlc_review::findings::validate_reply_bytes(answer.as_bytes()).is_ok(),
            valid,
            "{answer}"
        );
    }
    for (schema, entries, valid) in [
        (
            "adlc.review-tags/1",
            json!([{"id":"F1","tag":"sensitive","reason":"A claim."}]),
            true,
        ),
        (
            "adlc.review-tags/2",
            json!([{"id":"F1","tag":"sensitive","reason":"A claim."}]),
            false,
        ),
        ("adlc.review-tags/1", json!([]), false),
        (
            "adlc.review-tags/1",
            json!([{"id":"F1","tag":"other","reason":"A claim."}]),
            false,
        ),
        (
            "adlc.review-tags/1",
            json!([{"id":"F1","tag":"contract","reason":" "}]),
            false,
        ),
        (
            "adlc.review-tags/1",
            json!([{"id":"F1","tag":"contract","reason":"x".repeat(201)}]),
            false,
        ),
        (
            "adlc.review-tags/1",
            json!([{"id":"F1","tag":"sensitive","reason":"A."},{"id":"F1","tag":"sensitive","reason":"B."}]),
            false,
        ),
    ] {
        let record = json!({"schema":schema,"findings":entries});
        let parsed = serde_json::from_value::<adlc_evidence::review_tags::ReviewTagsEvidence>(
            record.clone(),
        );
        assert_eq!(
            parsed.is_ok_and(|evidence| evidence.shape_problem().is_none()),
            valid,
            "{record}"
        );
    }
    for (count, reason, truncated) in [
        (1, "short".to_string(), false),
        (300, "🧭".repeat(200), true),
        (500, "\"".repeat(200), true),
    ] {
        let entries: Vec<_> = (0..count)
            .rev()
            .map(|n| ConfirmedReviewTag {
                id: format!("F{n:04}"),
                tag: ReviewTag::Sensitive,
                reason: reason.clone(),
            })
            .collect();
        let mut record = ReviewTagsEvidence {
            schema: REVIEW_TAGS_SCHEMA.into(),
            findings: entries.clone(),
        };
        let bytes = record.bounded_bytes().unwrap();
        assert!(bytes.len() <= MAX_REVIEW_TAGS_BYTES);
        assert_eq!(record.findings[0].id, "F0000");
        assert_eq!(record.findings.len() < count, truncated);
        assert!(record.shape_problem().is_none());
        let mut reversed = ReviewTagsEvidence {
            schema: REVIEW_TAGS_SCHEMA.into(),
            findings: entries.into_iter().rev().collect(),
        };
        assert_eq!(reversed.bounded_bytes().unwrap(), bytes);
        assert_eq!(
            serde_json::from_slice::<ReviewTagsEvidence>(&bytes).unwrap(),
            record
        );
    }
    let mut boundary = ReviewTagsEvidence {
        schema: REVIEW_TAGS_SCHEMA.into(),
        findings: vec![ConfirmedReviewTag {
            id: "x".into(),
            tag: ReviewTag::Contract,
            reason: "A claim.".into(),
        }],
    };
    let length = serde_json::to_vec(&boundary).unwrap().len();
    boundary.findings[0].id = "x".repeat(MAX_REVIEW_TAGS_BYTES - length + 1);
    assert_eq!(
        boundary.bounded_bytes().unwrap().len(),
        MAX_REVIEW_TAGS_BYTES
    );
    boundary.findings[0].id.push('x');
    assert!(
        boundary
            .bounded_bytes()
            .unwrap_err()
            .contains("Cannot fit one confirmed finding")
    );
}

/// A reported risk becomes the risk kind of the finding's risk key: lowercase words joined by
/// single hyphens, capped. Nothing left means no kind.
#[test]
fn a_reported_risk_becomes_a_short_risk_kind() {
    let long = "a".repeat(adlc_review::findings::MAX_RISK_CHARS + 10);
    let capped = "a".repeat(adlc_review::findings::MAX_RISK_CHARS);
    for (reported, kind) in [
        ("overflow", Some("overflow")),
        ("  Integer Overflow!! ", Some("integer-overflow")),
        ("missing_test", Some("missing-test")),
        ("`rm -rf`\n", Some("rm-rf")),
        ("!!", None),
        ("", None),
        (long.as_str(), Some(capped.as_str())),
    ] {
        assert_eq!(
            adlc_review::findings::risk_kind(reported).as_deref(),
            kind,
            "{reported:?}"
        );
    }
}

/// Contract §11.2, "Review calibration set": each row of `calibration.jsonl` scores labelled
/// findings before and after a change.
#[test]
fn calibration_vectors_pass() {
    let vectors = include_str!("../../../../conformance/vectors/review/calibration.jsonl");
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let id = v["id"].as_str().unwrap();
        let cases: Vec<adlc_review::calibration::Case> =
            serde_json::from_value(v["cases"].clone()).unwrap();
        let report = adlc_review::calibration::score(&cases);
        if let Some(error) = v["expect"].get("error").and_then(Value::as_str) {
            assert_eq!(report.unwrap_err(), error, "{id}");
            continue;
        }
        let report = report.unwrap_or_else(|error| panic!("{id}: {error}"));
        let before: adlc_review::calibration::Score =
            serde_json::from_value(v["expect"]["before"].clone()).unwrap();
        let after: adlc_review::calibration::Score =
            serde_json::from_value(v["expect"]["after"].clone()).unwrap();
        assert_eq!((&report.before, &report.after), (&before, &after), "{id}");
        assert_eq!(report.line(), v["expect"]["line"].as_str().unwrap(), "{id}");
    }
}
