//! Practices of the base pack at the gate (contract §10, "Practices at the gate").
use super::*;

const CONFIG: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"packs":{"use":["rust-lint"],"external":[{"id":"example","path":"tools/example-pack"}]}}"#;
const PROSE: &str = "# Example pack\n\n## Notes\n\nA synthetic pack.\n";
const SIGNAL: &str = "repository/example/proof";

fn pack(gate: &str, when: &str) -> String {
    pack_with(gate, when, "")
}

fn pack_with(gate: &str, when: &str, plan: &str) -> String {
    format!(
        r#"{{"schema":"adlc.external-pack/2","id":"example","version":"1.0.0","prose":{{"planner":"planner.md"}},"practices":[{{"id":"proof","when":{{"paths":["{when}"]}}{plan},"files":{{"paths":["proof/**"]}},"measure":{{"command":["sh","tools/measure.sh"],"targets":[{{"paths":["src.rs"],"run":["area:a"]}}],"groupBy":["k"],"thresholds":{{"existing":{{"maxDropPoints":5}}}},"gate":"{gate}"}}}}]}}"#
    )
}

fn fixture(gate: &str, when: &str) -> Fixture {
    Fixture::build_with(
        CONFIG,
        &[
            ("tools/example-pack/pack.json", &pack(gate, when)),
            ("tools/example-pack/planner.md", PROSE),
        ],
    )
}

fn observation(passed: u64, failed: u64) -> String {
    json!({"schema":"adlc.measurement/1","observations":[
        {"target":"area:a","labels":{"k":"v"},"passed":passed,"failed":failed,"skipped":0,"errored":0}
    ]})
    .to_string()
}

fn blob(f: &Fixture, name: &str, text: &str) -> EvidenceRef {
    let mut entry = put_evidence(&f.repo.0, ID, EvidenceKind::TestOutput, text.as_bytes()).unwrap();
    entry.name = name.into();
    entry
}

const PLAN: &str = r#","plan":{"heading":"Proof","actions":["create","reuse"]}"#;

/// The record of the plan: one `reuse` of the measured target.
fn records() -> Vec<adlc_packs::practice_plan::Record> {
    vec![adlc_packs::practice_plan::Record {
        id: "R1".into(),
        outcome: 1,
        action: "reuse".into(),
        target: "area:a".into(),
        path: None,
        expect: None,
        reason: None,
    }]
}

const PRACTICES: &str = r#"{"schema":"adlc.practices/1","practices":[{"id":"example/proof","records":[{"id":"R1","outcome":1,"action":"reuse","target":"area:a"}]}]}"#;

/// A fixture whose head holds the run's `spec.md` with `section` and the records file.
fn planned(gate: &str, section: &str) -> Fixture {
    let mut f = Fixture::build_with(
        CONFIG,
        &[
            (
                "tools/example-pack/pack.json",
                &pack_with(gate, "src.rs", PLAN),
            ),
            ("tools/example-pack/planner.md", PROSE),
        ],
    );
    let spec = format!(
        "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n## Proof\n{section}\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test`\n"
    );
    f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), &spec);
    f.head = f
        .repo
        .commit(&format!(".adlc/changes/{ID}/practices.json"), PRACTICES);
    f
}

fn rendered() -> String {
    adlc_packs::practice_plan::render(true, &records())
}

/// A chain whose `measure` statement stores `base` and `head` result files and a record that
/// says `said`. `tree` is the commit whose tree the statement covers.
fn chain(f: &Fixture, said: &str, files: (&str, &str), tree: &str, statement_result: StepResult) {
    chain_with(f, said, files, tree, statement_result, None);
}

/// Like [`chain`]. With `used`, the statement stores those records as the ones it measured.
fn chain_with(
    f: &Fixture,
    said: &str,
    files: (&str, &str),
    tree: &str,
    statement_result: StepResult,
    used: Option<&str>,
) {
    let head_tree = git(&f.repo.0, &["rev-parse", &format!("{tree}^{{tree}}")]);
    let base_result = blob(f, "measure-result-base-1", files.0);
    let head_result = blob(f, "measure-result-head-1", files.1);
    let record = json!({
        "schema": "adlc.measure/1",
        "base": f.base,
        "head": f.head,
        "tree": head_tree,
        "pack": "example",
        "practice": "proof",
        "packDigest": "sha256:synthetic",
        "targets": ["area:a"],
        "verdict": said,
        "results": [
            {"side": "base", "trial": 1, "digest": base_result.digest},
            {"side": "head", "trial": 1, "digest": head_result.digest},
        ],
    });
    let mut record = record;
    let mut stored = Vec::new();
    if let Some(text) = used {
        let entry = blob(f, "practice-records/example/proof", text);
        record["recordsDigest"] = json!(entry.digest);
        stored.push(entry);
    }
    let record = blob(f, "measure/example/proof", &record.to_string());
    let mut steps: Vec<&str> = STEPS.to_vec();
    steps.insert(steps.len() - 1, "measure");
    let other = subject(&f.repo.0, tree, Some(&f.base)).unwrap();
    f.chain_steps(&steps, true, |_, st| {
        if matches!(st.predicate.step.as_str(), "measure" | "certificate") {
            st.predicate.signals = vec!["behavior-change".into(), SIGNAL.into()];
        }
        if st.predicate.step == "measure" {
            st.subject[0].digest = other.clone();
            st.predicate.result = statement_result.clone();
            st.predicate.evidence = vec![record.clone(), base_result.clone(), head_result.clone()];
            st.predicate.evidence.extend(stored.clone());
        }
    });
}

