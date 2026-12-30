//! A run from `start` to the end, driven by the scripted stand-in model
//! against `adlc-next serve`.

use crate::support;

use serde_json::{Value, json};
use support::model::{Call, Model, assert_packet, assert_refusal, note_path};

use crate::run_documents as run_documents_fixture;

/// A blocker report that asks the owner to choose a change of the approved design. After
/// planning it still opens `handover-stub-one` (contract §7.2, "Refusals").
const DESIGN_DECISION: &str = "The approved plan and the request disagree on the file format. I tried both readings, and each one breaks a test.\n\n- Decide: keep CSV, or change the export to TSV.\n\nReply `retry` after you choose, or `stop`.";

/// Asks the owner for a design decision with a blocker report.
fn ask_for_a_design_decision(model: &mut Model) -> Value {
    let reply = model.one(Call::send_with("done", json!({"reason": DESIGN_DECISION})));
    assert_eq!(reply["ok"], true, "{reply}");
    reply
}

#[test]
fn start_refuses_when_run_documents_are_ignored() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-ignored-documents");
    std::fs::write(repo.0.join(".adlc/.gitignore"), "*\n").unwrap();
    repo.git(&["add", "-f", ".adlc/.gitignore"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Ignore nested documents"]);
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-ignored");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".adlc/.gitignore:1:*")
    );
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("Commit .adlc/.gitignore")
    );
    let runs = repo.0.join(".git/adlc-next/runs");
    assert!(!runs.exists() || std::fs::read_dir(&runs).unwrap().next().is_none());
    assert!(!repo.0.join(".adlc/changes").exists());
    std::fs::write(repo.0.join(".adlc/.gitignore"), "# allow documents\n").unwrap();
    repo.git(&["add", "-f", ".adlc/.gitignore"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Allow nested documents"]);
    repo.init();
    repo.git(&["add", ".gitignore", ".adlc/config.json"]);
    repo.git(&[
        "commit",
        "--no-gpg-sign",
        "-m",
        "Keep run documents committable",
    ]);
    assert_packet(&ask(&mut serve, "start"), "stub-one", [1, 3]);
    drop(serve);
}

#[test]
fn start_repairs_and_commits_only_gitignore_once() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair");
    let before = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    let mut packet = reply.clone();
    packet.as_object_mut().unwrap().remove("notice");
    assert_packet(&packet, "stub-one", [1, 3]);
    assert!(
        reply["notice"]
            .as_str()
            .unwrap()
            .contains("repaired and committed .gitignore"),
        "{reply}"
    );
    assert_eq!(
        repo.git(&["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]),
        ".gitignore\n"
    );
    assert_ne!(repo.git(&["rev-parse", "HEAD"]), before);
    let repaired = std::fs::read_to_string(repo.0.join(".gitignore")).unwrap();
    assert_eq!(repaired, ".adlc/*\n!/.adlc/changes/\n!/.adlc/changes/**\n");
    let head = repo.git(&["rev-parse", "HEAD"]);
    let run = reply["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let folder = repo.0.join(format!(".adlc/changes/{run_folder}"));
    std::fs::create_dir_all(&folder).unwrap();
    for step in ["stub-one", "stub-two", "stub-three"] {
        std::fs::write(folder.join(format!("{step}.md")), "note\n").unwrap();
        ask(&mut serve, "done");
    }
    let second = ask(&mut serve, "start");
    assert_packet(&second, "stub-one", [1, 3]);
    assert!(second.get("notice").is_none(), "{second}");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(
        std::fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
        repaired
    );
}

#[test]
fn start_does_not_repair_or_commit_dirty_work() {
    use run_documents_fixture::{Repo, ask};
    for table in ["stubs", "signals-fixture"] {
        for dirty in [
            "staged",
            "unstaged",
            "ignore",
            "ignore-staged",
            "ignore-untracked",
        ] {
            let repo = Repo::new("start-repair-dirty");
            if dirty == "ignore-untracked" {
                repo.git(&["rm", ".gitignore"]);
                repo.git(&["commit", "--no-gpg-sign", "-m", "Remove ignore"]);
            }
            if dirty.starts_with("ignore") {
                std::fs::write(repo.0.join(".gitignore"), ".adlc/*\n# user change\n").unwrap();
                if dirty == "ignore-staged" {
                    repo.git(&["add", ".gitignore"]);
                }
            } else {
                std::fs::write(repo.0.join("other.txt"), "user work\n").unwrap();
                if dirty == "staged" {
                    repo.git(&["add", "other.txt"]);
                }
            }
            let head = repo.git(&["rev-parse", "HEAD"]);
            let status = repo.git(&["status", "--porcelain"]);
            let ignore = std::fs::read(repo.0.join(".gitignore")).unwrap();
            let mut serve = repo.serve(table);
            let reply = ask(&mut serve, "start");
            assert_refusal(&reply, "uncommitted-changes");
            assert_eq!(reply["refusal"]["audience"], "agent", "{reply}");
            assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
            assert_eq!(repo.git(&["status", "--porcelain"]), status);
            assert_eq!(std::fs::read(repo.0.join(".gitignore")).unwrap(), ignore);
        }
    }
}

#[cfg(unix)]
#[test]
fn start_refuses_symlinked_ignore_without_touching_target() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-symlink");
    std::fs::write(repo.0.join("target"), "do not change\n").unwrap();
    std::fs::remove_file(repo.0.join(".gitignore")).unwrap();
    std::os::unix::fs::symlink("target", repo.0.join(".gitignore")).unwrap();
    repo.git(&["add", ".gitignore", "target"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Set link"]);
    std::fs::write(repo.0.join(".git/info/exclude"), ".adlc/*\n").unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-check");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("symlink"),
        "{reply}"
    );
    assert_eq!(
        std::fs::read_to_string(repo.0.join("target")).unwrap(),
        "do not change\n"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
}

#[cfg(unix)]
#[test]
fn start_refuses_an_unreadable_gitignore_without_mutating_it() {
    use run_documents_fixture::{Repo, ask};
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new("start-repair-unreadable");
    let path = repo.0.join(".gitignore");
    std::fs::write(repo.0.join(".git/info/exclude"), ".adlc/*\n").unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if adlc_conformance::test_env::skip_when_permissions_are_ignored(
        "start_refuses_an_unreadable_gitignore_without_mutating_it",
    ) {
        return;
    }
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-check");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Cannot read .gitignore"),
        "{reply}"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), ".adlc/*\n");
}

#[test]
fn start_reports_a_failed_repair_commit_and_keeps_its_change() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-signing-fails");
    repo.git(&["config", "commit.gpgsign", "true"]);
    repo.git(&["config", "gpg.program", "/nonexistent/signing-program"]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-write");
    assert!(
        reply["refusal"]["next"].as_str().unwrap().contains("index"),
        "{reply}"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert!(
        std::fs::read_to_string(repo.0.join(".gitignore"))
            .unwrap()
            .contains("!/.adlc/changes/")
    );
    let status = repo.git(&["status", "--porcelain"]);
    drop(serve);
    let mut serve = repo.serve("stubs");
    assert_refusal(&ask(&mut serve, "start"), "uncommitted-changes");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(repo.git(&["status", "--porcelain"]), status);
    repo.git(&[
        "commit",
        "--no-gpg-sign",
        "-m",
        "Complete repair",
        "--",
        ".gitignore",
    ]);
    assert_eq!(ask(&mut serve, "start")["step"], "stub-one");
}

#[test]
fn start_creates_a_gitignore_to_override_local_excludes() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-local-excludes");
    repo.git(&["rm", ".gitignore"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Remove ignore"]);
    std::fs::write(repo.0.join(".git/info/exclude"), ".adlc/\n").unwrap();
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_eq!(reply["step"], "stub-one", "{reply}");
    assert_eq!(
        std::fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
        "!/.adlc/\n/.adlc/*\n!/.adlc/changes/\n!/.adlc/changes/**\n"
    );
    assert_eq!(
        repo.git(&["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"]),
        ".gitignore\n"
    );
}

#[test]
fn start_refuses_a_filter_without_running_it_or_repairing() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-filter");
    std::fs::write(repo.0.join(".gitattributes"), ".gitignore filter=fixture\n").unwrap();
    repo.git(&["add", ".gitattributes"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Set attribute"]);
    repo.git(&["config", "filter.fixture.clean", "touch filter-ran; cat"]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-check");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("filter"),
        "{reply}"
    );
    assert!(!repo.0.join("filter-ran").exists());
    assert_eq!(
        std::fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
        ".adlc/*\n"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
}

#[cfg(unix)]
#[test]
fn repair_commit_skips_hook_files() {
    use run_documents_fixture::{Repo, ask};
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new("start-repair-hooks");
    let hook = repo.0.join(".git/hooks/prepare-commit-msg");
    std::fs::write(&hook, "#!/bin/sh\ntouch hook-ran\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_eq!(reply["step"], "stub-one", "{reply}");
    assert!(!repo.0.join("hook-ran").exists());
}

#[test]
fn start_reports_the_repair_when_it_exposes_dirty_run_files() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-reveals-work");
    let folder = repo.0.join(".adlc/changes/old");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("spec.md"), "retroactive mode\n").unwrap();
    let old = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "uncommitted-changes");
    assert_eq!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .matches("repaired and committed .gitignore")
            .count(),
        1,
        "{reply}"
    );
    assert_ne!(repo.git(&["rev-parse", "HEAD"]), old);
    assert_eq!(
        std::fs::read_to_string(folder.join("spec.md")).unwrap(),
        "retroactive mode\n"
    );
    let repaired_head = repo.git(&["rev-parse", "HEAD"]);
    drop(serve);
    let mut serve = repo.serve("stubs");
    assert_refusal(&ask(&mut serve, "start"), "uncommitted-changes");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), repaired_head);
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(ask(&mut serve, "start")["step"], "stub-one");
}

