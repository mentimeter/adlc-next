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

/// The digest of the pack folder at the base, as the gate computes it.
fn pack_digest(f: &Fixture) -> String {
    let choice = adlc_packs::base_packs::base_choice(&f.repo.0, &f.base)
        .unwrap()
        .unwrap();
    match &choice.external[0].state {
        adlc_packs::external::Loaded::Active(pack) => pack.digest.clone(),
        other => panic!("the pack is not active: {other:?}"),
    }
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
    chain_with(f, said, files, tree, statement_result, None, &|_| {});
}

/// Like [`chain`]. With `used`, the statement stores those records as the ones it measured.
fn chain_with(
    f: &Fixture,
    said: &str,
    files: (&str, &str),
    tree: &str,
    statement_result: StepResult,
    used: Option<&str>,
    edit: &dyn Fn(&mut serde_json::Value),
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
        "packDigest": pack_digest(f),
        "targets": ["area:a"],
        "verdict": said,
        "results": [
            {"side": "base", "trial": 1, "digest": base_result.digest},
            {"side": "head", "trial": 1, "digest": head_result.digest},
        ],
    });
    let mut record = record;
    edit(&mut record);
    let mut stored = Vec::new();
    if let Some(text) = used {
        let entry = blob(f, "practice-records/example/proof", text);
        record["recordsDigest"] = json!(entry.digest);
        stored.push(entry);
    }
    let record = blob(f, "measure/example/proof", &record.to_string());
    let mut steps: Vec<&str> = STEPS.to_vec();
    steps.insert(steps.len() - 1, "measure");
    let approval = approval(f);
    if approval.is_some() {
        steps.insert(0, "plan-approval");
    }
    let other = subject(&f.repo.0, tree, Some(&f.base)).unwrap();
    f.chain_steps(&steps, true, |_, st| {
        approve(f, st, &approval);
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

/// The approval of the plan that the run folder at the head holds, when it holds one.
fn approval(f: &Fixture) -> Option<EvidenceRef> {
    let spec =
        std::fs::read_to_string(f.repo.0.join(format!(".adlc/changes/{ID}/spec.md"))).ok()?;
    Some(EvidenceRef {
        name: "approved-plan".into(),
        digest: head_covered(&f.repo.0, &spec).hash(),
    })
}

fn approve(f: &Fixture, st: &mut Statement, approval: &Option<EvidenceRef>) {
    if st.predicate.step == "plan-approval" {
        st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
        st.predicate.evidence = approval.iter().cloned().collect();
    }
}

fn without_measure(f: &Fixture) {
    let approval = approval(f);
    let mut steps: Vec<&str> = STEPS.to_vec();
    if approval.is_some() {
        steps.insert(0, "plan-approval");
    }
    f.chain_steps(&steps, true, |_, st| {
        approve(f, st, &approval);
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
            &|_| {},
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
        &|_| {},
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
        &|_| {},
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

const JUDGED_PROSE: &str =
    "# Example pack\n\n## Needs proof\n\nDoes this changed file need the measurement?\n";

fn judged_pack(gate: &str) -> String {
    format!(
        r#"{{"schema":"adlc.external-pack/2","id":"example","version":"1.0.0","prose":{{"planner":"planner.md"}},"practices":[{{"id":"proof","when":{{"paths":["src.rs"]}},"measure":{{"command":["sh","tools/measure.sh"],"targets":[{{"paths":["src.rs"],"run":["{{files}}"],"judge":"planner#needs-proof"}}],"groupBy":["k"],"thresholds":{{"existing":{{"maxDropPoints":5}}}},"gate":"{gate}"}}}}]}}"#
    )
}

/// A chain whose `measure` statement says that a judgment dropped `src.rs`. `blob` is the
/// recorded blob (`None` is the true one) and `verdict` is what the stored reply says.
fn judged_chain(f: &Fixture, blob_id: Option<&str>, verdict: &str) {
    let head_tree = git(&f.repo.0, &["rev-parse", &format!("{}^{{tree}}", f.head)]);
    let true_blob = git(&f.repo.0, &["rev-parse", &format!("{}:src.rs", f.head)]);
    let reply = json!({"targets": [{"target": "src.rs", "verdict": verdict, "reason": "A stub."}]});
    let record = json!({
        "schema": "adlc.measure/1",
        "base": f.base,
        "head": f.head,
        "tree": head_tree,
        "pack": "example",
        "practice": "proof",
        "packDigest": pack_digest(f),
        "targets": [],
        "dropped": [{"target": "src.rs", "entry": 0, "reason": "A stub.", "blob": blob_id.unwrap_or(&true_blob)}],
        "judgments": [{"entry": 0, "candidates": 1, "packet": "sha256:synthetic", "reply": "measure-judge-reply-0"}],
        "verdict": "pass",
        "results": [],
    });
    let reply = blob(f, "measure-judge-reply-0", &reply.to_string());
    let record = blob(f, "measure/example/proof", &record.to_string());
    let mut steps: Vec<&str> = STEPS.to_vec();
    steps.insert(steps.len() - 1, "measure");
    let other = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap();
    f.chain_steps(&steps, true, |_, st| {
        if matches!(st.predicate.step.as_str(), "measure" | "certificate") {
            st.predicate.signals = vec!["behavior-change".into(), SIGNAL.into()];
        }
        if st.predicate.step == "measure" {
            st.subject[0].digest = other.clone();
            st.predicate.result = StepResult::Pass;
            st.predicate.evidence = vec![record.clone(), reply.clone()];
        }
    });
}

fn judged_fixture(gate: &str) -> Fixture {
    Fixture::build_with(
        CONFIG,
        &[
            ("tools/example-pack/pack.json", &judged_pack(gate)),
            ("tools/example-pack/planner.md", JUDGED_PROSE),
        ],
    )
}

#[test]
fn a_dropped_target_holds_up_only_with_its_stored_reply_and_the_measured_file() {
    // (the recorded blob, the stored verdict, the part of the finding; none when accepted)
    let rows: [(Option<&str>, &str, &str); 3] = [
        (None, "drop", ""),
        (
            Some("0123456789012345678901234567890123456789"),
            "drop",
            "not the file of the measured tree",
        ),
        (None, "unsure", "the stored reply of entry 0 drops []"),
    ];
    for (blob_id, verdict, problem) in rows {
        for gate in ["advisory", "require"] {
            let f = judged_fixture(gate);
            judged_chain(&f, blob_id, verdict);
            let r = f.report(Mode::Enforce);
            if problem.is_empty() {
                assert_eq!(r.verdict, Verdict::Pass, "{gate}: {}", r.text);
                assert!(!line(&r), "{gate}: {}", r.text);
            } else {
                assert_eq!(
                    r.verdict,
                    Verdict::Fail,
                    "{blob_id:?} {verdict} {gate}: {}",
                    r.text
                );
            }
        }
    }
}

#[test]
fn a_measurement_made_with_another_pack_is_out_of_date_and_not_wrong() {
    for (gate, verdict) in [("advisory", Verdict::Pass), ("require", Verdict::Fail)] {
        let f = fixture(gate, "src.rs");
        chain_with(
            &f,
            "pass",
            HOLDS,
            &f.head,
            StepResult::Pass,
            None,
            &|record| {
                record["packDigest"] = json!("sha256:another");
            },
        );
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, verdict, "{gate}: {}", r.text);
        assert!(
            r.text.contains("another version of the pack"),
            "{gate}: {}",
            r.text
        );
        assert!(!r.text.contains("does not hold up"), "{gate}: {}", r.text);
    }
}

#[test]
fn the_trial_numbers_of_a_record_are_bounded_and_unique() {
    // (what the record adds to its result entries, the part of the finding)
    type Edit = fn(&mut serde_json::Value);
    let rows: [(Edit, &str); 4] = [
        (
            |record| {
                record["results"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"side": "head", "trial": 2, "digest": "sha256:x"}));
            },
            "names trial 2",
        ),
        (
            |record| {
                record["results"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"side": "head", "trial": 0, "digest": "sha256:x"}));
            },
            "names trial 0",
        ),
        (
            |record| {
                record["results"].as_array_mut().unwrap().push(
                    json!({"side": "head", "trial": 18446744073709551615u64, "digest": "sha256:x"}),
                );
            },
            "allows trials 1 to 1",
        ),
        (
            |record| {
                let again = record["results"][1].clone();
                record["results"].as_array_mut().unwrap().push(again);
            },
            "twice",
        ),
    ];
    for (edit, part) in rows {
        for gate in ["advisory", "require"] {
            let f = fixture(gate, "src.rs");
            chain_with(&f, "pass", HOLDS, &f.head, StepResult::Pass, None, &edit);
            let r = f.report(Mode::Enforce);
            assert_eq!(r.verdict, Verdict::Fail, "{part} {gate}: {}", r.text);
            assert!(r.text.contains(part), "{part} {gate}: {}", r.text);
        }
    }
}

