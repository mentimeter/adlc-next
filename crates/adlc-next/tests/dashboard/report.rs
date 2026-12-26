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
        assert!(!text.contains("master"), "{text}");
        assert!(
            !text
                .lines()
                .any(|line| line.starts_with("branch:") || line.starts_with("title:")),
            "{text}"
        );
    }
}

#[test]
fn reports_run_refusal_and_only_five_events_without_branch_or_title() {
    let (root, dir, run) = setup("report-current", "Fallback request");
    let ticket = root
        .join(".adlc/changes")
        .join(adlc_evidence::run_folder::name(&run, None));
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
            "step: stub-one",
            "status: open",
            "waiting for: agent",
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
    for hidden in [
        "earlier",
        "Do not print",
        "master",
        "A synthetic title",
        "Fallback request",
    ] {
        assert!(!text.contains(hidden), "{hidden}\n{text}");
    }
}

#[test]
fn reports_named_run_and_rejects_unknown_or_invalid_ids() {
    let (root, _, run) = setup("report-named", "A named run");
    git_output(&root, &["symbolic-ref", "HEAD", "refs/heads/other"]);
    assert_lines(&bundle(report(&root, &["report"])), &["run: none"]);
    for args in [vec!["report", "--run", &run], vec!["--run", &run, "report"]] {
        let text = bundle(report(&root, &args));
        assert_lines(&text, &[&format!("run: {run}")]);
        for hidden in ["master", "other", "A named run"] {
            assert!(!text.contains(hidden), "{hidden}\n{text}");
        }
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
fn scrubs_secrets_and_private_names_from_report_fields() {
    let known = ["synthetic", "report", "secret"].join("-");
    let github = ["synthetic", "github", "value"].join("-");
    let gateway = ["synthetic", "gateway", "value"].join("-");
    let common = format!("{}{}", ["gh", "p", "_"].concat(), "x".repeat(36));
    let (root, dir, run) = setup("report-scrubbing", &format!("Check {known}\nAnother line"));
    let home = adlc_conformance::fixture::outside_git_scratch("report-scrubbing-home");
    let branch = "synthetic-private-branch";
    let run_branch = "synthetic/run-branch-2";
    git_output(
        &root,
        &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
    );
    let path = dir.join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["branch"] = json!(run_branch);
    fs::write(path, saved.to_string()).unwrap();
    let folder = state::folder_of(&git::discover(&root).unwrap().common_dir, &run);
    let sep = std::path::MAIN_SEPARATOR;
    // Each row: text in the refusal message, and what the report shows for it.
    let private = [
        (format!("on {branch}."), "on <private>.".to_owned()),
        (format!("origin/{run_branch}"), "origin/<private>".into()),
        (
            format!(".adlc/changes/{folder}/spec.md"),
            ".adlc/changes/<private>/spec.md".into(),
        ),
        (
            dir.join("log.jsonl").display().to_string(),
            format!("<private>{sep}log.jsonl"),
        ),
        (
            root.join("src").display().to_string(),
            format!("<private>{sep}src"),
        ),
        (
            home.join(".config").display().to_string(),
            format!("<private>{sep}.config"),
        ),
        (format!("{branch}-other"), format!("{branch}-other")),
        ("master".into(), "master".into()),
    ];
    let (texts, shown): (Vec<_>, Vec<_>) = private.into_iter().unzip();
    state::append_log(
        &dir,
        &json!({"ts":123,"request":{"op":known},"reply":{"ok":false,"refusal":{
            "code":"synthetic-refusal",
            "message":format!("Value: {known} {github} {gateway} | {}", texts.join(" | ")),
            "next":common
        }}}),
    )
    .unwrap();
    let text = bundle(
        command(&root)
            .args(["report", "--run", &run])
            .env("GH_TOKEN", &known)
            .env("GITHUB_TOKEN", &github)
            .env("AI_GATEWAY_API_KEY", &gateway)
            .env("HOME", &home.path)
            .env("USERPROFILE", &home.path)
            .output()
            .unwrap(),
    );
    assert_lines(
        &text,
        &[
            &format!(
                "  message: Value: [redacted] [redacted] [redacted] | {}",
                shown.join(" | ")
            ),
            "  next: [redacted]",
            "  123 [redacted] refused synthetic-refusal",
        ],
    );
    for hidden in [known.as_str(), &github, &gateway, &common, "Another line"] {
        assert!(!text.contains(hidden), "{text}");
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
fn scrubs_secret_prefixes_at_the_refusal_limit_and_omits_the_request() {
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
    assert!(!text.contains(&secret[..8]), "{text}");
    assert!(!text.contains(&title_start), "{text}");
    assert_lines(&text, &[&format!("  message: {message_start}[redacted]")]);
}

#[test]
fn replaces_runs_of_three_or_more_backticks_in_report_fields() {
    let (root, dir, _) = setup("report-backticks", "A request");
    state::append_log(
        &dir,
        &json!({"ts":123,"request":{"op":"next"},"reply":{"ok":false,"refusal":{
            "code":"synthetic-refusal","message":"````text\nExample\n````",
            "next":"Keep `one` and ``two``, replace ```three```"
        }}}),
    )
    .unwrap();
    let text = bundle(report(&root, &["report"]));
    assert_lines(
        &text,
        &[
            "  message: ''''text Example ''''",
            "  next: Keep `one` and ``two``, replace '''three'''",
        ],
    );
    assert!(!text.contains("```"));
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
fn reports_finished_and_falls_back_to_counted_refusal() {
    let (root, dir, _) = setup("report-finished", "Finished request\nSecond line");
    let path = dir.join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["open"] = json!(state::step_ids(&dir).unwrap().len());
    saved["status"] = json!("finished");
    saved["counted_refusal"] =
        json!({"step":"stub-one","message":"é".repeat(2_001),"next":"Run the check."});
    fs::write(path, saved.to_string()).unwrap();
    let text = bundle(report(&root, &["report"]));
    assert_lines(
        &text,
        &[
            "step: finished",
            "status: finished",
            "last refusal: unknown",
            &format!("  message: {}", "é".repeat(2_000)),
            "  next: Run the check.",
        ],
    );
    assert!(!text.contains("Finished request"), "{text}");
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

#[test]
fn reports_run_conditions_as_numbers_only_for_open_and_stopped_runs() {
    let hostile = "<b>synthetic-hostile</b>";
    let alias = "synthetic-alias";
    for status in ["open", "stopped"] {
        let (root, dir, _) = setup("report-conditions", "Conditions request");
        let t0 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            - 60_000;
        let log = [
            json!({"ts":t0,"request":{"op":"start"},"reply":{"ok":true,"step":"stub-one","waitingFor":"agent"},"ms":5}),
            json!({"ts":t0 + 1000,"request":{"op":"done"},"reply":{"ok":true,"step":"stub-two","waitingFor":"agent","dispatch":{"role":"builder","model":alias}},"ms":5}),
        ];
        let text: String = log.iter().map(|line| format!("{line}\n")).collect();
        fs::write(dir.join("log.jsonl"), text).unwrap();
        let host = [
            json!({"ts":t0,"op":"start","step":"stub-one","load1":2.0,"cpus":4,"otherChecks":0,"otherActive":1}),
            json!({"ts":t0 + 1000,"op":"done","step":"stub-two","when":"before","load1":99.0,"cpus":1}),
            json!({"ts":t0 + 1000,"op":"done","step":"stub-two","when":"after","load1":5.0,"cpus":4,"otherChecks":hostile}),
            json!({"ts":t0 + 1000,"op":"next","step":hostile,"load1":1.0,"cpus":1,"label":hostile}),
        ];
        let text: String = host.iter().map(|line| format!("{line}\n")).collect();
        fs::write(dir.join(adlc_core::host_load::FILE), text).unwrap();
        adlc_core::run_usage::record(&dir, &json!({
            "op":"usage","session":"fixture","parentSession":null,"source":"opencode","semantics":"opencode-v2","dispatch":null,
            "messages":[{"id":"m1","model":{"providerID":"team","id":alias},"agent":"agent","time":{"created":t0 + 1100,"completed":t0 + 1600},"finish":"stop","error":false,"tokens":{"input":10,"output":300,"reasoning":100,"cache":{"read":0,"write":0}},"cost":0.01}]
        }))
        .unwrap_or_else(|e| panic!("{}", e.message));
        if status == "stopped" {
            let path = dir.join("state.json");
            let mut st: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            st["status"] = json!("stopped");
            fs::write(&path, st.to_string()).unwrap();
        }
        let text = bundle(report(&root, &["report"]));
        assert_lines(
            &text,
            &[
                &format!("status: {status}"),
                "run conditions:",
                "  stub-one: load per CPU 0.5, other checks 0, other active runs 1",
                "  stub-two: load per CPU 1.3, speed 1 messages, 400 tokens in 500 ms",
            ],
        );
        for hidden in ["synthetic-hostile", alias, "builder"] {
            assert!(!text.contains(hidden), "{status}: {hidden}\n{text}");
        }
    }
}