#[cfg(unix)]
#[test]
fn start_refuses_automatic_repair_for_executable_gitignore() {
    use run_documents_fixture::{Repo, ask};
    use std::os::unix::fs::PermissionsExt;
    let repo = Repo::new("start-repair-executable");
    let path = repo.0.join(".gitignore");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    repo.git(&["add", ".gitignore"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Make ignore executable"]);
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    repo.git(&["switch", "-c", "feature"]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("signals-fixture");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-check");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("executable"),
        "{reply}"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
    assert_eq!(std::fs::read_to_string(path).unwrap(), ".adlc/*\n");
}

#[test]
fn repair_does_not_create_an_unborn_branch_commit() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-unborn");
    repo.git(&["symbolic-ref", "HEAD", "refs/heads/unborn"]);
    repo.git(&["rm", "-rf", "--", "."]);
    std::fs::write(repo.0.join(".git/info/exclude"), ".adlc/*\n").unwrap();
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!repo.0.join(".gitignore").exists());
    let output = repo
        .command("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .unwrap();
    assert!(!output.status.success());
}

/// A branch with no commit and a person's global ignore line for `.adlc/`: `start` with a
/// request cannot commit the repair, so it names the global rule and the lines to commit.
#[test]
fn unborn_branch_with_a_global_ignore_names_the_rule() {
    use adlc_conformance::core::Serve;
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-unborn-global-ignore");
    repo.git(&["symbolic-ref", "HEAD", "refs/heads/unborn"]);
    repo.git(&["rm", "-rf", "--quiet", "--", "."]);
    let home = adlc_conformance::target_scratch!("start-unborn-global-ignore-home");
    std::fs::create_dir_all(home.path.join("config/git")).unwrap();
    let serve = |ignore: Option<&str>| {
        if let Some(text) = ignore {
            std::fs::write(home.path.join("config/git/ignore"), text).unwrap();
        }
        let config = home.path.join("config");
        let global = home.path.join("absent-global");
        Serve::start_with_env(
            std::path::Path::new(support::BIN),
            &repo.0,
            &[
                ("ADLC_NEXT_STEP_TABLE", "stubs"),
                ("HOME", home.path.to_str().unwrap()),
                ("XDG_CONFIG_HOME", config.to_str().unwrap()),
                ("GIT_CONFIG_GLOBAL", global.to_str().unwrap()),
                ("GIT_CONFIG_NOSYSTEM", "1"),
            ],
        )
        .unwrap()
    };

    let mut hostile = serve(Some(".adlc/\n"));
    let reply = ask(&mut hostile, "start");
    drop(hostile);
    assert_refusal(&reply, "run-documents-ignored");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("git/ignore:1:.adlc/"), "{reply}");
    assert!(message.contains("no commit"), "{reply}");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("!/.adlc/changes/**"), "{next}");
    assert!(next.contains("Commit .gitignore"), "{next}");
    assert!(!repo.0.join(".gitignore").exists());
    let head = repo
        .command("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .unwrap();
    assert!(!head.status.success(), "start made the first commit");

    // Without the global line, the same start succeeds.
    std::fs::remove_file(home.path.join("config/git/ignore")).unwrap();
    let mut plain = serve(None);
    let reply = ask(&mut plain, "start");
    assert_eq!(reply["ok"], true, "{reply}");
}

#[test]
fn personal_session_title_is_scrubbed_and_bounded_on_start_and_next() {
    let settings = ".git/personal/settings.json";
    let mut plain = Model::new("session-title-off").with_personal_settings();
    plain.replay(vec![Call::write(
        settings,
        r#"{"session":{"titleRule":""}}"#,
    )]);
    let packet = plain.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert!(packet.get("sessionTitle").is_none(), "{packet}");
    assert!(plain.one(Call::send("next")).get("sessionTitle").is_none());

    let mut model = Model::new("title").with_personal_settings();
    model.replay(vec![Call::write(
        settings,
        r#"{"session":{"titleRule":"{title} · {id} · {repo}"}}"#,
    )]);
    let secret = ["Bearer", &"a".repeat(32)].join(" ");
    let words = "Export rows for the weekly report ";
    let request = format!("`{words}` {secret}\nDo not include this line");
    let packet = model.one(Call::send_with("start", json!({"request":request})));
    let title = packet["sessionTitle"].as_str().unwrap();
    // Only the title part is shortened to fit 80 characters; the run id and the repository stay.
    // The scratch folder name sets the room that is left, so the expected title is built from it.
    let folder = model.repo.file_name().unwrap().to_str().unwrap();
    let suffix = format!(" · {} · {folder}", packet["run"].as_str().unwrap());
    let room = 80 - suffix.chars().count();
    assert!((2..words.len()).contains(&room), "room {room}: {title}");
    let head: String = words.chars().take(room - 1).collect();
    assert_eq!(title, format!("{}…{suffix}", head.trim_end()), "{title}");
    assert!(!title.contains(&"a".repeat(32)), "{title}");
    assert_eq!(model.one(Call::send("next"))["sessionTitle"], title);
}

#[test]
fn default_session_title_uses_the_issue_and_adds_the_ticket_title() {
    let mut model = Model::builtin("session-title-issue").with_personal_settings();
    let start = model.one(Call::send_with(
        "start",
        json!({"request":"Start the export for #123."}),
    ));
    assert_eq!(start["sessionTitle"], "#123 · P1", "{start}");
    assert!(
        start.get("taskName").is_none(),
        "no task name outside OpenChamber: {start}"
    );
    let run = start["run"].as_str().unwrap();
    support::planning::write_ticket(&model.repo, run);
    let next = model.one(Call::send("next"));
    assert_eq!(next["sessionTitle"], "#123 · P1 · Export rows", "{next}");
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"session":{"titleRule":"Change: {title}"}}"#,
    )]);
    let next = model.one(Call::send("next"));
    assert_eq!(next["sessionTitle"], "Change: Export rows", "{next}");
    for (rule, expected) in [
        (
            "[{ticket-id}] {phase-key} {phase-value}{flag} • {title}",
            "[#123] P1 Plan • Export rows",
        ),
        ("{ticket-id} {pr} {title}", "#123 Export rows"),
        ("{phase-value} — {title}", "Plan — Export rows"),
        ("Fixing rows", "Fixing rows"),
        // The default as a template; empty parts drop their separators.
        (
            "{flag}{ticket-id} · {phase-key} {phase-value} · {status} · {title}",
            "#123 · P1 Plan · Export rows",
        ),
        ("{status} · {pr} · {title} ·", "Export rows"),
        ("{phase-key} {title}", "P1 Export rows"),
        (
            "[{ticket-id}] {phase-key} {phase-value}{flag} • {title}",
            "[#123] P1 Plan • Export rows",
        ),
    ] {
        model.replay(vec![Call::write(
            ".git/personal/settings.json",
            json!({"session":{"titleRule":rule}}).to_string(),
        )]);
        let next = model.one(Call::send("next"));
        assert_eq!(next["sessionTitle"], expected, "{rule}: {next}");
    }
}

#[test]
fn root_session_title_tracks_waiting_retry_and_stop() {
    // The detailed preset shows the wait, the round, the stop and the certificate.
    let mut model = Model::new("session-title-wait")
        .with_title_rule("{flag}{ticket-id} · {phase-key} {phase-value} · {status} · {title}");
    let start = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = start["run"].as_str().unwrap();
    assert_eq!(start["sessionTitle"], "stub-one · Export rows");
    // The automatic retry asks no one, so the title does not wait.
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
    assert_eq!(
        model.one(Call::send("status"))["sessionTitle"],
        "stub-one · Export rows"
    );
    ask_for_a_design_decision(&mut model);
    for op in ["next", "status", "turn-ended"] {
        let reply = model.one(Call::send(op));
        assert_eq!(
            reply["sessionTitle"], "⏳ stub-one · Waiting for you · Export rows",
            "{reply}"
        );
    }
    assert!(model.one(Call::send("why")).get("sessionTitle").is_none());
    let answer = |model: &mut Model, text| {
        model.one(Call::send_with(
            "answer",
            json!({"question":"handover-stub-one","text":text}),
        ))
    };
    assert_eq!(
        answer(&mut model, "retry")["sessionTitle"],
        "stub-one · Export rows"
    );
    // A report counts after a refused check at the step.
    model.one(Call::send("done"));
    ask_for_a_design_decision(&mut model);
    assert_eq!(answer(&mut model, "stop")["sessionTitle"], "⚠️ Export rows");
    assert_eq!(
        model.one(Call::send("turn-ended"))["sessionTitle"],
        "⚠️ Export rows"
    );
    assert_eq!(
        model.one(Call::send_with("status", json!({"run":run})))["sessionTitle"],
        "⚠️ Export rows"
    );
}

