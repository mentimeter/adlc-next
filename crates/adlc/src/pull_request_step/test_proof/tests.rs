//! Tests for the Test proof summary, its run report section, the one-line footer hint and
//! the summary on the visual pages (contract §6, "`pull-request`: artifacts").

use super::*;
use crate::pull_request_step::run_report::{Report, escape};
use crate::pull_request_step::{artifacts, body, evidence_table, guide, tour, visual_report};
use serde_json::{Value, json};

const RUN: &str = "T-0000000000000000000000000A";

fn summary_of(case: &adlc_conformance::vectors::Case) -> Option<Summary> {
    let spec = case.str("spec");
    let proof = case.value.get("baseProof").filter(|value| !value.is_null());
    let base_tests = case.value.get("baseTests").filter(|value| !value.is_null());
    let log = case
        .value
        .get("log")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let review = case.value.get("review").filter(|value| !value.is_null());
    summary(spec, proof, base_tests, &log, review)
}

fn row_json(row: &Row) -> Value {
    json!({
        "path": row.path,
        "base": row.base,
        "runB": row.run_b,
        "doneWhen": row.done_when,
        "note": row.note,
    })
}

fn escaped(text: &str) -> String {
    let known = adlc_evidence::known_from_env();
    let known: Vec<&str> = known.iter().map(String::as_str).collect();
    escape(&adlc_evidence::scrub(text, &known))
}

fn expected_row_html(row: &Value) -> String {
    let path = escaped(row["path"].as_str().unwrap());
    let base = escaped(row["base"].as_str().unwrap());
    let run_b = row["runB"]
        .as_str()
        .map(escaped)
        .unwrap_or_else(|| "none".to_owned());
    let done_when = row["doneWhen"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|number| number.as_u64().unwrap().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let note = escaped(row["note"].as_str().unwrap_or_default());
    format!(
        "<tr><td><code>{path}</code></td><td>{base}</td><td>{run_b}</td><td>{done_when}</td><td>{note}</td></tr>"
    )
}

fn statement(
    run: &str,
    digest: adlc_evidence::Digest,
    step: &str,
    evidence: Vec<adlc_evidence::EvidenceRef>,
) -> adlc_evidence::Statement {
    use adlc_evidence::{Predicate, Statement, StepResult, Subject, Tool};
    Statement {
        _type: adlc_evidence::STATEMENT_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest,
        }],
        predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
        predicate: Predicate {
            ticket: run.into(),
            step: step.into(),
            eval: false,
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence,
            tool: Tool {
                version: "0.0.0".into(),
                policy: None,
                build: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    }
}

/// A synthetic repository with `spec` at the run folder and its run files, without a
/// `base-proof` statement.
fn repo_with_proof_file(
    label: &str,
    spec: &str,
    proof: &Value,
    log: &[Value],
) -> (crate::testutil::Scratch, std::path::PathBuf) {
    let repo = crate::testutil::temp_repo(label);
    std::fs::write(repo.join("base.txt"), "base\n").unwrap();
    // adlc-lint-ignore run-data-reference -- Builds a synthetic run folder whose spec sits at a commit.
    let folder = repo.join(format!(".adlc/changes/{RUN}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("spec.md"), spec).unwrap();
    let git = |args: &[&str]| crate::testutil::git(&repo, args).unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "--no-gpg-sign", "-m", "base"]);
    let dir = repo.join(".git/adlc-next/runs").join(RUN);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("base-proof.json"), proof.to_string()).unwrap();
    if !log.is_empty() {
        let text: String = log.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(dir.join("log.jsonl"), text).unwrap();
    }
    let st: crate::state::RunState = serde_json::from_value(json!({
        "run": RUN, "request": "Synthetic request", "session": "s-1", "open": 0,
        "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
        "answers": []
    }))
    .unwrap();
    crate::state::save_atomic(&dir, &st).unwrap();
    (repo, dir)
}

