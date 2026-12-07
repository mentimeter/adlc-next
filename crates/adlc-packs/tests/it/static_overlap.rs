//! Build runs the shipped static commands beside its tests, and `static-checks` reuses
//! only their passes on the same files and config (contract §11.1, "Static checks beside
//! build's tests"). A synthetic `tsc` counts its runs in a file outside the checkout.
use crate::support;
use adlc_packs::{
    command, static_overlap,
    steps::{self, Ctx, Verdict},
    trace,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use support::{TypeScriptScenario as Scenario, refusal};

const TYPECHECK_LOG: &str = "output/static-checks/typescript-typecheck.log";

/// Write a synthetic `tsc` at the shipped command's path. It appends one line to
/// `runs` each time it starts, and fails with a located error while `fail` exists.
/// While `tsc-slow` exists next to them, it waits a minute first. While `tsc-writes`
/// exists, it writes `written.txt` in the checkout.
fn synthetic_tsc(s: &Scenario) -> (PathBuf, PathBuf) {
    let runs = s.state.join("tsc-runs");
    let fail = s.state.join("tsc-fail");
    let slow = s.state.join("tsc-slow");
    let writes = s.state.join("tsc-writes");
    let script = format!(
        "const fs = require('fs');\n\
         fs.appendFileSync({runs}, 'run\\n');\n\
         if (fs.existsSync({slow})) {{ Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 60000); }}\n\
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
    let reused = static_overlap::reused(&s.state).unwrap().unwrap();
    assert_eq!(reused["schema"], "adlc.static-overlap/1");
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
        runs(&runs_file),
        2,
        "static-checks runs the failed check again"
    );
    assert!(static_overlap::reused(&s.state).unwrap().is_none());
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
    assert!(static_overlap::reused(&s.state).unwrap().is_none());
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
    // No built tree: static-checks runs build's checks first, then its own checks once.
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    assert_eq!(runs(&runs_file), 2);
    assert!(static_overlap::reused(&s.state).unwrap().is_none());
}

#[test]
fn closed_command_starts_run_no_static_check_beside_build() {
    let Some((s, runs_file, _)) = scenario("overlap-closed", json!({})) else {
        return;
    };
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let (verdict, tripped) = command::with_commands_closed(|| steps::build(&s.ctx()));
    assert!(tripped);
    assert_ne!(verdict, Verdict::Pass);
    assert_eq!(
        runs(&runs_file),
        0,
        "no command starts on the second thread"
    );
    assert!(!s.state.join(TYPECHECK_LOG).exists());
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
    assert!(static_overlap::reused(&s.state).unwrap().is_none());
}

#[test]
fn the_pass_is_kept_in_the_run_state_folder_only() {
    let Some((s, _, _)) = scenario("overlap-location", json!({})) else {
        return;
    };
    s.built();
    assert!(s.state.join("static-overlap.json").is_file());
    assert!(!s.top.join("static-overlap.json").exists());
    assert_eq!(
        support::git(
            &s.top,
            &[
                "status",
                "--porcelain",
                "--ignored",
                "--",
                "static-overlap.json"
            ]
        ),
        ""
    );
}

#[test]
fn a_static_check_that_timed_out_beside_build_is_not_kept() {
    let Some((s, runs_file, _)) = scenario("overlap-timeout", json!({})) else {
        return;
    };
    std::fs::write(s.state.join("tsc-slow"), "").unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    let mut short = s.ctx();
    short.deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    assert_eq!(steps::build(&short), Verdict::Pass);
    assert_eq!(runs(&runs_file), 1);
    assert!(!s.state.join("static-overlap.json").exists());
    std::fs::remove_file(s.state.join("tsc-slow")).unwrap();
    assert_eq!(steps::static_checks(&after_build(&s)), Verdict::Pass);
    assert_eq!(
        runs(&runs_file),
        2,
        "static-checks runs the timed-out check again"
    );
    assert!(static_overlap::reused(&s.state).unwrap().is_none());
}

#[test]
fn a_damaged_cache_runs_every_check_and_refuses_nothing() {
    for (label, damage) in [
        ("overlap-garbage", "not json"),
        (
            "overlap-schema",
            r#"{"schema":"adlc.static-overlap/9","checks":[]}"#,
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
            static_overlap::reused(&s.state).unwrap().is_none(),
            "{label}"
        );
    }
}
