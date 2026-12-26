use crate::support;
use adlc_evidence::measure::Rules;
use adlc_packs::{
    external::{Files, Measure, TargetEntry},
    measure_run::{self, Ran},
    measure_verdict::Outcome,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

const FAILING: &str = r#"printf '{"schema":"adlc.measurement/1","observations":[{"target":"area:a","labels":{"k":"v"},"passed":0,"failed":1,"skipped":0,"errored":0}]}' > "$ADLC_MEASURE_OUT"
"#;
const PASSING: &str = r#"printf '{"schema":"adlc.measurement/1","observations":[{"target":"area:a","labels":{"k":"v"},"passed":1,"failed":0,"skipped":0,"errored":0}]}' > "$ADLC_MEASURE_OUT"
"#;

fn write(top: &Path, path: &str, text: &str) {
    let path = top.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn measure(rules: Value, timeout_seconds: u64, paths: &[&str]) -> Measure {
    Measure {
        at: adlc_packs::external::At::AfterReview,
        mode: adlc_packs::external::Mode::Enforce,
        command: "sh tools/measure.sh".into(),
        rules: Rules::parse(&rules).unwrap(),
        targets: vec![TargetEntry {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            exclude: vec![],
            run: vec!["area:a".into()],
            judge: None,
        }],
        timeout_seconds,
        report: None,
        gate: adlc_packs::external::Gate::Advisory,
        pack_dir: String::new(),
    }
}

#[test]
fn a_measurement_runs_each_side_per_trial_and_names_what_it_could_not_do() {
    let existing = json!({"groupBy": ["k"], "thresholds": {"existing": {"maxDropPoints": 5}}});
    let staged = json!({
        "groupBy": ["k"],
        "thresholds": {"head": {"minPassRate": 100}},
        "trials": {"first": 1, "onFail": 2}
    });
    let head_only = json!({"base": "none", "thresholds": {"head": {"minPassRate": 100}}});
    // (name, script, measure, paths, expected verdict, result files, a part of the reasons)
    let rows: Vec<(&str, &str, Measure, Outcome, usize, &str)> = vec![
        (
            "pass",
            PASSING,
            measure(existing.clone(), 60, &["src/**"]),
            Outcome::Pass,
            2,
            "",
        ),
        (
            // The command gets the core's whole environment, and no git repository variable.
            "the command inherits the environment",
            "[ -n \"$CARGO_MANIFEST_DIR\" ] && [ -z \"$GIT_DIR\" ] || exit 4\n$PASSING",
            measure(existing.clone(), 60, &["src/**"]),
            Outcome::Pass,
            2,
            "",
        ),
        (
            "timeout",
            "echo run >> $STARTED\nexec sleep 5\n",
            measure(existing.clone(), 1, &["src/**"]),
            Outcome::Inconclusive,
            0,
            "did not finish within 1 seconds",
        ),
        (
            "a command that changes a tracked file on the base side",
            "[ \"$ADLC_MEASURE_SIDE\" = base ] && echo more >> src/a.txt\n$PASSING",
            measure(existing.clone(), 60, &["src/**"]),
            Outcome::Inconclusive,
            1,
            "changed a tracked file on the base side",
        ),
        (
            "a command that exits with an error",
            "echo starting; echo 'Error: the gateway key is not set' >&2; exit 7\n",
            measure(existing.clone(), 60, &["src/**"]),
            Outcome::Inconclusive,
            0,
            "exited with code 7 on the base side",
        ),
        (
            "a failing first trial runs the extra trials",
            FAILING,
            measure(staged, 60, &["src/**"]),
            Outcome::Fail,
            6,
            "",
        ),
        (
            // A commit leaves the tree clean, so only the commit that HEAD names shows it.
            "a command that commits",
            "if [ \"$ADLC_MEASURE_SIDE\" = head ]; then git -c user.name=t -c user.email=t@example.org commit -q --allow-empty -m moved; fi\n$PASSING",
            measure(existing.clone(), 60, &["src/**"]),
            Outcome::Inconclusive,
            1,
            "moved HEAD of the checkout",
        ),
        (
            "head only",
            PASSING,
            measure(head_only, 60, &["src/**"]),
            Outcome::Pass,
            1,
            "",
        ),
    ];
    for (name, script, measure, expect, files, part) in rows {
        let top = support::scratch("measure-run");
        let started_scratch = adlc_conformance::fixture::Scratch::temp("measure-run-started");
        let started = started_scratch.path.join("started");
        let script = script
            .replace("$PASSING", PASSING)
            .replace("$STARTED", &format!("'{}'", started.display()));
        write(&top, "tools/measure.sh", &script);
        write(&top, "src/a.txt", "one\n");
        support::commit(&top);
        let base = support::git(&top, &["rev-parse", "HEAD"]);
        write(&top, "src/a.txt", "two\n");
        support::commit(&top);
        let clock = (name == "timeout").then(adlc_base::clock::Manual::new);
        let _clock = clock.as_ref().map(adlc_base::clock::Manual::install);
        let _advance = clock.as_ref().map(|clock| {
            support::AdvanceEach::new(clock, started.clone(), std::time::Duration::from_secs(1))
        });
        let ran = measure_run::measure(
            &top,
            &base,
            &measure,
            Some(&Files::default()),
            &BTreeSet::new(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        drop(_advance);
        let Ran::Measured(measured) = ran else {
            panic!("{name}: the measurement did not start");
        };
        let reasons: Vec<&str> = measured
            .verdict
            .lines
            .iter()
            .map(|l| l.detail.as_str())
            .collect();
        assert_eq!(measured.verdict.outcome, expect, "{name}: {reasons:?}");
        if name.starts_with("a failing") {
            assert_eq!(measured.verdict.trials, 3, "{name}");
        }
        assert_eq!(measured.files.len(), files, "{name}");
        assert!(
            reasons.iter().any(|reason| reason.contains(part)),
            "{name}: {reasons:?}"
        );
    }
}

#[test]
fn a_change_that_matches_no_target_passes_before_any_command_runs() {
    let top = support::scratch("measure-run-none");
    write(&top, "tools/measure.sh", "exit 9\n");
    write(&top, "docs/a.txt", "one\n");
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    write(&top, "docs/a.txt", "two\n");
    support::commit(&top);
    let rules = json!({"thresholds": {"head": {"minPassRate": 100}}});
    let ran = measure_run::measure(
        &top,
        &base,
        &measure(rules, 60, &["src/**"]),
        None,
        &BTreeSet::new(),
    )
    .unwrap();
    assert!(
        matches!(ran, Ran::NothingToMeasure),
        "a change with no target must not run a command: {ran:?}"
    );
    assert_eq!(measure_run::NOTHING_TO_MEASURE, "nothing to measure");
}

#[test]
fn files_target_gives_each_changed_path_that_the_change_keeps() {
    let top = support::scratch("measure-files-target");
    for path in ["src/kept.ts", "src/gone.ts", "src/same.ts", "docs/a.md"] {
        write(&top, path, "one\n");
    }
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    write(&top, "src/kept.ts", "two\n");
    write(&top, "src/new.ts", "new\n");
    write(&top, "docs/a.md", "two\n");
    std::fs::remove_file(top.join("src/gone.ts")).unwrap();
    support::commit(&top);
    let head = support::git(&top, &["rev-parse", "HEAD"]);
    let changed = measure_run::changes_between(&top, &base, &head).unwrap();
    assert_eq!(
        changed.paths,
        ["docs/a.md", "src/gone.ts", "src/kept.ts", "src/new.ts"]
    );
    assert_eq!(changed.deleted, BTreeSet::from(["src/gone.ts".to_owned()]));
    let mut rules = measure(
        json!({"groupBy": ["k"], "thresholds": {"existing": {"maxDropPoints": 5}}}),
        60,
        &["src/**"],
    );
    // (the run entries of `src/**`, the targets)
    let rows: &[(&[&str], &[&str])] = &[
        (&["{files}"], &["src/kept.ts", "src/new.ts"]),
        (
            &["{files}", "area:a"],
            &["area:a", "src/kept.ts", "src/new.ts"],
        ),
        (&["area:a"], &["area:a"]),
    ];
    for (run, targets) in rows {
        rules.targets[0].run = run.iter().map(|item| (*item).to_owned()).collect();
        let got = measure_run::run_targets(&rules, &changed, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(&got, targets, "{run:?}");
    }
    // A change that only deletes a matched file adds no `{files}` target.
    rules.targets[0].run = vec!["{files}".into()];
    let only_deleted = measure_run::Changes {
        paths: vec!["src/gone.ts".into()],
        deleted: BTreeSet::from(["src/gone.ts".to_owned()]),
        ..Default::default()
    };
    assert!(
        measure_run::run_targets(&rules, &only_deleted, &BTreeSet::new(), &BTreeSet::new())
            .is_empty()
    );
}

#[test]
fn added_target_gives_each_path_that_the_change_adds() {
    let top = support::scratch("measure-added-target");
    let body = "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\n";
    for path in [
        "src/kept.ts",
        "src/old-name.ts",
        "src/moved.ts",
        "src/edited.ts",
    ] {
        write(&top, path, &format!("{path}\n{body}"));
    }
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    write(
        &top,
        "src/kept.ts",
        &format!("src/kept.ts\n{body}changed\n"),
    );
    write(&top, "src/new.ts", "new\n");
    // A pure rename adds nothing. A rename that also changed the file adds its new path.
    support::git(&top, &["mv", "src/old-name.ts", "src/pure.ts"]);
    support::git(&top, &["mv", "src/moved.ts", "src/changed-name.ts"]);
    write(
        &top,
        "src/changed-name.ts",
        &format!("src/moved.ts\n{body}one more line\n"),
    );
    write(&top, "docs/new.md", "new\n");
    support::commit(&top);
    let head = support::git(&top, &["rev-parse", "HEAD"]);
    let changed = measure_run::changes_between(&top, &base, &head).unwrap();
    assert_eq!(
        changed.added,
        BTreeSet::from([
            "docs/new.md".to_owned(),
            "src/changed-name.ts".to_owned(),
            "src/new.ts".to_owned()
        ])
    );
    let mut rules = measure(
        json!({"groupBy": ["k"], "thresholds": {"existing": {"maxDropPoints": 5}}}),
        60,
        &["src/**"],
    );
    rules.targets[0].run = vec!["{added}".into()];
    let got = measure_run::run_targets(&rules, &changed, &BTreeSet::new(), &BTreeSet::new());
    assert_eq!(got, ["src/changed-name.ts", "src/new.ts"]);
}

#[test]
fn a_command_runs_the_pack_files_of_the_run_base_and_the_rest_from_the_side() {
    let existing = json!({"groupBy": ["k"], "thresholds": {"existing": {"maxDropPoints": 5}}});
    // (name, command, pack folder the core knows, the pack is in the base, outcome, a part of the reasons)
    let rows = [
        (
            "an edited pack script does not change the measurement",
            "sh .adlc-packs/p/measure.sh",
            ".adlc-packs/p",
            true,
            Outcome::Pass,
            "",
        ),
        (
            "the same edit counts when the core does not know the pack folder",
            "sh .adlc-packs/p/measure.sh",
            "",
            true,
            Outcome::Fail,
            "",
        ),
        (
            "a script outside the pack folder runs from the side",
            "sh tools/measure.sh",
            ".adlc-packs/p",
            true,
            Outcome::Fail,
            "",
        ),
        (
            "a leading ./ names the same pack script",
            "sh ./.adlc-packs/p/measure.sh",
            ".adlc-packs/p",
            true,
            Outcome::Pass,
            "",
        ),
        (
            "a .. inside the path names the same pack script",
            "sh tools/../.adlc-packs/p/measure.sh",
            ".adlc-packs/p",
            true,
            Outcome::Pass,
            "",
        ),
        (
            "an absolute path into the checkout names the same pack script",
            "sh {top}/.adlc-packs/p/measure.sh",
            ".adlc-packs/p",
            true,
            Outcome::Pass,
            "",
        ),
        (
            "a path above the folder of its side is refused",
            "sh ../p/measure.sh",
            ".adlc-packs/p",
            true,
            Outcome::Inconclusive,
            "goes above the folder of its side",
        ),
        (
            "a pack folder that the base lacks is not run",
            "sh .adlc-packs/p/measure.sh",
            ".adlc-packs/p",
            false,
            Outcome::Inconclusive,
            "is not in the run base",
        ),
    ];
    for (name, command, pack_dir, in_base, expect, part) in rows {
        let top = support::scratch("measure-pack-files");
        write(&top, "tools/measure.sh", PASSING);
        write(&top, "src/a.txt", "one\n");
        if in_base {
            write(&top, ".adlc-packs/p/measure.sh", PASSING);
        }
        support::commit(&top);
        let base = support::git(&top, &["rev-parse", "HEAD"]);
        write(&top, "src/a.txt", "two\n");
        write(&top, "tools/measure.sh", FAILING);
        write(&top, ".adlc-packs/p/measure.sh", FAILING);
        support::commit(&top);
        let mut measure = measure(existing.clone(), 60, &["src/**"]);
        let top_shown = top.display().to_string().replace('\\', "/");
        measure.command = command.replace("{top}", &top_shown);
        measure.pack_dir = pack_dir.into();
        let ran = measure_run::measure(
            &top,
            &base,
            &measure,
            Some(&Files::default()),
            &BTreeSet::new(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let (outcome, reasons) = match ran {
            Ran::Measured(measured) => (
                measured.verdict.outcome,
                measured
                    .verdict
                    .lines
                    .iter()
                    .map(|line| line.detail.clone())
                    .collect::<Vec<_>>(),
            ),
            Ran::Inconclusive(reason) => (Outcome::Inconclusive, vec![reason]),
            Ran::NothingToMeasure => panic!("{name}: nothing to measure"),
        };
        assert_eq!(outcome, expect, "{name}: {reasons:?}");
        assert!(
            reasons.iter().any(|reason| reason.contains(part)),
            "{name}: {reasons:?}"
        );
    }
}

#[test]
fn a_command_that_edits_the_exported_pack_files_is_inconclusive() {
    let existing = json!({"groupBy": ["k"], "thresholds": {"existing": {"maxDropPoints": 5}}});
    // The script loosens its own copy after the first run. It still writes a passing result.
    let editing = format!("chmod u+w \"$0\"\necho '# loosened' >> \"$0\"\n{PASSING}");
    // (name, the script in the base, trials, a part of the reason or none when it measures)
    for (name, script, part) in [
        (
            "a script that edits its own export",
            editing.as_str(),
            Some("changed the exported pack files"),
        ),
        ("a script that leaves its export alone", PASSING, None),
    ] {
        let top = support::scratch("measure-pack-export");
        write(&top, "src/a.txt", "one\n");
        write(&top, ".adlc-packs/p/measure.sh", script);
        support::commit(&top);
        let base = support::git(&top, &["rev-parse", "HEAD"]);
        write(&top, "src/a.txt", "two\n");
        support::commit(&top);
        let mut measure = measure(existing.clone(), 60, &["src/**"]);
        measure.command = "sh .adlc-packs/p/measure.sh".into();
        measure.pack_dir = ".adlc-packs/p".into();
        let ran = measure_run::measure(
            &top,
            &base,
            &measure,
            Some(&Files::default()),
            &BTreeSet::new(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        match (ran, part) {
            (Ran::Inconclusive(reason), Some(part)) => {
                assert!(reason.contains(part), "{name}: {reason}");
            }
            (Ran::Measured(measured), None) => {
                assert_eq!(measured.verdict.outcome, Outcome::Pass, "{name}");
            }
            (_, _) => panic!("{name}: unexpected result"),
        }
    }
}

#[test]
fn the_planned_files_raise_the_targets_of_the_entries_that_they_match() {
    let mut rules = measure(
        json!({"groupBy": ["k"], "thresholds": {"existing": {"maxDropPoints": 5}}}),
        60,
        &["services/chat/**"],
    );
    rules.targets[0].run = vec!["batch:core".into()];
    rules.targets[0].exclude = vec!["services/chat/__snapshots__/**".into()];
    rules.targets.push(adlc_packs::external::TargetEntry {
        paths: vec!["services/editor/**".into()],
        run: vec!["{files}".into(), "area:editor".into()],
        ..Default::default()
    });
    // (the planned files, each target with the files that raise it)
    type Raised<'a> = &'a [(&'a str, &'a [&'a str])];
    let rows: &[(&[&str], Raised)] = &[
        (&["docs/readme.md"], &[]),
        (
            &["services/editor/a.ts", "services/editor/b.ts"],
            &[
                (
                    "area:editor",
                    &["services/editor/a.ts", "services/editor/b.ts"],
                ),
                ("services/editor/a.ts", &["services/editor/a.ts"]),
                ("services/editor/b.ts", &["services/editor/b.ts"]),
            ],
        ),
        (
            &["services/chat/send.ts"],
            &[("batch:core", &["services/chat/send.ts"])],
        ),
        // A planned file that an `exclude` glob matches raises none of the entry's targets.
        (&["services/chat/__snapshots__/prompt.snap"], &[]),
    ];
    for (planned, expected) in rows {
        let planned: BTreeSet<String> = planned.iter().map(|path| (*path).to_owned()).collect();
        let got = measure_run::planned_targets(&rules, &planned);
        let expected: std::collections::BTreeMap<String, BTreeSet<String>> = expected
            .iter()
            .map(|(target, files)| {
                (
                    (*target).to_owned(),
                    files.iter().map(|file| (*file).to_owned()).collect(),
                )
            })
            .collect();
        assert_eq!(got, expected, "{planned:?}");
    }
}