fn certified_with_signal(f: &Fixture) {
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "certificate" {
            st.predicate.signals = vec!["behavior-change".into(), SIGNAL.into()];
        }
    });
}

#[test]
fn a_pack_that_the_gate_cannot_use_fails_closed_when_it_is_required() {
    let external = |required: bool| {
        format!(
            r#"{{"signing":{{"mode":"git","emailDomain":"example.org"}},"packs":{{"use":["rust-lint"],"external":[{{"id":"example","path":"tools/example-pack","required":{required}}}]}}}}"#
        )
    };
    // (the config, the pack file, the verdict, the part of the comment)
    let broken = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"packs":{"use":["rust-lint"],"external":[{"id":"example"}]}}"#;
    let rows: [(String, &str, Verdict, &str); 3] = [
        (
            external(true),
            "{",
            Verdict::Fail,
            "The required pack `example` is refused at the base",
        ),
        (
            external(false),
            "{",
            Verdict::Pass,
            "Refused external rule pack 'example'",
        ),
        (
            broken.to_owned(),
            "{",
            Verdict::Fail,
            "cannot use the packs of the base",
        ),
    ];
    for (config, pack_file, verdict, part) in rows {
        let f = Fixture::build_with(
            &config,
            &[
                ("tools/example-pack/pack.json", pack_file),
                ("tools/example-pack/planner.md", PROSE),
            ],
        );
        certified_with_signal(&f);
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, verdict, "{part}: {}", r.text);
        assert!(r.text.contains(part), "{part}: {}", r.text);
    }
}

