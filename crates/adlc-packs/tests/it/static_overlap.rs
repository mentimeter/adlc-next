//! Build runs the shipped static commands beside its tests, and `static-checks` reuses
//! only their passes on the same files and config (contract §11.1, "Static checks beside
//! build's tests"). A synthetic `tsc` counts its runs in a file outside the checkout.
use crate::support;
use adlc_packs::{
    static_overlap,
    steps::{self, Ctx, Verdict},
    trace,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use support::{TypeScriptScenario as Scenario, refusal};

const TYPECHECK_LOG: &str = "output/static-checks/typescript-typecheck.log";

/// Write a synthetic `tsc` at the shipped command's path. It appends the folder that it
/// runs in, as one line, to `runs` each time it starts, and fails with a located error while `fail` exists.
/// While `tsc-slow` exists next to them, it waits a minute first. While `tsc-writes`
/// exists, it writes `written.txt` in the checkout.
fn synthetic_tsc(s: &Scenario) -> (PathBuf, PathBuf) {
    let runs = s.state.join("tsc-runs");
    let fail = s.state.join("tsc-fail");
    let slow = s.state.join("tsc-slow");
    let writes = s.state.join("tsc-writes");
    let script = format!(
        "const fs = require('fs');\n\
         fs.appendFileSync({runs}, process.cwd() + '\\n');\n\
         if (fs.existsSync({slow})) {{ fs.writeFileSync({slow} + '.started', 'yes'); Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 60000); }}\n\
         if (fs.existsSync({writes})) {{ fs.writeFileSync('written.txt', 'synthetic output\\n'); }}\n\
         console.log('synthetic tsc ran');\n\
         if (fs.existsSync({fail})) {{\n\
         \x20 console.log('src/shipping.ts(1,1): error TS2322: Synthetic type error.');\n\
         \x20 process.exit(2);\n\
         }}\n",
        runs = serde_json::to_string(&runs).unwrap(),
        fail = serde_json::to_string(&fail).unwrap(),
        slow = serde_json::to_string(&slow).unwrap(),
        writes = serde_json::to_string(&writes).unwrap(),
    );
    let tsc = s.top.join("node_modules/typescript/bin/tsc");
    std::fs::create_dir_all(tsc.parent().unwrap()).unwrap();
    std::fs::write(tsc, script).unwrap();
    (runs, fail)
}

fn runs(file: &Path) -> usize {
    std::fs::read_to_string(file).map_or(0, |text| text.lines().count())
}

/// The runs in the folder `dir`.
fn runs_in(file: &Path, dir: &Path) -> usize {
    let dir = dir.canonicalize().unwrap();
    std::fs::read_to_string(file).map_or(0, |text| {
        text.lines()
            .filter(|line| Path::new(line).canonicalize().ok().as_deref() == Some(dir.as_path()))
            .count()
    })
}

fn head_tree(top: &Path) -> String {
    support::git(top, &["rev-parse", "HEAD^{tree}"])
        .trim()
        .to_owned()
}

/// The context of a `static-checks` call after a passing build of this tree, so the
/// step does not run build again.
fn after_build(s: &Scenario) -> Ctx<'_> {
    let mut ctx = s.ctx();
    ctx.built_tree = Some(head_tree(&s.top));
    ctx
}

fn scenario(label: &str, overrides: serde_json::Value) -> Option<(Scenario, PathBuf, PathBuf)> {
    if !support::needs_node(label, false) {
        return None;
    }
    let s = Scenario::new(label, false, "node --test test/passing.test.ts", overrides);
    let (runs, fail) = synthetic_tsc(&s);
    s.change_source("\nexport const count: number = 1;\n");
    Some((s, runs, fail))
}

#[test]
fn tree_label_is_stable_and_changes_with_content_base_and_config() {
    let top = support::scratch("tree-label");
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"test":{"command":"true"}}"#,
    )
    .unwrap();
    std::fs::write(top.join("a.txt"), "one\n").unwrap();
    support::commit(&top);
    let run = adlc_conformance::fixture::Scratch::temp("tree-label-run");
    let head = support::git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(run.join("base"), &head).unwrap();
    let label = || static_overlap::tree_label(&top, &run).unwrap();
    let first = label();
    assert!(
        first.len() == 12 && first.chars().all(|c| c.is_ascii_hexdigit()),
        "{first}"
    );
    assert_eq!(first, label(), "the same inputs give the same label");

    std::fs::write(top.join("a.txt"), "two\n").unwrap();
    let content = label();
    assert_ne!(content, first, "changed file content changes the label");

    std::fs::write(
        top.join(".adlc/config.json"),
        r#"{"test":{"command":"false"}}"#,
    )
    .unwrap();
    let config = label();
    assert_ne!(config, content, "changed config changes the label");
    assert_ne!(config, first);

    support::commit(&top);
    let next = support::git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(run.join("base"), &next).unwrap();
    let base = label();
    assert_ne!(base, config, "changed base changes the label");
    assert_ne!(base, first);
}

