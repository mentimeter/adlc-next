//! A run from `start` to the end, driven by the scripted stand-in model
//! against `adlc-next serve`.

mod support;

use serde_json::{Value, json};
use support::model::{Call, Model, assert_packet, assert_refusal, note_path};

#[path = "support/run_documents.rs"]
mod run_documents_fixture;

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
    let folder = repo.0.join(format!(".adlc/changes/{run}"));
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
fn signal_driven_start_records_the_repair_commit_as_its_base() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-signal-base");
    let mut serve = repo.serve("signals-fixture");
    let reply = ask(&mut serve, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(
        reply["notice"]
            .as_str()
            .unwrap()
            .contains("repaired and committed"),
        "{reply}"
    );
    let run = reply["run"].as_str().unwrap();
    let base =
        std::fs::read_to_string(repo.0.join(format!(".git/adlc-next/runs/{run}/base"))).unwrap();
    assert_eq!(base, repo.git(&["rev-parse", "HEAD"]));
}

#[test]
fn normal_ignore_repair_on_a_topic_branch_is_not_existing_work() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-setup-only");
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    repo.git(&["switch", "-c", "feature"]);
    let mut serve = repo.serve("signals-fixture");
    let reply = ask(&mut serve, "start");
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap();
    let state: Value = serde_json::from_slice(
        &std::fs::read(repo.0.join(format!(".git/adlc-next/runs/{run}/state.json"))).unwrap(),
    )
    .unwrap();
    assert!(state.get("existingWork").is_none(), "{state}");
    assert_eq!(
        std::fs::read_to_string(repo.0.join(format!(".git/adlc-next/runs/{run}/base"))).unwrap(),
        repo.git(&["rev-parse", "HEAD"])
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

#[test]
fn start_does_not_commit_an_untracked_self_ignoring_root_ignore_file() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-untracked-self-ignoring-root");
    repo.git(&["rm", ".gitignore"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Remove ignore"]);
    let ignore = ".adlc/*\n.gitignore\n";
    std::fs::write(repo.0.join(".gitignore"), ignore).unwrap();
    std::fs::create_dir_all(repo.0.join(".opencode")).unwrap();
    std::fs::write(repo.0.join(".opencode/.gitignore"), ".gitignore\n").unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("signals-fixture");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "uncommitted-changes");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains(".gitignore"),
        "{reply}"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(
        std::fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
        ignore
    );
}

#[test]
fn start_does_not_repair_with_an_alternate_index() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-alternate-index");
    let alternate = repo.0.join(".git/alternate-index");
    std::fs::copy(repo.0.join(".git/index"), &alternate).unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let before = std::fs::read(&alternate).unwrap();
    let mut serve = adlc_conformance::core::Serve::start_with_env(
        std::path::Path::new(support::BIN),
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "stubs"),
            ("GIT_INDEX_FILE", alternate.to_str().unwrap()),
        ],
    )
    .unwrap();
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-check");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("GIT_INDEX_FILE"),
        "{reply}"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(std::fs::read(&alternate).unwrap(), before);
    assert_eq!(
        std::fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
        ".adlc/*\n"
    );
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
fn restored_failed_repair_can_be_retried_automatically() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-restore-and-retry");
    repo.git(&["config", "commit.gpgsign", "true"]);
    repo.git(&["config", "gpg.program", "/nonexistent/signing-program"]);
    let mut serve = repo.serve("stubs");
    assert_refusal(&ask(&mut serve, "start"), "run-documents-write");
    repo.git(&[
        "restore",
        "--source=HEAD",
        "--staged",
        "--worktree",
        ".gitignore",
    ]);
    repo.git(&["config", "commit.gpgsign", "false"]);
    let reply = ask(&mut serve, "start");
    assert_eq!(reply["step"], "stub-one", "{reply}");
    assert!(
        reply["notice"]
            .as_str()
            .unwrap()
            .contains("repaired and committed"),
        "{reply}"
    );
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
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

