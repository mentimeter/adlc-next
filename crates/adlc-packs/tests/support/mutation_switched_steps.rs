//! A step scenario for the switched build (contract, "Mutation: switched build"). A synthetic
//! runner stands in for the build tool, so the scenario controls how long the build takes.
use super::*;
use crate::manifest::{PackageKey, RelatedForm, Switch};

/// The runner is a program outside the repository, so the same test command runs on the
/// builder's tree and on the switched copy. Its control files are beside the program.
///
/// On the switched copy, the runner reads the folder of the switch and the mutant numbers
/// from the switched source. Its one test fails for every active mutant. On the builder's
/// tree it fails when the source differs from the built source, and logs the place
/// `tree-mutant`.
///
/// `classic-all` makes each run with an active mutant on the copy fail without a test line,
/// so the classic path decides every mutant. `copy-passes` makes each run with an active
/// mutant on the copy pass, so every mutant survives the switched build. On the tree, the
/// selected command alone, the classic baseline, fails with `tree-fails` and sleeps for the
/// seconds in `slow-tree`.
const RUNNER: &str = r##"
use std::{env, fs, io::Write, process, thread, time::Duration};
fn main() {
    let home = env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let flag = |name: &str| home.join(name).exists();
    let args: Vec<String> = env::args().skip(1).collect();
    let source = fs::read_to_string("src/lib.rs").unwrap();
    let dir = source.split("read_to_string(\"").nth(1)
        .and_then(|rest| rest.split("/active\")").next()).map(str::to_owned);
    // On the tree, the red test of test-first fails until the build writes this marker.
    if dir.is_none() && !std::path::Path::new(".git/green").exists() { process::exit(1) }
    let numbers: Vec<&str> = source.split("active == \"").skip(1)
        .filter_map(|rest| rest.split('"').next()).filter(|number| *number != "0").collect();
    let active = dir.as_ref()
        .map(|dir| fs::read_to_string(format!("{dir}/active")).unwrap_or_default())
        .unwrap_or_default();
    let unit = env::vars().find(|(name, _)| source.contains(&format!("static {name}:")))
        .map_or_else(|| "none".to_owned(), |(_, unit)| unit);
    let mutated = fs::read(".git/source").is_ok_and(|built| built != source.as_bytes());
    let place = if dir.is_some() { "copy" } else if mutated { "tree-mutant" } else { "tree" };
    let mut log = fs::OpenOptions::new().create(true).append(true).open(home.join("calls")).unwrap();
    writeln!(log, "{place}|{}|{unit}|{}", active.trim(), args.join(" ")).unwrap();
    if dir.is_none() && args == ["run"] {
        if flag("tree-fails") { println!("error: the base fails"); process::exit(1) }
        if let Ok(seconds) = fs::read_to_string(home.join("slow-tree")) {
            let seconds = seconds.trim();
            if seconds == "wait" {
                fs::write(home.join("slow-tree-started"), "yes").unwrap();
                while !home.join("slow-tree-release").exists() {
                    thread::sleep(Duration::from_millis(1));
                }
            } else {
                thread::sleep(Duration::from_secs(seconds.parse().unwrap()));
            }
        }
    }
    if dir.is_some() && flag("classic-all") && numbers.contains(&active.trim()) {
        println!("error: this run names no test");
        process::exit(1)
    }
    if args.iter().any(|word| word == "list") {
        if flag("slow-build") {
            fs::write(home.join("slow-build-started"), "yes").unwrap();
            thread::sleep(Duration::from_secs(8));
        }
        println!("{}", r#"{"executable":"/bin/checks","target":{"kind":["test"],"name":"checks"},"profile":{"test":true}}"#);
        process::exit(0)
    }
    let failed = match &dir {
        Some(dir) => {
            if active.trim() == "0" {
                let mut reach = fs::OpenOptions::new().create(true).append(true)
                    .open(format!("{dir}/reach/{unit}")).unwrap();
                for number in &numbers { writeln!(reach, "{number} /bin/checks").unwrap(); }
            }
            numbers.contains(&active.trim()) && !flag("copy-passes")
        }
        None => fs::read(".git/source").is_ok_and(|built| built != source.as_bytes()),
    };
    if failed { println!("test checks ... FAILED"); process::exit(101) }
    println!("test checks ... ok");
}
"##;

struct Switched {
    scenario: Scenario,
    pack: manifest::Pack,
    /// The folder of the runner and its control files.
    home: Scratch,
}

/// The compiled runner, built once for this test binary build and copied into each fixture.
fn compiled_runner() -> adlc_conformance::template::Template {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    RUNNER.hash(&mut hasher);
    let name = format!("pack-step-switched-runner-{:016x}", hasher.finish());
    adlc_conformance::template::prepared(&name, |tree| {
        let source = tree.join("helper.source");
        fs::write(&source, RUNNER).unwrap();
        let program = tree.join(format!("helper{}", std::env::consts::EXE_SUFFIX));
        assert!(
            std::process::Command::new("rustc")
                .arg(&source)
                .arg("-o")
                .arg(&program)
                .status()
                .unwrap()
                .success()
        );
        let _ = fs::remove_file(source);
        String::new()
    })
}

impl Switched {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let home = Scratch::new(&root.join("target/tmp"), "pack-step-switched-runner").unwrap();
        adlc_conformance::template::copy(&compiled_runner().path, &home.path);
        let program = home
            .path
            .canonicalize()
            .unwrap()
            .join(format!("helper{}", std::env::consts::EXE_SUFFIX));
        let scenario = Scenario::with_test(
            true,
            Some(json!({"command": format!("{} run", program.display())})),
        );
        // This fixture tests the step's own classic baseline, so build keeps no test run for it
        // (contract, "Mutation: the build's test run as the classic baseline").
        let _ = fs::remove_file(scenario.state.join("build-baseline.json"));
        let top = &scenario.scratch.path;
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        // Only the calls of the mutation step count.
        let _ = fs::remove_file(home.path.join("calls"));
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        pack.mutation.related = vec![RelatedForm {
            leave_out: None,
            build: None,
            switch: Some(Switch {
                env: vec![("SWITCHED_DIR".into(), "{dir}".into())],
                list: vec!["list".into()],
                units: [("test".to_owned(), vec!["--unit".into(), "{name}".into()])].into(),
                // The form names no way to run the tests that are no unit, so the whole
                // command is the baseline on the copy.
                rest: vec![],
                check_args: vec!["--short".into()],
                check_error: ": error".into(),
                check_command: None,
                files: None,
                workers: None,
            }),
            ends_with: vec!["helper".into(), "run".into()],
            args: vec!["run".into(), "--scoped".into(), "{package}".into()],
            require_test: false,
            package: Some(PackageKey {
                manifest: "Cargo.toml".into(),
                table: "package".into(),
                key: "name".into(),
            }),
            same_build: vec![],
            script_options: vec![],
            options: None,
            dependents: None,
            coverage: None,
            recheck: None,
        }];
        Self {
            scenario,
            pack,
            home,
        }
    }

    /// The fixture with build's kept related selection of `parts`, each the runner and
    /// `run` with the words of one part. The selection is a chain when it has several parts.
    /// Build keeps no test run, so a classic baseline would run in the step.
    fn kept(parts: &[&str]) -> Self {
        let mut fixture = Self::new();
        let top = fixture.scenario.scratch.path.clone();
        let program = fixture
            .home
            .path
            .canonicalize()
            .unwrap()
            .join(format!("helper{}", std::env::consts::EXE_SUFFIX));
        let configured = format!("{} run", program.display());
        fs::write(
            top.join(".adlc/config.json"),
            json!({"test":{"command":configured,"selection":"related"}}).to_string(),
        )
        .unwrap();
        for args in [
            vec!["add", ".adlc/config.json"],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "Related selection",
            ],
        ] {
            assert!(
                adlc_conformance::test_env::git()
                    .args(args)
                    .current_dir(&top)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        changes::record_base(&top, &fixture.scenario.state).unwrap();
        let plan = crate::related_plan::Plan {
            tree: adlc_evidence::subject(&top, "HEAD", None).unwrap().git_tree,
            commands: parts
                .iter()
                .map(|words| crate::related_plan::PlannedCommand {
                    command: format!("{configured} {words}"),
                    reason: "Covers the changed rule".into(),
                    tests: vec![crate::related_plan::PlannedTest {
                        path: "tests/new.rs".into(),
                        name: None,
                    }],
                })
                .collect(),
            uncertainty: None,
        };
        assert_eq!(
            crate::steps::build_selected(&fixture.scenario.ctx(), &plan),
            Verdict::Pass
        );
        let _ = fs::remove_file(fixture.scenario.state.join("build-baseline.json"));
        let _ = fs::remove_file(fixture.home.path.join("calls"));
        // The parts select the package with `--scoped`, as Cargo does with `-p`.
        fixture.pack.mutation.related[0].options = Some(manifest::RelatedOptions {
            keep: vec![],
            select: vec!["--scoped".into()],
            select_all: vec![],
        });
        fixture
    }

    fn check(&self) -> Verdict {
        check_with_packs(
            &self.scenario.ctx(),
            std::slice::from_ref(&self.pack),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        )
    }

    fn flag(&self, name: &str, on: bool) {
        self.flag_with(name, on.then_some("yes"));
    }

    fn flag_with(&self, name: &str, value: Option<&str>) {
        let path = self.home.path.join(name);
        if let Some(value) = value {
            fs::write(path, value).unwrap();
        } else {
            let _ = fs::remove_file(path);
        }
    }

    /// The calls of the runner: the place, the active mutant, the unit and the words.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.home.path.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn a_done_call_cut_in_the_switched_build_resumes_and_decides_every_mutant_without_a_rebuild() {
    let fixture = Switched::new();
    let state = fixture.scenario.state.join("mutation");
    let lists = |calls: &[String]| calls.iter().filter(|call| call.ends_with(" list")).count();
    // The build takes longer than the first call has. The call saved the copy, a finished
    // stage, so it reports progress and adds no try, also with a new cache key.
    fixture.flag("slow-build", true);
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let marker = fixture.home.path.join("slow-build-started");
    crate::mutation::set_budget_from_first_test_command(Some(Duration::from_secs(2)));
    let _advance =
        crate::test_advance::AdvanceAfter::new(&clock, marker.clone(), Duration::from_secs(2));
    let verdict = fixture.check();
    drop(_advance);
    let Verdict::Progressed { message, next } = &verdict else {
        panic!("{verdict:?}");
    };
    assert!(
        message.contains("during the compile of the switched copy, a stage of the switched build"),
        "{message}"
    );
    assert!(next.contains("Call done to continue"), "{next}");
    let cut = fixture.scenario.report();
    // The classic baseline waits for a classic verdict, so the stages start without it.
    assert!(cut["baselineMs"].is_null(), "{cut}");
    assert_eq!(cut["switched"]["status"], "building");
    assert_eq!(cut["switched"]["copied"], true);
    let name = cut["switched"]["name"].as_str().unwrap().to_owned();
    assert!(
        cut["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] == "pending")
    );
    let related = cut["relatedBaselines"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    assert!(related.contains("helper run --scoped "), "{related}");
    // Only the related baseline ran on the builder's tree, and the build started on the copy.
    let first = fixture.calls();
    assert!(
        first[0].starts_with("tree||none|run --scoped "),
        "{first:?}"
    );
    assert_eq!(lists(&first), 1);
    assert_eq!(first.len(), 2);
    // The second call resumes the same key. The budget cuts the build again, and the call
    // reports progress, so it adds no try.
    let _ = fs::remove_file(&marker);
    crate::mutation::set_budget_from_first_test_command(Some(Duration::from_secs(2)));
    let _advance =
        crate::test_advance::AdvanceAfter::new(&clock, marker.clone(), Duration::from_secs(2));
    let verdict = fixture.check();
    drop(_advance);
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    let second = fixture.calls();
    // No baseline ran again: only the build did.
    assert_eq!(second.len(), 3);
    assert_eq!(lists(&second), 2);
    // The third call finishes the build, the baseline and the reach map on the copy, and
    // every mutant is one run with the switch on, then the two runs of the test alone.
    fixture.flag("slow-build", false);
    crate::mutation::set_budget_from_first_test_command(None);
    assert_eq!(fixture.check(), Verdict::Pass);
    let report = fixture.scenario.report();
    assert_eq!(report["switched"]["status"], "ready");
    assert_eq!(report["switched"]["name"], name.as_str());
    assert_eq!(report["switched"]["commands"][&related]["cuts"], 2);
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "switch", "{mutant}");
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert_eq!(mutant["command"], related.as_str(), "{mutant}");
        assert_eq!(mutant["stoppedAt"], "test checks ... FAILED", "{mutant}");
        assert_eq!(mutant["reach"]["units"], 1, "{mutant}");
        assert_eq!(mutant["reach"]["complete"], true, "{mutant}");
        assert!(
            mutant["reach"]["command"]
                .as_str()
                .is_some_and(|command| command.ends_with(" --unit checks")),
            "{mutant}"
        );
    }
    let calls = fixture.calls();
    assert_eq!(lists(&calls), 3);
    // After the cuts, nothing ran on the builder's tree: no baseline and no mutant. The
    // switched build decided every mutant, so the classic baseline never ran.
    assert!(report["baselineMs"].is_null(), "{report}");
    assert!(
        calls[3..].iter().all(|call| call.starts_with("copy|")),
        "{calls:?}"
    );
    assert!(
        calls[3].starts_with("copy||none|run --scoped ") && calls[3].ends_with(" list"),
        "{calls:?}"
    );
    assert!(
        calls[4].starts_with("copy|0|1|run --scoped ") && calls[4].ends_with("--unit checks"),
        "{calls:?}"
    );
    assert!(calls[5].starts_with("copy|0|0|run --scoped "), "{calls:?}");
    let numbers = report["switched"]["numbers"].as_object().unwrap();
    assert_eq!(numbers.len(), mutants.len());
    for number in numbers.values() {
        assert!(
            calls
                .iter()
                .any(|call| call.starts_with(&format!("copy|{number}|none|run "))),
            "{calls:?}"
        );
    }
    // The summary names the path of each mutant, and the passed step removes the build.
    let summary: Value =
        serde_json::from_slice(&fs::read(state.join("summary.json")).unwrap()).unwrap();
    let message = summary["message"].as_str().unwrap();
    assert!(
        message.contains(&format!(
            " Switched build: {} decided by the tests that reach the mutant, 0 by the whole command on the switched build, 0 the classic way, ",
            mutants.len()
        )),
        "{message}"
    );
    // The mutants used the related command, so the summary gives no reason.
    assert!(!message.contains("related unavailable"), "{message}");
    assert!(!state.join("switched").exists());
    assert!(state.join("switched.json").is_file());
    // A later call reuses every saved outcome, with the saved build as its evidence.
    let before = fixture.calls().len();
    assert_eq!(fixture.check(), Verdict::Pass);
    assert_eq!(fixture.calls().len(), before);
}

/// How many times the classic baseline, the selected command alone, ran on the builder's tree.
fn classic_baselines(calls: &[String]) -> usize {
    calls
        .iter()
        .filter(|call| *call == "tree||none|run")
        .count()
}

/// Each row: the case, and the fixture. The kept selections are chains of parts that test
/// the package of the mutated file, so their switched build joins the parts. A part that
/// tests only another package stays out of the joined command.
#[test]
fn a_call_whose_switched_build_decides_every_mutant_runs_no_classic_baseline() {
    // Each row also names how many runs on the builder's tree it has: the related baseline
    // of a related form, and none for a kept selection.
    type Row = (&'static str, fn() -> Switched, usize);
    let rows: [Row; 3] = [
        ("a related form", Switched::new, 1),
        (
            "a kept related selection of two parts",
            || {
                Switched::kept(&[
                    "--scoped shipping --unit checks -- checks",
                    "--scoped shipping --unit checks -- other",
                ])
            },
            0,
        ),
        (
            "a kept related selection with a part of another package",
            || {
                Switched::kept(&[
                    "--scoped shipping --unit checks -- checks",
                    "--scoped billing --unit checks -- invoices",
                    "--scoped shipping --unit checks -- other",
                ])
            },
            0,
        ),
    ];
    for (case, fixture, tree_runs) in rows {
        let fixture = fixture();
        decides_every_mutant_without_a_classic_baseline(case, &fixture, tree_runs);
    }
    // A mutant that survives the joined command did not run the part of the other package,
    // so the classic path, which runs every part, decides it.
    let fixture = Switched::kept(&[
        "--scoped shipping --unit checks -- checks",
        "--scoped billing --unit checks -- invoices",
    ]);
    fixture.flag("copy-passes", true);
    assert_eq!(fixture.check(), Verdict::Pass);
    let report = fixture.scenario.report();
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "classic", "{mutant}");
        assert_eq!(mutant["command"], report["testCommand"], "{mutant}");
    }
    assert!(
        report["testCommand"]
            .as_str()
            .unwrap()
            .contains("--scoped billing"),
        "{report}"
    );
}