#[test]
fn build_runs_the_shipped_static_check_and_static_checks_reuses_its_pass() {
    let Some((s, runs_file, _)) = scenario("overlap-reuse", json!({})) else {
        return;
    };
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let (verdict, recorded) = trace::recording(|| steps::build(&s.ctx()));
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(runs(&runs_file), 1, "build runs the static check once");
    assert!(
        recorded
            .commands
            .iter()
            .any(|c| c["kind"] == "static" && c["id"] == "typescript-typecheck"),
        "the build line records the static command: {:?}",
        recorded.commands
    );
    let tree = static_overlap::tree_label(&s.top, &s.state).unwrap();
    assert!(
        recorded
            .commands
            .iter()
            .all(|command| command["tree"] == tree.as_str()),
        "every build command carries the tree label: {:?}",
        recorded.commands
    );
    let log = std::fs::read_to_string(s.state.join(TYPECHECK_LOG)).unwrap();
    assert!(log.contains("synthetic tsc ran"), "{log}");

    let (verdict, recorded) = trace::recording(|| steps::static_checks(&after_build(&s)));
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(runs(&runs_file), 1, "static-checks reuses the pass");
    assert!(
        !recorded
            .commands
            .iter()
            .any(|c| c["id"] == "typescript-typecheck"),
        "{:?}",
        recorded.commands
    );
    let reused = static_overlap::reused(&s.state, "static-checks")
        .unwrap()
        .unwrap();
    assert_eq!(reused["schema"], "adlc.static-overlap/2");
    assert_eq!(reused["step"], "build");
    assert_eq!(reused["tree"], head_tree(&s.top));
    assert_eq!(reused["checks"][0]["check"], "typescript/typecheck");
    assert_eq!(
        reused["checks"][0]["command"],
        "node node_modules/typescript/bin/tsc --noEmit"
    );
    assert!(reused["checks"][0]["ms"].is_u64(), "{reused}");
    assert_eq!(reused["checks"].as_array().unwrap().len(), 1);
}

#[test]
fn a_static_check_that_failed_beside_build_runs_again_and_refuses() {
    let Some((s, runs_file, fail)) = scenario("overlap-fail", json!({})) else {
        return;
    };
    std::fs::write(&fail, "").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(
        steps::build(&s.ctx()),
        Verdict::Pass,
        "a static failure is not a build failure"
    );
    assert_eq!(runs(&runs_file), 1);
    refusal(
        steps::static_checks(&after_build(&s)),
        "typescript/typecheck",
    );
    assert_eq!(
        runs_in(&runs_file, &s.top),
        2,
        "static-checks runs the failed check again"
    );
    // The failed check runs once more on the run base (contract §6, "Static checks that
    // failed on the base"), outside the checkout.
    assert_eq!(
        runs(&runs_file),
        3,
        "the failed check runs once on the base"
    );
    assert!(
        static_overlap::reused(&s.state, "static-checks")
            .unwrap()
            .is_none()
    );
}

