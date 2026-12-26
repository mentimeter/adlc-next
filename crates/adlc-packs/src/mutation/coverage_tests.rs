use super::{coverage::*, incremental::Rechecks, *};
use std::os::unix::fs::PermissionsExt;

fn scratch(name: &str) -> adlc_conformance::fixture::Scratch {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), name).unwrap()
}

fn script(top: &Path, name: &str, body: &str) {
    fs::write(top.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(top.join(name), fs::Permissions::from_mode(0o755)).unwrap();
}

/// Mutants of a source with four mutated lines.
fn mutants(top: &Path) -> Vec<Mutant> {
    let source = "fn main() {\n    let _ = 1;\n    let _ = 2;\n    let _ = 3;\n    let _ = 4;\n}\n";
    fs::write(top.join("source.rs"), source).unwrap();
    let mutants = builtin("rust")
        .unwrap()
        .generate(vec![Input {
            file: "source.rs".into(),
            bytes: source.into(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(mutants.len() >= MIN_MUTANTS);
    mutants
}

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

/// A form whose programs are scripts in the checkout.
fn form() -> manifest::Coverage {
    manifest::Coverage {
        env: vec![("COVERAGE_DIR".into(), "{dir}".into())],
        list: words("list"),
        units: [("test".to_owned(), words("--unit {name}"))].into(),
        objects: vec!["bin".into()],
        object: words("--object {object}"),
        tools: None,
        merge: words("./merge {profile} {raw}"),
        report: words("./report {profile} {objects} --sources {sources}"),
        fix: "Install the coverage programs.".into(),
    }
}

const RELATED: &str = "./runner test --kept";
const SELECTED: &str = "./runner test --all";

fn prepared(form: manifest::Coverage) -> related::Prepared {
    related::Prepared {
        kept: BTreeMap::new(),
        no_switch: None,
        no_switch_files: BTreeSet::new(),
        switch: BTreeMap::new(),
        coverage: [("source.rs".to_owned(), form.clone())].into(),
        related: [("source.rs".to_owned(), RELATED.to_owned())].into(),
        plans: [(
            "source.rs".to_owned(),
            related::Planned {
                switch: None,
                prefix: vec![],
                build: None,
                file_word: None,
                command: RELATED.into(),
                require_test: false,
                same_build: vec![],
                recheck: None,
                dependents: None,
                keep: words("--kept"),
                coverage: Some(form),
            },
        )]
        .into(),
    }
}

/// Unit `two` runs line 2 and unit `three` runs lines 2 and 3. Unit `broken` runs line 4
/// and fails. A unit of a kind that the form does not name is listed too.
fn scripts(top: &Path) {
    script(
        top,
        "runner",
        r#"printf '%s\n' "$*" >> calls
case "$*" in
  *list*)
    printf '%s\n' 'not json' \
      '{"executable":null,"target":{"kind":["lib"],"name":"dep"},"profile":{"test":false}}' \
      '{"executable":"/bin/two","target":{"kind":["test"],"name":"two"},"profile":{"test":true}}' \
      '{"executable":"/bin/three","target":{"kind":["test"],"name":"three"},"profile":{"test":true}}' \
      '{"executable":"/bin/broken","target":{"kind":["test"],"name":"broken"},"profile":{"test":true}}' \
      '{"executable":"/bin/other","target":{"kind":["bench"],"name":"other"},"profile":{"test":true}}' \
      '{"executable":"/bin/-x","target":{"kind":["test"],"name":"-x"},"profile":{"test":true}}' \
      '{"executable":"/bin/tool","target":{"kind":["bin"],"name":"tool"},"profile":{"test":false}}' ;;
  *"--unit broken"*) exit 1 ;;
  *"--unit "*) : > "$COVERAGE_DIR/raw/data" ;;
esac"#,
    );
    script(top, "merge", r#"[ -f "$2/data" ] && : > "$1""#);
    script(
        top,
        "report",
        r#"[ -f "$1" ] || exit 1
printf '%s\n' "$*" >> reports
last=""; for word in "$@"; do last="$word"; done
printf 'SF:%s\n' "$last"
case "$*" in
  *"--object /bin/two --object /bin/tool"*) printf 'DA:2,5\nDA:3,0\n' ;;
  *"--object /bin/three --object /bin/tool"*) printf 'DA:2,1\nDA:3,7,abc\nDA:5,0\n' ;;
  *) printf 'DA:4,1\n' ;;
esac
printf 'end_of_record\n'"#,
    );
}

