use super::{incremental::*, *};
use adlc_mutator::TestFile;

fn mutant(id: &str, line: usize, hash: &str, outcome: &str) -> Mutant {
    Mutant {
        path: None,
        classic_reason: None,
        switch_absence: None,
        reach: None,
        wrap: None,
        id: id.into(),
        file: "src/calc.ts".into(),
        line,
        column: 10,
        rule: "binary".into(),
        line_sha256: hash.into(),
        original: "*".into(),
        replacement: "/".into(),
        outcome: outcome.into(),
        ms: 0,
        build_ms: None,
        test_ms: None,
        timeout_ms: 0,
        tests: None,
        command: None,
        carried: false,
        killing_file: None,
        killing_file_identity: None,
        recheck: None,
        killing_test: None,
        recheck_test: None,
        matched: false,
        syntax_check: None,
        stopped_at: None,
        subset: None,
        shadow_kept: false,
        start: 0,
        end: 0,
    }
}

fn killer() -> TestFile {
    TestFile {
        file: "src/calc.test.ts".into(),
        project: None,
    }
}

fn killed(line: usize, hash: &str) -> Value {
    let mut old =
        serde_json::to_value(mutant(&format!("old:{line}"), line, hash, "killed")).unwrap();
    old["killingFile"] = json!(killer());
    old
}

fn earlier(mutants: Vec<Value>) -> Value {
    json!({"mutants": mutants})
}

#[test]
fn a_shifted_line_matches_and_plans_a_recheck_of_its_killing_file() {
    let mut mutants = vec![mutant("new:7", 7, "aa", "pending")];
    plan(&earlier(vec![killed(6, "aa")]), &mut mutants);
    assert!(mutants[0].matched);
    assert_eq!(mutants[0].recheck, Some(killer()));

    let related_command = "package test";
    let alone = "vitest run src/calc.test.ts";
    for (name, plan_command, expected) in [
        ("matching related plan", related_command, true),
        (
            "failed root plan with a passing scope",
            "root related",
            false,
        ),
    ] {
        let prepared = related::Prepared {
            related: [("src/calc.ts".into(), related_command.into())].into(),
            plans: [(
                "src/calc.ts".into(),
                related::Planned {
                    command: plan_command.into(),
                    require_test: true,
                    same_build: vec![],
                    recheck: Some((
                        vec!["vitest".into()],
                        manifest::RecheckForm {
                            args: vec!["run".into(), "{file}".into()],
                            project: None,
                        },
                    )),
                    dependents: None,
                    keep: vec![],
                    coverage: None,
                    switch: None,
                    prefix: vec![],
                    build: None,
                    file_word: None,
                },
            )]
            .into(),
            coverage: BTreeMap::new(),
            switch: BTreeMap::new(),
            kept: BTreeMap::new(),
            no_switch: None,
            no_switch_files: BTreeSet::new(),
        };
        let related_records = json!({related_command: {
            "passed": true, "key": "current", "command": related_command,
            "baselineMs": 1, "testFiles": [killer()]
        }})
        .as_object()
        .unwrap()
        .clone();
        let mut records = json!({alone: {
            "passed": true, "key": "current", "command": alone, "baselineMs": 1,
            "related": related_command, "file": killer()
        }})
        .as_object()
        .unwrap()
        .clone();
        let rechecks = prepare(
            Path::new("."),
            &prepared,
            &mutants,
            adlc_base::clock::now() + Duration::from_secs(10),
            "current",
            &related_records,
            &mut records,
            || panic!("{name}: cached baseline should not run"),
        )
        .unwrap();
        assert_eq!(rechecks.contains_key("new:7"), expected, "{name}");
    }
}

#[test]
fn unclear_or_changed_matches_run_in_full() {
    let cases: Vec<(&str, Vec<Value>, Vec<Mutant>)> = vec![
        (
            "changed line",
            vec![killed(6, "aa")],
            vec![mutant("n", 6, "bb", "pending")],
        ),
        (
            "two earlier matches",
            vec![killed(6, "aa"), killed(8, "aa")],
            vec![mutant("n", 6, "aa", "pending")],
        ),
        (
            "two current matches",
            vec![killed(6, "aa")],
            vec![
                mutant("n", 6, "aa", "pending"),
                mutant("m", 9, "aa", "pending"),
            ],
        ),
        (
            "no line hash",
            vec![killed(6, "")],
            vec![mutant("n", 6, "", "pending")],
        ),
    ];
    for (name, old, mut mutants) in cases {
        plan(&earlier(old), &mut mutants);
        for mutant in &mutants {
            assert!(!mutant.matched, "{name}");
            assert_eq!(mutant.recheck, None, "{name}");
            assert_eq!(mutant.recheck_test, None, "{name}");
        }
    }
    // Any other field of the match key that differs gives no match.
    for field in ["file", "rule", "original", "replacement", "column"] {
        let mut old = killed(6, "aa");
        old[field] = if field == "column" {
            json!(11)
        } else {
            json!("other")
        };
        let mut mutants = vec![mutant("n", 6, "aa", "pending")];
        plan(&earlier(vec![old]), &mut mutants);
        assert!(!mutants[0].matched, "{field}");
    }
}