/// A synthetic repository with `spec` at the run folder and a passing `base-proof`
/// statement whose evidence is `proof`. The run folder also holds `base-proof.json`, the
/// log lines and a minimal run state, as a real run does.
fn repo_with_proof(
    label: &str,
    spec: &str,
    proof: &Value,
    log: &[Value],
) -> (crate::testutil::Scratch, std::path::PathBuf) {
    let (repo, dir) = repo_with_proof_file(label, spec, proof, log);
    let digest = adlc_evidence::subject(&repo, "HEAD", None).unwrap();
    let bytes = serde_json::to_vec(proof).unwrap();
    let mut entry =
        adlc_evidence::put_evidence(&repo, RUN, adlc_evidence::EvidenceKind::TestOutput, &bytes)
            .unwrap();
    entry.name = "base-proof".into();
    adlc_evidence::append_local(
        &repo,
        RUN,
        statement(RUN, digest, "base-proof", vec![entry]),
        &adlc_evidence::Signer::Unsigned,
    )
    .unwrap();
    (repo, dir)
}

/// The `report` vectors: each row gives the summary counts, per-file rows, preserved
/// facts and the HTML section that the run report renders after Done when.
#[test]
fn report() {
    let cases = adlc_conformance::vectors::load("run-state/test-proof.jsonl")
        .unwrap_or_else(|error| panic!("{error}"));
    for case in &cases {
        let id = case.id();
        let expect = case.get("expect");
        let summary = summary_of(case);
        assert_eq!(
            summary.is_some(),
            expect["section"].as_bool().unwrap(),
            "{id}: section"
        );
        let evidence = evidence_table::rows(
            case.str("spec"),
            &[("base-proof".into(), "pass".into())],
            None,
            None,
            None,
        );
        match &summary {
            None => {
                assert!(expect["counts"].is_null(), "{id}: counts");
                assert_eq!(expect["rows"], json!([]), "{id}: rows");
                let page = Report {
                    evidence,
                    test_proof: None,
                    ..Report::default()
                }
                .render();
                assert!(!page.contains("id=\"test-proof\""), "{id}: {page}");
            }
            Some(summary) => {
                let counts = summary.counts_line();
                assert_eq!(
                    counts.as_deref().map(Value::from).unwrap_or(Value::Null),
                    expect["counts"],
                    "{id}: counts"
                );
                let rows: Vec<Value> = summary.rows().iter().map(row_json).collect();
                assert_eq!(Value::Array(rows), expect["rows"], "{id}: rows");
                let html = summary.html();
                assert!(html.contains("id=\"test-proof\""), "{id}: {html}");
                assert!(html.contains("Test proof"), "{id}: {html}");
                if let Some(expected) = expect.get("preserved") {
                    let facts = summary.preserved().expect("preserved facts");
                    assert_eq!(facts.route, expected["route"].as_str().unwrap(), "{id}");
                    let kept: Vec<Value> = facts.kept.iter().cloned().map(Value::from).collect();
                    assert_eq!(Value::Array(kept), expected["kept"], "{id}: kept");
                    assert_eq!(
                        facts.review,
                        expected["review"].as_str().unwrap(),
                        "{id}: review"
                    );
                    for kept in expected["kept"].as_array().unwrap() {
                        assert!(
                            html.contains(&escaped(kept.as_str().unwrap())),
                            "{id}: {kept}: {html}"
                        );
                    }
                    assert!(
                        html.contains(&escaped(expected["route"].as_str().unwrap())),
                        "{id}: route: {html}"
                    );
                    assert!(
                        html.contains(&escaped(expected["review"].as_str().unwrap())),
                        "{id}: review: {html}"
                    );
                    assert!(
                        !html.contains("<table"),
                        "{id}: preserved has no table: {html}"
                    );
                } else {
                    let counts = counts.as_deref().expect("a counts line");
                    assert!(html.contains(&escaped(counts)), "{id}: counts line: {html}");
                    assert!(html.contains("<details"), "{id}: folded: {html}");
                    assert!(html.contains("<table"), "{id}: table: {html}");
                    for row in expect["rows"].as_array().unwrap() {
                        let wanted = expected_row_html(row);
                        assert!(html.contains(&wanted), "{id}: missing {wanted}: {html}");
                    }
                }
                let page = Report {
                    evidence,
                    test_proof: Some(summary.clone()),
                    ..Report::default()
                }
                .render();
                let done_when = page.find("Done when").expect("the Done when section");
                let section = page
                    .find("id=\"test-proof\"")
                    .expect("the Test proof section");
                assert!(done_when < section, "{id}: the section follows Done when");
                assert_eq!(
                    artifacts::host_filter_problem(&artifacts::space_after_links(&page)),
                    None,
                    "{id}: the host takes the page"
                );
                let bare = Report {
                    evidence: evidence_table::rows(
                        case.str("spec"),
                        &[("base-proof".into(), "pass".into())],
                        None,
                        None,
                        None,
                    ),
                    test_proof: None,
                    ..Report::default()
                }
                .render();
                assert!(
                    !bare.contains("id=\"test-proof\""),
                    "{id}: no summary, no section"
                );
            }
        }
    }
    // A path is a scrubbed and escaped code span.
    let hostile = json!({
        "schema": "adlc.base-proof/1",
        "kind": "test-report",
        "baseResults": [{
            "path": "tests/<script>.rs",
            "result": "fails",
            "runBFailure": "test-failure",
            "doneWhen": [1],
        }],
    });
    let summary = summary(
        case_spec(&cases, "test-proof.mixed"),
        Some(&hostile),
        None,
        &[],
        None,
    )
    .expect("a summary");
    let html = summary.html();
    assert!(html.contains("tests/&lt;script&gt;.rs"), "{html}");
    assert!(!html.contains("<script"), "{html}");
    // The run report reads the summary of the latest passing base-proof statement.
    let mixed = find_case(&cases, "test-proof.mixed");
    let proof = mixed.get("baseProof");
    let log = mixed.get("log").as_array().cloned().unwrap_or_default();
    let (repo, dir) = repo_with_proof("test-proof-report", mixed.str("spec"), proof, &log);
    let report = Report::read(&repo, &dir, RUN, "HEAD");
    assert!(report.test_proof.is_some(), "the report holds the summary");
    let page = report.render();
    for wanted in [
        "id=\"test-proof\"",
        "Test proof: 1 fails on the base · 1 fails only by build or load · 1 passes on the base (not proof)",
        "<code>tests/a.rs</code>",
    ] {
        assert!(page.contains(wanted), "missing {wanted}: {page}");
    }
}

