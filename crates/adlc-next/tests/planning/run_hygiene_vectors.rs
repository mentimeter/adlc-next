//! Executable planning and startup hygiene vectors over real Git and Serve.
use crate::support;

use adlc_conformance::{core::Serve, schema, vectors};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::time::Duration;

struct Repo(adlc_conformance::fixture::Scratch);

impl Repo {
    fn new() -> Self {
        let repo = Self(support::scratch_repo("hygiene-vector"));
        fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        fs::write(
            repo.0.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        )
        .unwrap();
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let output = adlc_conformance::core::isolated_command("git")
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("GIT_CONFIG_GLOBAL", self.0.join("no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn commit_initial(&self) {
        self.git(&["add", "-f", ".gitignore", ".adlc/config.json"]);
        self.git(&["commit", "--no-gpg-sign", "-m", "Initial configuration"]);
    }

    fn serve(&self, table: &str) -> Serve {
        Serve::start_with_env(
            Path::new(support::BIN),
            &self.0,
            &[
                ("ADLC_NEXT_STEP_TABLE", table),
                ("HOME", self.0.to_str().unwrap()),
                ("XDG_CONFIG_HOME", self.0.join("no-xdg").to_str().unwrap()),
                (
                    "GIT_CONFIG_GLOBAL",
                    self.0.join("no-global").to_str().unwrap(),
                ),
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_COUNT", "0"),
            ],
        )
        .unwrap()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn ask(serve: &mut Serve, op: &str) -> Value {
    serve
        .ask(
            &json!({"id":op,"session":"vector-session","op":op,"request":"Export rows"})
                .to_string(),
            Duration::from_secs(30),
        )
        .unwrap()
}

fn cases(file: &str) -> Vec<vectors::Case> {
    let cases = vectors::load(file).unwrap();
    for case in &cases {
        schema::check_vector(file, &case.value).unwrap_or_else(|e| panic!("{}: {e}", case.at()));
    }
    cases
}

#[test]
fn run_folder_vectors_execute_through_plan_done() {
    for case in cases("planning/run-folder.jsonl") {
        let repo = Repo::new();
        fs::write(repo.0.join(".gitignore"), "# allow run documents\n").unwrap();
        repo.commit_initial();
        let mut serve = repo.serve("planning");
        let start = ask(&mut serve, "start");
        assert_eq!(start["step"], "plan", "{}: {start}", case.at());
        let run = start["run"].as_str().unwrap();
        let run_folder = adlc_evidence::run_folder::name(run, None);
        let folder = format!(".adlc/changes/{run_folder}");
        let dir = repo.0.join(&folder);
        support::planning::write_plan(&repo.0, run);
        fs::write(dir.join("questions.json"), "[]").unwrap();

        let files = case.get("files").as_array().unwrap();
        for source in ["committed", "untracked", "ignored"] {
            if source == "ignored" {
                let patterns: String = files
                    .iter()
                    .filter(|file| file["source"] == "ignored")
                    .map(|file| {
                        let path = file["path"].as_str().unwrap();
                        let escaped: String = path
                            .chars()
                            .flat_map(|ch| match ch {
                                '*' | '?' | '[' | ']' | ' ' => vec!['\\', ch],
                                _ => vec![ch],
                            })
                            .collect();
                        format!("/{folder}/{escaped}\n")
                    })
                    .collect();
                fs::write(repo.0.join(".git/info/exclude"), patterns).unwrap();
            }
            for file in files.iter().filter(|file| file["source"] == source) {
                let name = file["path"].as_str().unwrap();
                let path = dir.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "synthetic artifact\n").unwrap();
                if source == "ignored" {
                    repo.git(&["check-ignore", "--", &format!("{folder}/{name}")]);
                }
            }
            if source == "committed" {
                repo.git(&["add", "--", &folder]);
                repo.git(&[
                    "commit",
                    "--no-gpg-sign",
                    "-m",
                    "chore(plan): update plan files",
                    "--",
                    &folder,
                ]);
            }
        }
        let reply = ask(&mut serve, "done");
        match case.str("expect") {
            "accept" => {
                assert_eq!(reply["ok"], true, "{}: {reply}", case.at());
                assert_ne!(reply["step"], "plan", "{}: {reply}", case.at());
            }
            "plan-extra-files" => {
                assert_eq!(reply["ok"], false, "{}: {reply}", case.at());
                assert_eq!(
                    reply["refusal"]["code"],
                    case.str("expect"),
                    "{}: {reply}",
                    case.at()
                );
                let message = reply["refusal"]["message"].as_str().unwrap();
                for name in case.get("named").as_array().unwrap() {
                    let name = name.as_str().unwrap();
                    assert!(
                        message.contains(&format!("{folder}/{name}")),
                        "{}: {message}",
                        case.at()
                    );
                    assert_eq!(
                        fs::read_to_string(dir.join(name)).unwrap(),
                        "synthetic artifact\n"
                    );
                }
                assert!(
                    reply["refusal"]["next"].as_str().unwrap().contains("done"),
                    "{}: {reply}",
                    case.at()
                );
            }
            other => panic!("{}: unknown outcome {other}", case.at()),
        }
        drop(serve);
    }
}

#[test]
fn validation_retry_vectors_do_not_request_a_premature_commit() {
    for case in cases("planning/validation-retry.jsonl") {
        let repo = Repo::new();
        fs::write(repo.0.join(".gitignore"), "# allow run documents\n").unwrap();
        repo.commit_initial();
        let mut serve = repo.serve("planning");
        let start = ask(&mut serve, "start");
        assert_eq!(start["step"], "plan", "{}: {start}", case.at());
        let run = start["run"].as_str().unwrap();
        let run_folder = adlc_evidence::run_folder::name(run, None);
        let folder = format!(".adlc/changes/{run_folder}");
        let dir = repo.0.join(&folder);
        support::planning::write_plan(&repo.0, run);
        fs::write(dir.join("questions.json"), "[]").unwrap();
        if case.str("stage") == "questions" {
            let ready = ask(&mut serve, "done");
            assert_eq!(
                ready["refusal"]["code"],
                "uncommitted-changes",
                "{}: {ready}",
                case.at()
            );
            repo.git(&["add", "--", &folder]);
            repo.git(&[
                "commit",
                "--no-gpg-sign",
                "-m",
                "chore(plan): update plan files",
                "--",
                &folder,
            ]);
            let questions = ask(&mut serve, "done");
            assert_eq!(questions["step"], "questions", "{}: {questions}", case.at());
        }
        let head = repo.git(&["rev-parse", "HEAD"]);
        fs::write(dir.join(case.str("file")), case.str("content")).unwrap();
        if let Some(also) = case.value.get("also") {
            fs::write(
                dir.join(also["file"].as_str().unwrap()),
                also["content"].as_str().unwrap(),
            )
            .unwrap();
        }

        let refusal = ask(&mut serve, "done");
        assert_eq!(refusal["ok"], false, "{}: {refusal}", case.at());
        assert_eq!(
            refusal["refusal"]["code"],
            "not-ready",
            "{}: {refusal}",
            case.at()
        );
        let message = refusal["refusal"]["message"].as_str().unwrap();
        let next = refusal["refusal"]["next"].as_str().unwrap();
        assert!(
            message.contains(case.str("messageIncludes")),
            "{}: {refusal}",
            case.at()
        );
        for expected in case
            .value
            .get("messageIncludesAll")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            assert!(
                message.contains(expected.as_str().unwrap()),
                "{}: {refusal}",
                case.at()
            );
        }
        for expected in case.get("nextIncludes").as_array().unwrap() {
            assert!(
                next.to_lowercase()
                    .contains(&expected.as_str().unwrap().to_lowercase()),
                "{}: {refusal}",
                case.at()
            );
        }
        assert!(
            !next.to_lowercase().contains("commit"),
            "{}: {refusal}",
            case.at()
        );
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
        assert_eq!(
            ask(&mut serve, "next")["step"],
            case.str("stage"),
            "{}: {refusal}",
            case.at()
        );

        if case.str("stage") == "plan" {
            support::planning::write_plan(&repo.0, run);
        }
        fs::write(dir.join("questions.json"), "[]").unwrap();
        let retry = ask(&mut serve, "done");
        if case.str("stage") == "plan" {
            assert_eq!(
                retry["refusal"]["code"],
                "uncommitted-changes",
                "{}: {retry}",
                case.at()
            );
            assert!(
                retry["refusal"]["next"]
                    .as_str()
                    .unwrap()
                    .contains("commit"),
                "{}: {retry}",
                case.at()
            );
        } else {
            assert_eq!(retry["ok"], true, "{}: {retry}", case.at());
            assert_ne!(retry["step"], "questions", "{}: {retry}", case.at());
        }
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
        drop(serve);
    }
}

#[test]
fn spec_readability_vectors_run_at_planning_stages() {
    use adlc_ticket::{
        plan::{self, CheckError, Stage},
        program::Lookup,
    };
    let mut failures = Vec::new();
    for case in cases("planning/spec-readability.jsonl") {
        let repo = Repo::new();
        let run = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
        support::planning::write_plan(&repo.0, run);
        let dir = repo.0.join(".adlc/changes").join(run);
        fs::write(dir.join("questions.json"), "[]").unwrap();
        let section = case
            .value
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("Intent");
        let original = match section {
            "Out of scope" => "- Remote storage.",
            "Behavior choices" => "- Rows export as plain text.",
            "Done when" => "Rows are exported.",
            _ => "Keep exported rows readable.",
        };
        let mut spec = support::planning::SPEC.replace(original, case.str("intent"));
        if case.get("retroactive") == true {
            let path = dir.join("ticket.json");
            let mut ticket: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            ticket["retroactive"] = json!({
                "base":"a".repeat(40), "baseRef":"refs/remotes/origin/HEAD",
                "head":"b".repeat(40), "patchId":"c".repeat(40), "commitCount":1,
                "commits":[], "owner":{"kind":"runner", "reason":"no-token",
                    "head":"b".repeat(40), "readAt":"2026-11-16T10:00:00Z"},
                "intent":{"source":"commits"}
            });
            fs::write(path, ticket.to_string()).unwrap();
            spec = spec.replace(
                "\n---",
                "\n## Known gaps\nNone.\n\n## Quality repairs\nNone.\n\n---",
            );
        }
        if let Some(changed) = case.value.get("changedTests").and_then(Value::as_str) {
            spec = spec.replacen("\n---", &format!("\n## Changed tests\n{changed}\n\n---"), 1);
        }
        // A vector with more outcomes names one check per outcome.
        if let Some(count) = case.value.get("checks").and_then(Value::as_u64) {
            let checks: Vec<_> = (1..=count)
                .map(|n| format!("Check {n}: `cargo test case_{n}`"))
                .collect();
            spec = spec.replace(
                "Check 1: `cargo test`\nCheck 2: `EMPTY_INPUT=1 cargo test`",
                &checks.join("\n"),
            );
        }
        fs::write(dir.join("spec.md"), spec).unwrap();
        for (name, stage) in [
            ("plan", Stage::Plan),
            ("questions", Stage::Questions),
            ("plan-approval", Stage::Approval),
        ] {
            let result = plan::check_step(
                &repo.0,
                (run, run),
                &dir,
                &[],
                &Lookup::from_env(&repo.0),
                stage,
                &mut |_| Ok(None),
            );
            match (case.str("expect"), result) {
                ("accept", Ok(_)) => {}
                (expected, Err(CheckError::Problems(problems)))
                    if expected != "accept"
                        && problems.iter().any(|problem| match case.value.get("message").and_then(Value::as_str) {
                            // A whole-text limit names no section and no line.
                            Some(message) => problem.message.starts_with(message),
                            None => {
                                problem.line.is_some()
                                    && problem.message.contains(&format!("## {section}"))
                            }
                        } && problem.next.to_lowercase().contains(expected)) => {}
                (expected, _) => {
                    failures.push(format!("{} {name}: expected {expected}", case.at()))
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn check_line_vectors_run_at_planning_stages() {
    use adlc_ticket::{
        plan::{self, CheckError, Stage},
        program::Lookup,
    };
    let mut failures = Vec::new();
    for case in cases("planning/check-lines.jsonl") {
        let repo = Repo::new();
        let run = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
        support::planning::write_plan(&repo.0, run);
        let dir = repo.0.join(".adlc/changes").join(run);
        fs::write(dir.join("questions.json"), "[]").unwrap();
        let listed = "Check 1: `cargo test`\nCheck 2: `EMPTY_INPUT=1 cargo test`";
        assert!(support::planning::SPEC.contains(listed));
        let mut spec = support::planning::SPEC.replace(listed, case.str("checks"));
        if let Some(changes) = case.value.get("changes").and_then(Value::as_str) {
            let written = "### Changes\nAdd a text writer.\n";
            assert!(spec.contains(written));
            spec = spec.replace(written, &format!("### Changes\n{changes}\n"));
        }
        if let Some(test_plan) = case.value.get("testPlan").and_then(Value::as_str) {
            let written = "One test per outcome.";
            assert!(spec.contains(written));
            spec = spec.replace(written, test_plan);
        }
        if let Some(expected) = case.value.get("inferred").and_then(Value::as_object) {
            let parsed = adlc_ticket::spec::parse(&spec)
                .unwrap_or_else(|problems| panic!("{}: {problems:?}", case.at()));
            let inferred: serde_json::Map<String, Value> = parsed
                .inferred_check_links()
                .into_iter()
                .map(|link| {
                    (
                        link.file,
                        link.check.map_or(Value::Null, |number| json!(number)),
                    )
                })
                .collect();
            if &inferred != expected {
                failures.push(format!(
                    "{} inferred: expected {}, got {}",
                    case.at(),
                    Value::Object(expected.clone()),
                    Value::Object(inferred)
                ));
            }
        }
        fs::write(dir.join("spec.md"), spec).unwrap();
        if let Some(signals) = case.value.get("signals").and_then(Value::as_array) {
            let path = dir.join("ticket.json");
            let mut ticket: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            ticket["signals"] = signals
                .iter()
                .map(|id| json!({"id": id, "from": "request", "reason": "Synthetic signal"}))
                .collect();
            fs::write(path, ticket.to_string()).unwrap();
        }
        if let Some(scope) = case.value.get("scope") {
            let path = dir.join("ticket.json");
            let mut ticket: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            ticket["scope"] = scope.clone();
            fs::write(path, ticket.to_string()).unwrap();
        }
        if let Some(ignore) = case.value.get("ignore").and_then(Value::as_str) {
            fs::write(repo.0.join(".gitignore"), ignore).unwrap();
            if let Some(path) = case.value.get("tracked").and_then(Value::as_str) {
                let file = repo.0.join(path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, "rows\n").unwrap();
                repo.git(&["add", "-f", path]);
            }
        }
        // The start of each refusal that a vector expects.
        let expected = |k: u64| match case.str("expect") {
            "missing" => format!("Done-when line {k} ("),
            "repeated" => format!("Check {k} runs the same command as Check "),
            "ignored" => format!("### Changes names `{}`, but git ignores", case.str("path")),
            "evidence-only" => "Every check is a pull-request evidence check.".into(),
            "file-only" => format!("Check {k} only lists or tests "),
            "evidence-path" => format!(
                "The plan names `{}`, a path in a folder for evidence files.",
                case.str("path")
            ),
            _ => format!("### Changes names `{}`,", case.str("path")),
        };
        // The reason that the refusal names for a near-miss check line.
        let near = case.value.get("near").and_then(Value::as_str).map(|code| {
            adlc_ticket::spec::NearMissKind::ALL
                .into_iter()
                .find(|kind| kind.code() == code)
                .unwrap()
                .reason()
        });
        for (name, stage) in [
            ("plan", Stage::Plan),
            ("questions", Stage::Questions),
            ("plan-approval", Stage::Approval),
        ] {
            let result = plan::check_step(
                &repo.0,
                (run, run),
                &dir,
                &[],
                &Lookup::from_env(&repo.0),
                stage,
                &mut |_| Ok(None),
            );
            let outcome = case.value.get("outcome").and_then(Value::as_u64);
            let passed = match (case.str("expect"), outcome, &result) {
                ("accept", _, Ok(_)) => true,
                ("evidence-only", _, Err(CheckError::Problems(problems))) => {
                    problems.iter().any(|p| p.message.starts_with(&expected(0)))
                }
                ("ignored", _, Err(CheckError::Problems(problems))) => {
                    problems.iter().any(|p| p.message.starts_with(&expected(0)))
                }
                // The refusal names the check line and the next action.
                ("file-only", Some(n), Err(CheckError::Problems(problems))) => {
                    problems.iter().any(|p| {
                        p.message.starts_with(&expected(n))
                            && p.line.is_some()
                            && p.next.starts_with(&format!("Replace Check {n}: `"))
                    })
                }
                // The refusal names the place of the path and the next action.
                ("evidence-path", _, Err(CheckError::Problems(problems))) => {
                    problems.iter().any(|p| {
                        p.message.starts_with(&expected(0))
                            && p.next.contains(case.str("path"))
                            && (p.file == "ticket.json" || p.line.is_some())
                    })
                }
                ("uncovered", _, Err(CheckError::Problems(problems))) => {
                    let named = problems
                        .iter()
                        .filter(|p| p.message.starts_with("### Changes names "))
                        .collect::<Vec<_>>();
                    named.len() == 1 && named[0].message.starts_with(&expected(0))
                }
                (_, Some(n), Err(CheckError::Problems(problems))) => {
                    let named: Vec<_> = (1..=2)
                        .filter(|k| {
                            problems.iter().any(|p| {
                                p.message.starts_with(&expected(*k))
                                    && near.is_none_or(|reason| p.message.contains(reason))
                            })
                        })
                        .collect();
                    named == [n]
                }
                _ => false,
            };
            if !passed {
                let got = match &result {
                    Ok(_) => "accepted".to_string(),
                    Err(CheckError::Problems(problems)) => problems
                        .iter()
                        .map(|p| p.message.clone())
                        .collect::<Vec<_>>()
                        .join(" | "),
                    Err(_) => "another error".to_string(),
                };
                failures.push(format!("{} {name}: {got}", case.at()));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn issue_repository_vectors_execute_through_serve() {
    for case in cases("planning/issue-repository.jsonl") {
        let repo = Repo::new();
        fs::write(
            repo.0.join(".gitignore"),
            ".adlc/*\n!/.adlc/changes/\n!/.adlc/changes/**\n",
        )
        .unwrap();
        repo.commit_initial();
        repo.git(&["remote", "add", "origin", case.str("origin")]);
        let home = repo.0.to_str().unwrap();
        // A missing gh makes an issue read fail fast, so no row reaches the network.
        let gh = repo.0.join("no-gh");
        let mut serve = Serve::start_with_env(
            Path::new(support::BIN),
            &repo.0,
            &[
                ("ADLC_NEXT_STEP_TABLE", "stubs"),
                ("ADLC_NEXT_GH", gh.to_str().unwrap()),
                ("HOME", home),
                ("XDG_CONFIG_HOME", repo.0.join("no-xdg").to_str().unwrap()),
                (
                    "GIT_CONFIG_GLOBAL",
                    repo.0.join("no-global").to_str().unwrap(),
                ),
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_COUNT", "0"),
            ],
        )
        .unwrap();
        let reply = serve
            .ask(
                &json!({"id":"start","session":"vector-session","op":"start","request":case.str("request")})
                    .to_string(),
                Duration::from_secs(60),
            )
            .unwrap();
        let refused = reply["refusal"]["code"] == "issue-other-repository";
        assert_eq!(
            refused,
            case.str("expect") == "refuse",
            "{}: {reply}",
            case.at()
        );
    }
}

#[test]
fn start_ignore_vectors_execute_through_serve() {
    for case in cases("planning/start-ignore.jsonl") {
        // The local-exclude, new-ignore-file and tool-owned kinds need a signal-driven table; signals.rs
        // runs them.
        if case.str("kind").starts_with("local-")
            || case.str("kind").starts_with("tool-owned-")
            || case.str("kind") == "ignore-file-new"
        {
            continue;
        }
        if case.str("kind") == "symlink" && !cfg!(unix) {
            eprintln!("{}: skipped, symlinks require Unix", case.at());
            continue;
        }
        let repo = Repo::new();
        if case.str("kind") == "symlink" {
            fs::write(repo.0.join("target"), case.str("initial")).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink("target", repo.0.join(".gitignore")).unwrap();
            repo.git(&["add", "target"]);
            fs::write(repo.0.join(".git/info/exclude"), ".adlc/*\n").unwrap();
        } else {
            fs::write(repo.0.join(".gitignore"), case.str("initial")).unwrap();
            #[cfg(unix)]
            if case.str("kind") == "executable" {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(repo.0.join(".gitignore"), fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
        }
        repo.commit_initial();
        #[cfg(windows)]
        if case.str("kind") == "executable" {
            repo.git(&["update-index", "--chmod=+x", ".gitignore"]);
            repo.git(&["commit", "--no-gpg-sign", "-m", "Make ignore executable"]);
        }
        if case.str("kind") == "commit-retry" {
            repo.git(&["config", "commit.gpgsign", "true"]);
            repo.git(&["config", "gpg.program", "/nonexistent/signing-program"]);
        }
        if case.str("kind") == "dirty-retry" {
            fs::create_dir_all(repo.0.join(".adlc/changes/old")).unwrap();
            fs::write(repo.0.join(".adlc/changes/old/spec.md"), "old run\n").unwrap();
        }
        let before = repo.git(&["rev-parse", "HEAD"]);
        let mut serve = repo.serve("stubs");
        let reply = ask(&mut serve, "start");
        let expected = case.get("expect");
        if case.str("kind") == "repair" {
            assert_eq!(reply["ok"], true, "{}: {reply}", case.at());
            assert_eq!(reply["step"], "stub-one", "{}: {reply}", case.at());
            assert!(
                reply["notice"]
                    .as_str()
                    .unwrap()
                    .contains(expected["noticeIncludes"].as_str().unwrap()),
                "{}: {reply}",
                case.at()
            );
            assert_ne!(repo.git(&["rev-parse", "HEAD"]), before);
            assert_eq!(
                repo.git(&["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]),
                ".gitignore\n"
            );
            assert_eq!(
                fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
                expected["contents"].as_str().unwrap()
            );
            let repaired_head = repo.git(&["rev-parse", "HEAD"]);
            let folder = repo
                .0
                .join(".adlc/changes")
                .join(reply["folder"].as_str().unwrap());
            fs::create_dir_all(&folder).unwrap();
            for step in ["stub-one", "stub-two", "stub-three"] {
                fs::write(folder.join(format!("{step}.md")), "note\n").unwrap();
                let done = ask(&mut serve, "done");
                assert_eq!(done["ok"], true, "{}: {done}", case.at());
            }
            let second = ask(&mut serve, "start");
            assert_eq!(second["ok"], true, "{}: {second}", case.at());
            assert_eq!(second["step"], "stub-one", "{}: {second}", case.at());
            assert!(second.get("notice").is_none(), "{}: {second}", case.at());
            assert_eq!(repo.git(&["rev-parse", "HEAD"]), repaired_head);
            assert_eq!(
                fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
                expected["contents"].as_str().unwrap()
            );
        } else if matches!(case.str("kind"), "commit-retry" | "dirty-retry") {
            assert_eq!(reply["ok"], false, "{}: {reply}", case.at());
            assert_eq!(
                reply["refusal"]["code"],
                expected["firstCode"],
                "{}: {reply}",
                case.at()
            );
            if case.str("kind") == "commit-retry" {
                assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
            } else {
                assert_ne!(repo.git(&["rev-parse", "HEAD"]), before);
                assert!(
                    reply["refusal"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("repaired and committed .gitignore"),
                    "{}: {reply}",
                    case.at()
                );
            }
            let after = repo.git(&["rev-parse", "HEAD"]);
            let status = repo.git(&["status", "--porcelain"]);
            drop(serve);
            let mut retry_serve = repo.serve("stubs");
            let retry = ask(&mut retry_serve, "start");
            assert_eq!(retry["ok"], false, "{}: {retry}", case.at());
            assert_eq!(
                retry["refusal"]["code"],
                expected["retryCode"],
                "{}: {retry}",
                case.at()
            );
            assert_eq!(repo.git(&["rev-parse", "HEAD"]), after);
            assert_eq!(repo.git(&["status", "--porcelain"]), status);
            if case.str("kind") == "commit-retry" {
                repo.git(&[
                    "commit",
                    "--no-gpg-sign",
                    "-m",
                    "Complete repair",
                    "--",
                    ".gitignore",
                ]);
            } else {
                fs::remove_dir_all(repo.0.join(".adlc/changes/old")).unwrap();
            }
            let resumed = ask(&mut retry_serve, "start");
            assert_eq!(resumed["step"], "stub-one", "{}: {resumed}", case.at());
            drop(retry_serve);
            continue;
        } else {
            assert_eq!(reply["ok"], false, "{}: {reply}", case.at());
            assert_eq!(
                reply["refusal"]["code"],
                expected["code"],
                "{}: {reply}",
                case.at()
            );
            assert!(
                reply["refusal"]["message"]
                    .as_str()
                    .unwrap()
                    .contains(expected["messageIncludes"].as_str().unwrap()),
                "{}: {reply}",
                case.at()
            );
            if case.str("kind") == "executable" {
                assert_eq!(
                    fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
                    case.str("initial")
                );
                assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
                continue;
            }
            assert_eq!(
                fs::read_to_string(repo.0.join("target")).unwrap(),
                case.str("initial")
            );
            assert!(
                fs::symlink_metadata(repo.0.join(".gitignore"))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(repo.git(&["rev-parse", "HEAD"]), before);
            let runs = repo.0.join(".git/adlc-next/runs");
            assert!(!runs.exists() || fs::read_dir(runs).unwrap().next().is_none());
        }
        drop(serve);
    }
}

#[test]
fn listener_vectors_name_only_processes_in_the_worktree() {
    use adlc_core::listeners::{Listener, inside};
    for case in cases("run-state/listeners.jsonl") {
        let table = case.get("listeners").as_array().unwrap();
        let listeners = table
            .iter()
            .map(|l| Listener {
                port: l["port"].as_u64().unwrap() as u16,
                pid: l["pid"].as_u64().unwrap() as u32,
                command: l["command"].as_str().unwrap().into(),
                cwd: l["cwd"].as_str().unwrap().into(),
            })
            .collect();
        let caller = u32::try_from(case.get("caller").as_u64().unwrap()).unwrap();
        let ports: Vec<u64> = inside(Path::new(case.str("root")), caller, listeners)
            .iter()
            .map(|l| u64::from(l.port))
            .collect();
        let expected: Vec<u64> = case
            .get("expect")
            .as_array()
            .unwrap()
            .iter()
            .map(|port| port.as_u64().unwrap())
            .collect();
        assert_eq!(ports, expected, "{}", case.at());
    }
    // The machine reader finds a child's listener by its working directory, and only there. This
    // test process holds the same listener, and the reader never names it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        /// Stops the child even when the check panics.
        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let cwd = std::env::current_dir().unwrap();
        let shared = std::os::fd::OwnedFd::from(socket.try_clone().unwrap());
        let child = Child(
            std::process::Command::new("sleep")
                .arg("30")
                .current_dir(&cwd)
                .stdin(shared)
                .spawn()
                .unwrap(),
        );
        let listeners = |root: &Path| {
            let mut pids: Vec<u32> = adlc_core::listeners::in_worktree(root)
                .iter()
                .filter(|l| l.port == port)
                .map(|l| l.pid)
                .collect();
            pids.sort_unstable();
            pids
        };
        let outside = Repo::new();
        assert_eq!(
            listeners(&cwd),
            vec![child.0.id()],
            "port {port} in {}",
            cwd.display()
        );
        assert!(listeners(&outside.0).is_empty(), "port {port} outside");
    }
}
