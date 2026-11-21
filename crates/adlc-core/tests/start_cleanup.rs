#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod repo_fixture;

use adlc_core::engine::Engine;
use adlc_core::steps::{CheckCtx, Dispatch, Outcome, Step, StepTable};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::Path;

fn entries(dir: &Path) -> BTreeSet<std::ffi::OsString> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect()
}

fn block_persistence(ctx: &CheckCtx, file: &str) -> Option<Dispatch> {
    // Packet calls this step's dispatch hook once, after the startup writes and
    // before persist. Fail only the subsequent persistence call.
    assert!(ctx.state_dir.join("base").is_file());
    assert!(ctx.state_dir.join("step-table.json").is_file());
    assert_eq!(
        std::fs::read_to_string(ctx.state_dir.join("request.txt")).unwrap(),
        "Export rows"
    );
    assert!(!ctx.state_dir.join("state.json").exists());
    std::fs::create_dir(ctx.state_dir.join(file)).unwrap();
    None
}

fn block_state(ctx: &CheckCtx) -> Option<Dispatch> {
    block_persistence(ctx, "state.json")
}

fn block_log(ctx: &CheckCtx) -> Option<Dispatch> {
    // State persistence can succeed; appending the log must then fail.
    block_persistence(ctx, "log.jsonl")
}

fn engine(repo: &Path, dispatch: Option<fn(&CheckCtx) -> Option<Dispatch>>) -> Engine {
    Engine::new(
        repo.to_path_buf(),
        StepTable::new(vec![Step {
            id: "custom",
            instruction: "Call done.",
            may_write: &[],
            why: "Exercise startup persistence failures.",
            check: |_| Outcome::Pass,
            dispatch,
        }])
        .unwrap(),
    )
}

fn persistence_failure_leaves_no_run_directory(dispatch: fn(&CheckCtx) -> Option<Dispatch>) {
    let repo = repo_fixture::Repo::new();
    let runs = repo.0.join(".git/adlc-next/runs");
    let existing = runs.join("existing-run");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("keep"), "preserve this run\n").unwrap();
    let before = entries(&runs);
    let request = json!({"op":"start", "session":"s-1", "request":"Export rows"});
    let failing = engine(&repo.0, Some(dispatch));

    for _ in 0..2 {
        let reply = failing.handle(&request);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["refusal"]["code"], "state-io", "{reply}");
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .starts_with("Could not write the run state at "),
            "start must reach persistence before failing: {reply}"
        );
        // Nothing was billed, so nothing is archived or announced.
        assert!(
            !reply["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains("Paid usage"),
            "{reply}"
        );
        assert!(!repo.0.join(".git/adlc-next/refused-starts").exists());
        assert_eq!(entries(&runs), before, "failed start left a partial run");
        assert_eq!(
            std::fs::read_to_string(existing.join("keep")).unwrap(),
            "preserve this run\n"
        );
    }

    let reply = engine(&repo.0, None).handle(&request);
    assert_eq!(reply["ok"], true, "{reply}");
    let dir = runs.join(reply["run"].as_str().unwrap());
    assert!(dir.join("state.json").is_file());
    assert!(dir.join("log.jsonl").is_file());
    assert_eq!(entries(&runs).len(), before.len() + 1);
}

#[test]
fn start_state_persistence_failure_leaves_no_run_directory() {
    persistence_failure_leaves_no_run_directory(block_state);
}

#[test]
fn start_log_persistence_failure_leaves_no_run_directory() {
    persistence_failure_leaves_no_run_directory(block_log);
}

#[cfg(unix)]
struct RestoreRunPermissions(std::path::PathBuf);

#[cfg(unix)]
impl Drop for RestoreRunPermissions {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;

        if let Ok(entries) = std::fs::read_dir(&self.0) {
            for entry in entries.flatten() {
                let _ =
                    std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(0o700));
            }
        }
    }
}

#[cfg(unix)]
fn block_state_and_cleanup(ctx: &CheckCtx) -> Option<Dispatch> {
    use std::os::unix::fs::PermissionsExt;

    let result = block_state(ctx);
    std::fs::write(ctx.state_dir.join("state.json/keep"), "block removal").unwrap();
    std::fs::set_permissions(ctx.state_dir, std::fs::Permissions::from_mode(0o333)).unwrap();
    result
}

