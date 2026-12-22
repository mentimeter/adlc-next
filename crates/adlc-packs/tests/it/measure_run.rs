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
            run: vec!["area:a".into()],
            judge: None,
        }],
        timeout_seconds,
        report: None,
        gate: adlc_packs::external::Gate::Advisory,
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
            "sleep 5\n",
            measure(existing.clone(), 1, &["src/**"]),
            Outcome::Inconclusive,
            0,
            "did not finish within 1 seconds",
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
        let script = script.replace("$PASSING", PASSING);
        write(&top, "tools/measure.sh", &script);
        write(&top, "src/a.txt", "one\n");
        support::commit(&top);
        let base = support::git(&top, &["rev-parse", "HEAD"]);
        write(&top, "src/a.txt", "two\n");
        support::commit(&top);
        let ran = measure_run::measure(
            &top,
            &base,
            &measure,
            Some(&Files::default()),
            &BTreeSet::new(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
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