#[test]
fn changed_files_after_build_run_the_static_check_again() {
    let Some((s, runs_file, _)) = scenario("overlap-moved", json!({})) else {
        return;
    };
    s.built();
    assert_eq!(runs(&runs_file), 1);
    s.change_source("\nexport const count: number = 2;\n");
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(runs(&runs_file), 2, "other files reuse nothing");
    assert!(
        static_overlap::reused(&s.state, "static-checks")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_static_check_that_writes_a_file_beside_build_keeps_no_pass() {
    let Some((s, runs_file, _)) = scenario("overlap-writes", json!({})) else {
        return;
    };
    std::fs::write(s.state.join("tsc-writes"), "").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    refusal(steps::build(&s.ctx()), "changed the code while it ran");
    assert_eq!(runs(&runs_file), 1, "build runs the static check once");
    assert!(
        !s.state.join("static-overlap.json").exists(),
        "a changed tree keeps no pass"
    );
    // Without the write, the next build keeps the pass for static-checks.
    std::fs::remove_file(s.state.join("tsc-writes")).unwrap();
    std::fs::remove_file(s.top.join("written.txt")).unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(runs(&runs_file), 2);
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(runs(&runs_file), 2, "static-checks reuses the pass");
}

#[test]
fn the_static_check_runs_while_build_checks_run() {
    let Some((s, runs_file, _)) = scenario("overlap-concurrent", json!({})) else {
        return;
    };
    // This done-when check passes only when the static check starts before it ends.
    std::fs::write(
        s.top.join("wait.cjs"),
        format!(
            "const fs = require('fs');\n\
             const end = Date.now() + 60000;\n\
             (function poll() {{\n\
             \x20 if (fs.existsSync({runs})) process.exit(0);\n\
             \x20 if (Date.now() > end) {{ console.error('no static check ran beside build'); process.exit(1); }}\n\
             \x20 setTimeout(poll, 20);\n\
             }})();\n",
            runs = serde_json::to_string(&runs_file).unwrap(),
        ),
    )
    .unwrap();
    s.spec("node wait.cjs", "node --test test/strong.test.ts");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(runs(&runs_file), 1);
}

#[test]
fn a_rebuild_inside_static_checks_runs_no_static_check_beside_it() {
    let Some((s, runs_file, _)) = scenario("overlap-rebuild", json!({})) else {
        return;
    };
    s.built();
    assert_eq!(runs(&runs_file), 1);
    // No built tree: static-checks runs build's checks first, then reuses the pass of the
    // earlier build on the same tree.
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    assert_eq!(runs(&runs_file), 1);
    let reused = static_overlap::reused(&s.state, "static-checks")
        .unwrap()
        .unwrap();
    assert_eq!(reused["step"], "build");
    assert_eq!(reused["checks"][0]["check"], "typescript/typecheck");
}

#[cfg(unix)]
#[test]
fn a_test_first_pass_carries_to_build_and_static_checks_on_the_same_tree() {
    if !support::needs_node(
        "static_overlap::a_test_first_pass_carries_to_build_and_static_checks_on_the_same_tree",
        false,
    ) {
        return;
    }
    let s = Scenario::new("overlap-test-first", true, "node check.cjs", json!({}));
    let (runs_file, _fail) = synthetic_tsc(&s);
    std::fs::write(
        s.top.join("check.cjs"),
        "if (require('fs').existsSync('.git/red')) process.exit(1);\n",
    )
    .unwrap();
    std::fs::write(s.top.join(".git/red"), "").unwrap();
    let test = s.top.join("test/failing.test.ts");
    let text = std::fs::read_to_string(&test).unwrap();
    std::fs::write(&test, format!("{text}\n// Changed test.\n")).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(runs(&runs_file), 1, "test-first runs typecheck once");
    std::fs::remove_file(s.top.join(".git/red")).unwrap();
    // The tree did not change: build reuses the test-first pass.
    s.spec(
        "node --test test/passing.test.ts",
        "node --test test/strong.test.ts",
    );
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(runs(&runs_file), 1, "build reuses the test-first pass");
    let built = static_overlap::reused(&s.state, "build").unwrap().unwrap();
    assert_eq!(built["step"], "test-first");
    assert_eq!(built["checks"][0]["check"], "typescript/typecheck");
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(runs(&runs_file), 1, "static-checks reuses the pass");
    let reused = static_overlap::reused(&s.state, "static-checks")
        .unwrap()
        .unwrap();
    assert_eq!(reused["schema"], "adlc.static-overlap/2");
    assert_eq!(reused["step"], "test-first");
    let pass: serde_json::Value =
        serde_json::from_slice(&std::fs::read(s.state.join("static-overlap.json")).unwrap())
            .unwrap();
    assert_eq!(pass["schema"], "adlc.static-overlap/2");
    let entry = pass["passes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pass| pass["step"] == "test-first")
        .unwrap();
    assert_eq!(entry["files"], json!([]));
    assert_eq!(entry["cwd"], ".");
    assert_eq!(entry["check"], "typescript/typecheck");
    assert_eq!(
        entry["command"],
        "node node_modules/typescript/bin/tsc --noEmit"
    );
    assert!(
        entry["key"].is_string() && entry["base"].is_string(),
        "{pass}"
    );
    assert!(
        entry["snapshot"].is_string() && entry["configDigest"].is_string(),
        "{pass}"
    );
    assert!(
        entry["binaryVersion"].is_string() && entry["ms"].is_u64(),
        "{pass}"
    );
}

#[test]
fn a_config_change_runs_the_static_check_again() {
    let Some((s, runs_file, _)) = scenario("overlap-config", json!({})) else {
        return;
    };
    s.built();
    assert_eq!(runs(&runs_file), 1);
    let config = s.top.join(".adlc/config.json");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{text}\n")).unwrap();
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(runs(&runs_file), 2, "a changed config reuses nothing");
    assert!(
        static_overlap::reused(&s.state, "static-checks")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_replaced_static_check_waits_for_static_checks() {
    let Some((s, runs_file, _)) = scenario(
        "overlap-replaced",
        json!({"typescript/typecheck":"node node_modules/typescript/bin/tsc --noEmit"}),
    ) else {
        return;
    };
    s.built();
    assert_eq!(
        runs(&runs_file),
        0,
        "a replacement may write, so build does not run it"
    );
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(runs(&runs_file), 1);
    assert!(
        static_overlap::reused(&s.state, "static-checks")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_beside_tests_check_covered_by_a_repository_check_is_skipped() {
    if !support::needs_node(
        "static_overlap::a_beside_tests_check_covered_by_a_repository_check_is_skipped",
        false,
    ) {
        return;
    }
    let s = Scenario::new(
        "overlap-covered-beside",
        false,
        "node --test test/passing.test.ts",
        json!({}),
    );
    let (runs_file, _fail) = synthetic_tsc(&s);
    let config_path = s.top.join(".adlc/config.json");
    let mut config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["repositoryChecks"] = json!([{
        "name": "typecheck",
        "command": "node node_modules/typescript/bin/tsc --noEmit",
        "paths": ["**/*.ts"],
        "covers": ["typescript/typecheck"]
    }]);
    std::fs::write(&config_path, config.to_string()).unwrap();
    support::commit_config(&s.top);
    s.change_source("\nexport const count: number = 1;\n");
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    assert_eq!(
        runs(&runs_file),
        0,
        "the repository check covers the beside-tests check at build"
    );
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(
        runs(&runs_file),
        1,
        "the covering repository check runs once at static-checks"
    );
}

#[test]
fn a_static_check_that_timed_out_beside_build_is_not_kept() {
    if !support::needs_node(
        "static_overlap::a_static_check_that_timed_out_beside_build_is_not_kept",
        false,
    ) {
        return;
    }
    let s = Scenario::new("overlap-timeout", false, "./.git/step-check", json!({}));
    let (runs_file, _) = synthetic_tsc(&s);
    s.change_source("\nexport const count: number = 1;\n");
    let helper = s.top.join(".git/step-check");
    crate::evidence_repo::write_executable(&helper, "#!/bin/sh\nexit 0\n", 0o755);
    s.spec("./.git/step-check", "./.git/step-check");
    std::fs::write(s.state.join("tsc-slow"), "").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    // The two done-when checks and the test command finish first, and the core records each
    // finished command. Move the manual clock only after those records exist and the slow
    // static check has started, so only the static check reaches the time limit.
    let state = s.state.clone();
    let tsc_started = s.state.join("tsc-slow.started");
    let manual = clock.clone();
    let advance = std::thread::spawn(move || {
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let quick_finished = std::fs::read_to_string(state.join("check-command.json"))
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .and_then(|record| record["finished"].as_array().map(Vec::len))
                .unwrap_or(0)
                >= 3;
            if quick_finished && tsc_started.exists() {
                manual.advance(std::time::Duration::from_secs(8));
                return;
            }
            if std::time::Instant::now() >= limit {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    });
    let mut short = s.ctx();
    short.deadline = adlc_base::clock::now() + std::time::Duration::from_secs(8);
    let verdict = adlc_packs::command::recording_groups_in(&s.state, || steps::build(&short));
    let _ = advance.join();
    assert_eq!(verdict, Verdict::Pass);
    assert_eq!(runs(&runs_file), 1);
    assert!(!s.state.join("static-overlap.json").exists());
    std::fs::remove_file(s.state.join("tsc-slow")).unwrap();
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(
        runs(&runs_file),
        2,
        "static-checks runs the timed-out check again"
    );
    assert!(
        static_overlap::reused(&s.state, "static-checks")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_damaged_cache_runs_every_check_and_refuses_nothing() {
    for (label, damage) in [
        ("overlap-garbage", "not json"),
        (
            "overlap-schema",
            r#"{"schema":"adlc.static-overlap/9","checks":[]}"#,
        ),
        (
            "overlap-v1",
            r#"{"schema":"adlc.static-overlap/1","snapshot":"x","configDigest":"x","checks":[]}"#,
        ),
    ] {
        let Some((s, runs_file, _)) = scenario(label, json!({})) else {
            return;
        };
        s.built();
        std::fs::write(s.state.join("static-overlap.json"), damage).unwrap();
        assert_eq!(
            steps::static_checks(&after_build(&s)),
            Verdict::Pass,
            "{label}"
        );
        assert_eq!(runs(&runs_file), 2, "{label}");
        assert!(
            static_overlap::reused(&s.state, "static-checks")
                .unwrap()
                .is_none(),
            "{label}"
        );
    }
}