fn without_measure(f: &Fixture) {
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "certificate" {
            st.predicate.signals = vec!["behavior-change".into(), SIGNAL.into()];
        }
    });
}

const HOLDS: (&str, &str) = (
    r#"{"schema":"adlc.measurement/1","observations":[{"target":"area:a","labels":{"k":"v"},"passed":20,"failed":0,"skipped":0,"errored":0}]}"#,
    r#"{"schema":"adlc.measurement/1","observations":[{"target":"area:a","labels":{"k":"v"},"passed":20,"failed":0,"skipped":0,"errored":0}]}"#,
);

fn line(r: &Report) -> bool {
    r.text.contains("Practice `example/proof`")
}

#[test]
fn a_practice_with_no_statement_is_a_notice_under_advisory_and_a_finding_under_require() {
    let f = fixture("advisory", "src.rs");
    without_measure(&f);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text
            .contains("no passing measurement covers the certified commit"),
        "{}",
        r.text
    );

    let f = fixture("require", "src.rs");
    without_measure(&f);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains("`measure.gate` is `require`"), "{}", r.text);
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Warn, "{}", r.text);
}

#[test]
fn a_passing_statement_that_holds_up_covers_the_certified_commit() {
    for gate in ["advisory", "require"] {
        let f = fixture(gate, "src.rs");
        chain(&f, "pass", HOLDS, &f.head, StepResult::Pass);
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Pass, "{gate}: {}", r.text);
        assert!(!line(&r), "{gate}: {}", r.text);
    }
}

#[test]
fn a_statement_whose_verdict_does_not_match_its_result_files_fails_in_both_modes() {
    let dropped = observation(10, 10);
    for gate in ["advisory", "require"] {
        let f = fixture(gate, "src.rs");
        chain(&f, "pass", (HOLDS.0, &dropped), &f.head, StepResult::Pass);
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{gate}: {}", r.text);
        assert!(r.text.contains("does not hold up"), "{gate}: {}", r.text);
        assert!(r.text.contains("give"), "{gate}: {}", r.text);
    }
}

#[test]
fn a_pass_on_an_older_tree_and_a_statement_that_does_not_pass_are_not_covered() {
    let f = fixture("require", "src.rs");
    chain(&f, "pass", HOLDS, &f.first, StepResult::Pass);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains("older tree"), "{}", r.text);

    let dropped = observation(10, 10);
    let f = fixture("require", "src.rs");
    chain(&f, "fail", (HOLDS.0, &dropped), &f.head, StepResult::Fail);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains("does not pass"), "{}", r.text);

    let f = fixture("advisory", "src.rs");
    chain(&f, "pass", HOLDS, &f.first, StepResult::Pass);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(line(&r), "{}", r.text);
}

#[test]
fn a_measurement_stands_when_only_the_run_folder_changed_after_it() {
    // (the path that a later commit writes, whether the measurement still covers the tree)
    let rows: [(&str, bool); 3] = [
        ("RUNFOLDER", true),
        (".adlc/changes/other-run/run-record.json", false),
        ("src.rs", false),
    ];
    for (path, covered) in rows {
        let mut f = fixture("require", "src.rs");
        let measured = f.head.clone();
        let path = path.replace("RUNFOLDER", &format!(".adlc/changes/{ID}/run-record.json"));
        if let Some(parent) = std::path::Path::new(&path).parent() {
            std::fs::create_dir_all(f.repo.0.join(parent)).unwrap();
        }
        f.head = f.repo.commit(&path, "{}\n");
        chain(&f, "pass", HOLDS, &measured, StepResult::Pass);
        let r = f.report(Mode::Enforce);
        if covered {
            assert_eq!(r.verdict, Verdict::Pass, "{path}: {}", r.text);
            assert!(!line(&r), "{path}: {}", r.text);
        } else {
            assert_eq!(r.verdict, Verdict::Fail, "{path}: {}", r.text);
            assert!(r.text.contains("older tree"), "{path}: {}", r.text);
        }
    }
}

