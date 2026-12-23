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
            if mutated && !killer.trim().is_empty() {
                if flag("related-two-failures") {
                    println!(" RUN  v3.2.4 /synthetic\n\n Failed Tests 2\n\n FAIL  {} > first\nAssertionError: unequal\n FAIL  tests/b.test.ts > second\nAssertionError: unequal\n\n Test Files  2 failed (2)\n      Tests  2 failed (2)", killer.trim());
                    process::exit(1)
                }
                fail(killer.trim(), "AssertionError: unequal")
            }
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
        Self::with_two_failures(recheck, false)
    }

    fn with_two_failures(recheck: bool, two_failures: bool) -> Self {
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
        if two_failures {
            fs::write(top.join(".git/related-two-failures"), "yes").unwrap();
        }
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
    let fixture = Recheck::with_two_failures(true, true);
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
        "survived", "pending", "timeout", "unviable", "no file", "base", "schema",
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

/// A synthetic test runner with libtest lines. Its part `one` runs `fees::alpha`, its part
/// `two` runs `fees::doubles`, and a run without a part runs both. `fees::doubles` fails for
/// every mutant, unless `.git/killer-passes` exists and the test runs alone. Each run of a
/// part sleeps for the milliseconds in `.git/full-ms`, and a run of one test alone for those
/// in `.git/alone-ms`, so the scenario can measure the time of a call.
const LIBTEST_RUNNER: &str = r#"
use std::{env, fs, io::Write, path::Path, process, thread, time::Duration};
fn flag(name: &str) -> bool { Path::new(".git").join(name).exists() }
fn ms(name: &str) -> u64 { fs::read_to_string(Path::new(".git").join(name)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0) }
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if !flag("green") { process::exit(1) }
    let mutated = fs::read(".git/source").is_ok_and(|source| source != fs::read("src/lib.rs").unwrap());
    let mut log = fs::OpenOptions::new().create(true).append(true).open(".git/calls").unwrap();
    writeln!(log, "{}{}", if mutated { "mutant " } else { "" }, args.join(" ")).unwrap();
    if args.iter().any(|word| word == "--exact") {
        thread::sleep(Duration::from_millis(ms("alone-ms")));
        let name = args.last().unwrap();
        println!("running 1 test");
        if mutated && name == "fees::doubles" && !flag("killer-passes") {
            println!("test {name} ... FAILED");
            println!("test result: FAILED. 0 passed; 1 failed;");
            process::exit(101)
        }
        println!("test {name} ... ok");
        println!("test result: ok. 1 passed; 0 failed;");
        process::exit(0)
    }
    thread::sleep(Duration::from_millis(ms("full-ms")));
    let part = args.get(1).map(String::as_str);
    if part != Some("two") { println!("test fees::alpha ... ok"); }
    if part != Some("one") {
        if mutated {
            println!("test fees::doubles ... FAILED");
            println!("test result: FAILED. 0 passed; 1 failed;");
            process::exit(101)
        }
        println!("test fees::doubles ... ok");
    }
    println!("test result: ok. 2 passed; 0 failed;");
}
"#;

/// A change with many mutants on new lines.
const MANY: (&str, &str) = (
    "return 9900;",
    "let a = weight_kg + 1;\n        let b = a * 2 - 3;\n        let c = b / 4 + a % 5;\n        if a > b && c < 9 || a == 7 {\n            return 9901 + c;\n        }\n        return 9900 + a - b + c * 6;",
);

struct Libtest {
    scenario: Scenario,
    pack: manifest::Pack,
}

impl Libtest {
    fn new() -> Self {
        let scenario = Scenario::with_lib_change(
            true,
            Some(json!({"command": format!("./.git/helper{} run", std::env::consts::EXE_SUFFIX)})),
            Some(LIBTEST_RUNNER),
            None,
            Some(MANY),
        );
        let top = &scenario.scratch.path;
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        // A test file of this run that the review fix edits later.
        fs::write(top.join("tests/fees.rs"), "// Fee tests.\n").unwrap();
        changes::save_built(
            &scenario.state,
            &changes::snapshot(top, &scenario.state).unwrap(),
        )
        .unwrap();
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        Self { scenario, pack }
    }