#[test]
fn session_title_stays_with_root_after_child_adopts_and_old_runs_stay_untitled() {
    // The detailed preset shows the wait, the round, the stop and the certificate.
    let mut model = Model::new("session-title-adopt")
        .with_title_rule("{flag}{ticket-id} · {phase-key} {phase-value} · {status} · {title}")
        .with_env(vec![("ADLC_NEXT_STEP_TABLE", "build-steps".into())]);
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap();
    let step = started["step"].as_str().unwrap();
    assert_eq!(step, "test-first");
    assert_eq!(started["dispatch"]["title"], "P3 Test · Write tests");
    assert!(
        started["instruction"]
            .as_str()
            .unwrap()
            .contains("dispatch.title")
    );
    let call =
        |model: &mut Model, op, session| model.one(Call::send_with(op, json!({"session":session})));
    call(&mut model, "status", "s-1");
    let child = model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-1","tool":"read","args":{"filePath":"README.md"}}),
    ));
    assert_eq!(child["decision"], "allow", "{child}");
    for op in ["next", "status", "turn-ended"] {
        let reply = call(&mut model, op, "child");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply.get("sessionTitle").is_none(), "{reply}");
    }
    for op in ["status", "turn-ended"] {
        let reply = call(&mut model, op, "s-1");
        assert_eq!(reply["sessionTitle"], "P3 Test · Export rows", "{reply}");
    }
    // Two plugin copies report the same turn of the root: only the first gets the title.
    let turn = |model: &mut Model| {
        model.one(Call::send_with(
            "turn-ended",
            json!({"session":"s-1","turnId":"turn-a"}),
        ))
    };
    let first = turn(&mut model);
    assert_eq!(first["sessionTitle"], "P3 Test · Export rows", "{first}");
    let again = turn(&mut model);
    assert_eq!(again["duplicate"], true, "{again}");
    assert!(again.get("sessionTitle").is_none(), "{again}");
    let log = model.log(run);
    let adoption = log
        .iter()
        .find(|entry| entry["event"] == "session-adopted")
        .unwrap();
    assert_eq!(adoption["role"], "builder", "{adoption}");
    assert_eq!(adoption["step"], step, "{adoption}");

    let builder = call(&mut model, "next", "child");
    assert!(builder["dispatch"].is_null(), "{builder}");
    let returned = call(&mut model, "next", "s-1");
    assert_eq!(returned["sessionTitle"], "P3 Test · Export rows");
    let log = model.log(run);
    let hand_back = log
        .iter()
        .find(|entry| entry["event"] == "session-adopted" && entry["from"] == "child")
        .unwrap();
    assert_eq!(hand_back["role"], "builder", "{hand_back}");
    assert_eq!(hand_back["step"], step, "{hand_back}");

    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        state.as_object_mut().unwrap().remove("root_session"),
        Some(json!("s-1"))
    );
    std::fs::write(path, state.to_string()).unwrap();
    for op in ["next", "status", "turn-ended"] {
        let reply = call(&mut model, op, "s-1");
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply.get("sessionTitle").is_none(), "{reply}");
    }
}

fn finish_for_session_title(model: &mut Model) -> String {
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap();
    for step in ["stub-one", "stub-two", "stub-three"] {
        assert_eq!(finish(model, run, step)["ok"], true);
    }
    run.to_owned()
}

#[test]
fn session_title_failed_close_clears_an_earlier_pass() {
    // The detailed preset shows the wait, the round, the stop and the certificate.
    let mut model = Model::new("session-title-failed-close")
        .with_title_rule("{flag}{ticket-id} · {phase-key} {phase-value} · {status} · {title}");
    let run = finish_for_session_title(&mut model);
    let repo = run_documents_fixture::Repo::existing(model.repo.clone());
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(dir.join("pull-request.json"), r#"{"number":470}"#).unwrap();
    assert_eq!(
        model.one(Call::send("status"))["sessionTitle"],
        "☑️ P5 Review · Export rows"
    );
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["close"]["result"], "pass", "{state}");
    // Simulate reopening the final step without moving the branch tip. The
    // certificate must be issued again, rather than reusing the existing ref.
    state["status"] = json!("open");
    state["open"] = json!(2);
    state["waiting_for"] = json!("agent");
    std::fs::write(&path, state.to_string()).unwrap();
    repo.git(&["update-ref", "-d", &format!("refs/adlc/cert/{run}")]);
    model.replay(vec![Call::write(
        ".adlc/config.json",
        r#"{"signing":{"mode":"invalid"}}"#,
    )]);
    assert_refusal(&model.one(Call::send("done")), "signing-config");
    let refused: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_ne!(refused["close"]["result"], "pass", "{refused}");
    // Repeat from the same earlier pass, with a signer that fails during close.
    std::fs::write(&path, state.to_string()).unwrap();
    repo.git(&["config", "gpg.format", "openpgp"]);
    let missing = model.repo.join(".git/nonexistent-signing-program");
    repo.git(&["config", "gpg.program", missing.to_str().unwrap()]);
    model.replay(vec![Call::write(
        ".adlc/config.json",
        r#"{"signing":{"mode":"git"}}"#,
    )]);

    let last = model.one(Call::send("done"));
    assert_eq!(last["ok"], true, "{last}");
    assert!(last["step"].is_null(), "{last}");
    let log = model.log(&run);
    assert!(
        log.iter()
            .any(|entry| entry["event"] == "certificate-failed"),
        "{log:?}"
    );
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_ne!(saved["close"]["result"], "pass", "{saved}");
    assert_eq!(last["sessionTitle"], "⚠️ P5 Review · Export rows", "{last}");
    let status = model.one(Call::send("status"));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["sessionTitle"], last["sessionTitle"], "{status}");
}

#[test]
fn finished_session_title_uses_recorded_close_and_live_branch_tip() {
    let name = "lifecycle::finished_session_title_uses_recorded_close_and_live_branch_tip";
    if std::env::var("ADLC_SIGNING_TEST").as_deref() == Ok(name) {
        finished_mutation_packet_rows();
        return;
    }
    // The detailed preset shows the wait, the round, the stop and the certificate.
    let mut model = Model::new("session-title-recorded-close")
        .with_title_rule("{flag}{ticket-id} · {phase-key} {phase-value} · {status} · {title}");
    let run = finish_for_session_title(&mut model);
    let repo = run_documents_fixture::Repo::existing(model.repo.clone());
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["status"], "finished");
    let branch = state["branch"].as_str().unwrap();
    let branch_ref = format!("refs/heads/{branch}");
    let head = repo.git(&["rev-parse", &branch_ref]).trim().to_owned();
    let pr = dir.join("pull-request.json");
    let record =
        |sha: &str| std::fs::write(&pr, json!({"number":470,"headSha":sha}).to_string()).unwrap();
    let title = |model: &mut Model, expected: &str| {
        let status = model.one(Call::send_with("status", json!({"run":run})));
        assert_eq!(status["ok"], true, "{status}");
        assert_eq!(status["sessionTitle"], expected, "{status}");
    };
    let certified = "☑️ P5 Review · Export rows";
    let not_certified = "⚠️ P5 Review · Export rows";
    record(&head);
    title(&mut model, certified);
    title(&mut model, certified);
    assert!(!dir.join("close-result.json").exists());
    let saved = state.as_object_mut().unwrap().remove("close").unwrap();
    std::fs::write(&path, state.to_string()).unwrap();
    // An older state without the field cannot borrow a pass from a sidecar.
    std::fs::write(dir.join("close-result.json"), saved.to_string()).unwrap();
    title(&mut model, not_certified);
    state["close"] = json!({"result":"failed"});
    std::fs::write(&path, state.to_string()).unwrap();
    title(&mut model, not_certified);
    state["close"] = saved;
    std::fs::write(&path, state.to_string()).unwrap();
    title(&mut model, certified);

    repo.git(&[
        "commit",
        "--allow-empty",
        "--no-gpg-sign",
        "-m",
        "New commit",
    ]);
    title(&mut model, not_certified);
    let new_head = repo.git(&["rev-parse", &branch_ref]).trim().to_owned();
    record(&new_head);
    title(&mut model, not_certified);
    // The cached PR head is not a certification input.
    repo.git(&["update-ref", &branch_ref, &head]);
    title(&mut model, certified);
    repo.git(&[
        "commit",
        "--amend",
        "--allow-empty",
        "--no-gpg-sign",
        "-m",
        "Amended base",
    ]);
    title(&mut model, not_certified);
    repo.git(&["reset", "--soft", &new_head]);
    title(&mut model, not_certified);
    repo.git(&["update-ref", &branch_ref, &head]);
    title(&mut model, certified);
    let branch_file = model.repo.join(".git").join(&branch_ref);
    std::fs::write(
        &branch_file,
        format!("{:0>width$}\n", "1", width = head.len()),
    )
    .unwrap();
    let failed = repo
        .command("git")
        .args(["for-each-ref", "--format=%(objecttype)", &branch_ref])
        .output()
        .unwrap();
    assert!(!failed.status.success(), "{failed:?}");
    title(&mut model, not_certified);
    std::fs::write(branch_file, format!("{head}\n")).unwrap();

    std::fs::remove_file(pr).unwrap();
    title(&mut model, "Finished · Export rows");
    state["pullRequestHeld"] = json!(true);
    std::fs::write(path, state.to_string()).unwrap();
    title(&mut model, "☑️ P5 Review · Export rows");
    assert!(crate::fixture::isolated(name));
}