fn decides_every_mutant_without_a_classic_baseline(
    case: &str,
    fixture: &Switched,
    tree_runs: usize,
) {
    assert_eq!(fixture.check(), Verdict::Pass, "{case}");
    let report = fixture.scenario.report();
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed", "{case}: {mutant}");
        assert_eq!(mutant["path"], "switch", "{case}: {mutant}");
    }
    // No classic baseline and no mutant in the source. The mutants had the provisional
    // limit of the baseline on the switched copy.
    let calls = fixture.calls();
    assert_eq!(classic_baselines(&calls), 0, "{case}: {calls:?}");
    assert!(!calls.iter().any(|call| call.starts_with("tree-mutant|")));
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.starts_with("tree|"))
            .count(),
        tree_runs,
        "{case}: {calls:?}"
    );
    assert!(report["baselineMs"].is_null(), "{report}");
    assert!(report["passedTests"].is_null(), "{report}");
    if report["selection"].is_object() {
        // The switched build joins the parts: the package, then every name filter.
        let full = report["switched"]["commands"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(full.len(), 1, "{case}: {full:?}");
        assert!(
            full[0].ends_with(" run --scoped shipping -- checks other"),
            "{case}: {full:?}"
        );
        // Each mutant keeps the selected chain as its full command.
        for mutant in mutants {
            assert_eq!(mutant["command"], report["testCommand"], "{case}: {mutant}");
        }
    }
    let switched = report["switchedBaselineMs"].as_u64().unwrap();
    for mutant in mutants {
        assert_eq!(
            mutant["timeoutMs"].as_u64().unwrap(),
            60_000.max(5 * switched),
            "{mutant}"
        );
    }
}