    fn top(&self) -> &Path {
        &self.scenario.scratch.path
    }

    fn check(&self) -> Verdict {
        check_with_packs(
            &self.scenario.ctx(),
            std::slice::from_ref(&self.pack),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        )
    }

    fn set(&self, name: &str, value: &str) {
        fs::write(self.top().join(".git").join(name), value).unwrap();
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.top().join(".git/calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// A review fix that adds one line to the test file of this run.
    fn edit_test(&self) {
        let top = self.top();
        let path = top.join("tests/fees.rs");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{text}// One more line.\n")).unwrap();
        changes::save_built(
            &self.scenario.state,
            &changes::snapshot(top, &self.scenario.state).unwrap(),
        )
        .unwrap();
        let _ = fs::remove_file(top.join(".git/calls"));
    }
}

/// The scenario of a review fix that edits one line of a test file, with each earlier kill
/// by a named test. Each row: the case, what changes before the second round, and how the
/// mutants of the second round are decided.
#[test]
fn after_a_test_edit_each_earlier_kill_runs_only_its_killing_test() {
    let helper = format!("./.git/helper{} run", std::env::consts::EXE_SUFFIX);
    let alone = format!("{helper} -- --exact fees::doubles");
    type Row<'a> = (&'a str, fn(&Libtest), &'a str);
    let rows: [Row; 4] = [
        ("the killing test still fails alone", |_| {}, "recheck"),
        (
            "the killing test passes alone now",
            |fixture| fixture.set("killer-passes", "yes"),
            "selected",
        ),
        (
            "an earlier timeout with a known killing test",
            |fixture| {
                let path = fixture.scenario.state.join("mutation/result.json");
                let mut saved = fixture.scenario.report();
                for mutant in saved["mutants"].as_array_mut().unwrap() {
                    mutant["outcome"] = json!("timeout");
                }
                fs::write(path, saved.to_string()).unwrap();
            },
            "recheck",
        ),
        (
            "an earlier timeout whose killing test passes alone now",
            |fixture| {
                let path = fixture.scenario.state.join("mutation/result.json");
                let mut saved = fixture.scenario.report();
                for mutant in saved["mutants"].as_array_mut().unwrap() {
                    mutant["outcome"] = json!("timeout");
                }
                fs::write(path, saved.to_string()).unwrap();
                fixture.set("killer-passes", "yes");
            },
            "selected",
        ),
    ];
    for (case, change, decided) in rows {
        let fixture = Libtest::new();
        assert_eq!(fixture.check(), Verdict::Pass, "{case}");
        let first = fixture.scenario.report();
        let mutants = first["mutants"].as_array().unwrap();
        for mutant in mutants {
            assert_eq!(mutant["outcome"], "killed", "{case}: {mutant}");
            // The runner's report names the killing test and the command that ran it.
            assert_eq!(
                mutant["killingTest"],
                json!({"name": "fees::doubles", "command": helper}),
                "{case}: {mutant}"
            );
        }
        fixture.edit_test();
        change(&fixture);
        assert_eq!(fixture.check(), Verdict::Pass, "{case}");
        let second = fixture.scenario.report();
        // A Rust test file is not named like a test, so no kill carries over after its edit.
        assert!(second["carry"].get("edited").is_none(), "{case}");
        let calls = fixture.calls();
        for mutant in second["mutants"].as_array().unwrap() {
            assert_eq!(mutant["outcome"], "killed", "{case}: {mutant}");
            assert_eq!(mutant["matched"], true, "{case}: {mutant}");
            assert!(mutant.get("carried").is_none(), "{case}: {mutant}");
            assert_eq!(mutant["tests"], decided, "{case}: {mutant}");
            if decided == "recheck" {
                assert_eq!(mutant["command"], alone.as_str(), "{case}: {mutant}");
            }
        }
        // One recheck baseline of the test alone on the unmutated tree serves every mutant.
        let alone_call = "run -- --exact fees::doubles".to_owned();
        assert_eq!(
            calls.iter().filter(|call| **call == alone_call).count(),
            1,
            "{case}: {calls:?}"
        );
        let full_mutant_runs = calls.iter().filter(|call| *call == "mutant run").count();
        if decided == "recheck" {
            assert_eq!(full_mutant_runs, 0, "{case}: {calls:?}");
        } else {
            // The full command stops at the failed line, and the test passes alone, so the
            // full command runs again without the stop.
            assert_eq!(full_mutant_runs, 2 * mutants.len(), "{case}: {calls:?}");
        }
        let totals = crate::mutation::totals(&fixture.scenario.state).unwrap();
        assert_eq!(
            totals["rechecked"],
            if decided == "recheck" {
                mutants.len()
            } else {
                0
            },
            "{case}"
        );
    }
}

/// The measurement of the issue: 30 or more mutants, each killed before, and a one-line edit
/// of a test file. Without the killing tests, the round after the edit runs every mutant in
/// full. With them, it runs none in full. The times are printed for the record.
#[test]
fn a_one_line_test_edit_reruns_no_mutant_in_full_and_takes_less_time() {
    let mut times = Vec::new();
    for with_tests in [false, true] {
        let fixture = Libtest::new();
        assert_eq!(fixture.check(), Verdict::Pass);
        let count = fixture.scenario.report()["mutants"]
            .as_array()
            .unwrap()
            .len();
        assert!(count >= 30, "{count} mutants");
        if !with_tests {
            // The result of a core that kept no killing test.
            let path = fixture.scenario.state.join("mutation/result.json");
            let mut saved = fixture.scenario.report();
            for mutant in saved["mutants"].as_array_mut().unwrap() {
                mutant.as_object_mut().unwrap().remove("killingTest");
            }
            fs::write(path, saved.to_string()).unwrap();
        }
        fixture.set("full-ms", "300");
        fixture.set("alone-ms", "50");
        fixture.edit_test();
        let started = Instant::now();
        assert_eq!(fixture.check(), Verdict::Pass);
        let took = started.elapsed();
        let calls = fixture.calls();
        let full = calls.iter().filter(|call| *call == "mutant run").count();
        assert_eq!(full, if with_tests { 0 } else { count }, "{calls:?}");
        eprintln!(
            "round after a one-line test edit, {count} mutants, killing tests kept: {with_tests}: {} ms, {full} mutants in full",
            took.as_millis()
        );
        times.push(took);
    }
    assert!(times[1] < times[0], "{times:?}");
}

/// A kept related selection that is a chain of two commands: the kill in its second command
/// saves the killing test with that command, which can run it alone.
#[test]
fn a_kept_chain_saves_the_killing_test_with_its_own_command() {
    let fixture = Libtest::new();
    let top = fixture.top().to_path_buf();
    let helper = format!("./.git/helper{} run", std::env::consts::EXE_SUFFIX);
    fs::write(
        top.join(".adlc/config.json"),
        json!({"test":{"command":helper,"selection":"related"}}).to_string(),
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
        commands: ["one", "two"]
            .iter()
            .map(|part| crate::related_plan::PlannedCommand {
                command: format!("{helper} {part}"),
                reason: "Covers the changed rule".into(),
                tests: ["tests/new.rs", "tests/fees.rs"]
                    .iter()
                    .map(|path| crate::related_plan::PlannedTest {
                        path: (*path).into(),
                        name: None,
                    })
                    .collect(),
            })
            .collect(),
        uncertainty: None,
    };
    assert_eq!(
        crate::steps::build_selected(&fixture.scenario.ctx(), &plan),
        Verdict::Pass
    );
    let _ = fs::remove_file(top.join(".git/calls"));
    assert_eq!(fixture.check(), Verdict::Pass);
    let result = fixture.scenario.report();
    assert!(result["selection"].is_object(), "{result}");
    let calls = fixture.calls();
    for mutant in result["mutants"].as_array().unwrap() {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(
            mutant["killingTest"],
            json!({"name": "fees::doubles", "command": format!("{helper} two")}),
            "{mutant}"
        );
        // The chain stopped at the failed line in its second command, and the test ran alone
        // with that command.
        assert_eq!(
            mutant["stoppedAt"], "test fees::doubles ... FAILED",
            "{mutant}"
        );
    }
    assert!(
        calls
            .iter()
            .any(|call| call == "mutant run two -- --exact fees::doubles"),
        "{calls:?}"
    );
}

/// With `test.selection: "related"`, a kept command that the build form of the related form
/// made gives each file that it names the related command of that form, which stops at the
/// first failed test. Another kept command runs as it is (contract, "Mutation: related
/// tests", "A kept command of a build form").
#[test]
fn a_kept_command_of_a_build_form_runs_the_related_command_of_each_file_it_names() {
    // Each row: the words of the kept command after the runner, and whether the mutants of
    // `src/lib.rs` run its related command.
    let rows = [
        ("related src/lib.rs src/other.rs --all", true),
        ("related src/other.rs --all", false),
    ];
    for (words, mapped) in rows {
        let helper = format!("./.git/helper{}", std::env::consts::EXE_SUFFIX);
        let configured = format!("{helper} run");
        let scenario =
            Scenario::with_helper(true, Some(json!({"command": configured})), Some(RUNNER));
        let top = scenario.scratch.path.clone();
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        fs::write(top.join(".git/related"), format!("{KILLER}\n")).unwrap();
        fs::write(top.join(".git/related-kills"), KILLER).unwrap();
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
        changes::record_base(&top, &scenario.state).unwrap();
        let kept = format!("{helper} {words}");
        let plan = crate::related_plan::Plan {
            tree: adlc_evidence::subject(&top, "HEAD", None).unwrap().git_tree,
            commands: vec![crate::related_plan::PlannedCommand {
                command: kept.clone(),
                reason: "changed files and the tests that the runner relates to them".into(),
                tests: vec![crate::related_plan::PlannedTest {
                    path: "tests/new.rs".into(),
                    name: None,
                }],
            }],
            uncertainty: None,
        };
        assert_eq!(
            crate::steps::build_selected(&scenario.ctx(), &plan),
            Verdict::Pass,
            "{words}"
        );
        let _ = fs::remove_file(top.join(".git/calls"));
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        pack.mutation.related = vec![RelatedForm {
            leave_out: None,
            build: Some(manifest::RelatedBuild {
                args: vec!["related".into(), "{files}".into(), "--all".into()],
                build_files: vec![],
                leave_out: false,
            }),
            switch: None,
            ends_with: vec!["helper".into(), "run".into()],
            args: vec!["related".into(), "{file}".into(), "--bail".into()],
            require_test: true,
            package: None,
            same_build: vec![],
            options: None,
            script_options: vec![],
            dependents: None,
            coverage: None,
            recheck: None,
        }];
        let verdict = check_totals_with_packs(
            &scenario.ctx(),
            std::slice::from_ref(&pack),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        )
        .err()
        .unwrap_or(Verdict::Pass);
        assert_eq!(verdict, Verdict::Pass, "{words}");
        let calls = fs::read_to_string(top.join(".git/calls")).unwrap_or_default();
        let mutant_calls: Vec<&str> = calls
            .lines()
            .filter_map(|line| line.strip_prefix("mutant "))
            .collect();
        assert!(!mutant_calls.is_empty(), "{words}: {calls}");
        let expected = if mapped {
            "related src/lib.rs --bail"
        } else {
            words
        };
        assert!(
            mutant_calls.iter().all(|call| *call == expected),
            "{words}: {calls}"
        );
        let report = scenario.report();
        let killed = report["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] == "killed");
        assert!(killed, "{words}: {report}");
    }
}