fn finished_mutation_packet_rows() {
    use adlc::steps::{Outcome, Step, StepTable};
    use adlc_evidence::{
        EvidenceKind, MUTATION_TOOL_ERROR_EVIDENCE, MUTATION_TOOL_ERROR_REASON,
        MUTATION_TOOL_ERROR_SCHEMA, MutationToolError, MutationToolErrorKind,
        MutationToolErrorStage, Predicate, Signer, Statement, StepResult, Subject, Tool,
    };

    let mut mismatches = Vec::new();
    for (name, held, later_pass, valid_pack) in [
        ("finished with tool error", false, false, true),
        ("held with tool error", true, false, true),
        ("finished after mutation pass", false, true, true),
        ("held after mutation pass", true, true, true),
        ("unknown mutator pack", false, false, false),
    ] {
        let top = support::scratch_repo("finished-mutation-packet");
        std::fs::write(top.join("note.txt"), "Synthetic change\n").unwrap();
        support::git(&top, &["add", "note.txt"]);
        support::git(
            &top,
            &["commit", "--no-gpg-sign", "-qm", "Synthetic change"],
        );
        let repo = adlc::git::discover(&top).unwrap();
        let run = "T-00000000000000000000000001";
        let dir = adlc::state::run_dir(&repo.common_dir, run);
        std::fs::create_dir_all(&dir).unwrap();
        let st: adlc::state::RunState = serde_json::from_value(json!({
            "run":run,"request":"Synthetic change","branch":repo.branch,"session":"holder",
            "open":1,"status":"finished","pullRequestHeld":held,"flail":{},
            "waiting_for":"owner","questions":[],"answers":[]
        }))
        .unwrap();
        let digest = adlc_evidence::subject(&top, "HEAD", None).unwrap();
        let receipt = MutationToolError {
            schema: MUTATION_TOOL_ERROR_SCHEMA.into(),
            kind: MutationToolErrorKind::BuiltinMutatorInit,
            stage: MutationToolErrorStage::PackAsset,
            pack: if valid_pack { "rust" } else { "unknown" }.into(),
            attempts: 2,
            reason: MUTATION_TOOL_ERROR_REASON.into(),
            tree: digest.git_tree.clone(),
            restoration_verified: true,
            prior_completed: 1,
            prior_pending: 2,
        };
        let bytes = serde_json::to_vec(&receipt).unwrap();
        let mut evidence =
            adlc_evidence::put_evidence(&top, run, EvidenceKind::TestOutput, &bytes).unwrap();
        evidence.name = MUTATION_TOOL_ERROR_EVIDENCE.into();
        let statement = |step: &str, result: StepResult, evidence| Statement {
            _type: adlc_evidence::STATEMENT_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: digest.clone(),
            }],
            predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
            predicate: Predicate {
                ticket: run.into(),
                step: step.into(),
                eval: false,
                result,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence,
                tool: Tool {
                    version: "0.0.0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-01-01T00:00:00Z".into(),
            },
        };
        let failed = statement(
            "mutation",
            StepResult::NotRun {
                reason: MUTATION_TOOL_ERROR_REASON.into(),
            },
            vec![evidence.clone()],
        );
        assert!(receipt.matches_statement(&failed), "{name}");
        assert_eq!(
            adlc_evidence::read_evidence(&top, run, &evidence).unwrap(),
            Some(bytes),
            "{name}"
        );
        adlc_evidence::append_local(&top, run, failed, &Signer::Unsigned).unwrap();
        if later_pass {
            let mut passed = adlc_evidence::put_evidence(
                &top,
                run,
                EvidenceKind::TestOutput,
                br#"{"selected":1,"run":1,"carriedOver":0,"cached":0}"#,
            )
            .unwrap();
            passed.name = "mutation".into();
            adlc_evidence::append_local(
                &top,
                run,
                statement("mutation", StepResult::Pass, vec![passed]),
                &Signer::Unsigned,
            )
            .unwrap();
        }
        adlc_evidence::append_local(
            &top,
            run,
            statement("certificate", StepResult::Pass, vec![]),
            &Signer::Unsigned,
        )
        .unwrap();
        adlc_evidence::check_chain(&top, run, &adlc_evidence::Verify::Unsigned).unwrap();
        let chain = adlc_evidence::read_chain(&top, run).unwrap();
        let latest_mutation = chain
            .iter()
            .rev()
            .map(|(_, bytes)| serde_json::from_slice::<Statement>(bytes).unwrap())
            .find(|statement| statement.predicate.step == "mutation")
            .unwrap();
        assert_eq!(
            matches!(latest_mutation.predicate.result, StepResult::Pass),
            later_pass,
            "{name}"
        );
        let table = StepTable::new(vec![Step {
            id: "mutation",
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise the finished packet.",
            check: |_| Outcome::Continue,
            dispatch: None,
        }])
        .unwrap();
        let engine = support::held_engine(top.path.clone(), table);
        let packet = engine.packet(&st, &repo).unwrap();
        assert_eq!(packet["ok"], true, "{name}: {packet}");
        assert!(packet["step"].is_null(), "{name}: {packet}");
        let instruction = packet["instruction"].as_str().unwrap().to_lowercase();
        let incomplete = instruction.contains("mutation did not complete")
            || instruction.contains("mutation is incomplete")
            || instruction.contains("mutation was incomplete")
            || instruction.contains("mutation could not complete");
        let expected_incomplete = !later_pass && valid_pack;
        if incomplete != expected_incomplete {
            mismatches.push(format!("{name}: {packet}"));
        }
        if expected_incomplete {
            assert!(!instruction.contains("mutation passed"), "{name}: {packet}");
            assert_eq!(
                packet["mutationToolError"]["schema"], MUTATION_TOOL_ERROR_SCHEMA,
                "{name}: {packet}"
            );
            assert_eq!(
                packet["mutationToolError"]["reason"], MUTATION_TOOL_ERROR_REASON,
                "{name}: {packet}"
            );
        } else {
            assert!(packet["mutationToolError"].is_null(), "{name}: {packet}");
        }
        if held {
            assert!(instruction.contains("hold"), "{name}: {packet}");
            assert!(
                instruction.contains("open the pull request"),
                "{name}: {packet}"
            );
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[cfg(unix)]
#[test]
fn finished_session_title_rejects_fifo_and_symlink_records_without_blocking() {
    // The detailed preset shows the wait, the round, the stop and the certificate.
    let mut model = Model::new("session-title-unsafe-records")
        .with_title_rule("{flag}{ticket-id} · {phase-key} {phase-value} · {status} · {title}");
    let run = finish_for_session_title(&mut model);
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let pr = dir.join("pull-request.json");
    let original_pr = dir.join("saved-pr.json");
    std::fs::write(&original_pr, r#"{"number":470}"#).unwrap();
    let assert_uncertified = |model: &mut Model, expected| {
        let started = std::time::Instant::now();
        let reply = model.one(Call::send("status"));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{reply}"
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["sessionTitle"], expected, "{reply}");
    };
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&pr)
            .status()
            .unwrap()
            .success()
    );
    assert_uncertified(&mut model, "⚠️ P5 Review · Export rows");
    std::fs::remove_file(&pr).unwrap();
    std::os::unix::fs::symlink(&original_pr, &pr).unwrap();
    assert_uncertified(&mut model, "⚠️ P5 Review · Export rows");
    std::fs::remove_file(&pr).unwrap();
    std::fs::copy(&original_pr, pr).unwrap();
    std::os::unix::fs::symlink(original_pr, dir.join("close-result.json")).unwrap();
    let status = model.one(Call::send("status"));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["sessionTitle"], "☑️ P5 Review · Export rows");
}

#[test]
fn personal_title_rule_never_reaches_the_builder_dispatch() {
    let mut model = Model::new("builder-title-rule")
        .with_personal_settings()
        .with_env(vec![("ADLC_NEXT_STEP_TABLE", "build-steps".into())]);
    let settings = ".git/personal/settings.json";
    // The builder dispatch comes at `test-first`, so test-first is on.
    model.replay(vec![Call::write(
        settings,
        r#"{"testFirst":{"mode":"on"}}"#,
    )]);
    let packet = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
    let next = |model: &mut Model| model.one(Call::send_with("next", json!({"id":"preferences"})));
    let baseline = next(&mut model);
    model.replay(vec![Call::write(
        settings,
        r#"{"pullRequest":{"titleRule":""}}"#,
    )]);
    assert_eq!(next(&mut model), baseline);
    model.replay(vec![Call::write(
        settings,
        r#"{"pullRequest":{"titleRule":"Start with a verb"}}"#,
    )]);
    // The title rule shapes the pull request title only; commit subjects keep their form.
    assert_eq!(next(&mut model), baseline);
    let brief = baseline["dispatch"]["brief"].as_str().unwrap();
    assert!(
        brief.contains(adlc::pull_request_step::COMMIT_SUBJECT_LINE),
        "{brief}"
    );
}

#[test]
fn every_logged_request_has_ms() {
    let mut model = Model::new("timing-every-request");
    let run = start(&mut model);
    model.one(Call::send("next"));
    finish(&mut model, &run, "stub-one");
    model.one(Call::send("status"));
    let entries: Vec<_> = model
        .log(&run)
        .into_iter()
        .filter(|entry| entry.get("request").is_some())
        .collect();
    assert_eq!(entries.len(), 4);
    for entry in entries {
        assert!(entry["ms"].as_u64().is_some(), "{entry}");
    }
}

#[test]
fn done_line_has_phases_and_commands() {
    let mut s =
        crate::scenario::Scenario::new("timing-build", false, "Synthetic metadata-only change");
    s.spec(
        &support::file_check("Cargo.toml"),
        &support::file_check("Cargo.lock"),
    );
    assert_eq!(s.done()["step"], "build");
    let reply = s.done();
    assert_eq!(reply["step"], "static-checks", "{reply}");
    let text = std::fs::read_to_string(s.state().join("log.jsonl")).unwrap();
    let entries: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let line = entries
        .iter()
        .rev()
        .find(|line| line["request"]["op"] == "done")
        .unwrap();
    assert!(line["phases"]["lock"].as_u64().is_some(), "{line}");
    assert!(line["phases"]["check"].as_u64().is_some(), "{line}");
    assert!(line["phases"]["packet"].as_u64().is_some(), "{line}");
    assert!(line.get("commandsDropped").is_none(), "{line}");
    let commands = line["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 3);
    for (command, kind, id) in [
        (&commands[0], "check", "check-1"),
        (&commands[1], "check", "check-2"),
        (&commands[2], "test", "test"),
    ] {
        assert_eq!(command["step"], "build");
        assert_eq!(command["kind"], kind);
        assert_eq!(command["id"], id);
        assert_eq!(command["exit"], 0);
        assert!(command["ms"].as_u64().is_some());
        // A command that ran has the key of its text, never the text.
        let key = command["key"].as_str().unwrap();
        assert!(
            key.len() == 12 && key.chars().all(|c| c.is_ascii_hexdigit()),
            "{command}"
        );
        let tree = command["tree"].as_str().unwrap();
        assert!(
            tree.len() == 12 && tree.chars().all(|c| c.is_ascii_hexdigit()),
            "{command}"
        );
        if kind == "test" && command.get("buildMs").is_some() {
            let build = command["buildMs"].as_u64().unwrap();
            let test = command["testMs"].as_u64().unwrap();
            assert_eq!(build + test, command["ms"].as_u64().unwrap(), "{command}");
            assert_eq!(command.as_object().unwrap().len(), 9);
        } else {
            assert!(command.get("buildMs").is_none(), "{command}");
            assert!(command.get("testMs").is_none(), "{command}");
            assert_eq!(command.as_object().unwrap().len(), 7);
        }
    }
}

#[test]
fn refusal_cause_is_logged_and_the_reply_is_unchanged() {
    let mut model = Model::new("timing-refusal");
    let run = start(&mut model);
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "not-ready");
    let keys: Vec<_> = reply["refusal"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["audience", "code", "message", "next"]);
    assert_eq!(reply["refusal"]["audience"], "agent");
    let log = model.log(&run);
    assert_eq!(log.last().unwrap()["cause"], "unclassified");
    let reply = model.one(Call::send_with("done", json!({"step":"stub-three"})));
    assert_refusal(&reply, "wrong-step");
    assert_eq!(model.log(&run).last().unwrap()["cause"], "wrong-step");
}

