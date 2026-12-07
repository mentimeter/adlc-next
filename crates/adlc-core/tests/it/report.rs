use crate::support;

use adlc_core::{engine::Engine, git, ids, state, steps};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn command(root: &Path) -> Command {
    let mut command = support::command();
    command
        .current_dir(root)
        .env_remove("OPENCHAMBER_RUNTIME")
        .env_remove("OPENCODE")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("AI_GATEWAY_API_KEY");
    command
}

fn report(root: &Path, args: &[&str]) -> Output {
    command(root).args(args).output().unwrap()
}

fn bundle(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn assert_lines(text: &str, lines: &[&str]) {
    for line in lines {
        assert!(text.lines().any(|actual| actual == *line), "{line}\n{text}");
    }
}

fn setup(label: &str, request: &str) -> (adlc_conformance::fixture::Scratch, PathBuf, String) {
    let root = support::scratch_repo(label);
    let engine = Engine::new(root.path.clone(), steps::stubs());
    let reply = support::handle(
        &engine,
        &json!({"session":"fixture","op":"start","request":request}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap().to_owned();
    let dir = state::run_dir(&git::discover(&root).unwrap().common_dir, &run);
    (root, dir, run)
}

fn git_output(root: &Path, args: &[&str]) -> Vec<u8> {
    let output = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output.stdout
}

#[test]
fn reports_no_run_in_or_outside_git() {
    let root = support::scratch_repo("report-empty");
    let outside = adlc_conformance::fixture::outside_git_scratch("report-outside-git");
    for cwd in [&root.path, &outside.path] {
        let text = bundle(report(cwd, &["report"]));
        assert_lines(
            &text,
            &[
                &format!("adlc-next: adlc-next {}", adlc_core::version()),
                &format!("os: {} {}", std::env::consts::OS, std::env::consts::ARCH),
                "harness: unknown",
                "run: none",
            ],
        );
    }
}

#[test]
fn outside_git_folder_sees_no_run_open_in_the_checkout_under_test() {
    // Cargo's target folder sits inside the checkout under test. When adlc-next
    // builds itself, that checkout can have a run open on its own branch.
    let (root, _, run) = setup("report-open-checkout", "Open on the checkout's branch");
    let target = root.path.join("target").join("tmp");
    fs::create_dir_all(&target).unwrap();
    let inside = adlc_conformance::fixture::Scratch::under(&target, "report-inside-checkout");
    assert_lines(
        &bundle(report(&inside, &["report"])),
        &[&format!("run: {run}")],
    );
    let outside = adlc_conformance::fixture::outside_git_scratch("report-open-outside");
    assert_eq!(
        adlc_conformance::fixture::enclosing_checkout(&outside),
        None
    );
    assert_lines(&bundle(report(&outside, &["report"])), &["run: none"]);
}

#[test]
fn reports_branch_run_refusal_and_only_five_events() {
    let (root, dir, run) = setup("report-current", "Fallback title");
    let ticket = root.join(".adlc/changes").join(&run);
    fs::create_dir_all(&ticket).unwrap();
    fs::write(
        ticket.join("ticket.json"),
        r#"{"title":"A synthetic title"}"#,
    )
    .unwrap();
    let path = dir.join("log.jsonl");
    fs::write(&path, "not json\n").unwrap();
    for ts in 1..=8 {
        let reply = match ts {
            2 => json!({"ok":false,"refusal":{"code":"earlier","message":"Old","next":"Old"}}),
            5 => {
                json!({"ok":false,"refusal":{"code":"synthetic-refusal","message":"Try again.","next":"Run the check."}})
            }
            8 => json!({"ok":false}),
            _ => json!({"ok":true,"step":"stub-one","instruction":"Do not print this text."}),
        };
        state::append_log(
            &dir,
            &json!({"ts":ts,"request":{"op":"next"},"reply":reply}),
        )
        .unwrap();
    }
    let text = bundle(report(&root, &["report"]));
    assert_lines(
        &text,
        &[
            &format!("run: {run}"),
            "branch: master",
            "step: stub-one",
            "status: open",
            "waiting for: agent",
            "title: A synthetic title",
            "last refusal: synthetic-refusal",
            "  message: Try again.",
            "  next: Run the check.",
            "log (last 5 events):",
            "  5 next refused synthetic-refusal",
            "  7 next stub-one ok",
        ],
    );
    let (_, log) = text.split_once("log (last 5 events):\n").unwrap();
    assert_eq!(log.lines().count(), 5, "{text}");
    assert!(
        !text.contains("earlier") && !text.contains("Do not print"),
        "{text}"
    );
}

#[test]
fn reports_named_run_and_rejects_unknown_or_invalid_ids() {
    let (root, _, run) = setup("report-named", "A named run");
    git_output(&root, &["symbolic-ref", "HEAD", "refs/heads/other"]);
    assert_lines(&bundle(report(&root, &["report"])), &["run: none"]);
    for args in [vec!["report", "--run", &run], vec!["--run", &run, "report"]] {
        let text = bundle(report(&root, &args));
        assert_lines(&text, &[&format!("run: {run}"), "branch: master"]);
    }
    for id in [ids::new_ticket_id(), "../invalid".into()] {
        let output = report(&root, &["report", "--run", &id]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(&id) && error.contains("adlc-next dashboard"),
            "{error}"
        );
    }
}

#[test]
fn rejects_session_and_extra_arguments() {
    let root = support::scratch_repo("report-usage");
    for args in [
        vec!["--session", "fixture", "report"],
        vec!["report", "--session", "fixture"],
        vec!["report", "extra"],
        vec!["report", "--run"],
        vec!["--run", "first", "report", "--run", "second"],
    ] {
        let output = report(&root, &args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("adlc-next report [--run ID]"),
            "{output:?}"
        );
    }
}

#[test]
fn scrubs_known_values_and_common_secret_forms() {
    let known = ["synthetic", "report", "secret"].join("-");
    let github = ["synthetic", "github", "value"].join("-");
    let gateway = ["synthetic", "gateway", "value"].join("-");
    let common = format!("{}{}", ["gh", "p", "_"].concat(), "x".repeat(36));
    let (root, dir, _) = setup("report-scrubbing", &format!("Check {known}\nAnother line"));
    state::append_log(
        &dir,
        &json!({"ts":123,"request":{"op":known},"reply":{"ok":false,"refusal":{
            "code":"synthetic-refusal","message":format!("Value: {known} {github} {gateway}"),"next":common
        }}}),
    )
    .unwrap();
    let text = bundle(
        command(&root)
            .arg("report")
            .env("GH_TOKEN", &known)
            .env("GITHUB_TOKEN", &github)
            .env("AI_GATEWAY_API_KEY", &gateway)
            .output()
            .unwrap(),
    );
    assert_lines(
        &text,
        &[
            "title: Check [redacted]",
            "  message: Value: [redacted] [redacted] [redacted]",
            "  next: [redacted]",
            "  123 [redacted] refused synthetic-refusal",
        ],
    );
    for secret in [&known, &github, &gateway, &common] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[test]
fn scrubs_judge_endpoint_key_in_report() {
    let key = ["synthetic", "judge", "value"].join("-");
    let (root, dir, _) = setup("report-judge-scrubbing", &format!("Check {key}"));
    state::append_log(&dir, &json!({"ts":123,"request":{"op":"next"},"reply":{"ok":false,"refusal":{"code":"example","message":key,"next":"Retry."}}})).unwrap();
    let text = bundle(
        command(&root)
            .arg("report")
            .env("ADLC_JUDGE_API_KEY", &key)
            .output()
            .unwrap(),
    );
    assert!(!text.contains(&key), "{text}");
    assert!(text.contains("[redacted]"), "{text}");
}

#[test]
fn scrubs_secret_prefixes_at_the_title_and_refusal_limits() {
    let secret = ["hidden", "gateway", "value"].join("-").repeat(256);
    let title_start = "x".repeat(108);
    let message_start = "y".repeat(1988);
    let (root, dir, _) = setup(
        "report-redact-before-cap",
        &format!("{title_start}{secret}"),
    );
    state::append_log(
        &dir,
        &json!({"ts":123,"request":{"op":"next"},"reply":{"ok":false,"refusal":{
            "code":"synthetic-refusal","message":format!("{message_start}{secret}"),"next":"Retry."
        }}}),
    )
    .unwrap();
    let text = bundle(
        command(&root)
            .arg("report")
            .env("AI_GATEWAY_API_KEY", &secret)
            .output()
            .unwrap(),
    );
    for label in ["title:", "  message:"] {
        let line = text.lines().find(|line| line.starts_with(label)).unwrap();
        assert!(!line.contains(&secret[..8]), "secret prefix in {label}");
    }
    assert_lines(
        &text,
        &[
            &format!("title: {title_start}[redacted]"),
            &format!("  message: {message_start}[redacted]"),
        ],
    );
}

#[test]
fn replaces_runs_of_three_or_more_backticks_in_report_fields() {
    let (root, dir, _) = setup(
        "report-backticks",
        "Keep `one` and ``two``, replace ```three```",
    );
    state::append_log(
        &dir,
        &json!({"ts":123,"request":{"op":"next"},"reply":{"ok":false,"refusal":{
            "code":"synthetic-refusal","message":"````text\nExample\n````","next":"Retry."
        }}}),
    )
    .unwrap();
    let text = bundle(report(&root, &["report"]));
    assert_lines(
        &text,
        &[
            "title: Keep `one` and ``two``, replace '''three'''",
            "  message: ''''text Example ''''",
        ],
    );
    assert!(!text.contains("```"));
}

#[test]
fn replaces_runs_of_three_or_more_tildes_in_report_fields() {
    let (root, dir, _) = setup(
        "report-tildes",
        "Keep ~one~ and ~~two~~, replace ~~~three~~~",
    );
    state::append_log(
        &dir,
        &json!({"ts":123,"request":{"op":"next"},"reply":{"ok":false,"refusal":{
            "code":"synthetic-refusal","message":"~~~~text\nExample\n~~~~~","next":format!("{}~~~~", "x".repeat(1999))
        }}}),
    )
    .unwrap();
    let text = bundle(report(&root, &["report"]));
    assert_lines(
        &text,
        &[
            "title: Keep ~one~ and ~~two~~, replace ---three---",
            "  message: ----text Example -----",
            &format!("  next: {}-", "x".repeat(1999)),
        ],
    );
    assert!(!text.contains("~~~"));
}

fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files_by_path = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_by_path.extend(files(&path));
        } else {
            files_by_path.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files_by_path
}

#[test]
fn reports_without_writing_repo_or_run_files() {
    let (root, dir, _) = setup("report-read-only", "Only read");
    let git = git::discover(&root).unwrap();
    let status = || git_output(&root, &["status", "--porcelain", "--ignored"]);
    let before_status = status();
    let before_run = files(&dir);
    let before_git = files(&git.common_dir);
    bundle(report(&root, &["report"]));
    assert_eq!(files(&dir), before_run);
    assert_eq!(files(&git.common_dir), before_git);
    assert_eq!(status(), before_status);
}

#[test]
fn report_ignores_invalid_eval_mode_without_writing() {
    let (root, _, run) = setup("report-invalid-eval", "Only read");
    let before = files(&root);
    let text = bundle(
        command(&root)
            .arg("report")
            .env("ADLC_NEXT_EVAL", root.join("missing-eval.json"))
            .output()
            .unwrap(),
    );
    assert_lines(&text, &[&format!("run: {run}")]);
    assert_eq!(files(&root), before);
}

#[test]
fn reports_finished_and_falls_back_to_counted_refusal() {
    let (root, dir, _) = setup(
        "report-finished",
        &format!("{}\nSecond line", "é".repeat(121)),
    );
    let path = dir.join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["open"] = json!(state::step_ids(&dir).unwrap().len());
    saved["status"] = json!("finished");
    saved["counted_refusal"] =
        json!({"step":"stub-one","message":"Try again.","next":"Run the check."});
    fs::write(path, saved.to_string()).unwrap();
    let text = bundle(report(&root, &["report"]));
    assert_lines(
        &text,
        &[
            "step: finished",
            "status: finished",
            &format!("title: {}", "é".repeat(120)),
            "last refusal: unknown",
            "  message: Try again.",
            "  next: Run the check.",
        ],
    );
}

#[cfg(unix)]
#[test]
fn detects_harness_and_reads_only_the_first_version_line() {
    let root = support::scratch_repo("report-harness");
    let opencode = root.join("opencode");
    support::write_executable(&opencode, "#!/bin/sh\nprintf 'v2.3.2\\nextra\\n'\n", 0o700);
    let run = |openchamber: &str, opencode: &str| {
        bundle(
            command(&root)
                .arg("report")
                .env("PATH", &root)
                .env("OPENCHAMBER_RUNTIME", openchamber)
                .env("OPENCODE", opencode)
                .output()
                .unwrap(),
        )
    };
    assert_lines(
        &run("set", "set"),
        &["harness: OpenChamber (opencode v2.3.2)"],
    );
    assert_lines(&run("", "set"), &["harness: OpenCode (opencode v2.3.2)"]);
    assert_lines(
        &bundle(
            command(&root)
                .arg("report")
                .env("PATH", &root)
                .output()
                .unwrap(),
        ),
        &["harness: unknown"],
    );
    fs::remove_file(opencode).unwrap();
    assert_lines(&run("", "set"), &["harness: OpenCode (version unknown)"]);
}