fn find_case<'a>(
    cases: &'a [adlc_conformance::vectors::Case],
    id: &str,
) -> &'a adlc_conformance::vectors::Case {
    cases
        .iter()
        .find(|case| case.id() == id)
        .unwrap_or_else(|| panic!("no vector {id}"))
}

fn case_spec<'a>(cases: &'a [adlc_conformance::vectors::Case], id: &str) -> &'a str {
    find_case(cases, id).str("spec")
}

/// The `footer` vectors: with the published run report, one line links its Test proof
/// section only when a file is not proof or proves only by a build or load failure. Without
/// the report, the per-file list stays.
#[test]
fn footer() {
    let cases = adlc_conformance::vectors::load("run-state/test-proof.jsonl")
        .unwrap_or_else(|error| panic!("{error}"));
    for case in &cases {
        let id = case.id();
        let expect = case.get("expect");
        let summary = summary_of(case);
        let fallback: Vec<String> = summary
            .as_ref()
            .map(Summary::fallback_lines)
            .unwrap_or_default();
        let wanted: Vec<&str> = expect["fallback"].as_str().into_iter().collect();
        assert_eq!(fallback, wanted, "{id}: fallback");
        let report_url = case.value.get("reportUrl").and_then(Value::as_str);
        match (&summary, report_url) {
            (Some(summary), Some(url)) => {
                let line = summary.footer_line(url);
                assert_eq!(
                    line.as_deref().map(Value::from).unwrap_or(Value::Null),
                    expect["footer"],
                    "{id}: footer line"
                );
            }
            _ => assert!(expect["footer"].is_null(), "{id}: no footer line"),
        }
    }
    let mixed = find_case(&cases, "test-proof.mixed");
    let spec = mixed.str("spec");
    let proof = mixed.get("baseProof");
    let url = mixed.value["reportUrl"].as_str().unwrap();
    let line = mixed.get("expect")["footer"].as_str().unwrap();
    let fallback = mixed.get("expect")["fallback"].as_str().unwrap();
    let (repo, dir) = repo_with_proof("test-proof-footer", spec, proof, &[]);
    let with_report = guide::body_with_footer(
        &repo,
        &dir,
        RUN,
        None,
        "Synthetic change.\n",
        false,
        &[],
        Some(url),
        &[],
    )
    .unwrap();
    assert!(with_report.contains(line), "{with_report}");
    assert!(
        !with_report.contains("`tests/c.rs` (passes on base, not proof)"),
        "the published report replaces the per-file list: {with_report}"
    );
    assert!(
        body::check(&with_report, &body::Rules::default())
            .refusals
            .is_empty(),
        "{with_report}"
    );
    let without_report = guide::body_with_footer(
        &repo,
        &dir,
        RUN,
        None,
        "Synthetic change.\n",
        false,
        &[],
        None,
        &[],
    )
    .unwrap();
    assert!(without_report.contains(fallback), "{without_report}");
    assert!(
        !without_report.contains("🧪 Test proof:"),
        "{without_report}"
    );
    assert!(
        body::check(&without_report, &body::Rules::default())
            .refusals
            .is_empty(),
        "{without_report}"
    );
    for (id, expected) in [
        ("test-proof.all-failing-on-base", false),
        ("test-proof.preserved-behaviour", false),
    ] {
        let case = find_case(&cases, id);
        let proof = case.get("baseProof");
        let log = case.get("log").as_array().cloned().unwrap_or_default();
        let (repo, dir) = repo_with_proof(id, case.str("spec"), proof, &log);
        let full = guide::body_with_footer(
            &repo,
            &dir,
            RUN,
            None,
            "Synthetic change.\n",
            false,
            &[],
            Some(url),
            &[],
        )
        .unwrap();
        assert_eq!(full.contains("🧪 Test proof:"), expected, "{id}: {full}");
    }
    let moved = find_case(&cases, "test-proof.moved");
    let (repo, dir) = repo_with_proof(
        "test-proof-footer-moved",
        moved.str("spec"),
        moved.get("baseProof"),
        &[],
    );
    let full = guide::body_with_footer(
        &repo,
        &dir,
        RUN,
        None,
        "Synthetic change.\n",
        false,
        &[],
        Some(url),
        &[],
    )
    .unwrap();
    assert!(
        full.contains(moved.get("expect")["footer"].as_str().unwrap()),
        "{full}"
    );
    // Without a readable summary there is no report section to link, so the footer keeps
    // the per-file list from base-proof.json.
    let (repo, dir) = repo_with_proof_file(
        "test-proof-footer-no-summary",
        mixed.str("spec"),
        proof,
        &[],
    );
    let no_summary = guide::body_with_footer(
        &repo,
        &dir,
        RUN,
        None,
        "Synthetic change.\n",
        false,
        &[],
        Some(url),
        &[],
    )
    .unwrap();
    assert!(no_summary.contains(fallback), "{no_summary}");
    assert!(!no_summary.contains("🧪 Test proof:"), "{no_summary}");
    assert!(
        body::check(&no_summary, &body::Rules::default())
            .refusals
            .is_empty(),
        "{no_summary}"
    );
}