#[test]
fn a_classic_verdict_follows_the_classic_baseline_and_uses_its_limit() {
    let fixture = Switched::new();
    fixture.flag("classic-all", true);
    // A slow classic baseline gives a full limit above the 60 s floor. The manual clock
    // starts at the baseline's marker, and its release lets the command finish.
    fixture.flag_with("slow-tree", Some("wait"));
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let release = fixture.home.path.join("slow-tree-release");
    let _advance = crate::test_advance::AdvanceAfter::new_with_release(
        &clock,
        fixture.home.path.join("slow-tree-started"),
        Duration::from_secs(13),
        Some(release),
    );
    assert_eq!(fixture.check(), Verdict::Pass);
    let report = fixture.scenario.report();
    let baseline = report["baselineMs"].as_u64().unwrap();
    assert!(baseline >= 13_000, "{report}");
    assert!(report["passedTests"].is_array(), "{report}");
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "classic", "{mutant}");
        assert_eq!(mutant["classicReason"], "verdict-undecided", "{mutant}");
        // The full limit of the classic baseline, not the provisional one.
        assert_eq!(
            mutant["timeoutMs"].as_u64().unwrap(),
            5 * baseline,
            "{mutant}"
        );
        // The baseline time is no part of a mutant's time.
        assert!(mutant["ms"].as_u64().unwrap() < 13_000, "{mutant}");
    }
    let reasons = json!({"verdict-undecided": mutants.len()});
    assert_eq!(report["classicReasons"], reasons, "{report}");
    let state = fixture.scenario.state.clone();
    let summary: Value =
        serde_json::from_slice(&fs::read(state.join("mutation/summary.json")).unwrap()).unwrap();
    let message = summary["message"].as_str().unwrap();
    assert!(
        message.contains(&format!(
            "Classic path: {} mutants (verdict-undecided: {}).",
            mutants.len(),
            mutants.len()
        )),
        "{message}"
    );
    let totals: Value =
        serde_json::from_slice(&fs::read(state.join("mutation/totals.json")).unwrap()).unwrap();
    assert_eq!(totals["classicReasons"], reasons, "{totals}");
    let telemetry = fs::read_to_string(state.join("mutation/telemetry.jsonl")).unwrap();
    let last: Value = serde_json::from_str(telemetry.lines().last().unwrap()).unwrap();
    assert_eq!(last["schema"], "adlc.mutation-telemetry/1", "{last}");
    assert_eq!(last["classicReasons"], reasons, "{last}");
    // The switch tried the first mutant, then the classic baseline ran once on the tree,
    // before the first mutant in the source.
    let calls = fixture.calls();
    assert_eq!(classic_baselines(&calls), 1, "{calls:?}");
    let at = |prefix: &str| calls.iter().position(|call| call.starts_with(prefix));
    let baseline_at = calls
        .iter()
        .position(|call| call == "tree||none|run")
        .unwrap();
    let first_switch = calls
        .iter()
        .position(|call| {
            call.starts_with("copy|") && !call.starts_with("copy|0|") && !call.starts_with("copy||")
        })
        .unwrap();
    assert!(first_switch < baseline_at, "{calls:?}");
    assert!(baseline_at < at("tree-mutant|").unwrap(), "{calls:?}");
}