#[cfg(unix)]
#[test]
fn start_refuses_symlinked_nested_ignore_parent() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("start-repair-nested-link");
    repo.git(&["rm", "-r", "--", ".adlc"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Remove config"]);
    std::fs::create_dir(repo.0.join("target-dir")).unwrap();
    std::os::unix::fs::symlink("target-dir", repo.0.join(".adlc")).unwrap();
    repo.git(&["add", "-f", ".adlc"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Link nested parent"]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("stubs");
    let reply = ask(&mut serve, "start");
    assert_refusal(&reply, "run-documents-check");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("symbolic link"),
        "{reply}"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert!(!repo.0.join("target-dir/.gitignore").exists());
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
    std::fs::write(folder.join("spec.md"), "existing work\n").unwrap();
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
        "existing work\n"
    );
    let repaired_head = repo.git(&["rev-parse", "HEAD"]);
    drop(serve);
    let mut serve = repo.serve("stubs");
    assert_refusal(&ask(&mut serve, "start"), "uncommitted-changes");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), repaired_head);
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(ask(&mut serve, "start")["step"], "stub-one");
}

#[test]
fn fixed_table_still_allows_unrelated_dirty_work_without_a_pending_repair() {
    use run_documents_fixture::{Repo, ask};
    let repo = Repo::new("fixed-table-unrelated-dirty");
    std::fs::write(repo.0.join(".gitignore"), "# no ignored documents\n").unwrap();
    repo.git(&["add", ".gitignore"]);
    repo.git(&["commit", "--no-gpg-sign", "-m", "Allow documents"]);
    std::fs::write(repo.0.join("unrelated.txt"), "uncommitted\n").unwrap();
    repo.git(&["add", "unrelated.txt"]);
    let status = repo.git(&["status", "--porcelain"]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    let mut serve = repo.serve("stubs");
    assert_eq!(ask(&mut serve, "start")["step"], "stub-one");
    assert_eq!(repo.git(&["status", "--porcelain"]), status);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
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
        r#"{"session":{"titleRule":"{request} · {run} · {repo}"}}"#,
    )]);
    let secret = ["Bearer", &"a".repeat(32)].join(" ");
    let request = format!("`Export` {secret}\nDo not include this line");
    let packet = model.one(Call::send_with("start", json!({"request":request})));
    let title = packet["sessionTitle"].as_str().unwrap();
    assert!(
        title.starts_with(&format!(
            "Export Bearer [redacted] · {} · title-",
            packet["run"].as_str().unwrap()
        )),
        "{title}"
    );
    assert_eq!(title.chars().count(), 80);
    assert!(title.ends_with("… · stub-one"), "{title}");
    assert_eq!(model.one(Call::send("next"))["sessionTitle"], title);
}

#[test]
fn default_session_title_uses_the_issue_and_adds_the_ticket_title() {
    let mut model = Model::builtin("session-title-issue").with_personal_settings();
    let start = model.one(Call::send_with(
        "start",
        json!({"request":"Start the export for #123."}),
    ));
    assert_eq!(start["sessionTitle"], "#123 · plan", "{start}");
    let run = start["run"].as_str().unwrap();
    support::planning::write_ticket(&model.repo, run);
    let next = model.one(Call::send("next"));
    assert_eq!(next["sessionTitle"], "#123 · plan · Export rows", "{next}");
    model.replay(vec![Call::write(
        ".git/personal/settings.json",
        r#"{"session":{"titleRule":"Change: {label}"}}"#,
    )]);
    let next = model.one(Call::send("next"));
    assert_eq!(
        next["sessionTitle"], "Change: #123 · Export rows · plan",
        "{next}"
    );
}

#[test]
fn session_title_uses_request_words_when_ticket_title_is_unsafe_or_oversized() {
    let mut model = Model::builtin("session-title-oversized-ticket");
    let started = model.one(Call::send_with(
        "start",
        json!({"request":"Export rows for #123 with headers today"}),
    ));
    assert_eq!(started["sessionTitle"], "#123 · plan", "{started}");
    let run = started["run"].as_str().unwrap();
    support::planning::write_ticket(&model.repo, run);
    let ticket = model.repo.join(format!(".adlc/changes/{run}/ticket.json"));
    let original = std::fs::read_to_string(&ticket).unwrap();
    std::fs::write(&ticket, original.clone() + &" ".repeat(64 * 1024)).unwrap();
    let expected = "Export rows for #123 with headers · plan";
    let reply = model.one(Call::send("next"));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["sessionTitle"], expected, "{reply}");
    #[cfg(unix)]
    {
        let target = ticket.with_file_name("saved-ticket.json");
        std::fs::write(&target, original).unwrap();
        std::fs::remove_file(&ticket).unwrap();
        std::os::unix::fs::symlink(target, &ticket).unwrap();
        let reply = model.one(Call::send("status"));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["sessionTitle"], expected, "{reply}");
    }
}

