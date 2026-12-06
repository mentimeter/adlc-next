//! Step scenarios for rechecking earlier kills after a review fix. A synthetic runner prints
//! vitest-shaped reports, so each scenario controls what the related run, the recheck baseline
//! and the recheck with a mutant report.
use super::*;
use crate::manifest::{RecheckForm, RelatedForm};

const RUNNER: &str = r#"
use std::{env, fs, io::Write, path::Path, process};
fn flag(name: &str) -> bool { Path::new(".git").join(name).exists() }
fn read(name: &str) -> String { fs::read_to_string(Path::new(".git").join(name)).unwrap_or_default() }
fn pass(files: &[&str]) -> ! {
    println!(" RUN  v3.2.4 /synthetic\n");
    for file in files { println!(" ✓ {file} (1 test) 0ms"); }
    let n = files.len();
    println!("\n Test Files  {n} passed ({n})\n      Tests  {n} passed ({n})");
    process::exit(0)
}
fn fail(file: &str, diagnostic: &str) -> ! {
    println!(" RUN  v3.2.4 /synthetic\n\n ❯ {file} (1 test | 1 failed) 0ms\n\n Failed Tests 1 \n\n FAIL  {file} > checks the fee\n{diagnostic}\n\n Test Files  1 failed (1)\n      Tests  1 failed (1)");
    process::exit(1)
}
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    // The red test of test-first fails until the build writes this marker.
    if !flag("green") { process::exit(1) }
    let mutated = fs::read(".git/source").is_ok_and(|source| source != fs::read("src/lib.rs").unwrap());
    let mut log = fs::OpenOptions::new().create(true).append(true).open(".git/calls").unwrap();
    writeln!(log, "{}{}", if mutated { "mutant " } else { "" }, args.join(" ")).unwrap();
    match args.first().map(String::as_str) {
        Some("run") if args.len() == 1 => process::exit(i32::from(mutated)),
        Some("related") => {
            let listed = read("related");
            let deleted = read("deleted");
            let files: Vec<&str> = listed.lines().filter(|f| !deleted.lines().any(|d| d == *f)).collect();
            let killer = read("related-kills");
            if mutated && !killer.trim().is_empty() { fail(killer.trim(), "AssertionError: unequal") }
            pass(&files)
        }
        Some("run") => {
            let file = args[1].as_str();
            if read("deleted").lines().any(|d| d == file) {
                println!("No test files found, exiting with code 1");
                process::exit(1)
            }
            if !mutated {
                if flag("recheck-baseline-fails") { process::exit(1) }
                if flag("recheck-baseline-two") { pass(&[file, "tests/other.test.ts"]) }
                if flag("recheck-baseline-empty") { println!("No test files found"); process::exit(0) }
                pass(&[file])
            }
            if flag("recheck-load") { fail(file, "Error: Failed to load url ./missing") }
            if flag("recheck-other") { fail("tests/other.test.ts", "AssertionError: unequal") }
            if flag("recheck-kills") { fail(file, "AssertionError: unequal") }
            pass(&[file])
        }
        _ => process::exit(2),
    }
}
"#;

const KILLER: &str = "tests/a.test.ts";

struct Recheck {
    scenario: Scenario,
    pack: manifest::Pack,
}