/// Visual pages show the same Test proof summary with a link to the run report section
/// when its address is known, and name the run report in plain text otherwise. A
/// preserved-behaviour run shows its route facts instead of the table, and a run without
/// base proof shows no Test proof section.
#[test]
fn visual() {
    let cases = adlc_conformance::vectors::load("run-state/test-proof.jsonl")
        .unwrap_or_else(|error| panic!("{error}"));
    let mixed_case = find_case(&cases, "test-proof.mixed");
    let mixed = summary_of(mixed_case).expect("mixed summary");
    let preserved_case = find_case(&cases, "test-proof.preserved-behaviour");
    let preserved = summary_of(preserved_case).expect("preserved summary");
    let url = "https://github.com/example/project/pull/7/artifacts/2";
    let commit = "a".repeat(40);
    let graph = json!({
        "schema": tour::SCHEMA,
        "summary": "Synthetic change.",
        "modules": [],
        "flows": [],
        "couplingNotes": [],
        "stops": [],
    });
    struct Row<'a> {
        name: &'a str,
        page: &'a str,
        report_url: Option<&'a str>,
        summary: Option<&'a Summary>,
        preserved: bool,
        linked: bool,
    }
    let rows = [
        Row {
            name: "visual diff with the run report",
            page: "diff",
            report_url: Some(url),
            summary: Some(&mixed),
            preserved: false,
            linked: true,
        },
        Row {
            name: "visual diff without the run report address",
            page: "diff",
            report_url: None,
            summary: Some(&mixed),
            preserved: false,
            linked: false,
        },
        Row {
            name: "code tour with the run report",
            page: "tour",
            report_url: Some(url),
            summary: Some(&mixed),
            preserved: false,
            linked: true,
        },
        Row {
            name: "preserved-behaviour on a visual page",
            page: "diff",
            report_url: Some(url),
            summary: Some(&preserved),
            preserved: true,
            linked: true,
        },
        Row {
            name: "no base proof on a visual page",
            page: "diff",
            report_url: Some(url),
            summary: None,
            preserved: false,
            linked: false,
        },
    ];
    for row in rows {
        let html = match row.page {
            "diff" => visual_report::VisualPage {
                rung: "preview".into(),
                test_proof: row.summary.cloned(),
                report_url: row.report_url.map(str::to_owned),
                ..visual_report::VisualPage::default()
            }
            .render(),
            "tour" => tour::render(
                &graph,
                &commit,
                None,
                None,
                None,
                None,
                |_, _, _| None,
                row.summary,
                row.report_url,
            ),
            _ => unreachable!(),
        };
        if row.summary.is_none() {
            assert!(!html.contains("Test proof"), "{}: {html}", row.name);
            assert!(!html.contains("id=\"test-proof\""), "{}: {html}", row.name);
            assert!(!html.contains("#test-proof"), "{}: {html}", row.name);
            continue;
        }
        assert!(html.contains("id=\"test-proof\""), "{}: {html}", row.name);
        let summary = row.summary.unwrap();
        if row.preserved {
            let facts = summary.preserved().expect("preserved facts");
            assert!(
                html.contains(&escaped(&facts.route)),
                "{}: route: {html}",
                row.name
            );
            for kept in &facts.kept {
                assert!(
                    html.contains(&escaped(kept)),
                    "{}: kept {kept}: {html}",
                    row.name
                );
            }
            assert!(
                html.contains(&escaped(&facts.review)),
                "{}: review: {html}",
                row.name
            );
            assert!(!html.contains("<table"), "{}: no table: {html}", row.name);
        } else {
            let counts = summary.counts_line().expect("counts");
            assert!(
                html.contains(&escaped(&counts)),
                "{}: counts: {html}",
                row.name
            );
            assert!(html.contains("<table"), "{}: table: {html}", row.name);
            for proof_row in summary.rows() {
                let path = format!("<code>{}</code>", escaped(&proof_row.path));
                assert!(html.contains(&path), "{}: {path}: {html}", row.name);
            }
        }
        if row.linked {
            assert!(
                html.contains(&format!("href=\"{url}#test-proof\"")),
                "{}: link: {html}",
                row.name
            );
            assert!(html.contains("the run report"), "{}: {html}", row.name);
        } else {
            assert!(!html.contains("#test-proof"), "{}: {html}", row.name);
            assert!(
                html.contains("Details in the run report."),
                "{}: plain page name: {html}",
                row.name
            );
        }
        assert_eq!(
            artifacts::host_filter_problem(&artifacts::space_after_links(&html)),
            None,
            "{}: the host takes the page",
            row.name
        );
    }
    // The visual page reads the report address from the published artifact record.
    let dir = crate::testutil::temp_dir("test-proof-visual-url");
    std::fs::write(
        dir.join("pull-request.json"),
        json!({"artifacts": [{
            "name": "ADLC run report",
            "commit": commit,
            "status": "published",
            "url": "https://github.com/example/project/pull/7/artifacts/2",
        }]})
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        artifacts::published_url(&dir, "ADLC run report", &commit).as_deref(),
        Some(url)
    );
    // A run without a visual page publishes no extra page:
    // `each_level_publishes_only_the_artifacts_that_add_something` in `pull_request_step.rs`
    // asserts that the published names hold only the run report without a visual page.
}