#[test]
fn a_chain_closed_by_minimal_still_gets_the_practice_check() {
    for (gate, verdict) in [("advisory", Verdict::Pass), ("require", Verdict::Fail)] {
        let f = fixture(gate, "src.rs");
        f.chain_steps(&["minimal"], true, |_, _| {});
        let r = f.report(Mode::Enforce);
        assert!(
            r.text
                .contains("Practice `example/proof` applies to this pull request"),
            "{gate}: {}",
            r.text
        );
        if verdict == Verdict::Fail {
            assert_eq!(r.verdict, verdict, "{gate}: {}", r.text);
        }
    }
}

fn plan_only_pack() -> String {
    format!(
        r#"{{"schema":"adlc.external-pack/2","id":"example","version":"1.0.0","prose":{{"planner":"planner.md"}},"practices":[{{"id":"proof","when":{{"paths":["src.rs"]}}{PLAN},"files":{{"paths":["proof/**"]}}}}]}}"#
    )
}

fn plan_only(with_plan: bool) -> Fixture {
    let mut f = Fixture::build_with(
        CONFIG,
        &[
            ("tools/example-pack/pack.json", &plan_only_pack()),
            ("tools/example-pack/planner.md", PROSE),
        ],
    );
    if with_plan {
        let spec = format!(
            "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n## Proof\n{}\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test`\n",
            rendered()
        );
        f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), &spec);
        f.head = f
            .repo
            .commit(&format!(".adlc/changes/{ID}/practices.json"), PRACTICES);
    }
    f
}

#[test]
fn a_practice_with_a_plan_and_no_measure_needs_its_records_and_an_approval() {
    // (records and section in the run folder, a plan approval in the chain, the part of the finding)
    let rows: [(bool, bool, &str); 3] = [
        (false, false, "neither records for it"),
        (true, false, "no passing `plan-approval` statement"),
        (true, true, ""),
    ];
    for (with_plan, approved, part) in rows {
        let f = plan_only(with_plan);
        if approved {
            certified_with_signal_approved(&f);
        } else {
            certified_with_signal(&f);
        }
        let r = f.report(Mode::Enforce);
        if part.is_empty() {
            assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
            assert!(!line(&r), "{}", r.text);
        } else {
            assert_eq!(r.verdict, Verdict::Fail, "{part}: {}", r.text);
            assert!(r.text.contains(part), "{part}: {}", r.text);
        }
    }
}

fn certified_with_signal_approved(f: &Fixture) {
    let approval = approval(f);
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, true, |_, st| {
        approve(f, st, &approval);
        if st.predicate.step == "certificate" {
            st.predicate.signals = vec!["behavior-change".into(), SIGNAL.into()];
        }
    });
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