#[cfg(unix)]
#[test]
fn failed_state_removal_names_manual_cleanup() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let uid = Command::new("id").arg("-u").output().unwrap();
    assert!(uid.status.success());
    if String::from_utf8_lossy(&uid.stdout).trim() == "0" {
        eprintln!("skipped: root can list a directory with mode 333");
        return;
    }

    let repo = repo_fixture::Repo::new();
    let runs = repo.0.join(".git/adlc-next/runs");
    let _restore = RestoreRunPermissions(runs.clone());
    let request = json!({"op":"start", "session":"s-1", "request":"Export rows"});
    let reply = engine(&repo.0, Some(block_state_and_cleanup)).handle(&request);
    let dirs: Vec<_> = std::fs::read_dir(&runs)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(dirs.len(), 1, "failed cleanup must leave its directory");
    let dir = &dirs[0];
    assert!(
        std::fs::read_dir(dir).is_err(),
        "cleanup must fail to list the run directory"
    );
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let state = dir.canonicalize().unwrap().join("state.json");
    assert!(state.join("keep").is_file());
    let error = std::fs::rename(dir.join("state.json.tmp"), &state).unwrap_err();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "state-io", "{reply}");
    assert_eq!(
        reply["refusal"]["message"],
        format!(
            "Could not write the run state at {}: {error}.",
            dir.canonicalize().unwrap().display()
        ),
        "{reply}"
    );
    assert_eq!(
        reply["refusal"]["next"],
        format!(
            "Check that the folder is writable and the disk is not full, then repeat the request. Remove {} by hand before retrying start; otherwise start refuses run-open.",
            state.display()
        ),
        "{reply}"
    );
}

#[cfg(unix)]
fn block_log_and_cleanup(ctx: &CheckCtx) -> Option<Dispatch> {
    use std::os::unix::fs::PermissionsExt;

    let result = block_log(ctx);
    // Allow creating and unlinking entries, but not listing them for recursive removal.
    std::fs::set_permissions(ctx.state_dir, std::fs::Permissions::from_mode(0o333)).unwrap();
    result
}

#[cfg(unix)]
#[test]
fn failed_cleanup_does_not_leave_an_open_run() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let uid = Command::new("id").arg("-u").output().unwrap();
    assert!(uid.status.success());
    if String::from_utf8_lossy(&uid.stdout).trim() == "0" {
        eprintln!("skipped: root can list a directory with mode 333");
        return;
    }

    let repo = repo_fixture::Repo::new();
    let runs = repo.0.join(".git/adlc-next/runs");
    let _restore = RestoreRunPermissions(runs.clone());
    let request = json!({"op":"start", "session":"s-1", "request":"Export rows"});
    let first = engine(&repo.0, Some(block_log_and_cleanup)).handle(&request);
    let dirs: Vec<_> = std::fs::read_dir(&runs)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let denied: Vec<_> = dirs
        .iter()
        .map(|dir| std::fs::read_dir(dir).is_err())
        .collect();
    // Restore access before assertions so fixture teardown can remove the directory.
    for dir in &dirs {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(dirs.len(), 1, "failed cleanup must leave its directory");
    assert_eq!(
        denied,
        [true],
        "cleanup must fail to list the run directory"
    );
    let dir = &dirs[0];
    let error = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log.jsonl"))
        .unwrap_err();
    assert_eq!(first["ok"], false, "{first}");
    assert_eq!(first["refusal"]["code"], "state-io", "{first}");
    assert_eq!(
        first["refusal"]["message"],
        format!(
            "Could not write the run state at {}: {error}.",
            dir.canonicalize().unwrap().display()
        ),
        "{first}"
    );
    assert_eq!(
        first["refusal"]["next"],
        "Check that the folder is writable and the disk is not full, then repeat the request.",
        "{first}"
    );
    let state_exists = dir.join("state.json").exists();
    let second = engine(&repo.0, None).handle(&request);
    assert!(!state_exists, "failed cleanup left state.json");
    assert_eq!(
        second["ok"], true,
        "second start must not be refused: {second}"
    );
}

#[test]
fn failed_start_does_not_list_the_repository_on_the_dashboard() {
    let repo = repo_fixture::Repo::new();
    let list = repo.0.join(".git/personal-state/repos.json");
    let request = json!({"op":"start", "session":"s-1", "request":"Export rows"});

    let reply = engine(&repo.0, Some(block_state))
        .with_repo_list(Some(list.clone()))
        .handle(&request);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        !list.exists(),
        "a failed start must not list the repository"
    );

    let reply = engine(&repo.0, None)
        .with_repo_list(Some(list.clone()))
        .handle(&request);
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(list.is_file(), "a persisted start lists the repository");
}