#[test]
fn a_pull_request_that_no_when_rule_matches_and_that_carries_no_signal_needs_nothing() {
    let f = fixture("require", "other/**");
    f.chain_steps(STEPS, true, |_, _| {});
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!line(&r), "{}", r.text);
}

#[test]
fn the_diff_raises_a_practice_that_the_certificate_does_not_name() {
    let f = fixture("require", "src.rs");
    f.chain_steps(STEPS, true, |_, _| {});
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(line(&r), "{}", r.text);
}

#[test]
fn proof_files_of_the_base_pack_are_not_code_at_the_gate() {
    let f = fixture("advisory", "src.rs");
    let policy = adlc_gate::policy::BasePolicy::read(&f.repo.0, &f.base, None).unwrap();
    assert!(policy.rules.is_verification("proof/cases/a.ts"));
    assert!(!policy.rules.is_verification("src/a.ts"));
    // A pack that the gate cannot read leaves every file code.
    let f = Fixture::build_with(
        CONFIG,
        &[
            ("tools/example-pack/pack.json", "{"),
            ("tools/example-pack/planner.md", PROSE),
        ],
    );
    let policy = adlc_gate::policy::BasePolicy::read(&f.repo.0, &f.base, None).unwrap();
    assert!(!policy.rules.is_verification("proof/cases/a.ts"));
}

#[test]
fn an_exempt_pull_request_skips_the_practices() {
    let config = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"mode":"enforce","exemptPaths":["docs/**"]},"packs":{"use":["rust-lint"],"external":[{"id":"example","path":"tools/example-pack"}]}}"#;
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join("tools/example-pack")).unwrap();
    std::fs::create_dir_all(repo.0.join("docs")).unwrap();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit("tools/example-pack/pack.json", &pack("require", "docs/**"));
    repo.commit("tools/example-pack/planner.md", PROSE);
    repo.commit(".adlc/config.json", config);
    let base = repo.commit("docs/guide.md", "# Guide\n");
    let head = repo.commit("docs/guide.md", "# Guide\n\nMore words.\n");
    let comments = FakeComments::default();
    let r = verify(
        Input {
            base: &base,
            head: &head,
            pr: 7,
            mode: Some(Mode::Enforce),
            secret: &Secret::new(String::new()),
        },
        &SafeGit(repo.0.clone()),
        &Host("author@example.org"),
        &comments,
    );
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(r.text.contains("gate.exemptPaths"), "{}", r.text);
    assert!(!line(&r), "{}", r.text);
}

fn canonical() -> String {
    adlc_packs::practice_plan::canonical_text(true, &records())
}

#[test]
fn records_that_do_not_render_to_the_approved_section_fail_in_both_modes() {
    for gate in ["advisory", "require"] {
        let f = planned(gate, "| Id | Outcome |\n|---|---|\n| R1 | 1 |\n");
        chain_with(
            &f,
            "pass",
            HOLDS,
            &f.head,
            StepResult::Pass,
            Some(&canonical()),
        );
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{gate}: {}", r.text);
        assert!(
            r.text.contains("do not render to the section `## Proof`"),
            "{gate}: {}",
            r.text
        );
    }
}

#[test]
fn a_statement_that_used_the_approved_records_is_covered() {
    let f = planned("require", &rendered());
    chain_with(
        &f,
        "pass",
        HOLDS,
        &f.head,
        StepResult::Pass,
        Some(&canonical()),
    );
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!line(&r), "{}", r.text);
}

#[test]
fn a_statement_that_used_other_records_does_not_hold_up() {
    let f = planned("advisory", &rendered());
    chain_with(
        &f,
        "pass",
        HOLDS,
        &f.head,
        StepResult::Pass,
        Some("| other |\n"),
    );
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text
            .contains("not the records that render to the approved section"),
        "{}",
        r.text
    );
}

#[test]
fn a_statement_that_does_not_pass_still_has_to_hold_up() {
    // (what the record says, the result of the statement, the files, the part of the finding)
    let dropped = observation(10, 10);
    let rows: [(&str, StepResult, (&str, &str), &str); 2] = [
        ("fail", StepResult::Fail, HOLDS, "does not hold up"),
        (
            "fail",
            StepResult::Fail,
            (HOLDS.0, dropped.as_str()),
            "does not pass",
        ),
    ];
    for (said, result, files, part) in rows {
        for gate in ["advisory", "require"] {
            let f = fixture(gate, "src.rs");
            chain(&f, said, files, &f.head, result.clone());
            let r = f.report(Mode::Enforce);
            let integrity = part == "does not hold up";
            if integrity || gate == "require" {
                assert_eq!(r.verdict, Verdict::Fail, "{part} {gate}: {}", r.text);
            } else {
                assert_eq!(r.verdict, Verdict::Pass, "{part} {gate}: {}", r.text);
            }
            assert!(r.text.contains(part), "{part} {gate}: {}", r.text);
        }
    }
}
