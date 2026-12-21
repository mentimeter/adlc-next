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
}
impl Provider for TwoReviewers {
    fn send(&self, request: &ModelRequest) -> Result<ModelReply, ProviderError> {
        if let Some(answer) = support::dismissal_checks(request, true) {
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
                {"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic bug in the parser"},
                {"severity":"medium","path":"src/a.rs","line":2,"text":"Synthetic bug in the parser"},
            ]})
        } else {
            json!({"findings":[
                {"severity":"high","path":"src/a.rs","line":1,"text":"  synthetic BUG in\nthe   parser "},
                {"severity":"medium","path":"src/a.rs","line":1,"text":"Synthetic bug in the parsers"},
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
        signals: vec!["behavior-change".into()],
        config: &ModelsConfig::builtin(),
        provider: Some(provider),
        autofix: Default::default(),
        covered: None,
    })
}

fn read(repo: &Repo, name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(repo.dir.join(name)).unwrap()).unwrap()
}

fn verdict(id: &Value, path: &Value) -> Value {
    json!({"id":id,"verdict":"confirmed","reason":"Read the synthetic code.","checked":{"paths":[path],"commands":[]}})
}

fn write_verdicts(repo: &Repo, verdicts: Vec<Value>) {
    repo.write(
        &format!(".adlc/changes/{RUN}/review-verdicts.json"),
        &json!({ "verdicts": verdicts }).to_string(),
    );
}

#[test]
fn identical_findings_from_two_reviewers_merge_and_near_duplicates_stay_apart() {
    let repo = Repo::default();
    repo.write("src/a.rs", "changed one\nchanged two\n");
    let provider = TwoReviewers::default();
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
    assert_eq!(
        merged["merged"],
        json!([{"id":"R1-tests-1","reviewer":"tests"}])
    );
    assert_eq!(findings[1]["id"], "R1-correctness-2");
    assert_eq!(findings[1]["line"], 2);
    assert_eq!(findings[2]["id"], "R1-tests-2");
    assert!(findings[1].get("merged").is_none());
    assert!(findings[2].get("merged").is_none());
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "verifier");

    // The verdict names the merged item. A verdict for a merged source is unknown.
    let path = &merged["path"];
    write_verdicts(
        &repo,
        vec![
            verdict(&merged["id"], path),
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
            verdict(&merged["id"], path),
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

    // The fixer gets the merged item with its sources.
    assert_eq!(step::dispatch(&repo.dir).unwrap().unwrap().role, "fixer");
    let confirmed = read(&repo, "review-findings.json");
    assert_eq!(confirmed.as_array().unwrap().len(), 2);
    assert_eq!(confirmed[0]["merged"][0]["id"], "R1-tests-1");
    repo.write("src/a.rs", "fixed one\nfixed two\n");
    assert_eq!(advance(&repo, &provider).unwrap(), Action::Pass);
    let systems = provider.systems.lock().unwrap();
    assert_eq!(systems.len(), 2, "no reviewer re-reviews the fix");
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
