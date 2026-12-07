use crate::support;

use serde_json::Value;

#[test]
fn missing_statement_identity_names_git_configuration_not_signal_state() {
    let repo = support::scratch_repo("signals-no-identity");
    let commit = adlc_conformance::test_env::git()
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "Fixture",
        ])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(commit.status.success());
    assert!(
        adlc_conformance::test_env::git()
            .args(["config", "user.useConfigOnly", "true"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    for key in ["user.name", "user.email"] {
        let _ = adlc_conformance::test_env::git()
            .args(["config", "--local", "--unset-all", key])
            .current_dir(&repo)
            .output()
            .unwrap();
    }
    let home = repo.join("empty-home");
    std::fs::create_dir(&home).unwrap();
    let global = home.join("empty-gitconfig");
    std::fs::write(&global, "").unwrap();
    for args in [
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "Synthetic home fixture",
        ],
    ] {
        let output = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(output.status.success());
    }
    let mut command = support::command();
    command
        .args(["start", "Edit .github/workflows/ci.yml"])
        .current_dir(&repo)
        .env("ADLC_NEXT_STEP_TABLE", "signals-fixture")
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", &home)
        .env("GIT_CONFIG_GLOBAL", global)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    for name in [
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "EMAIL",
    ] {
        command.env_remove(name);
    }
    let out = command.output().unwrap();
    assert!(!out.status.success());
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("git config user.name"), "{reply}");
    assert!(next.contains("git config user.email"), "{reply}");
    assert!(!next.contains("signals.json"), "{reply}");
}