fn measure_with(
    top: &Path,
    form: manifest::Coverage,
    mutants: &[Mutant],
    records: &mut serde_json::Map<String, Value>,
    budget: Duration,
) -> related::Prepared {
    let prepared = prepared(form);
    measure(
        &Measure {
            top,
            dir: &top.join("state/coverage"),
            key: "this-key",
            deadline: adlc_base::clock::now() + budget,
            selected: SELECTED,
            baselines: [(RELATED.to_owned(), 1000), (SELECTED.to_owned(), 1000)].into(),
            min_estimate: Duration::from_secs(4),
        },
        &prepared,
        mutants,
        records,
        || Ok(()),
    )
    .unwrap();
    prepared
}

#[test]
fn measurement_keeps_the_units_that_pass_and_the_mutated_lines_they_run() {
    let scratch = scratch("coverage-measure");
    let top = &scratch.path;
    scripts(top);
    let mutants = mutants(top);
    let mut records = serde_json::Map::new();
    let prepared = measure_with(top, form(), &mutants, &mut records, Duration::from_secs(60));
    let record = &records[RELATED];
    assert_eq!(record["status"], "measured", "{record}");
    assert_eq!(record["complete"], true, "{record}");
    assert_eq!(record["key"], "this-key", "{record}");
    let units = record["units"].as_array().unwrap();
    assert_eq!(
        units
            .iter()
            .map(|unit| (
                unit["select"].clone(),
                unit["passed"].clone(),
                unit["lines"].clone()
            ))
            .collect::<Vec<_>>(),
        vec![
            (
                json!(["--unit", "two"]),
                json!(true),
                json!({"source.rs":[2]})
            ),
            (
                json!(["--unit", "three"]),
                json!(true),
                json!({"source.rs":[2, 3]})
            ),
            // A unit that fails has no lines. The report never ran for it.
            (json!(["--unit", "broken"]), json!(false), Value::Null),
        ],
        "{record}"
    );
    // Each command is the related command with the words before its kept option.
    assert_eq!(
        fs::read_to_string(top.join("calls")).unwrap(),
        "test list --kept\ntest --unit two --kept\ntest --unit three --kept\ntest --unit broken --kept\n"
    );
    let source = top.canonicalize().unwrap().join("source.rs");
    assert_eq!(
        fs::read_to_string(top.join("reports"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    assert!(
        fs::read_to_string(top.join("reports"))
            .unwrap()
            .lines()
            .all(|line| line.ends_with(&format!("--sources {}", source.display())))
    );
    let subsets = subsets(&prepared, SELECTED, &mutants, "this-key", &records);
    // The unit that failed alone can fail without any mutant, so this record chooses no
    // tests: every mutant runs the full command.
    assert!(subsets.is_empty());
    // Without an unknown unit, a line that no unit runs has no covering command.
    let mut clean = records.clone();
    clean[RELATED]["units"].as_array_mut().unwrap().pop();
    let subsets = super::coverage::subsets(&prepared, SELECTED, &mutants, "this-key", &clean);
    for mutant in &mutants {
        let expected = match mutant.line {
            2 => (
                2,
                Some("./runner test --unit two --unit three --kept".to_owned()),
            ),
            3 => (1, Some("./runner test --unit three --kept".to_owned())),
            _ => (0, None),
        };
        assert_eq!(subsets[&mutant.id], expected, "line {}", mutant.line);
    }
    // A measurement with units left to measure chooses no tests.
    clean[RELATED]["complete"] = json!(false);
    assert!(super::coverage::subsets(&prepared, SELECTED, &mutants, "this-key", &clean).is_empty());
    // Another key has no measurement.
    assert!(
        super::coverage::subsets(&prepared, SELECTED, &mutants, "other-key", &records).is_empty()
    );
    // The measurement leaves no profile behind.
    assert!(!top.join("state/coverage/raw").exists());
}

#[test]
fn measurement_is_cut_at_its_share_of_the_time_and_a_later_call_measures_the_rest() {
    let scratch = scratch("coverage-measure-resume");
    let top = &scratch.path;
    scripts(top);
    let mutants = mutants(top);
    let mut records = serde_json::Map::new();
    // No time: nothing runs and nothing is recorded.
    measure_with(top, form(), &mutants, &mut records, Duration::ZERO);
    assert!(records.is_empty());
    assert!(!top.join("calls").exists());
    // A saved part of the same key is kept, and only the other units run.
    records.insert(
        RELATED.into(),
        json!({"key":"this-key","status":"measured","complete":false,"ms":5,"keep":["--kept"],
            "units":[{"select":["--unit","two"],"passed":true,"ms":1,"lines":{"source.rs":[2]}}]}),
    );
    measure_with(top, form(), &mutants, &mut records, Duration::from_secs(60));
    assert_eq!(records[RELATED]["complete"], true);
    assert_eq!(records[RELATED]["units"].as_array().unwrap().len(), 3);
    assert_eq!(
        fs::read_to_string(top.join("calls")).unwrap(),
        "test list --kept\ntest --unit three --kept\ntest --unit broken --kept\n"
    );
    // A complete record of this key runs nothing more.
    fs::remove_file(top.join("calls")).unwrap();
    measure_with(top, form(), &mutants, &mut records, Duration::from_secs(60));
    assert!(!top.join("calls").exists());
}

#[test]
fn mutants_that_run_the_selected_command_measure_it_and_add_the_words_at_its_end() {
    let scratch = scratch("coverage-measure-selected");
    let top = &scratch.path;
    scripts(top);
    let mutants = mutants(top);
    // No related command passed its baseline for the file, so its mutants run the selected one.
    let mut prepared = prepared(form());
    prepared.related.clear();
    prepared.plans.clear();
    let mut records = serde_json::Map::new();
    measure(
        &Measure {
            top,
            dir: &top.join("state/coverage"),
            key: "this-key",
            deadline: adlc_base::clock::now() + Duration::from_secs(60),
            selected: SELECTED,
            baselines: [(RELATED.to_owned(), 1000), (SELECTED.to_owned(), 1000)].into(),
            min_estimate: Duration::from_secs(4),
        },
        &prepared,
        &mutants,
        &mut records,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(records[SELECTED]["complete"], true, "{records:?}");
    assert_eq!(records[SELECTED]["keep"], json!([]));
    assert!(
        fs::read_to_string(top.join("calls"))
            .unwrap()
            .starts_with("test --all list\ntest --all --unit two\n")
    );
    let subsets = subsets(&prepared, SELECTED, &mutants, "this-key", &records);
    let line_3 = mutants.iter().find(|mutant| mutant.line == 3).unwrap();
    assert!(
        subsets.is_empty(),
        "the unit that failed alone stops every choice"
    );
    records[SELECTED]["units"].as_array_mut().unwrap().pop();
    let subsets = super::coverage::subsets(&prepared, SELECTED, &mutants, "this-key", &records);
    let command = "./runner test --all --unit three";
    assert_eq!(subsets[&line_3.id], (1, Some(command.to_owned())));
    // The saved kill holds with the baseline of the selected command under the same key.
    let kill = json!({"outcome":"killed","tests":"covering","file":"source.rs","line":3,
        "command":command,"subset":{"units":1,"command":command,"ms":1,"killed":true}});
    let result = json!({"key":"this-key","testCommand":SELECTED,"baselineMs":5,"coverage":records});
    assert!(related::verified_kill(&result, &kill));
    let mut other = result.clone();
    other["testCommand"] = json!("./runner test");
    assert!(!related::verified_kill(&other, &kill));
}

#[test]
fn few_pending_mutants_measure_nothing() {
    let scratch = scratch("coverage-measure-few");
    let top = &scratch.path;
    scripts(top);
    let mut mutants = mutants(top);
    for mutant in mutants.iter_mut().skip(MIN_MUTANTS - 1) {
        mutant.outcome = "killed".into();
    }
    let mut records = serde_json::Map::new();
    let prepared = measure_with(top, form(), &mutants, &mut records, Duration::from_secs(60));
    // The record says why nothing was measured.
    assert_eq!(
        records[RELATED],
        json!({"key":"this-key","status":"skipped","pending":MIN_MUTANTS - 1,
            "minimumPending":MIN_MUTANTS,"estimateMs":3000,"minimumMs":4000})
    );
    assert!(!top.join("calls").exists());
    assert!(subsets(&prepared, SELECTED, &mutants, "this-key", &records).is_empty());
}

#[test]
fn missing_programs_and_failed_lists_give_a_note_and_no_covering_tests() {
    let scratch = scratch("coverage-measure-missing");
    let top = &scratch.path;
    scripts(top);
    let mutants = mutants(top);
    let mut missing = form();
    missing.tools = Some(manifest::CoverageTools {
        dir: words("./folder"),
        relative: "bin".into(),
    });
    script(top, "folder", "printf '%s\\n' \"$PWD/tools\"");
    fs::create_dir_all(top.join("tools/bin")).unwrap();
    fs::write(top.join("tools/bin/merge"), "").unwrap();
    missing.merge[0] = "merge".into();
    missing.report[0] = "report".into();
    let mut no_units = form();
    no_units.units = [("other".to_owned(), words("--unit {name}"))].into();
    let mut no_list = form();
    no_list.list = words("list --fail");
    for (form, note) in [
        (
            missing,
            "report not found. Install the coverage programs. Each mutant runs every test of the command.",
        ),
        (no_units, "the list command named no test unit."),
        (
            no_list,
            "the command that builds and lists the test units failed or did not finish in its share of the step time.",
        ),
    ] {
        script(
            top,
            "runner",
            r#"case "$*" in *--fail*) exit 1 ;; *list*) printf '%s\n' '{"executable":"/bin/two","target":{"kind":["test"],"name":"two"},"profile":{"test":true}}' ;; esac"#,
        );
        let mut records = serde_json::Map::new();
        let prepared = measure_with(top, form, &mutants, &mut records, Duration::from_secs(60));
        let record = &records[RELATED];
        assert_eq!(record["status"], "unavailable", "{record}");
        assert_eq!(record["note"], note, "{record}");
        assert!(subsets(&prepared, SELECTED, &mutants, "this-key", &records).is_empty());
        // The note stands for this key: a later call does not try again.
        script(top, "runner", "exit 9");
        let before = records.clone();
        measure_with(
            top,
            prepared.coverage["source.rs"].clone(),
            &mutants,
            &mut records,
            Duration::from_secs(60),
        );
        assert_eq!(records, before);
    }
}

#[test]
fn pending_full_runs_that_would_take_little_time_measure_nothing() {
    let scratch = scratch("coverage-measure-cheap");
    let top = &scratch.path;
    scripts(top);
    let mutants = mutants(top);
    let prepared = prepared(form());
    let mut records = serde_json::Map::new();
    measure(
        &Measure {
            top,
            dir: &top.join("state/coverage"),
            key: "this-key",
            deadline: adlc_base::clock::now() + Duration::from_secs(60),
            selected: SELECTED,
            baselines: [(RELATED.to_owned(), 10)].into(),
            min_estimate: MIN_ESTIMATE,
        },
        &prepared,
        &mutants,
        &mut records,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(records[RELATED]["status"], "skipped");
    assert_eq!(records[RELATED]["estimateMs"], 10 * mutants.len() as u64);
    assert_eq!(records[RELATED]["minimumMs"], 600_000);
    assert!(!top.join("calls").exists());
    assert!(subsets(&prepared, SELECTED, &mutants, "this-key", &records).is_empty());
}

#[test]
fn a_saved_kill_by_covering_tests_needs_its_measurement_and_related_baseline() {
    let units = json!([
        {"select":["--unit","two"],"passed":true,"lines":{"source.rs":[2]}},
        {"select":["--unit","three"],"passed":true,"lines":{"source.rs":[2,3]}},
    ]);
    // A classic kill needs the classic baseline of the key.
    let result = json!({
        "key":"this-key",
        "baselineMs":5,
        "relatedBaselines":{RELATED:{"passed":true,"key":"this-key","command":RELATED,"baselineMs":5}},
        "coverage":{RELATED:{"key":"this-key","status":"measured","complete":true,"keep":["--kept"],"units":units}},
    });
    let kill = |line: u64, command: &str| {
        json!({"outcome":"killed","tests":"covering","file":"source.rs","line":line,
            "command":command,"subset":{"units":1,"command":command,"ms":1,"killed":true}})
    };
    let both = "./runner test --unit two --unit three --kept";
    for (line, command) in [(2, both), (3, "./runner test --unit three --kept")] {
        assert!(
            related::verified_kill(&result, &kill(line, command)),
            "{line} {command}"
        );
    }
    for (line, command) in [
        // Not the units that run the line.
        (3, both),
        (2, "./runner test --unit three --kept"),
        (2, "./runner test --unit two --kept"),
        (5, RELATED),
        (2, "./runner test --unit two --unit three"),
        (2, "./other test --unit two --unit three --kept"),
    ] {
        assert!(
            !related::verified_kill(&result, &kill(line, command)),
            "{line} {command}"
        );
    }
    // A unit that did not pass alone voids every saved kill of the command.
    let mut with_failed = result.clone();
    with_failed["coverage"][RELATED]["units"]
        .as_array_mut()
        .unwrap()
        .push(json!({"select":["--unit","broken"],"passed":false}));
    assert!(!related::verified_kill(&with_failed, &kill(2, both)));
    let good = kill(2, both);
    let mut other = good.clone();
    other["subset"]["killed"] = json!(false);
    assert!(!related::verified_kill(&result, &other));
    for (pointer, value) in [
        ("/key", json!("other-key")),
        ("/coverage/.~1runner test --kept/key", json!("other-key")),
        (
            "/coverage/.~1runner test --kept/status",
            json!("unavailable"),
        ),
        (
            "/relatedBaselines/.~1runner test --kept/passed",
            json!(false),
        ),
        ("/coverage/.~1runner test --kept/complete", json!(false)),
        ("/coverage", json!({})),
    ] {
        let mut result = result.clone();
        *result.pointer_mut(pointer).unwrap() = value;
        assert!(!related::verified_kill(&result, &good), "{pointer}");
    }
    // A carried kill was proved under its own key.
    let mut carried = kill(9, "anything");
    carried["carried"] = json!(true);
    assert!(related::verified_kill(&result, &carried));
}

/// What libtest prints for the failed test `a`, with the exit code of a failed run.
const FAILED_TEST: &str = "printf 'test a ... FAILED\\n\\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\\n'; exit 101";
/// What libtest prints when test `a` passes.
const PASSED_TEST: &str = "printf 'test a ... ok\\n'; exit 0";

/// Runs every mutant with the covering command `./check subset` and the full command
/// `./check full`. Test `a` passed in the baseline of the full command.
fn run_with_subset(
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
            limit,
            deadline: Some(deadline),
            subsets: mutants
                .iter()
                .map(|mutant| (mutant.id.clone(), (1, Some("./check subset".to_owned()))))
                .collect(),
            ..Default::default()
        },
        decided_by: None,
        killing_test: None,
        stopped_at: None,
        classic: Classic::default(),
        passed_tests: [(
            "./check full".to_owned(),
            std::sync::Arc::new(["a".to_owned()].into()),
        )]
        .into(),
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

/// A `check` script that logs each call as `<source state> <words>`. On the unmutated
/// source it runs `clean`. On a mutant, the covering command runs `subset` and the full
/// command runs `full`.
fn check_script(top: &Path, clean: &str, subset: &str, full: &str) {
    script(
        top,
        "check",
        &format!(
            "if cmp -s source.rs original; then state=clean; else state=mutant; fi\nprintf '%s %s\\n' \"$state\" \"$*\" >> calls\nif [ $state = clean ]; then {clean}; fi\nif [ \"$1\" = subset ]; then {subset}; fi\n{full}"
        ),
    );
}

/// Two mutants of the same line, so both get the same covering command.
fn two_mutants(top: &Path) -> Vec<Mutant> {
    let mut mutants = mutants(top);
    mutants.truncate(2);
    fs::copy(top.join("source.rs"), top.join("original")).unwrap();
    mutants
}

#[test]
fn only_a_named_baseline_test_that_fails_again_alone_is_a_kill_by_the_covering_tests() {
    let unknown = FAILED_TEST.replace("test a ", "test b ");
    // A test that prints the failed line itself: it passes when it runs alone.
    let fake = format!("if [ \"$2\" = -- ]; then exit 0; fi; {FAILED_TEST}");
    // What the covering tests do, what the full command does, and the outcome of the
    // second mutant. The first mutant always runs the full command: no test is proven yet.
    let cases = [
        (FAILED_TEST, "exit 0", "killed", true),
        (fake.as_str(), "exit 0", "survived", false),
        // A failed test that the baseline does not name proves nothing here.
        (unknown.as_str(), "exit 0", "survived", false),
        // Neither does a failure without a failed test, such as a build error or an unknown
        // unit. The pack's syntaxCheck passes here, so a full command with the same failure
        // would be a kill. The covering tests never get that benefit.
        ("exit 101", "exit 0", "survived", false),
        ("exit 0", "exit 0", "survived", false),
        (
            "echo hit >> subset-slow-started; while [ ! -e subset-slow-release ]; do sleep 0.02; done",
            "exit 0",
            "survived",
            false,
        ),
        ("exit 0", FAILED_TEST, "killed", false),
        ("exit 101", "exit 101", "killed", false),
    ];
    for (index, (subset, full, outcome, by_subset)) in cases.into_iter().enumerate() {
        let scratch = scratch(&format!("coverage-runner-{index}"));
        let top = &scratch.path;
        let mut mutants = two_mutants(top);
        check_script(top, PASSED_TEST, subset, full);
        let clock = subset
            .contains("subset-slow-started")
            .then(adlc_base::clock::Manual::new);
        let _clock = clock.as_ref().map(adlc_base::clock::Manual::install);
        let _advance = clock.as_ref().map(|clock| {
            crate::test_advance::AdvanceEach::new(
                clock,
                top.join("subset-slow-started"),
                Duration::from_secs(2),
            )
        });
        run_with_subset(
            top,
            &mut mutants,
            Duration::from_secs(2),
            adlc_base::clock::now() + Duration::from_secs(120),
        )
        .unwrap();
        drop(_advance);
        let calls = fs::read_to_string(top.join("calls")).unwrap();
        // The first mutant: the full command decided it.
        assert_eq!(mutants[0].tests, Some(TestSelection::Selected), "{index}");
        assert_eq!(
            mutants[0].outcome,
            if full == "exit 0" {
                "survived"
            } else {
                "killed"
            },
            "{index}"
        );
        assert!(!mutants[0].subset.as_ref().unwrap().killed, "{index}");
        let mutant = &mutants[1];
        assert_eq!(mutant.outcome, outcome, "{index}");
        let subset = mutant.subset.as_ref().unwrap();
        assert_eq!(subset.units, 1, "{index}");
        assert_eq!(subset.command.as_deref(), Some("./check subset"), "{index}");
        assert_eq!(subset.killed, by_subset, "{index}");
        if by_subset {
            assert_eq!(mutant.tests, Some(TestSelection::Covering), "{index}");
            assert_eq!(mutant.command.as_deref(), Some("./check subset"), "{index}");
            assert_eq!(mutant.stopped_at.as_deref(), Some("test a ... FAILED"));
            // The first mutant: covering run, full command, then the proof on the restored
            // source. The second: covering run and the same test alone. No full command.
            assert_eq!(
                calls,
                "mutant subset\nmutant full\nclean subset -- --exact a\nmutant subset\nmutant subset -- --exact a\n",
                "{index}"
            );
        } else {
            // The full command decided, with its full limit, after the covering tests.
            assert_eq!(mutant.tests, Some(TestSelection::Selected), "{index}");
            assert_eq!(mutant.command.as_deref(), Some("./check full"), "{index}");
            // A full run that stops at a failed test confirms it alone, as without coverage.
            let last = calls.lines().last().unwrap();
            assert!(last.starts_with("mutant full"), "{index}: {calls}");
        }
    }
}

#[test]
fn a_test_that_fails_alone_without_the_mutant_never_kills_by_the_covering_tests() {
    // The test fails alone on the unmutated source too, or passes there without its
    // passed-test line. Either way it is no proof, and the full command decides each mutant.
    for (index, clean) in [FAILED_TEST, "exit 0", "exit 101"].into_iter().enumerate() {
        let scratch = scratch(&format!("coverage-runner-unproven-{index}"));
        let top = &scratch.path;
        let mut mutants = two_mutants(top);
        check_script(top, clean, FAILED_TEST, "exit 0");
        run_with_subset(
            top,
            &mut mutants,
            Duration::from_secs(2),
            adlc_base::clock::now() + Duration::from_secs(120),
        )
        .unwrap();
        for mutant in &mutants {
            assert_eq!(mutant.outcome, "survived", "{index}");
            assert_eq!(mutant.tests, Some(TestSelection::Selected), "{index}");
            assert!(!mutant.subset.as_ref().unwrap().killed, "{index}");
        }
        // One proof run for the call. The second mutant does not ask again.
        assert_eq!(
            fs::read_to_string(top.join("calls")).unwrap(),
            "mutant subset\nmutant full\nclean subset -- --exact a\nmutant subset\nmutant full\n",
            "{index}"
        );
    }
}

#[test]
fn a_full_run_after_the_covering_tests_without_its_full_limit_stays_pending() {
    let scratch = scratch("coverage-runner-cut");
    let top = &scratch.path;
    script(
        top,
        "check",
        "touch started-$1; while [ ! -e release-$1 ]; do sleep 0.02; done",
    );
    let mut mutants = mutants(top);
    mutants.truncate(1);
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _subset = crate::test_advance::AdvanceAfter::new(
        &clock,
        top.join("started-subset"),
        Duration::from_secs(3),
    );
    let _full = crate::test_advance::AdvanceAfter::new(
        &clock,
        top.join("started-full"),
        Duration::from_millis(500),
    );
    run_with_subset(
        top,
        &mut mutants,
        Duration::from_secs(3),
        adlc_base::clock::now() + Duration::from_millis(3500),
    )
    .unwrap();
    drop((_subset, _full));
    assert_eq!(mutants[0].outcome, "pending");
    assert_eq!(mutants[0].subset, None);
}

#[test]
fn a_mutant_without_a_covering_unit_runs_the_full_command_at_once() {
    let scratch = scratch("coverage-runner-uncovered");
    let top = &scratch.path;
    script(top, "check", "printf '%s\\n' \"$1\" >> calls");
    let mut mutants = mutants(top);
    mutants.truncate(1);
    let packs = manifest::builtin().unwrap();
    let mut pack = packs.iter().find(|p| p.id == "rust").unwrap().clone();
    pack.syntax_check = Some("true".into());
    let deadline = adlc_base::clock::now() + Duration::from_secs(60);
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
            limit: Duration::from_secs(60),
            deadline: Some(deadline),
            subsets: [(mutants[0].id.clone(), (0, None))].into(),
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
        deadline,
        Duration::from_secs(60),
        &mut runner,
    )
    .unwrap();
    assert_eq!(mutants[0].outcome, "survived");
    assert_eq!(mutants[0].tests, Some(TestSelection::Selected));
    assert_eq!(
        mutants[0].subset,
        Some(adlc_mutator::Subset {
            units: 0,
            command: None,
            ms: 0,
            killed: false
        })
    );
    assert_eq!(fs::read_to_string(top.join("calls")).unwrap(), "full\n");
}

#[test]
fn doctor_finds_the_coverage_tools_of_a_pack_where_the_measurement_looks() {
    let scratch = scratch("coverage-doctor-tools");
    let top = &scratch.path;
    script(top, "folder", "printf '%s\\n' \"$PWD/tools\"");
    fs::create_dir_all(top.join("tools/bin")).unwrap();
    let packs = manifest::builtin().unwrap();
    let mut pack = packs.iter().find(|p| p.id == "rust").unwrap().clone();
    let form = pack.mutation.related[0].coverage.as_mut().unwrap();
    form.tools = Some(manifest::CoverageTools {
        dir: words("./folder"),
        relative: "bin".into(),
    });
    let names = [form.merge[0].clone(), form.report[0].clone()];
    let fix = form.fix.clone();
    assert_eq!(fix, "Run `rustup component add llvm-tools`.");
    let found = |pack: &Pack| tools(top, pack, Duration::from_secs(10));
    for (name, present, expected) in [
        (
            "neither tool",
            &[][..],
            Tools::Missing {
                programs: names.to_vec(),
                fix: fix.clone(),
            },
        ),
        (
            "only the merge tool",
            &names[..1],
            Tools::Missing {
                programs: names[1..].to_vec(),
                fix: fix.clone(),
            },
        ),
        ("both tools", &names[..], Tools::Found),
    ] {
        for tool in present {
            fs::write(top.join("tools/bin").join(tool), "").unwrap();
        }
        assert_eq!(found(&pack), expected, "{name}");
    }
    // A pack whose related forms have no coverage form needs no tools.
    for related in &mut pack.mutation.related {
        related.coverage = None;
    }
    assert_eq!(found(&pack), Tools::NoForm);
}

#[test]
fn a_check_of_the_run_kills_a_mutant_before_the_full_command_with_the_proof_of_the_covering_tests()
{
    // What the run's check does, what the full command does, the outcome of the second
    // mutant and whether the check killed it. The first mutant always runs the full command:
    // no test is proven yet.
    let fake = format!("if [ \"$2\" = -- ]; then exit 0; fi; {FAILED_TEST}");
    let cases = [
        (FAILED_TEST, "exit 0", "killed", true),
        // A test that prints the failed line itself passes alone, so it proves nothing.
        (fake.as_str(), "exit 0", "survived", false),
        // A failure without a failed test proves nothing either: the full command decides.
        ("exit 101", FAILED_TEST, "killed", false),
        ("exit 0", "exit 0", "survived", false),
    ];
    for (index, (check, full, outcome, by_check)) in cases.into_iter().enumerate() {
        let scratch = scratch(&format!("checks-first-{index}"));
        let top = &scratch.path;
        let mut mutants = two_mutants(top);
        check_script(top, PASSED_TEST, check, full);
        let packs = manifest::builtin().unwrap();
        let mut pack = packs.iter().find(|p| p.id == "rust").unwrap().clone();
        pack.syntax_check = Some("true".into());
        let deadline = adlc_base::clock::now() + Duration::from_secs(120);
        let limit = Duration::from_secs(2);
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
                limit,
                deadline: Some(deadline),
                checks_first: vec!["./check subset".into()],
                ..Default::default()
            },
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: [(
                "./check full".to_owned(),
                std::sync::Arc::new(["a".to_owned()].into()),
            )]
            .into(),
        };
        adlc_mutator::run(
            top,
            &top.join("state"),
            &mut mutants,
            deadline,
            limit,
            &mut runner,
        )
        .unwrap();
        let calls = fs::read_to_string(top.join("calls")).unwrap();
        assert_eq!(mutants[0].tests, Some(TestSelection::Selected), "{index}");
        let mutant = &mutants[1];
        assert_eq!(mutant.outcome, outcome, "{index}: {calls}");
        assert!(mutant.subset.is_none(), "{index}");
        if by_check {
            assert_eq!(mutant.tests, Some(TestSelection::Checks), "{index}");
            assert_eq!(mutant.command.as_deref(), Some("./check subset"), "{index}");
            assert_eq!(mutant.stopped_at.as_deref(), Some("test a ... FAILED"));
            // The second mutant ran the check and its failed test alone: no full command.
            assert_eq!(
                calls,
                "mutant subset\nmutant full\nclean subset -- --exact a\nmutant subset\nmutant subset -- --exact a\n",
                "{index}"
            );
            // The saved kill holds only with the check under this key.
            let result = json!({
                "baselineMs": 1,
                "checksFirst": ["./check subset"],
            });
            let saved = serde_json::to_value(mutant).unwrap();
            assert!(related::verified_kill(&result, &saved), "{saved}");
            let other = json!({"baselineMs": 1, "checksFirst": []});
            assert!(!related::verified_kill(&other, &saved), "{saved}");
        } else {
            assert_eq!(mutant.tests, Some(TestSelection::Selected), "{index}");
            assert_eq!(mutant.command.as_deref(), Some("./check full"), "{index}");
            assert!(calls.lines().any(|line| line.starts_with("mutant full")));
        }
    }
}