#[test]
fn only_an_earlier_kill_with_a_killing_file_gives_a_plan() {
    for outcome in ["survived", "pending", "timeout", "unviable", "invalid"] {
        let mut old = killed(6, "aa");
        old["outcome"] = json!(outcome);
        let mut mutants = vec![mutant("n", 6, "aa", "pending")];
        plan(&earlier(vec![old]), &mut mutants);
        assert!(mutants[0].matched, "{outcome}");
        assert_eq!(mutants[0].recheck, None, "{outcome}");
    }
    let mut old = killed(6, "aa");
    old.as_object_mut().unwrap().remove("killingFile");
    let mut mutants = vec![mutant("n", 6, "aa", "pending")];
    plan(&earlier(vec![old]), &mut mutants);
    assert!(mutants[0].matched);
    assert_eq!(mutants[0].recheck, None);
    // A kill or a timeout with a named killing test, and no killing file, plans a recheck of
    // that test. A changed line has no match, so it never does (see above).
    let test = adlc_mutator::KillingTest {
        name: "fees::doubles".into(),
        command: "cargo test -p fees --test it -- fees::".into(),
    };
    for (outcome, planned) in [
        ("killed", true),
        ("timeout", true),
        ("survived", false),
        ("unviable", false),
        ("pending", false),
    ] {
        let mut old = killed(6, "aa");
        old.as_object_mut().unwrap().remove("killingFile");
        old["outcome"] = json!(outcome);
        old["killingTest"] = json!(test);
        let mut mutants = vec![mutant("n", 6, "aa", "pending")];
        plan(&earlier(vec![old]), &mut mutants);
        assert_eq!(mutants[0].recheck, None, "{outcome}");
        assert_eq!(
            mutants[0].recheck_test,
            planned.then(|| test.clone()),
            "{outcome}"
        );
    }
    // A mutant that already has an outcome, such as a carried kill, needs no recheck.
    let mut mutants = vec![mutant("n", 6, "aa", "killed")];
    plan(&earlier(vec![killed(6, "aa")]), &mut mutants);
    assert!(mutants[0].matched);
    assert_eq!(mutants[0].recheck, None);
}

