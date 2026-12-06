use super::{incremental::*, *};
use adlc_mutator::TestFile;

fn mutant(id: &str, line: usize, hash: &str, outcome: &str) -> Mutant {
    Mutant {
        path: None,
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
        timeout_ms: 0,
        tests: None,
        command: None,
        carried: false,
        killing_file: None,
        recheck: None,
        matched: false,
        syntax_check: None,
        stopped_at: None,
        subset: None,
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
    // A mutant that already has an outcome, such as a carried kill, needs no recheck.
    let mut mutants = vec![mutant("n", 6, "aa", "killed")];
    plan(&earlier(vec![killed(6, "aa")]), &mut mutants);
    assert!(mutants[0].matched);
    assert_eq!(mutants[0].recheck, None);
}

#[test]
fn hints_need_the_same_base_command_binary_and_assets() {
    let saved = json!({"schema":"adlc.mutation-result/1","base":"b","testCommand":"c",
        "binaryVersion":crate::binary_version(),"packAssets":"a","mutants":[]});
    assert!(usable(&saved, "b", "c", "a"));
    for (field, value) in [
        ("schema", json!("adlc.mutation-result/0")),
        ("base", json!("other")),
        ("testCommand", json!("other")),
        ("binaryVersion", json!("other")),
        ("packAssets", json!("other")),
        ("mutants", Value::Null),
    ] {
        let mut changed = saved.clone();
        changed[field] = value;
        assert!(!usable(&changed, "b", "c", "a"), "{field}");
    }
}

fn recheck_result() -> (Value, Value) {
    let related = "vitest related src/calc.ts --run --bail=1 --isolate";
    let command = "vitest run src/calc.test.ts --isolate";
    // A classic kill needs the classic baseline of the key.
    let result = json!({
        "key": "k",
        "baselineMs": 5,
        "relatedBaselines": {related: {"passed":true,"key":"k","command":related,"baselineMs":5,
            "testFiles":[killer()]}},
        "recheckBaselines": {command: {"passed":true,"key":"k","command":command,"baselineMs":3,
            "related":related,"file":killer()}},
    });
    let mutant =
        json!({"outcome":"killed","tests":"recheck","command":command,"killingFile":killer()});
    (result, mutant)
}

#[test]
fn a_recheck_kill_needs_its_own_baselines_under_the_key() {
    let (result, mutant) = recheck_result();
    assert!(verified_recheck(&result, &mutant));
    assert!(related::verified_kill(&result, &mutant));
    let command = mutant["command"].as_str().unwrap().to_owned();
    let related = result["recheckBaselines"][&command]["related"]
        .as_str()
        .unwrap()
        .to_owned();
    type Break<'a> = Box<dyn Fn(&mut Value, &mut Value) + 'a>;
    let breaks: Vec<Break<'_>> = vec![
        Box::new(|r, _| r["key"] = json!("other")),
        Box::new(|r, _| r["recheckBaselines"] = json!({})),
        Box::new(|r, _| r["recheckBaselines"][&command]["passed"] = json!(false)),
        Box::new(|r, _| r["recheckBaselines"][&command]["file"]["file"] = json!("src/x.test.ts")),
        Box::new(|r, _| r["recheckBaselines"][&command]["related"] = json!("other")),
        Box::new(|r, _| r["relatedBaselines"][&related]["testFiles"] = json!([])),
        Box::new(|r, _| r["relatedBaselines"][&related]["key"] = json!("old")),
        Box::new(|_, m| m["killingFile"]["project"] = json!("unit")),
        Box::new(|_, m| m["command"] = json!("vitest run src/other.test.ts --isolate")),
    ];
    for (index, change) in breaks.iter().enumerate() {
        let (mut result, mut mutant) = recheck_result();
        change(&mut result, &mut mutant);
        assert!(!verified_recheck(&result, &mutant), "{index}");
        assert!(!related::verified_kill(&result, &mutant), "{index}");
    }
}

#[test]
fn counts_report_new_mutants_and_recheck_kills() {
    let mutants = [
        json!({"outcome":"killed","tests":"recheck","matched":true}),
        json!({"outcome":"killed","tests":"related","matched":true}),
        json!({"outcome":"survived","tests":"related"}),
        json!({"outcome":"pending"}),
    ];
    assert_eq!(counts(&mutants), (2, 1));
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
                },
            )]
            .into_iter()
            .collect(),
            limit,
            deadline: Some(deadline),
            ..Default::default()
        },
        decided_by: None,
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
        (KILL.to_owned(), "recheck"),
        (KILL.replace("AssertionError", "Error"), "related"),
        (
            KILL.replace("src/calc.test.ts", "src/other.test.ts"),
            "related",
        ),
        ("exit 0".to_owned(), "related"),
        ("sleep 5".to_owned(), "related"),
    ];
    for (index, (recheck, decided)) in cases.into_iter().enumerate() {
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> calls\nif [ \"$1\" = recheck ]; then {recheck}; fi\nexit 1\n"
        );
        let (scratch, mut mutants) = runner_fixture(&format!("recheck-runner-{index}"), &script);
        let top = &scratch.path;
        run_with_recheck(
            top,
            &mut mutants,
            Duration::from_secs(60),
            Instant::now() + Duration::from_secs(120),
        )
        .unwrap();
        let mutant = &mutants[0];
        assert_eq!(mutant.outcome, "killed", "{index}");
        let calls = fs::read_to_string(top.join("calls")).unwrap();
        if decided == "recheck" {
            assert_eq!(mutant.tests, Some(TestSelection::Recheck), "{index}");
            assert_eq!(mutant.command.as_deref(), Some("./check recheck"));
            assert_eq!(mutant.killing_file, Some(killer()));
            assert_eq!(calls, "recheck\n");
        } else {
            // The selected command decided, after the recheck proved nothing.
            assert_eq!(mutant.tests, Some(TestSelection::Selected), "{index}");
            assert_eq!(mutant.command.as_deref(), Some("./check full"), "{index}");
            assert_eq!(calls, "recheck\nfull\n", "{index}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_full_run_without_its_full_limit_stays_pending() {
    // The mutant starts with its full limit. The recheck times out and proves nothing, so the
    // full run gets less than its limit and is cut: the mutant stays pending, not `timeout`.
    let script = "#!/bin/sh\nsleep 5\n";
    let (scratch, mut mutants) = runner_fixture("recheck-runner-cut", script);
    let top = &scratch.path;
    run_with_recheck(
        top,
        &mut mutants,
        Duration::from_secs(3),
        Instant::now() + Duration::from_millis(3500),
    )
    .unwrap();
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