#[test]
fn a_failing_base_refuses_when_the_classic_baseline_runs() {
    let fixture = Switched::new();
    fixture.flag("classic-all", true);
    fixture.flag("tree-fails", true);
    let (verdict, trace) = crate::trace::recording(|| fixture.check());
    let Verdict::NotReady { message, .. } = &verdict else {
        panic!("{verdict:?}");
    };
    assert!(
        message.contains("The test command fails without mutants."),
        "{message}"
    );
    assert!(
        trace.causes.contains(&"baseline-failed"),
        "{:?}",
        trace.causes
    );
    // No mutant reached the source, and no classic verdict was saved.
    let calls = fixture.calls();
    assert_eq!(classic_baselines(&calls), 1, "{calls:?}");
    assert!(!calls.iter().any(|call| call.starts_with("tree-mutant|")));
    let report = fixture.scenario.report();
    assert!(report["baselineMs"].is_null(), "{report}");
    assert!(
        report["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] == "pending"),
        "{report}"
    );
}

#[test]
fn a_cut_classic_baseline_resumes_on_the_next_done_call() {
    let fixture = Switched::new();
    fixture.flag("classic-all", true);
    fixture.flag_with("slow-tree", Some("wait"));
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = crate::test_advance::AdvanceAfter::new(
        &clock,
        fixture.home.path.join("slow-tree-started"),
        Duration::from_secs(4),
    );
    // The stages fit in the budget. The classic baseline that the first mutant needs does not.
    crate::mutation::set_budget_from_first_test_command(Some(Duration::from_secs(4)));
    let verdict = fixture.check();
    let Verdict::NotReady { message, next } = &verdict else {
        panic!("{verdict:?}");
    };
    assert!(
        message.contains("The step budget ran out in the classic baseline"),
        "{message}"
    );
    assert!(next.contains("Call done to continue"), "{next}");
    let cut = fixture.scenario.report();
    assert!(cut["baselineMs"].is_null(), "{cut}");
    assert_eq!(cut["classicNeeded"], true, "{cut}");
    assert_eq!(cut["switched"]["status"], "ready", "{cut}");
    assert!(
        cut["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] == "pending"),
        "{cut}"
    );
    let first = fixture.calls();
    assert!(!first.iter().any(|call| call.starts_with("tree-mutant|")));
    // The next call resumes the key. It runs the classic baseline before any mutant, then
    // decides every mutant the classic way.
    fixture.flag_with("slow-tree", None);
    crate::mutation::set_budget_from_first_test_command(None);
    assert_eq!(fixture.check(), Verdict::Pass);
    let calls = fixture.calls()[first.len()..].to_vec();
    assert_eq!(classic_baselines(&calls), 1, "{calls:?}");
    let baseline_at = calls
        .iter()
        .position(|call| call == "tree||none|run")
        .unwrap();
    // The stages were saved, so nothing built again, and no mutant ran before the baseline.
    assert!(
        calls[..baseline_at]
            .iter()
            .all(|call| !call.ends_with(" list")
                && !call.starts_with("tree-mutant|")
                && (call.starts_with("copy|0|")
                    || call.starts_with("copy||")
                    || call.starts_with("tree|"))),
        "{calls:?}"
    );
    let report = fixture.scenario.report();
    assert!(report["baselineMs"].is_u64(), "{report}");
    for mutant in report["mutants"].as_array().unwrap() {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "classic", "{mutant}");
    }
}

#[test]
fn a_classic_outcome_without_the_classic_baseline_is_not_reused() {
    use crate::mutation::related::verified_kill;
    let result =
        |baseline: Value| json!({"key": "k", "baselineMs": baseline, "relatedBaselines": {}});
    let mutant = |outcome: &str, path: Value, carried: bool| json!({"id": "m", "outcome": outcome, "path": path, "carried": carried, "tests": "selected", "command": "c"});
    for outcome in ["killed", "timeout", "unviable"] {
        for path in [Value::Null, json!("classic")] {
            // Without a classic baseline under the key, the outcome runs again.
            assert!(!verified_kill(
                &result(Value::Null),
                &mutant(outcome, path.clone(), false)
            ));
            assert!(verified_kill(
                &result(json!(5)),
                &mutant(outcome, path.clone(), false)
            ));
            // A carried outcome had the classic baseline of its own key.
            assert!(verified_kill(
                &result(Value::Null),
                &mutant(outcome, path, true)
            ));
        }
    }
    // A recheck or a covering kill is a classic kill too, whatever its own records say.
    for tests in ["recheck", "covering", "related", "checks"] {
        let mut kill = mutant("killed", Value::Null, false);
        kill["tests"] = json!(tests);
        assert!(!verified_kill(&result(Value::Null), &kill), "{tests}");
    }
    // A survivor removes nothing, so it needs no baseline.
    assert!(verified_kill(
        &result(Value::Null),
        &mutant("survived", Value::Null, false)
    ));
}