#[test]
fn refusal_before_state_is_saved_is_logged() {
    let mut model = Model::new("refused-before-save");
    let run = start(&mut model);
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let state = std::fs::read(dir.join("state.json")).unwrap();
    let lines = model.log(&run).len();
    std::fs::write(
        dir.join("step-table.json"),
        r#"{"name":"planning","steps":["plan"]}"#,
    )
    .unwrap();
    let reply = model.one(Call::send("next"));
    assert_refusal(&reply, "table-mismatch");
    let log = model.log(&run);
    assert_eq!(log.len(), lines + 1, "{log:?}");
    let line = log.last().unwrap();
    assert_eq!(line["request"]["op"], "next", "{line}");
    assert_eq!(line["reply"]["refusal"], reply["refusal"], "{line}");
    assert_eq!(line["cause"], "table-mismatch", "{line}");
    assert!(line["ms"].as_u64().is_some(), "{line}");
    assert_eq!(std::fs::read(dir.join("state.json")).unwrap(), state);
}

#[test]
fn status_reports_step_timing_and_old_logs_are_unknown() {
    let mut s =
        crate::scenario::Scenario::new("timing-status", false, "Synthetic metadata-only change");
    s.spec(
        &support::file_check("Cargo.toml"),
        &support::file_check("Cargo.lock"),
    );
    assert_eq!(s.done()["step"], "build");
    assert_eq!(s.done()["step"], "static-checks");
    let status = s.ask("status", json!({}));
    let timing = &status["timing"]["build"];
    assert_eq!(timing["done"], 1, "{status}");
    assert_eq!(timing["refused"], 0);
    assert_eq!(timing["causes"], json!({}));
    assert_eq!(timing["commands"], json!({"test":1,"check":2}));
    assert!(timing["adlcMs"].as_u64().is_some());
    assert!(timing["wallMs"].as_u64().is_some());
    let path = s.state().join("log.jsonl");
    let old = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut entry: Value = serde_json::from_str(line).unwrap();
            if let Some(object) = entry.as_object_mut() {
                for key in [
                    "ms",
                    "phases",
                    "commands",
                    "commandsDropped",
                    "cause",
                    "causes",
                ] {
                    object.remove(key);
                }
            }
            entry.to_string() + "\n"
        })
        .collect::<String>();
    std::fs::write(&path, old).unwrap();
    let status = s.ask("status", json!({}));
    assert_eq!(status["timing"]["build"]["done"], 1);
    assert!(status["timing"]["build"]["adlcMs"].is_null(), "{status}");
    assert!(status["timing"]["build"]["commands"].is_null(), "{status}");
    std::fs::remove_file(&path).unwrap();
    assert!(s.ask("status", json!({}))["timing"].is_null());
}

fn start(model: &mut Model) -> String {
    let reply = model.one(Call::send_with(
        "start",
        json!({ "request": "Keep line breaks" }),
    ));
    assert_packet(&reply, "stub-one", [1, 3]);
    reply["run"].as_str().expect("run id").to_string()
}

fn finish(model: &mut Model, run: &str, step: &str) -> Value {
    let mut replies = model.replay(vec![
        Call::write(note_path(run, step), "finished\n"),
        Call::send("done"),
    ]);
    replies.remove(0)
}

#[cfg(unix)]
#[test]
fn notification_finish_is_sent_once_after_state_is_saved() {
    use crate::notifier::{Stub, events};
    let mut model = Model::new("notify-finish").with_personal_settings();
    let stub = Stub::new(
        &model.repo,
        true,
        "grep -q '\"status\": \"finished\"' .git/adlc-next/runs/*/state.json",
    );
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let run = start(&mut model);
    for step in ["stub-one", "stub-two", "stub-three"] {
        assert_eq!(finish(&mut model, &run, step)["ok"], true);
    }
    model.one(Call::send("status"));
    model.one(Call::send("done"));
    stub.expect(&model.repo, &["Keep line breaks finished"]);
    assert_eq!(events(model.log(&run)), vec![("finished".into(), true)]);
}