#[cfg(unix)]
fn runner_fixture(name: &str, script: &str) -> (adlc_conformance::fixture::Scratch, Vec<Mutant>) {
    use std::os::unix::fs::PermissionsExt;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), name).unwrap();
    let top = &scratch.path;
    fs::write(top.join("check"), script).unwrap();
    fs::set_permissions(top.join("check"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(top.join("source.rs"), "fn main() { let _ = 1; }\n").unwrap();
    let mut mutants = builtin("rust")
        .unwrap()
        .generate(vec![Input {
            file: "source.rs".into(),
            bytes: fs::read(top.join("source.rs")).unwrap(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    mutants.truncate(1);
    (scratch, mutants)
}

#[cfg(unix)]
fn run_with_recheck(
    top: &Path,
    mutants: &mut [Mutant],
    limit: Duration,
    deadline: Instant,
) -> Result<(), MutatorError> {
    let packs = manifest::builtin().unwrap();
    let mut pack = packs.iter().find(|p| p.id == "rust").unwrap().clone();
    pack.syntax_check = Some("true".into());
    let mut runner = CommandRunner {
        switched: None,
        top,
        command: "./check full",
        related: BTreeMap::new(),
        packs: std::slice::from_ref(&pack),
        log: None,
        setup_error: None,
        killing_file: None,
        syntax_check: None,
        rechecks: Rechecks {
            by_id: [(
                mutants[0].id.clone(),
                Recheck {
                    command: "./check recheck".into(),
                    file: killer(),
                    limit: Duration::from_secs(1),
                    test: None,
                },
            )]
            .into_iter()
            .collect(),
            limit,
            deadline: Some(deadline),
            ..Default::default()
        },
        decided_by: None,
        killing_test: None,
        stopped_at: None,
        classic: Classic::default(),
        passed_tests: BTreeMap::new(),
    };
    adlc_mutator::run(
        top,
        &top.join("state"),
        mutants,
        deadline,
        limit,
        &mut runner,
    )
}

#[cfg(unix)]
const KILL: &str = "printf ' RUN  v3.2.4 /s\\n\\n Failed Tests 1\\n\\n FAIL  src/calc.test.ts > doubles\\nAssertionError: unequal\\n\\n Test Files  1 failed (1)\\n      Tests  1 failed (1)\\n'; exit 1";

#[cfg(unix)]
#[test]
fn only_a_verified_failure_of_the_killing_file_is_a_recheck_kill() {
    let cases = [
        ("killing file", KILL.to_owned(), "recheck"),
        ("not an assertion", KILL.replace("AssertionError", "Error"), "related"),
        (
            "another file",
            KILL.replace("src/calc.test.ts", "src/other.test.ts"),
            "related",
        ),
        (
            "killing file and another file",
            KILL.replace("Failed Tests 1", "Failed Tests 2")
                .replace("AssertionError: unequal", "AssertionError: unequal\\n FAIL  src/other.test.ts > other\\nAssertionError: unequal")
                .replace("Test Files  1 failed (1)", "Test Files  2 failed (2)")
                .replace("Tests  1 failed (1)", "Tests  2 failed (2)"),
            "related",
        ),
        ("passes", "exit 0".to_owned(), "related"),
        (
            "timeout",
            "echo hit >> recheck-slow-started; while [ ! -e recheck-slow-release ]; do sleep 0.02; done"
                .to_owned(),
            "related",
        ),
    ];
    for (index, (name, recheck, decided)) in cases.into_iter().enumerate() {
        if name == "killing file and another file" {
            let report = recheck
                .strip_prefix("printf '")
                .and_then(|text| text.strip_suffix("'; exit 1"))
                .unwrap()
                .replace("\\n", "\n");
            assert!(test_report::reports_failed_test(&report), "{name}");
            assert_eq!(test_report::killing_file(&report), Some(killer()), "{name}");
        }
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> calls\nif [ \"$1\" = recheck ]; then {recheck}; fi\nexit 1\n"
        );
        let (scratch, mut mutants) = runner_fixture(&format!("recheck-runner-{index}"), &script);
        let top = &scratch.path;
        let clock = (name == "timeout").then(adlc_base::clock::Manual::new);
        let _clock = clock.as_ref().map(adlc_base::clock::Manual::install);
        let _advance = clock.as_ref().map(|clock| {
            crate::test_advance::AdvanceEach::new(
                clock,
                top.join("recheck-slow-started"),
                Duration::from_secs(1),
            )
        });
        run_with_recheck(
            top,
            &mut mutants,
            Duration::from_secs(60),
            adlc_base::clock::now() + Duration::from_secs(120),
        )
        .unwrap();
        drop(_advance);
        let mutant = &mutants[0];
        assert_eq!(mutant.outcome, "killed", "{name}");
        let calls = fs::read_to_string(top.join("calls")).unwrap();
        if decided == "recheck" {
            assert_eq!(mutant.tests, Some(TestSelection::Recheck), "{name}");
            assert_eq!(mutant.command.as_deref(), Some("./check recheck"), "{name}");
            assert_eq!(mutant.killing_file, Some(killer()), "{name}");
            assert_eq!(calls, "recheck\n", "{name}");
        } else {
            // The selected command decided, after the recheck proved nothing.
            assert_eq!(mutant.tests, Some(TestSelection::Selected), "{name}");
            assert_eq!(mutant.command.as_deref(), Some("./check full"), "{name}");
            assert_eq!(calls, "recheck\nfull\n", "{name}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_full_run_without_its_full_limit_stays_pending() {
    // The mutant starts with its full limit. The recheck times out and proves nothing, so the
    // full run gets less than its limit and is cut: the mutant stays pending, not `timeout`.
    let script = "#!/bin/sh\ntouch started-$1; while [ ! -e release-$1 ]; do sleep 0.02; done\n";
    let (scratch, mut mutants) = runner_fixture("recheck-runner-cut", script);
    let top = &scratch.path;
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _recheck = crate::test_advance::AdvanceAfter::new(
        &clock,
        top.join("started-recheck"),
        Duration::from_secs(1),
    );
    let _full = crate::test_advance::AdvanceAfter::new(
        &clock,
        top.join("started-full"),
        Duration::from_millis(2500),
    );
    run_with_recheck(
        top,
        &mut mutants,
        Duration::from_secs(3),
        adlc_base::clock::now() + Duration::from_millis(3500),
    )
    .unwrap();
    drop((_recheck, _full));
    assert_eq!(
        mutants[0].timeout_ms, 3000,
        "the mutant started with its full limit"
    );
    assert_eq!(mutants[0].outcome, "pending");
    assert_eq!(mutants[0].killing_file, None);
    assert_eq!(
        fs::read_to_string(top.join("source.rs")).unwrap(),
        "fn main() { let _ = 1; }\n"
    );
}

/// Each row: the saved command, the selected command now, and whether a kill of the saved
/// command is a kill of the selected one.
#[test]
fn hints_need_a_selected_command_that_runs_every_saved_test() {
    let one = "cargo test -p fees --test it -- fees::".to_owned();
    let two = "cargo test -p fees --lib rates::".to_owned();
    let extended = command::chain(&[one.clone(), two.clone()]);
    let other = command::chain(&[two.clone(), "cargo test -p fees --test more".to_owned()]);
    for (row, saved, now, same) in [
        ("the same command", one.as_str(), one.as_str(), true),
        (
            "a selection extended after a test edit",
            one.as_str(),
            extended.as_str(),
            true,
        ),
        ("the same chain", extended.as_str(), extended.as_str(), true),
        (
            "a chain without a saved part",
            extended.as_str(),
            other.as_str(),
            false,
        ),
        ("another command", one.as_str(), two.as_str(), false),
        (
            "a chain that the core did not build",
            one.as_str(),
            "cargo test && true",
            false,
        ),
    ] {
        assert_eq!(same_tests(saved, now), same, "{row}");
    }
}

/// Each row: what the killing test does alone with the mutant, and how the mutant is decided.
#[cfg(unix)]
#[test]
fn a_recheck_of_a_killing_test_kills_only_when_that_test_fails_alone() {
    for (index, (alone, decided)) in [
        ("echo 'test fees::doubles ... FAILED'; exit 101", "recheck"),
        // The killing test now passes, so the full command decides.
        ("echo 'test fees::doubles ... ok'; exit 0", "selected"),
        // Another failed test proves nothing about this one.
        ("echo 'test fees::other ... FAILED'; exit 101", "selected"),
        ("exit 101", "selected"),
    ]
    .into_iter()
    .enumerate()
    {
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> calls\nif [ \"$*\" = full ]; then echo 'test fees::doubles ... FAILED'; echo 'test result: FAILED. 0 passed; 1 failed;'; exit 101; fi\n{alone}\n"
        );
        let (scratch, mut mutants) = runner_fixture(&format!("recheck-test-{index}"), &script);
        let top = &scratch.path;
        let test = adlc_mutator::KillingTest {
            name: "fees::doubles".into(),
            command: "./check full".into(),
        };
        let packs = manifest::builtin().unwrap();
        let mut pack = packs.iter().find(|p| p.id == "rust").unwrap().clone();
        pack.syntax_check = Some("true".into());
        let limit = Duration::from_secs(60);
        let mut runner = CommandRunner {
            switched: None,
            top,
            command: "./check full",
            related: BTreeMap::new(),
            packs: std::slice::from_ref(&pack),
            log: None,
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: Rechecks {
                by_id: [(
                    mutants[0].id.clone(),
                    Recheck {
                        command: "./check full -- --exact fees::doubles".into(),
                        file: TestFile {
                            file: String::new(),
                            project: None,
                        },
                        limit,
                        test: Some((test.clone(), "test fees::doubles ... FAILED".into())),
                    },
                )]
                .into_iter()
                .collect(),
                limit,
                deadline: Some(adlc_base::clock::now() + Duration::from_secs(120)),
                ..Default::default()
            },
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::new(),
        };
        adlc_mutator::run(
            top,
            &top.join("state"),
            &mut mutants,
            adlc_base::clock::now() + Duration::from_secs(120),
            limit,
            &mut runner,
        )
        .unwrap();
        let mutant = &mutants[0];
        assert_eq!(mutant.outcome, "killed", "{index}");
        // Either way the mutant names the test that killed it, for the next review fix.
        assert_eq!(mutant.killing_test, Some(test.clone()), "{index}");
        let calls = fs::read_to_string(top.join("calls")).unwrap();
        if decided == "recheck" {
            assert_eq!(mutant.tests, Some(TestSelection::Recheck), "{index}");
            assert_eq!(calls, "full -- --exact fees::doubles\n", "{index}");
        } else {
            assert_eq!(mutant.tests, Some(TestSelection::Selected), "{index}");
            assert_eq!(calls, "full -- --exact fees::doubles\nfull\n", "{index}");
        }
    }
}