#[test]
fn root_session_title_tracks_waiting_retry_and_stop() {
    let mut model = Model::new("session-title-wait");
    let start = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = start["run"].as_str().unwrap();
    assert_eq!(start["sessionTitle"], "Export rows · stub-one");
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
    for op in ["next", "status", "turn-ended"] {
        let reply = model.one(Call::send(op));
        assert_eq!(
            reply["sessionTitle"], "⏳ Export rows · stub-one",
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
        "Export rows · stub-one"
    );
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
    assert_eq!(
        answer(&mut model, "stop")["sessionTitle"],
        "Export rows · stopped"
    );
    assert_eq!(
        model.one(Call::send("turn-ended"))["sessionTitle"],
        "Export rows · stopped"
    );
    assert_eq!(
        model.one(Call::send_with("status", json!({"run":run})))["sessionTitle"],
        "Export rows · stopped"
    );
}

#[test]
fn session_title_stays_with_root_after_child_adopts_and_old_runs_stay_untitled() {
    let mut model = Model::new("session-title-adopt")
        .with_env(vec![("ADLC_NEXT_STEP_TABLE", "build-steps".into())]);
    let started = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = started["run"].as_str().unwrap();
    let step = started["step"].as_str().unwrap();
    assert_eq!(started["dispatch"]["title"], format!("{step} · builder"));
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
        assert_eq!(
            reply["sessionTitle"],
            format!("Export rows · {step}"),
            "{reply}"
        );
    }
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
    assert_eq!(returned["sessionTitle"], format!("Export rows · {step}"));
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

#[test]
fn session_title_moves_only_when_the_next_call_is_outside_the_run_tree() {
    let mut model = Model::new("session-title-resume-tree");
    let start = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert_eq!(start["sessionTitle"], "Export rows · stub-one");
    for (session, parent) in [
        ("child", "s-1"),
        ("grandchild", "child"),
        ("replacement", "outside"),
    ] {
        let checked = model.one(Call::send_with(
            "tool-before",
            json!({"session":session,"parentSession":parent,"tool":"read","args":{}}),
        ));
        assert_eq!(checked["decision"], "allow", "{checked}");
    }
    let next = model.one(Call::send_with("next", json!({"session":"grandchild"})));
    support::model::assert_untitled_packet(&next, "stub-one", [1, 3]);
    let next = model.one(Call::send_with("next", json!({"session":"replacement"})));
    assert_eq!(next["sessionTitle"], "Export rows · stub-one", "{next}");
    let old = model.one(Call::send_with("status", json!({"session":"s-1"})));
    assert!(old.get("sessionTitle").is_none(), "{old}");
}

#[test]
fn session_title_is_omitted_for_unreadable_personal_settings() {
    let mut model = Model::new("session-title-broken-settings").with_personal_settings();
    let file = ".git/personal/settings.json";
    let write = |text: &str| Call::write(file, text);
    let broken = r#"{"session":{"titleRule":""},"notify":{"waiting":"broken"}}"#;
    model.replay(vec![write(broken)]);
    let start = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    support::model::assert_untitled_packet(&start, "stub-one", [1, 3]);
    model.replay(vec![write("{}")]);
    assert_eq!(
        model.one(Call::send("status"))["sessionTitle"],
        "Export rows · stub-one"
    );
    model.replay(vec![write(broken)]);
    for op in ["next", "status", "turn-ended"] {
        let reply = model.one(Call::send(op));
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply.get("sessionTitle").is_none(), "{reply}");
    }
}