#[cfg(unix)]
#[test]
fn notification_handover_is_scrubbed_and_stop_notifies() {
    use crate::notifier::{Stub, events};
    let mut model = Model::new("notify-handover").with_personal_settings();
    let stub = Stub::new(&model.repo, true, "");
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let secret = format!("Bearer {}", "a".repeat(32));
    let started = model.one(Call::send_with("start", json!({
        "request": format!("Export\trows {secret} ``private_example()`` src/private.rs\nfn private_example() {{}}")
    })));
    let run = started["run"].as_str().unwrap();
    // The first set of tries ends in the automatic retry, which notifies no one.
    for _ in 0..5 {
        assert_refusal(&model.one(Call::send("done")), "not-ready");
    }
    assert_eq!(support::auto_retries(&model.repo, run, "stub-one"), 1);
    let reply = ask_for_a_design_decision(&mut model);
    assert_eq!(reply["questions"][0]["id"], "handover-stub-one", "{reply}");
    // A wait is left to the harness: ADLC sends nothing.
    model.one(Call::send("turn-ended"));
    stub.expect(&model.repo, &[]);
    model.one(Call::send("next"));
    let stopped = model.one(Call::send_with(
        "answer",
        json!({"question":"handover-stub-one","text":"stop"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    let text = "Export rows Bearer [redacted] stopped";
    stub.expect(&model.repo, &[text]);
    assert_eq!(events(model.log(run)), vec![("stopped".into(), true)]);
}

#[cfg(unix)]
#[test]
fn notification_hanging_program_does_not_fail_finish() {
    notification_unsuccessful_program("exec sleep 30", true);
}

#[cfg(unix)]
fn notification_unsuccessful_program(action: &str, hangs: bool) {
    use crate::notifier::{Stub, events};
    use std::time::{Duration, Instant};
    let mut model = Model::new("notify-failure").with_personal_settings();
    let stub = Stub::new(&model.repo, true, action);
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let run = start(&mut model);
    for step in ["stub-one", "stub-two"] {
        assert_eq!(finish(&mut model, &run, step)["ok"], true);
    }
    let now = Instant::now();
    assert_eq!(finish(&mut model, &run, "stub-three")["ok"], true);
    // The event is that finish returns before the hanging program ends (30 s). The bound leaves
    // room for a loaded host.
    assert!(
        now.elapsed() < Duration::from_secs(25),
        "{:?}",
        now.elapsed()
    );
    if hangs {
        assert!(now.elapsed() >= Duration::from_secs(5));
    }
    stub.expect(&model.repo, &["Keep line breaks finished"]);
    assert_eq!(events(model.log(&run)), vec![("finished".into(), false)]);
}

#[test]
fn start_then_three_stub_steps_in_order() {
    let mut model = Model::new("lifecycle-order");
    let run = start(&mut model);
    assert!(run.starts_with("T-"), "{run}");
    assert_packet(&model.one(Call::send("next")), "stub-one", [1, 3]);

    assert_packet(&finish(&mut model, &run, "stub-one"), "stub-two", [2, 3]);
    assert_packet(&finish(&mut model, &run, "stub-two"), "stub-three", [3, 3]);
    let last = finish(&mut model, &run, "stub-three");
    assert_eq!(last["ok"], true, "{last}");
    assert!(last["step"].is_null(), "{last}");
    assert_eq!(last["position"], json!([3, 3]));
    assert_eq!(last["waitingFor"], "owner");
    assert_eq!(last["mayWrite"], json!([]));
    assert_eq!(last["run"], run.as_str());

    let status = model.one(Call::send("status"));
    assert_eq!(status["finished"], true, "{status}");
}

#[test]
fn out_of_order_done_is_refused() {
    let mut model = Model::new("lifecycle-order-refused");
    start(&mut model);
    let reply = model.one(Call::send_with("done", json!({ "step": "stub-three" })));
    assert_refusal(&reply, "wrong-step");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("stub-one")
    );
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-one", "no step was skipped: {status}");
}

#[test]
fn done_before_start_is_refused_no_run() {
    let mut model = Model::new("lifecycle-no-run");
    let reply = model.one(Call::send("done"));
    assert_refusal(&reply, "no-run");
    assert!(reply["refusal"]["next"].as_str().unwrap().contains("start"));
    let reply = model.one(Call::send("next"));
    assert_refusal(&reply, "no-run");
}

#[test]
fn start_with_an_open_run_is_refused() {
    let mut model = Model::new("lifecycle-run-open");
    let run = start(&mut model);
    let reply = model.one(Call::send_with("start", json!({ "request": "again" })));
    assert_refusal(&reply, "run-open");
    assert!(reply["refusal"]["next"].as_str().unwrap().contains(&run));
}

#[test]
fn refused_unrelated_start_does_not_adopt_on_next() {
    let mut model = Model::new("lifecycle-refused-start-adoption");
    let run = start(&mut model);
    let refusal = model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    assert_refusal(&refusal, "run-open");

    model.replay(vec![
        Call::Kill,
        Call::Restart {
            session: "s-2".into(),
        },
    ]);
    for op in ["next", "done", "answer"] {
        let reply = model.one(Call::send(op));
        assert_refusal(&reply, "resume-confirmation-required");
        assert!(reply.get("sessionTitle").is_none(), "{reply}");
    }
    let ended = model.one(Call::send("turn-ended"));
    assert!(ended.get("nudge").is_none_or(Value::is_null), "{ended}");
    let status = model.one(Call::send_with("status", json!({"session":"s-1"})));
    assert_eq!(status["session"], "s-1", "{status}");
    assert!(
        model
            .log(&run)
            .iter()
            .all(|entry| entry["event"] != "session-adopted"),
        "the refused start must not adopt the run"
    );
}

#[test]
fn refused_same_request_can_still_resume_from_a_new_session() {
    let mut model = Model::new("lifecycle-same-request-resume");
    let run = start(&mut model);
    let reply = model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":" Keep line breaks "}),
    ));
    assert_refusal(&reply, "run-open");
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_packet(&next, "stub-one", [1, 3]);
    assert_eq!(next["run"], run);
}

#[test]
fn blocked_session_descendants_cannot_adopt_but_holder_can_continue() {
    let mut model = Model::new("lifecycle-blocked-descendant");
    start(&mut model);
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    let recorded = model.one(Call::send_with(
        "tool-before",
        json!({"session":"child","parentSession":"s-2","tool":"read","args":{}}),
    ));
    assert_eq!(recorded["decision"], "allow", "{recorded}");
    for op in ["next", "done", "answer"] {
        let reply = model.one(Call::send_with(op, json!({"session":"child"})));
        assert_refusal(&reply, "resume-confirmation-required");
    }
    let holder = model.one(Call::send_with("next", json!({"session":"s-1"})));
    assert_packet(&holder, "stub-one", [1, 3]);
}

#[test]
fn sibling_cannot_adopt_through_a_blocked_sessions_parent() {
    let mut model = Model::new("lifecycle-blocked-sibling");
    start(&mut model);
    for session in ["s-2", "sibling"] {
        let reply = model.one(Call::send_with(
            "tool-before",
            json!({"session":session,"parentSession":"other-root","tool":"read","args":{}}),
        ));
        assert_eq!(reply["decision"], "allow", "{reply}");
    }
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    let next = model.one(Call::send_with("next", json!({"session":"sibling"})));
    assert_refusal(&next, "resume-confirmation-required");
    assert!(
        next["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("session whose start was refused"),
        "{next}"
    );
    let guard = model.one(Call::send_with(
        "tool-before",
        json!({"session":"s-2","parentSession":"other-root","tool":"bash","args":{"command":"git fetch"}}),
    ));
    assert_eq!(guard["decision"], "allow", "{guard}");
}

#[test]
fn later_calls_stay_blocked_if_an_inflight_call_adopted_first() {
    let mut model = Model::new("lifecycle-blocked-inflight-adoption");
    let run = start(&mut model);
    let refused = model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    assert_refusal(&refused, "run-open");
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    // The earlier call may finish after the conflict was recorded.
    state["session"] = json!("s-2");
    state["root_session"] = json!("s-2");
    state["sessions"] = json!(["s-1", "s-2"]);
    std::fs::write(path, state.to_string()).unwrap();
    for op in ["next", "done", "answer"] {
        let reply = model.one(Call::send_with(op, json!({"session":"s-2"})));
        assert_refusal(&reply, "resume-confirmation-required");
        assert!(reply.get("sessionTitle").is_none(), "{reply}");
    }
}

#[test]
fn cyclic_and_overlong_ancestry_keep_a_block_after_repair() {
    for kind in ["cycle", "depth"] {
        let mut model = Model::new(&format!("lifecycle-start-{kind}"));
        let run = start(&mut model);
        let common = model.repo.join(".git");
        if kind == "cycle" {
            adlc::state::record_parent(&common, "s-2", "link").unwrap();
            adlc::state::record_parent(&common, "link", "s-2").unwrap();
        } else {
            adlc::state::record_parent(&common, "s-2", "parent-0").unwrap();
            for index in 0..34 {
                adlc::state::record_parent(
                    &common,
                    &format!("parent-{index}"),
                    &format!("parent-{}", index + 1),
                )
                .unwrap();
            }
        }
        let refused = model.one(Call::send_with(
            "start",
            json!({"session":"s-2", "request":"Change a different feature"}),
        ));
        assert_eq!(refused["ok"], false, "{kind}: {refused}");
        let name: String = "s-2".bytes().map(|byte| format!("{byte:02x}")).collect();
        std::fs::remove_file(common.join("adlc-next/sessions").join(name)).unwrap();
        model.replay(vec![Call::Restart {
            session: "s-2".into(),
        }]);
        let next = model.one(Call::send("next"));
        assert_refusal(&next, "resume-confirmation-required");
        assert!(
            model
                .log(&run)
                .iter()
                .all(|entry| entry["event"] != "session-adopted")
        );
    }
}

#[test]
fn damaged_adoption_policy_never_allows_a_resume() {
    let mut model = Model::new("lifecycle-damaged-adoption-policy");
    let run = start(&mut model);
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/adoption-policy.json"));
    let original = std::fs::read(&path).unwrap();
    for invalid in ["{}", "not-json"] {
        std::fs::write(&path, invalid).unwrap();
        let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
        assert_eq!(next["ok"], false, "{next}");
        assert!(next.get("sessionTitle").is_none(), "{next}");
        let guard = model.one(Call::send_with(
            "tool-before",
            json!({"session":"s-2","tool":"write","args":{"filePath":"src/new.txt","content":"note"}}),
        ));
        assert_eq!(guard["decision"], "deny", "{guard}");
    }
    std::fs::remove_file(&path).unwrap();
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(next["ok"], false, "{next}");
    let guard = model.one(Call::send_with(
        "tool-before",
        json!({"session":"s-2","tool":"write","args":{"filePath":"src/new.txt","content":"note"}}),
    ));
    assert_eq!(guard["decision"], "deny", "{guard}");
    std::fs::write(path, original).unwrap();
    assert!(
        model
            .log(&run)
            .iter()
            .all(|entry| entry["event"] != "session-adopted")
    );
}

#[test]
fn done_before_write_is_not_ready_then_accepted() {
    let mut model = Model::new("lifecycle-not-ready");
    let run = start(&mut model);
    // One turn: `done` arrives before the write that makes it true.
    let replies = model.replay(vec![
        Call::send("done"),
        Call::write(note_path(&run, "stub-one"), "finished\n"),
        Call::send("done"),
    ]);
    assert_eq!(replies.len(), 2);
    assert_refusal(&replies[0], "not-ready");
    assert_packet(&replies[1], "stub-two", [2, 3]);
    let status = model.one(Call::send("status"));
    assert_eq!(status["step"], "stub-two", "{status}");
    assert_eq!(status["flail"]["count"], 0, "{status}");
}

#[test]
fn a_held_run_reopens_after_a_same_patch_rebase_and_refuses_another_patch() {
    let origin = adlc_conformance::fixture::Scratch::temp("held-rebase-origin");
    support::git(origin.path(), &["init", "--bare", "--quiet"]);
    let model = Model::signal_driven("held-rebase");
    let settings = model.repo.join(".git/personal/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        r#"{"pullRequest":{"hold":true},"notify":{"waiting":false}}"#,
    )
    .unwrap();
    let mut model = model.with_personal_settings();
    let manifest = |version: &str| {
        format!("{{\n  \"name\": \"web\",\n  \"dependencies\": {{ \"vite\": \"{version}\" }}\n}}\n")
    };
    let lock = |version: &str| format!("packages:\n  /vite@{version}: {{}}\n");
    std::fs::write(model.repo.join("package.json"), manifest("7.3.6")).unwrap();
    std::fs::write(model.repo.join("pnpm-lock.yaml"), lock("7.3.6")).unwrap();
    let commit_all = |model: &Model, message: &str| {
        support::git(&model.repo, &["add", "package.json", "pnpm-lock.yaml"]);
        support::git(&model.repo, &["commit", "--no-gpg-sign", "-qm", message]);
    };
    support::git(&model.repo, &["add", ".adlc/config.json"]);
    commit_all(&model, "Base dependency");
    support::git(
        &model.repo,
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    support::git(
        &model.repo,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    support::git(&model.repo, &["fetch", "--quiet", "origin"]);
    support::git(
        &model.repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    support::git(&model.repo, &["switch", "--quiet", "-c", "change"]);
    let fields = json!({
        "request":"Bump vite to 7.3.8",
        "capabilities":{"judgeDispatch":true}
    });
    let refused = model.one(Call::send_with("start", fields.clone()));
    let brief = refused["refusal"]["dispatch"]["brief"].as_str().unwrap();
    let packet = brief
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it."))
        .map(|(path, _)| std::path::PathBuf::from(path))
        .expect("the judge brief names the packet file");
    let id = packet.file_stem().unwrap().to_str().unwrap().to_owned();
    let verdicts = json!({"verdicts":[
        {"signal":"behavior-change","verdict":"none","reason":"A dependency version changes"},
        {"signal":"unclear-request","verdict":"none","reason":"The request is clear"}
    ]})
    .to_string();
    let mut again = fields;
    again["judgeReplies"] = json!({id: verdicts});
    let started = model.one(Call::send_with("start", again));
    assert_eq!(started["step"], "minimal", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    std::fs::write(model.repo.join("package.json"), manifest("7.3.8")).unwrap();
    std::fs::write(model.repo.join("pnpm-lock.yaml"), lock("7.3.8")).unwrap();
    commit_all(&model, "Bump vite");
    for expected in ["static-checks", "advisory-check"] {
        let reply = model.one(Call::send("done"));
        assert_eq!(reply["step"], expected, "{reply}");
    }
    let finished = model.one(Call::send("done"));
    assert_eq!(finished["ok"], true, "{finished}");
    assert!(finished["step"].is_null(), "{finished}");
    let dir = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let state = || -> Value { serde_json::from_slice(&std::fs::read(&dir).unwrap()).unwrap() };
    assert_eq!(state()["status"], "finished");
    assert_eq!(state()["pullRequestHeld"], true);
    let chain = adlc_evidence::read_chain(&model.repo, &run).unwrap();
    let certified_statement: adlc_evidence::Statement =
        serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert_eq!(certified_statement.predicate.step, "certificate");
    let certified = certified_statement.subject[0].digest.git_commit.clone();
    let patch = certified_statement.subject[0]
        .digest
        .patch_id
        .clone()
        .expect("the certificate has a patch id");
    // Origin's main moves on, and the owner rebases the run branch onto it.
    support::git(&model.repo, &["switch", "--quiet", "main"]);
    std::fs::write(model.repo.join("merged.txt"), "Merged\n").unwrap();
    support::git(&model.repo, &["add", "merged.txt"]);
    support::git(
        &model.repo,
        &["commit", "--no-gpg-sign", "-qm", "Merge another change"],
    );
    support::git(&model.repo, &["push", "--quiet", "origin", "main"]);
    support::git(&model.repo, &["switch", "--quiet", "change"]);
    support::git(&model.repo, &["fetch", "--quiet", "origin"]);
    let release = json!({"overrides":[{"key":"pullRequest.hold","value":"false","quote":"open the pull request"}]});
    // A rebase that adds another change to the patch still refuses.
    std::fs::write(model.repo.join("package.json"), manifest("7.3.9")).unwrap();
    std::fs::write(model.repo.join("pnpm-lock.yaml"), lock("7.3.9")).unwrap();
    commit_all(&model, "Change the dependency again");
    support::git(&model.repo, &["rebase", "--quiet", "origin/main"]);
    let changed_head = support::git(&model.repo, &["rev-parse", "HEAD"]);
    assert_ne!(changed_head, certified);
    let refused = model.one(Call::send_with("next", release.clone()));
    assert_eq!(
        refused["refusal"]["code"], "pull-request-moved",
        "{refused}"
    );
    assert_eq!(state()["status"], "finished");
    // A clean rebase of the same patch reopens the run at the certificate step.
    support::git(&model.repo, &["reset", "--quiet", "--hard", &certified]);
    support::git(&model.repo, &["rebase", "--quiet", "origin/main"]);
    let rebased = support::git(&model.repo, &["rev-parse", "HEAD"]);
    assert_ne!(rebased, certified);
    support::git(
        &model.repo,
        &["push", "--quiet", "--force", "origin", "change"],
    );
    let reopened = model.one(Call::send_with("next", release));
    assert_eq!(reopened["ok"], true, "{reopened}");
    assert_eq!(reopened["step"], "pull-request", "{reopened}");
    assert_eq!(state()["status"], "open");
    assert_eq!(state()["certificateDeferred"], true);
    assert_ne!(state()["pullRequestHeld"], true);
    // The pull-request done writes the new certificate before it checks the pull request.
    let done = model.one(Call::send("done"));
    assert_eq!(done["ok"], false, "{done}");
    let chain = adlc_evidence::read_chain(&model.repo, &run).unwrap();
    let rebuilt: adlc_evidence::Statement =
        serde_json::from_slice(&chain.last().unwrap().1).unwrap();
    assert_eq!(rebuilt.predicate.step, "certificate");
    let new_certified = &rebuilt.subject[0].digest.git_commit;
    assert_ne!(new_certified, &certified);
    assert_eq!(
        rebuilt.subject[0].digest.patch_id.as_deref(),
        Some(patch.as_str())
    );
    let head = support::git(&model.repo, &["rev-parse", "HEAD"]);
    support::git(
        &model.repo,
        &["merge-base", "--is-ancestor", &rebased, &head],
    );
    assert_eq!(new_certified, &head);
}

#[test]
fn status_does_not_adopt_another_session() {
    assert_read_does_not_adopt("status");
}

fn assert_read_does_not_adopt(op: &str) {
    let mut model = Model::new(&format!("lifecycle-read-{op}"));
    let run = start(&mut model);
    let path = model
        .repo
        .join(".git/adlc-next/runs")
        .join(&run)
        .join("state.json");
    let before: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let reply = model.one(Call::send_with(op, json!({"session":"s-2"})));
    assert_eq!(reply["ok"], true, "{reply}");
    let after: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(after["session"], "s-1", "{after}");
    for field in ["sessions", "builder", "builderStep"] {
        assert_eq!(after[field], before[field], "{field} changed");
    }
    assert!(
        model
            .log(&run)
            .iter()
            .all(|entry| entry["event"] != "session-adopted")
    );
    let status = model.one(Call::send("status"));
    assert_eq!(status["session"], "s-1", "{status}");
}

#[test]
fn kill_mid_step_resumes_with_new_session() {
    let mut model = Model::new("lifecycle-kill");
    let run = start(&mut model);
    assert_packet(&finish(&mut model, &run, "stub-one"), "stub-two", [2, 3]);

    model.replay(vec![
        Call::Kill,
        Call::Restart {
            session: "s-2".into(),
        },
    ]);
    let resumed = model.one(Call::send("next"));
    assert_packet(&resumed, "stub-two", [2, 3]);
    assert_eq!(resumed["sessionTitle"], "Keep line breaks");
    assert_eq!(resumed["run"], run.as_str());
    let status = model.one(Call::send("status"));
    assert_eq!(status["session"], "s-2", "{status}");
    assert_eq!(status["step"], "stub-two", "{status}");
    assert_eq!(status["sessionTitle"], resumed["sessionTitle"]);

    let log = model.log(&run);
    let exchanges: Vec<&Value> = log.iter().filter(|e| e.get("request").is_some()).collect();
    // start, done, next, status (the restart sent nothing).
    assert_eq!(exchanges.len(), 4, "{log:?}");
    assert!(exchanges.iter().all(|e| e["reply"].is_object()));
    let adopted: Vec<&Value> = log
        .iter()
        .filter(|e| e["event"] == "session-adopted")
        .collect();
    assert_eq!(adopted.len(), 1, "{log:?}");
    assert_eq!(adopted[0]["from"], "s-1");
    assert_eq!(adopted[0]["to"], "s-2");
}

#[test]
fn flail_counter_ends_the_run_after_the_automatic_retry() {
    let mut model = Model::new("lifecycle-flail");
    let run = start(&mut model);
    // The first times the tries run out, ADLC gives the agent automatic rounds and asks
    // no one.
    let rounds = adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT as usize;
    for _ in 0..3 * rounds {
        assert_refusal(&model.one(Call::send("done")), "not-ready");
    }
    assert_eq!(support::auto_retries(&model.repo, &run, "stub-one"), rounds);
    let next = model.one(Call::send("next"));
    assert_eq!(next["waitingFor"], "agent", "{next}");
    assert!(next["questions"].is_null(), "{next}");
    // The second time, ADLC ends the run and asks no one (contract §7.2, "Rules for
    // `done`: an unresolved end").
    let first = model.one(Call::send("done"));
    assert_refusal(&first, "not-ready");
    let second = model.one(Call::send("done"));
    assert_refusal(&second, "not-ready");
    let third = model.one(Call::send("done"));
    assert_refusal(&third, "not-ready");
    assert_eq!(support::auto_retries(&model.repo, &run, "stub-one"), rounds);
    let next_action = third["refusal"]["next"].as_str().unwrap();
    assert!(next_action.contains("asks no question"), "{next_action}");
    assert!(!next_action.contains("handover-stub-one"), "{next_action}");

    let next = model.one(Call::send("next"));
    assert!(next["step"].is_null(), "{next}");
    assert!(next["questions"].is_null(), "{next}");
    let status = model.one(Call::send("status"));
    assert_eq!(status["status"], "stopped", "{status}");
    assert_eq!(status["stopped"]["by"], "core", "{status}");
    assert!(status["handover"].is_null(), "{status}");
    let report = status["stopped"]["report"].as_str().unwrap();
    assert!(next_action.ends_with(report), "{next_action}");
    assert!(
        report.contains("These steps did not run: `stub-two`"),
        "{report}"
    );
    let log = model.log(&run);
    let ended: Vec<&Value> = log
        .iter()
        .filter(|event| event["event"] == "unresolved")
        .collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(ended[0]["by"], "core", "{ended:?}");

    let stopped = model.one(Call::send("done"));
    assert_refusal(&stopped, "run-stopped");
}

#[test]
fn answer_uses_reply_when_text_is_missing() {
    let mut model = Model::new("lifecycle-answer-reply");
    let run = start(&mut model);
    // The first set of tries ends in the automatic retry. A design decision then asks the owner.
    for _ in 0..5 {
        model.one(Call::send("done"));
    }
    ask_for_a_design_decision(&mut model);
    for text in [Value::Null, json!(["retry"])] {
        let invalid = model.one(Call::send_with(
            "answer",
            json!({ "question": "handover-stub-one", "text": text, "reply": "retry" }),
        ));
        assert_refusal(&invalid, "bad-request");
    }
    let answer = model.one(Call::send_with(
        "answer",
        json!({ "question": "handover-stub-one", "reply": "retry" }),
    ));
    assert_eq!(answer["ok"], true, "{answer}");
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let state: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(state["answers"][0]["text"], "retry", "{state}");
}

#[test]
fn every_request_and_answer_is_logged() {
    let mut model = Model::new("lifecycle-log");
    let run = start(&mut model);
    // The first set of tries ends in the automatic retry. A design decision then asks the owner.
    for _ in 0..5 {
        model.one(Call::send("done"));
    }
    ask_for_a_design_decision(&mut model);
    let answer = model.one(Call::send_with(
        "answer",
        json!({ "question": "handover-stub-one", "text": "retry" }),
    ));
    assert_eq!(answer["ok"], true, "{answer}");
    let odd = model.one(Call::send_with(
        "answer",
        json!({ "question": "no-such-question", "text": "  Exactly   this  " }),
    ));
    assert_refusal(&odd, "unknown-question");

    let log = model.log(&run);
    let exchanges: Vec<&Value> = log.iter().filter(|e| e.get("request").is_some()).collect();
    assert_eq!(exchanges.len(), 9, "start, 6 done, 2 answers: {log:?}");
    assert_eq!(exchanges[0]["request"]["op"], "start");
    assert_eq!(exchanges[7]["request"]["text"], "retry");
    assert_eq!(exchanges[7]["reply"]["ok"], true);
    assert_eq!(exchanges[8]["request"]["text"], "  Exactly   this  ");
    assert_eq!(exchanges[8]["reply"]["refusal"]["code"], "unknown-question");
    assert_eq!(support::auto_retries(&model.repo, &run, "stub-one"), 1);
    assert!(exchanges.iter().all(|e| e["ts"].is_number()));
}

/// A GitHub stand-in for the old-core start notice: it answers the release list from a file
/// and logs each call.
#[cfg(unix)]
struct OldCoreTools {
    _tools: adlc_conformance::fixture::Scratch,
    gh: std::path::PathBuf,
    wrapper: std::path::PathBuf,
    releases: std::path::PathBuf,
    compare: std::path::PathBuf,
    advisories: std::path::PathBuf,
    log: std::path::PathBuf,
    state: std::path::PathBuf,
    repos: std::path::PathBuf,
}

#[cfg(unix)]
impl OldCoreTools {
    fn new(label: &str) -> Self {
        let tools = support::tool_dir(label);
        let gh = tools.path.join("gh");
        let wrapper = tools.path.join("serve-core");
        let releases = tools.path.join("releases.json");
        let compare = tools.path.join("compare.json");
        let advisories = tools.path.join("advisories.json");
        let log = tools.path.join("gh.log");
        let version = env!("CARGO_PKG_VERSION");
        let list = format!(
            r#"[{{"tag_name":"v0.2.0","draft":false,"prerelease":true,"published_at":"2026-12-21T00:00:00Z","assets":[]}},{{"tag_name":"v{version}","draft":false,"prerelease":true,"published_at":"2026-12-18T00:00:00Z","assets":[]}}]"#
        );
        std::fs::write(&releases, format!("{list}\n")).unwrap();
        std::fs::write(
            &compare,
            "{\"behind\":3,\"total\":3,\"files\":[\"crates/adlc/src/steps.rs\"]}\n",
        )
        .unwrap();
        support::write_executable(
            &gh,
            "#!/bin/sh\nif [ \"$1\" != api ]; then exit 1; fi\nprintf '%s\\n' \"$2\" >> \"$FAKE_GH_LOG\"\ncase \"$2\" in\n  repos/mentimeter/adlc-next/releases*)\n    IFS= read -r body < \"$FAKE_GH_RELEASES\"\n    printf '%s\\n' \"$body\" ;;\n  repos/mentimeter/adlc-next/compare/*)\n    IFS= read -r body < \"$FAKE_GH_COMPARE\"\n    printf '%s\\n' \"$body\" ;;\n  repos/mentimeter/adlc-next/contents/release/advisories.json*)\n    [ -f \"$FAKE_GH_ADVISORIES\" ] || exit 1\n    IFS= read -r body < \"$FAKE_GH_ADVISORIES\"\n    printf '%s\\n' \"$body\" ;;\n  *) exit 1 ;;\nesac\n",
            0o755,
        );
        support::write_executable(
            &wrapper,
            &format!(
                "#!/bin/sh\nunset CARGO_MANIFEST_DIR\nexec '{}' \"$@\"\n",
                support::BIN
            ),
            0o755,
        );
        Self {
            state: tools.path.join("state"),
            repos: tools.path.join("repos.json"),
            _tools: tools,
            gh,
            wrapper,
            releases,
            compare,
            advisories,
            log,
        }
    }

    fn serve(&self, repo: &run_documents_fixture::Repo) -> adlc_conformance::core::Serve {
        let repo_text = repo.0.to_string_lossy().into_owned();
        let env = [
            ("ADLC_NEXT_STEP_TABLE", "stubs".to_string()),
            ("HOME", repo_text.clone()),
            (
                "XDG_CONFIG_HOME",
                repo.0.join("home-config").to_string_lossy().into_owned(),
            ),
            ("XDG_STATE_HOME", self.state.to_string_lossy().into_owned()),
            ("ADLC_NEXT_REPOS", self.repos.to_string_lossy().into_owned()),
            ("ADLC_NEXT_GH", self.gh.to_string_lossy().into_owned()),
            ("GH_TOKEN", "synthetic-read-value".to_string()),
            (
                "FAKE_GH_RELEASES",
                self.releases.to_string_lossy().into_owned(),
            ),
            (
                "FAKE_GH_COMPARE",
                self.compare.to_string_lossy().into_owned(),
            ),
            (
                "FAKE_GH_ADVISORIES",
                self.advisories.to_string_lossy().into_owned(),
            ),
            ("FAKE_GH_LOG", self.log.to_string_lossy().into_owned()),
            (
                "GIT_CONFIG_GLOBAL",
                repo.0.join("absent-global").to_string_lossy().into_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
            ("GIT_CONFIG_COUNT", "0".to_string()),
        ];
        let env: Vec<(&str, &str)> = env
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        adlc_conformance::core::Serve::start_with_env(&self.wrapper, &repo.0, &env).unwrap()
    }
}

#[cfg(unix)]
fn old_core_start(serve: &mut adlc_conformance::core::Serve) -> Value {
    serve
        .ask(
            &json!({"id":"start","session":"old-core","op":"start","request":"Keep line breaks"})
                .to_string(),
            std::time::Duration::from_secs(30),
        )
        .unwrap()
}

#[cfg(unix)]
#[test]
fn start_shows_when_the_core_is_behind_main() {
    let tools = OldCoreTools::new("old-core-behind");
    // The public advisories file names a minimum above this core.
    std::fs::write(
        &tools.advisories,
        r#"{"schema":"adlc.advisories/1","advisories":[{"id":"minimum-9","kind":"minimum","version":"9.0.0","summary":"Versions below 9.0.0 cannot read new run records."}]}"#,
    )
    .unwrap();
    let repo = run_documents_fixture::Repo::new("old-core-behind-repo");
    // The run base's update settings name one more advisories file.
    std::fs::write(
        repo.0.join(".adlc/updates.json"),
        r#"{"schema":"adlc.updates/1","advisories":{"repository":"example-org/example-private","path":"advisories.json"}}"#,
    )
    .unwrap();
    repo.git(&["add", "-f", ".adlc/updates.json"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "update settings"]);
    // A check file that cannot be written: start still asks GitHub only once for each read.
    std::fs::create_dir_all(&tools.state).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tools.state, std::fs::Permissions::from_mode(0o555)).unwrap();
    }
    let mut serve = tools.serve(&repo);
    let reply = old_core_start(&mut serve);
    assert_eq!(reply["ok"], true, "{reply}");
    let notice = reply["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains(
            "This core is from Dec 18; v0.2.0 is from Dec 21 and has 3 more commits. Run adlc-next update v0.2.0 --yes in the shell."
        ),
        "{reply}"
    );
    assert!(
        notice.contains(&format!(
            "An advisory names this core, adlc-next {}: minimum-9 (below the minimum version 9.0.0): \"Versions below 9.0.0 cannot read new run records.\" Run adlc-next update v0.2.0 --yes in the shell.",
            env!("CARGO_PKG_VERSION")
        )),
        "{reply}"
    );
    let calls = std::fs::read_to_string(&tools.log).unwrap();
    assert_eq!(calls.lines().count(), 4, "{calls}");
    assert!(
        calls.contains("repos/mentimeter/adlc-next/contents/release/advisories.json?ref=main"),
        "{calls}"
    );
    assert!(
        calls.contains("repos/example-org/example-private/contents/advisories.json"),
        "{calls}"
    );
    assert!(
        calls.contains("repos/mentimeter/adlc-next/releases?per_page=20"),
        "{calls}"
    );
    assert!(
        calls.contains("repos/mentimeter/adlc-next/compare/v"),
        "{calls}"
    );
}

#[cfg(unix)]
#[test]
fn blocker_handover_shows_when_the_core_is_behind_main() {
    let tools = OldCoreTools::new("old-core-blocker");
    let repo = run_documents_fixture::Repo::new("old-core-blocker-repo");
    let mut serve = tools.serve(&repo);
    let reply = old_core_start(&mut serve);
    assert_eq!(reply["ok"], true, "{reply}");
    for n in 0..5 {
        let done = serve
            .ask(
                &json!({"id":format!("done-{n}"),"session":"old-core","op":"done"}).to_string(),
                std::time::Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(done["refusal"]["code"], "not-ready", "{done}");
    }
    let blocker = serve
        .ask(
            &json!({"id":"blocker","session":"old-core","op":"done","reason":DESIGN_DECISION})
                .to_string(),
            std::time::Duration::from_secs(30),
        )
        .unwrap();
    let text = blocker["questions"][0]["text"].as_str().unwrap_or_default();
    assert!(
        text.contains("This core is from Dec 18; v0.2.0 is from Dec 21 and has 3 more commits."),
        "{blocker}"
    );
    // Step `stub-one` is not in the step map, so no changed-module line appears.
    assert!(!text.contains("A newer commit changes"), "{blocker}");
    let calls = std::fs::read_to_string(&tools.log).unwrap();
    assert_eq!(
        calls.lines().count(),
        3,
        "the blocker handover read GitHub again: {calls}"
    );
}

#[cfg(unix)]
#[test]
fn a_fresh_update_check_makes_no_network_read() {
    let tools = OldCoreTools::new("old-core-cache");
    let first_repo = run_documents_fixture::Repo::new("old-core-cache-first");
    let mut serve = tools.serve(&first_repo);
    let first = old_core_start(&mut serve);
    assert!(
        first["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("This core is from Dec 18"),
        "{first}"
    );
    assert!(tools.log.exists());
    std::fs::remove_file(&tools.log).unwrap();
    let second_repo = run_documents_fixture::Repo::new("old-core-cache-second");
    let mut serve = tools.serve(&second_repo);
    let second = old_core_start(&mut serve);
    let notice = second["notice"].as_str().unwrap_or_default();
    assert!(
        notice.contains("This core is from Dec 18; v0.2.0 is from Dec 21 and has 3 more commits."),
        "{second}"
    );
    assert!(
        !tools.log.exists(),
        "the fresh update check read GitHub again: {}",
        std::fs::read_to_string(&tools.log).unwrap_or_default()
    );
}

#[test]
fn blocked_resume_does_not_adopt_a_closed_run() {
    let mut model = Model::new("lifecycle-blocked-closed");
    let run = start(&mut model);
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["status"] = json!("stopped");
    std::fs::write(&path, state.to_string()).unwrap();
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_refusal(&next, "run-closed");
    assert!(next.get("sessionTitle").is_none(), "{next}");
    assert!(
        model
            .log(&run)
            .iter()
            .all(|entry| entry["event"] != "session-adopted")
    );
}