impl Recheck {
    /// A first full run in which the related run kills every mutant with `KILLER`.
    fn new(recheck: bool) -> Self {
        let scenario = Scenario::with_helper(
            true,
            Some(json!({"command": format!("./.git/helper{} run", std::env::consts::EXE_SUFFIX)})),
            Some(RUNNER),
        );
        let top = &scenario.scratch.path;
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        fs::write(
            top.join(".git/related"),
            format!("{KILLER}\ntests/b.test.ts\n"),
        )
        .unwrap();
        fs::write(top.join(".git/related-kills"), KILLER).unwrap();
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        pack.mutation.related = vec![RelatedForm {
            switch: None,
            ends_with: vec!["helper".into(), "run".into()],
            args: vec!["related".into(), "{file}".into(), "--isolate".into()],
            require_test: true,
            package: None,
            same_build: vec![],
            options: None,
            script_options: vec![],
            dependents: None,
            coverage: None,
            recheck: recheck.then(|| RecheckForm {
                args: vec!["run".into(), "{file}".into(), "--isolate".into()],
                project: Some(vec!["--project".into(), "{project}".into()]),
            }),
        }];
        let fixture = Self { scenario, pack };
        assert_eq!(fixture.check(), Verdict::Pass);
        let first = fixture.scenario.report();
        assert!(first["mutants"].as_array().unwrap().iter().all(|m| {
            m["outcome"] == "killed"
                && m["tests"] == "related"
                && m["killingFile"]["file"] == KILLER
        }));
        fixture
    }

    fn check(&self) -> Verdict {
        self.totals().err().unwrap_or(Verdict::Pass)
    }

    fn totals(&self) -> Result<Value, Verdict> {
        check_totals_with_packs(
            &self.scenario.ctx(),
            std::slice::from_ref(&self.pack),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        )
    }

    fn top(&self) -> &Path {
        &self.scenario.scratch.path
    }

    fn flag(&self, name: &str) {
        fs::write(self.top().join(".git").join(name), "yes").unwrap();
    }

    /// A review fix: `edit` changes the library, and the new tree becomes the build.
    fn fix(&self, edit: impl FnOnce(String) -> String) {
        let top = self.top();
        let source = fs::read_to_string(top.join("src/lib.rs")).unwrap();
        let fixed = edit(source.clone());
        assert_ne!(fixed, source);
        fs::write(top.join("src/lib.rs"), &fixed).unwrap();
        fs::write(top.join(".git/source"), &fixed).unwrap();
        changes::save_built(
            &self.scenario.state,
            &changes::snapshot(top, &self.scenario.state).unwrap(),
        )
        .unwrap();
        let _ = fs::remove_file(top.join(".git/calls"));
    }