#[test]
fn finished_session_title_reports_pull_request_and_local_certification() {
    let mut model = Model::new("session-title-pr");
    let start = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    let run = start["run"].as_str().unwrap();
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    let path = dir.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    state["status"] = json!("finished");
    std::fs::write(&path, state.to_string()).unwrap();
    let head = adlc_conformance::test_env::git()
        .args(["rev-parse", "HEAD"])
        .current_dir(&model.repo)
        .output()
        .unwrap();
    assert!(head.status.success(), "{head:?}");
    let head = String::from_utf8(head.stdout).unwrap();
    let pr = dir.join("pull-request.json");
    std::fs::write(&pr, json!({"number":470,"headSha":head.trim()}).to_string()).unwrap();
    let status = |model: &mut Model| model.one(Call::send("status"));
    assert_eq!(
        status(&mut model)["sessionTitle"],
        "Export rows · PR #470 · not certified"
    );
    let certificate = adlc_evidence::close_run(&adlc_evidence::CloseRun {
        repo: &model.repo,
        ticket: run,
        branch: state["branch"].as_str(),
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert_eq!(certificate.event, "certificate", "{certificate:?}");
    assert_eq!(
        status(&mut model)["sessionTitle"],
        "Export rows · PR #470 · not certified"
    );
    std::fs::remove_file(pr).unwrap();
    assert_eq!(status(&mut model)["sessionTitle"], "Export rows · finished");
    state["pullRequestHeld"] = json!(true);
    std::fs::write(path, state.to_string()).unwrap();
    assert_eq!(
        status(&mut model)["sessionTitle"],
        "Export rows · not certified"
    );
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
    let mut model = Model::new("session-title-failed-close");
    let run = finish_for_session_title(&mut model);
    let repo = run_documents_fixture::Repo::existing(model.repo.clone());
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(dir.join("pull-request.json"), r#"{"number":470}"#).unwrap();
    assert_eq!(
        model.one(Call::send("status"))["sessionTitle"],
        "Export rows · PR #470 · certified"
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
    assert_eq!(
        last["sessionTitle"], "Export rows · PR #470 · not certified",
        "{last}"
    );
    let status = model.one(Call::send("status"));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["sessionTitle"], last["sessionTitle"], "{status}");
}

#[test]
fn finished_session_title_uses_recorded_close_and_live_branch_tip() {
    let mut model = Model::new("session-title-recorded-close");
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
    let certified = "Export rows · PR #470 · certified";
    let not_certified = "Export rows · PR #470 · not certified";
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
    title(&mut model, "Export rows · finished");
    state["pullRequestHeld"] = json!(true);
    std::fs::write(path, state.to_string()).unwrap();
    title(&mut model, "Export rows · certified");
}

#[cfg(unix)]
#[test]
fn finished_session_title_rejects_fifo_and_symlink_records_without_blocking() {
    let mut model = Model::new("session-title-unsafe-records");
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
    assert_uncertified(&mut model, "Export rows · not certified");
    std::fs::remove_file(&pr).unwrap();
    std::os::unix::fs::symlink(&original_pr, &pr).unwrap();
    assert_uncertified(&mut model, "Export rows · not certified");
    std::fs::remove_file(&pr).unwrap();
    std::fs::copy(&original_pr, pr).unwrap();
    std::os::unix::fs::symlink(original_pr, dir.join("close-result.json")).unwrap();
    let status = model.one(Call::send("status"));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(status["sessionTitle"], "Export rows · PR #470 · certified");
}

#[test]
fn personal_title_rule_reaches_the_builder_dispatch() {
    let mut model = Model::new("builder-title-rule")
        .with_personal_settings()
        .with_env(vec![("ADLC_NEXT_STEP_TABLE", "build-steps".into())]);
    let packet = model.one(Call::send_with("start", json!({"request":"Export rows"})));
    assert_eq!(packet["dispatch"]["role"], "builder", "{packet}");
    let settings = ".git/personal/settings.json";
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
    let revised = next(&mut model);
    assert_eq!(
        revised["dispatch"]["brief"].as_str().unwrap(),
        format!(
            "{}\nTitle rule: Start with a verb",
            baseline["dispatch"]["brief"].as_str().unwrap()
        )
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
        support::scenario::Scenario::new("timing-build", false, "Synthetic metadata-only change");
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
        (&commands[0], "test", "test"),
        (&commands[1], "check", "check-1"),
        (&commands[2], "check", "check-2"),
    ] {
        assert_eq!(command["step"], "build");
        assert_eq!(command["kind"], kind);
        assert_eq!(command["id"], id);
        assert_eq!(command["exit"], 0);
        assert!(command["ms"].as_u64().is_some());
        assert_eq!(command.as_object().unwrap().len(), 5);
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
fn refusal_before_state_is_saved_says_when_it_cannot_be_logged() {
    let mut model = Model::new("refused-unlogged");
    let run = start(&mut model);
    let dir = model.repo.join(format!(".git/adlc-next/runs/{run}"));
    std::fs::write(
        dir.join("step-table.json"),
        r#"{"name":"planning","steps":["plan"]}"#,
    )
    .unwrap();
    std::fs::remove_file(dir.join("log.jsonl")).unwrap();
    std::fs::create_dir(dir.join("log.jsonl")).unwrap();
    let reply = model.one(Call::send("next"));
    assert_refusal(&reply, "table-mismatch");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.ends_with("The request and its refusal could not be logged."),
        "{reply}"
    );
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(
        next.ends_with("Make the run log writable before the next request."),
        "{reply}"
    );
}

#[test]
fn status_reports_step_timing_and_old_logs_are_unknown() {
    let mut s =
        support::scenario::Scenario::new("timing-status", false, "Synthetic metadata-only change");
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
    assert!(timing["coreMs"].as_u64().is_some());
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
    assert!(status["timing"]["build"]["coreMs"].is_null(), "{status}");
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
    use support::notifier::{Stub, events};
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
fn notification_handover_is_scrubbed_and_stop_is_silent() {
    use support::notifier::{Stub, events};
    let mut model = Model::new("notify-handover").with_personal_settings();
    let stub = Stub::new(&model.repo, true, "");
    model = model.with_env(vec![(stub.env().0, stub.env().1.into())]);
    let secret = format!("Bearer {}", "a".repeat(32));
    let started = model.one(Call::send_with("start", json!({
        "request": format!("Export\trows {secret} ``private_example()`` src/private.rs\nfn private_example() {{}}")
    })));
    let run = started["run"].as_str().unwrap();
    assert_refusal(&model.one(Call::send("done")), "not-ready");
    model.one(Call::send("turn-ended"));
    let reply = model.one(Call::send("turn-ended"));
    assert!(
        reply["nudge"]
            .as_str()
            .unwrap()
            .contains("handover-stub-one")
    );
    let text = "Export rows Bearer [redacted] waits for a handover";
    stub.expect(&model.repo, &[text]);
    model.one(Call::send("next"));
    let stopped = model.one(Call::send_with(
        "answer",
        json!({"question":"handover-stub-one","text":"stop"}),
    ));
    assert_eq!(stopped["status"], "stopped", "{stopped}");
    stub.expect(&model.repo, &[text]);
    assert_eq!(events(model.log(run)), vec![("handover".into(), true)]);
}

#[cfg(unix)]
#[test]
fn notification_failed_program_does_not_fail_finish() {
    notification_unsuccessful_program("exit 7", false);
}

#[cfg(unix)]
#[test]
fn notification_hanging_program_does_not_fail_finish() {
    notification_unsuccessful_program("exec sleep 30", true);
}

#[cfg(unix)]
fn notification_unsuccessful_program(action: &str, hangs: bool) {
    use std::time::{Duration, Instant};
    use support::notifier::{Stub, events};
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
    // The blocked session is still outside the run's tree, so the run open in
    // this worktree denies the write without applying its step rules.
    assert_eq!(guard["decision"], "deny", "{guard}");
    assert!(
        guard["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("outside its session tree"),
        "{guard}"
    );
}

#[test]
fn unreadable_blocked_session_ancestry_cannot_allow_sibling_adoption() {
    let mut model = Model::new("lifecycle-blocked-unreadable-parent");
    let run = start(&mut model);
    for session in ["s-2", "sibling"] {
        model.one(Call::send_with(
            "tool-before",
            json!({"session":session,"parentSession":"other-root","tool":"read","args":{}}),
        ));
    }
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    let name: String = "s-2".bytes().map(|byte| format!("{byte:02x}")).collect();
    let path = model.repo.join(".git/adlc-next/sessions").join(name);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let next = model.one(Call::send_with("next", json!({"session":"sibling"})));
    assert_eq!(next["ok"], false, "{next}");
    assert!(next.get("sessionTitle").is_none(), "{next}");
    assert!(
        model
            .log(&run)
            .iter()
            .all(|entry| entry["event"] != "session-adopted")
    );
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
fn unreadable_ancestry_during_start_does_not_allow_a_later_adoption() {
    let mut model = Model::new("lifecycle-start-unreadable-parent");
    let run = start(&mut model);
    model.one(Call::send_with(
        "tool-before",
        json!({"session":"s-2","parentSession":"outside","tool":"read","args":{}}),
    ));
    let name: String = "s-2".bytes().map(|byte| format!("{byte:02x}")).collect();
    let path = model.repo.join(".git/adlc-next/sessions").join(name);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let refused = model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    assert_eq!(refused["ok"], false, "{refused}");
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(next["ok"], false, "{next}");
    assert!(next.get("sessionTitle").is_none(), "{next}");
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, "outside").unwrap();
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

#[test]
fn cyclic_and_overlong_ancestry_keep_a_block_after_repair() {
    for kind in ["cycle", "depth"] {
        let mut model = Model::new(&format!("lifecycle-start-{kind}"));
        let run = start(&mut model);
        let common = model.repo.join(".git");
        if kind == "cycle" {
            adlc_core::state::record_parent(&common, "s-2", "link").unwrap();
            adlc_core::state::record_parent(&common, "link", "s-2").unwrap();
        } else {
            adlc_core::state::record_parent(&common, "s-2", "parent-0").unwrap();
            for index in 0..34 {
                adlc_core::state::record_parent(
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
fn interrupted_adoption_policy_update_never_allows_resume() {
    let mut model = Model::new("lifecycle-interrupted-adoption-policy");
    let run = start(&mut model);
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    let index = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/adoption-sessions"));
    let orphan = index.join("orphan");
    std::fs::write(&orphan, "").unwrap();
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_eq!(next["ok"], false, "{next}");
    assert!(next.get("sessionTitle").is_none(), "{next}");
    std::fs::remove_file(orphan).unwrap();
    let next = model.one(Call::send_with("next", json!({"session":"s-2"})));
    assert_refusal(&next, "resume-confirmation-required");
}

#[test]
fn damaged_policy_does_not_block_a_proven_unrelated_session() {
    let mut model = Model::new("lifecycle-damaged-policy-unrelated");
    let run = start(&mut model);
    model.one(Call::send_with(
        "start",
        json!({"session":"s-2", "request":"Change a different feature"}),
    ));
    let path = model
        .repo
        .join(format!(".git/adlc-next/runs/{run}/adoption-policy.json"));
    std::fs::write(path, "not-json").unwrap();
    let read = model.one(Call::send_with(
        "tool-before",
        json!({"session":"unrelated","tool":"read","args":{"filePath":"README.md"}}),
    ));
    assert_eq!(read["decision"], "allow", "{read}");
    // The damaged policy does not decide the write: the run open in this
    // worktree denies it because the session is outside the run's tree.
    let write = model.one(Call::send_with(
        "tool-before",
        json!({"session":"unrelated","tool":"write","args":{"filePath":"src/new.txt","content":"note"}}),
    ));
    assert_eq!(write["decision"], "deny", "{write}");
    assert!(
        write["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("outside its session tree"),
        "{write}"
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
fn status_does_not_adopt_another_session() {
    assert_read_does_not_adopt("status");
}

#[test]
fn why_does_not_adopt_another_session() {
    assert_read_does_not_adopt("why");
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
    assert_eq!(resumed["sessionTitle"], "Keep line breaks · stub-two");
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
fn flail_counter_hands_over_to_owner() {
    let mut model = Model::new("lifecycle-flail");
    start(&mut model);
    let first = model.one(Call::send("done"));
    assert_refusal(&first, "not-ready");
    let second = model.one(Call::send("done"));
    assert_refusal(&second, "not-ready");
    let third = model.one(Call::send("done"));
    assert_refusal(&third, "not-ready");
    let next_action = third["refusal"]["next"].as_str().unwrap();
    assert!(next_action.contains("owner"), "{next_action}");
    assert!(next_action.contains("handover-stub-one"), "{next_action}");

    let next = model.one(Call::send("next"));
    assert_eq!(next["waitingFor"], "owner", "{next}");
    assert_eq!(next["questions"][0]["id"], "handover-stub-one", "{next}");
    assert_eq!(next["questions"][0]["options"], json!(["retry", "stop"]));
    let status = model.one(Call::send("status"));
    assert_eq!(status["waitingFor"], "owner", "{status}");
    assert_eq!(status["flail"], json!({ "count": 3, "limit": 3 }));
    assert!(status["handover"].is_string(), "{status}");

    let waiting = model.one(Call::send("done"));
    assert_refusal(&waiting, "waiting-for-owner");
    assert_eq!(waiting["refusal"]["audience"], "agent", "{waiting}");
}

#[test]
fn answer_uses_reply_when_text_is_missing() {
    let mut model = Model::new("lifecycle-answer-reply");
    let run = start(&mut model);
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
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
    for _ in 0..3 {
        model.one(Call::send("done"));
    }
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
    assert_eq!(exchanges.len(), 6, "start, 3 done, 2 answers: {log:?}");
    assert_eq!(exchanges[0]["request"]["op"], "start");
    assert_eq!(exchanges[4]["request"]["text"], "retry");
    assert_eq!(exchanges[4]["reply"]["ok"], true);
    assert_eq!(exchanges[5]["request"]["text"], "  Exactly   this  ");
    assert_eq!(exchanges[5]["reply"]["refusal"]["code"], "unknown-question");
    assert!(exchanges.iter().all(|e| e["ts"].is_number()));
}