    /// Adds a statement above the changed line, so that line moves down by one.
    fn shift(&self) {
        self.fix(|source| {
            source.replacen(
                "    if weight_kg > 30 {",
                "    let _fixed = weight_kg + 1;\n    if weight_kg > 30 {",
                1,
            )
        });
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.top().join(".git/calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn mutants(&self) -> Vec<Value> {
        self.scenario.report()["mutants"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn on_line(&self, text: &str) -> Vec<Value> {
        let source = fs::read_to_string(self.top().join("src/lib.rs")).unwrap();
        let line = source.lines().position(|l| l.contains(text)).unwrap() + 1;
        self.mutants()
            .into_iter()
            .filter(|m| m["line"] == line)
            .collect()
    }
}

fn recheck_run() -> String {
    format!("mutant run {KILLER} --isolate")
}

#[test]
fn a_one_line_fix_runs_its_mutants_in_full_and_rechecks_earlier_kills() {
    let fixture = Recheck::new(true);
    fixture.flag("recheck-kills");
    fixture.shift();
    let totals = fixture.totals().unwrap();
    let moved = fixture.on_line("return 9901;");
    let added = fixture.on_line("let _fixed");
    assert!(!moved.is_empty() && !added.is_empty());
    for mutant in &moved {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["tests"], "recheck", "{mutant}");
        assert_eq!(mutant["matched"], true, "{mutant}");
        assert_eq!(mutant["killingFile"]["file"], KILLER, "{mutant}");
        assert_eq!(
            mutant["command"],
            format!(
                "./.git/helper{} run {KILLER} --isolate",
                std::env::consts::EXE_SUFFIX
            )
        );
    }
    for mutant in &added {
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert!(mutant.get("matched").is_none(), "{mutant}");
        assert!(mutant.get("recheck").is_none(), "{mutant}");
    }
    assert_eq!(totals["rechecked"], moved.len());
    assert_eq!(totals["new"], added.len());
    assert_eq!(totals["selected"], moved.len() + added.len());
    let calls = fixture.calls();
    // One recheck baseline on the unmutated tree serves every rechecked mutant.
    assert_eq!(
        calls
            .iter()
            .filter(|c| *c == &format!("run {KILLER} --isolate"))
            .count(),
        1
    );
    assert_eq!(
        calls.iter().filter(|c| *c == &recheck_run()).count(),
        moved.len()
    );
    let result = fixture.scenario.report();
    assert!(crate::mutation::related::verified_kill(&result, &moved[0]));
}

#[test]
fn a_changed_line_never_takes_the_recheck() {
    let fixture = Recheck::new(true);
    fixture.flag("recheck-kills");
    fixture.fix(|source| source.replacen("return 9901;", "return 9902;", 1));
    assert_eq!(fixture.check(), Verdict::Pass);
    let totals = crate::mutation::totals(&fixture.scenario.state).unwrap();
    assert_eq!(totals["rechecked"], 0);
    assert_eq!(totals["new"], totals["selected"]);
    assert!(
        fixture
            .mutants()
            .iter()
            .all(|m| m["tests"] == "related" && m.get("recheck").is_none())
    );
    assert!(!fixture.calls().iter().any(|c| c.starts_with("run ")));
}

#[test]
fn a_caller_change_that_drops_the_killing_file_runs_in_full_and_reports_the_survivor() {
    let fixture = Recheck::new(true);
    fixture.flag("recheck-kills");
    // The related run no longer reaches the old killing file, and no other file kills.
    fs::write(fixture.top().join(".git/related"), "tests/b.test.ts\n").unwrap();
    fs::remove_file(fixture.top().join(".git/related-kills")).unwrap();
    fixture.shift();
    let Verdict::NotReady { message, .. } = fixture.check() else {
        panic!("a survivor must refuse the step");
    };
    assert!(message.contains("Surviving mutants"), "{message}");
    for mutant in fixture.on_line("return 9901;") {
        assert_eq!(mutant["outcome"], "survived", "{mutant}");
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert_eq!(mutant["recheck"]["file"], KILLER, "the plan stays saved");
    }
    assert!(
        !fixture
            .calls()
            .iter()
            .any(|c| c.contains("--isolate") && c.contains("run "))
    );
}

#[test]
fn a_killing_file_that_passes_with_the_mutant_runs_the_full_related_command() {
    for flag in [None, Some("recheck-load"), Some("recheck-other")] {
        let fixture = Recheck::new(true);
        if let Some(flag) = flag {
            fixture.flag(flag);
        }
        fixture.shift();
        assert_eq!(fixture.check(), Verdict::Pass, "{flag:?}");
        let moved = fixture.on_line("return 9901;");
        let calls = fixture.calls();
        for mutant in &moved {
            assert_eq!(mutant["outcome"], "killed", "{flag:?} {mutant}");
            assert_eq!(mutant["tests"], "related", "{flag:?} {mutant}");
            assert_eq!(mutant["timeoutMs"], 60_000, "{flag:?}: the full limit");
        }
        assert_eq!(
            calls.iter().filter(|c| *c == &recheck_run()).count(),
            moved.len(),
            "{flag:?}"
        );
        assert_eq!(
            crate::mutation::totals(&fixture.scenario.state).unwrap()["rechecked"],
            0
        );
    }
}

#[test]
fn a_recheck_baseline_that_cannot_vouch_runs_every_mutant_in_full() {
    for flag in [
        "recheck-baseline-fails",
        "recheck-baseline-two",
        "recheck-baseline-empty",
    ] {
        let fixture = Recheck::new(true);
        fixture.flag("recheck-kills");
        fixture.flag(flag);
        fixture.shift();
        assert_eq!(fixture.check(), Verdict::Pass, "{flag}");
        let result = fixture.scenario.report();
        let record = &result["recheckBaselines"][format!(
            "./.git/helper{} run {KILLER} --isolate",
            std::env::consts::EXE_SUFFIX
        )];
        assert_eq!(record["passed"], false, "{flag}: {result}");
        assert!(record.get("key").is_none(), "{flag}");
        assert!(
            result["mutants"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["tests"] == "related"),
            "{flag}"
        );
        assert!(!fixture.calls().contains(&recheck_run()), "{flag}");
    }
}

#[test]
fn without_a_recheck_form_every_mutant_runs_in_full() {
    let fixture = Recheck::new(false);
    fixture.flag("recheck-kills");
    fixture.shift();
    assert_eq!(fixture.check(), Verdict::Pass);
    assert!(fixture.mutants().iter().all(|m| m["tests"] == "related"));
    assert!(!fixture.calls().iter().any(|c| c.starts_with("run ")));
    // The match is still counted, so `new` stays the same as with a recheck form.
    let totals = crate::mutation::totals(&fixture.scenario.state).unwrap();
    assert_eq!(totals["new"], fixture.on_line("let _fixed").len());
}

#[test]
fn earlier_outcomes_other_than_a_recorded_kill_and_changed_inputs_force_full_runs() {
    for change in [
        "survived", "pending", "timeout", "unviable", "no file", "base", "command", "version",
        "assets", "schema",
    ] {
        let fixture = Recheck::new(true);
        fixture.flag("recheck-kills");
        let path = fixture.scenario.state.join("mutation/result.json");
        let mut saved = fixture.scenario.report();
        for mutant in saved["mutants"].as_array_mut().unwrap() {
            match change {
                "survived" | "pending" | "timeout" | "unviable" => {
                    mutant["outcome"] = json!(change)
                }
                "no file" => {
                    mutant.as_object_mut().unwrap().remove("killingFile");
                }
                _ => {}
            }
        }
        match change {
            "base" => saved["base"] = json!("0000000000000000000000000000000000000000"),
            "command" => saved["testCommand"] = json!("another-command"),
            "version" => saved["binaryVersion"] = json!("another-version"),
            "assets" => saved["packAssets"] = json!("different-assets"),
            "schema" => saved["schema"] = json!("adlc.mutation-result/0"),
            _ => {}
        }
        fs::write(&path, saved.to_string()).unwrap();
        fixture.shift();
        assert_eq!(fixture.check(), Verdict::Pass, "{change}");
        for mutant in fixture.on_line("return 9901;") {
            assert_eq!(mutant["outcome"], "killed", "{change}: {mutant}");
            assert_eq!(mutant["tests"], "related", "{change}: {mutant}");
        }
        assert!(!fixture.calls().contains(&recheck_run()), "{change}");
    }
}

#[test]
fn the_incremental_run_and_a_run_without_a_saved_result_give_the_same_outcomes() {
    let outcomes = |fresh: bool| {
        let fixture = Recheck::new(true);
        fixture.flag("recheck-kills");
        if fresh {
            fs::remove_file(fixture.scenario.state.join("mutation/result.json")).unwrap();
        }
        fixture.shift();
        assert_eq!(fixture.check(), Verdict::Pass);
        let totals = crate::mutation::totals(&fixture.scenario.state).unwrap();
        let outcomes = fixture
            .mutants()
            .iter()
            .map(|m| {
                (
                    m["id"].clone(),
                    m["outcome"].clone(),
                    m["killingFile"].clone(),
                )
            })
            .collect::<Vec<_>>();
        (outcomes, totals)
    };
    let (incremental, with_hints) = outcomes(false);
    let (full, fresh) = outcomes(true);
    assert_eq!(incremental, full);
    assert_eq!(with_hints["selected"], fresh["selected"]);
    assert_eq!(with_hints["skipped"], fresh["skipped"]);
    assert_eq!(fresh["rechecked"], 0);
    assert_eq!(fresh["new"], fresh["selected"]);
    assert!(with_hints["rechecked"].as_u64().unwrap() > 0);
}

#[test]
fn a_resumed_call_keeps_the_recheck_plan_and_its_counts() {
    let fixture = Recheck::new(true);
    fixture.flag("recheck-kills");
    fixture.shift();
    assert_eq!(fixture.check(), Verdict::Pass);
    let finished = fixture.scenario.report();
    let finished_totals = crate::mutation::totals(&fixture.scenario.state).unwrap();
    // A cut call leaves mutants pending under the same key; the next call finishes them.
    let mut cut = finished.clone();
    for mutant in cut["mutants"].as_array_mut().unwrap() {
        for field in ["command", "tests", "killingFile", "syntaxCheck"] {
            mutant.as_object_mut().unwrap().remove(field);
        }
        mutant["outcome"] = json!("pending");
    }
    fs::write(
        fixture.scenario.state.join("mutation/result.json"),
        cut.to_string(),
    )
    .unwrap();
    let _ = fs::remove_file(fixture.top().join(".git/calls"));
    assert!(matches!(fixture.check(), Verdict::Pass));
    let resumed = fixture.scenario.report();
    assert_eq!(resumed["key"], finished["key"]);
    // The saved recheck baseline still vouches, so it does not run again.
    assert!(!fixture.calls().contains(&format!("run {KILLER} --isolate")));
    for (before, after) in finished["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .zip(resumed["mutants"].as_array().unwrap())
    {
        for field in ["outcome", "tests", "matched", "recheck", "killingFile"] {
            assert_eq!(before.get(field), after.get(field), "{field}: {after}");
        }
    }
    let totals = crate::mutation::totals(&fixture.scenario.state).unwrap();
    assert_eq!(totals["rechecked"], finished_totals["rechecked"]);
    assert_eq!(totals["new"], finished_totals["new"]);
}

#[test]
fn a_recheck_kill_without_its_baseline_evidence_is_not_reused() {
    let fixture = Recheck::new(true);
    fixture.flag("recheck-kills");
    fixture.shift();
    assert_eq!(fixture.check(), Verdict::Pass);
    let mut saved = fixture.scenario.report();
    saved["recheckBaselines"] = json!({});
    fs::write(
        fixture.scenario.state.join("mutation/result.json"),
        saved.to_string(),
    )
    .unwrap();
    let _ = fs::remove_file(fixture.top().join(".git/calls"));
    // The forged result has kills that its own evidence cannot support, so they run again.
    assert_eq!(fixture.check(), Verdict::Pass);
    assert!(fixture.calls().contains(&format!("run {KILLER} --isolate")));
    let result = fixture.scenario.report();
    for mutant in fixture.on_line("return 9901;") {
        assert!(crate::mutation::related::verified_kill(&result, &mutant));
    }
}

#[test]
fn a_deleted_killing_file_runs_the_mutant_in_full() {
    let fixture = Recheck::new(true);
    fixture.flag("recheck-kills");
    // The fix deletes the old killing file; another related file now kills the mutant.
    fs::write(fixture.top().join(".git/deleted"), format!("{KILLER}\n")).unwrap();
    fs::write(fixture.top().join(".git/related-kills"), "tests/b.test.ts").unwrap();
    fixture.shift();
    assert_eq!(fixture.check(), Verdict::Pass);
    let result = fixture.scenario.report();
    for mutant in fixture.on_line("return 9901;") {
        assert_eq!(
            mutant["recheck"]["file"], KILLER,
            "the plan names the old file"
        );
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert_eq!(mutant["killingFile"]["file"], "tests/b.test.ts", "{mutant}");
    }
    // The related baseline no longer lists the file, so no recheck baseline or recheck runs.
    assert_eq!(result["recheckBaselines"], json!({}), "{result}");
    assert!(!fixture.calls().iter().any(|c| c.contains(KILLER)));
    assert_eq!(
        crate::mutation::totals(&fixture.scenario.state).unwrap()["rechecked"],
        0
    );
}
