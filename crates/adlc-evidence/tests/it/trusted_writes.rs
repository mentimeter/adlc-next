#![cfg(unix)]
use crate::support;
use adlc_evidence::*;
use std::{ffi::OsStr, path::Path, process::Command};
use support::*;

fn script(path: &Path, marker: &Path) {
    write_executable(
        path,
        &format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
        0o755,
    );
}

fn child(name: &str) -> Option<std::path::PathBuf> {
    (std::env::var("ADLC_TRUSTED_WRITE_TEST").as_deref() == Ok(name))
        .then(|| std::env::var_os("ADLC_TRUSTED_WRITE_REPO").unwrap().into())
}

fn reexec(name: &str, repo: &Path, env: &[(&str, &OsStr)]) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", &format!("trusted_writes::{name}"), "--nocapture"])
        .current_dir(repo)
        .env("ADLC_TRUSTED_WRITE_TEST", name)
        .env("ADLC_TRUSTED_WRITE_REPO", repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
        .env_remove("SSH_AUTH_SOCK");
    for (key, value) in env {
        command.env(key, value);
    }
    let out = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed;"),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn evidence_writes_ignore_planted_git_hooks_and_hostile_clone_config() {
    let name = "evidence_writes_ignore_planted_git_hooks_and_hostile_clone_config";
    if let Some(top) = child(name) {
        let commit = append(&top, TICKET, statement(&top, "build"), &Signer::Unsigned).unwrap();
        set_reviewed(&top, TICKET, "HEAD").unwrap();
        assert_eq!(read_chain(&top, TICKET).unwrap()[0].0, commit);
        for marker in [
            "planted-git-ran",
            "hook-ran",
            "default-hook-ran",
            "config-hook-ran",
            "alias-ran",
            "fsmonitor-ran",
        ] {
            assert!(!top.join(marker).exists(), "{marker}");
        }
        return;
    }
    let repo = Repo::new();
    let bin = repo.0.join("bin");
    std::fs::create_dir(&bin).unwrap();
    script(&bin.join("git"), &repo.0.join("planted-git-ran"));
    git(&repo.0, &["add", "bin"]);
    git(
        &repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "Planted git"],
    );
    let hooks = repo.0.join(".git/planted-hooks");
    std::fs::create_dir(&hooks).unwrap();
    script(
        &hooks.join("reference-transaction"),
        &repo.0.join("hook-ran"),
    );
    let default_hooks = repo.0.join(".git/hooks");
    std::fs::create_dir_all(&default_hooks).unwrap();
    script(
        &default_hooks.join("reference-transaction"),
        &repo.0.join("default-hook-ran"),
    );
    let fsmonitor = repo.0.join(".git/planted-fsmonitor");
    script(&fsmonitor, &repo.0.join("fsmonitor-ran"));
    let config_hook = format!(": > '{}'", repo.0.join("config-hook-ran").display());
    let alias = format!("!: > '{}'", repo.0.join("alias-ran").display());
    for (key, value) in [
        ("core.hooksPath", hooks.to_str().unwrap()),
        ("core.fsmonitor", fsmonitor.to_str().unwrap()),
        ("hook.planted.event", "reference-transaction"),
        ("hook.planted.command", &config_hook),
        ("alias.update-ref", &alias),
        ("alias.mktree", &alias),
        ("alias.commit-tree", &alias),
    ] {
        git(&repo.0, &["config", key, value]);
    }
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    reexec(
        name,
        &repo.0,
        &[
            ("PATH", path.as_os_str()),
            ("GIT_CONFIG_GLOBAL", repo.0.join("no-global").as_os_str()),
        ],
    );
    // The fixture is live: a plain git ref write runs the clone's hook, which refuses it.
    let plain = output(
        &repo.0,
        &["update-ref", "refs/heads/fixture-check", "HEAD"],
        &[],
    );
    assert!(!plain.status.success());
    assert!(repo.0.join("hook-ran").exists());
}

#[test]
fn evidence_writes_keep_global_identity_and_signing_setup() {
    let name = "evidence_writes_keep_global_identity_and_signing_setup";
    if let Some(top) = child(name) {
        let allowed = top.join("allowed signers");
        let verify = Verify::AllowedSigners(allowed);
        let commit = append(&top, TICKET, statement(&top, "build"), &Signer::Git).unwrap();
        assert!(has_signature(&top, &commit).unwrap());
        assert_eq!(
            git(&top, &["show", "-s", "--format=%an <%ae>|%cn", &commit]),
            "Global Person <author@example.org>|Global Person"
        );
        // Clone config still overrides global config, as in git.
        git(&top, &["config", "user.name", "Clone Person"]);
        let mut review = statement(&top, "review");
        review.predicate.signals.push("test-lint-ignore".into());
        let commit = append(&top, TICKET, review, &Signer::Git).unwrap();
        assert_eq!(
            git(&top, &["show", "-s", "--format=%an", &commit]),
            "Clone Person"
        );
        assert!(check_chain(&top, TICKET, &verify).unwrap().signed);
        let signed: serde_json::Value =
            serde_json::from_str(&git(&top, &["show", &format!("{commit}:statement.json")]))
                .unwrap();
        assert_eq!(
            signed["predicate"]["signals"],
            serde_json::json!(["test-lint-ignore"])
        );
        return;
    }
    let repo = Repo::new();
    let Some(_) = key(&repo.0) else {
        return;
    };
    let signing_key = git(&repo.0, &["config", "user.signingkey"]);
    for key in ["user.name", "user.email", "gpg.format", "user.signingkey"] {
        git(&repo.0, &["config", "--unset", key]);
    }
    let global = repo.0.join("global config");
    std::fs::write(
        &global,
        format!(
            "[user]\n\tname = Global Person\n\temail = author@example.org\n\tsigningkey = {signing_key}\n[gpg]\n\tformat = ssh\n[gpg \"ssh\"]\n\tprogram = ssh-keygen\n"
        ),
    )
    .unwrap();
    reexec(
        name,
        &repo.0,
        &[
            ("GIT_CONFIG_GLOBAL", global.as_os_str()),
            ("HOME", repo.0.as_os_str()),
        ],
    );
}

#[test]
fn signed_writes_refuse_clone_signing_program_paths() {
    let name = "signed_writes_refuse_clone_signing_program_paths";
    if let Some(top) = child(name) {
        let program = top.join(".git/planted-signer");
        let marker = top.join("planted-signer-ran");
        script(&program, &marker);
        let path = program.to_str().unwrap();
        let included = top.join(".git/included-signing");
        std::fs::write(&included, format!("[gpg]\n\tprogram = {path}\n")).unwrap();
        let included = included.to_str().unwrap();
        git(&top, &["config", "extensions.worktreeConfig", "true"]);
        let before = read_chain(&top, TICKET).unwrap();
        for (scope, key, value) in [
            ("--local", "gpg.program", path),
            ("--local", "gpg.openpgp.program", path),
            ("--local", "gpg.ssh.program", path),
            ("--local", "gpg.x509.program", path),
            ("--worktree", "gpg.ssh.program", path),
            ("--local", "gpg.ssh.defaultKeyCommand", "ssh-add -L"),
            ("--local", "include.path", included),
        ] {
            git(&top, &["config", scope, key, value]);
            let error = append(&top, TICKET, statement(&top, "build"), &Signer::Git).unwrap_err();
            let refused = if key == "include.path" {
                "gpg.program"
            } else {
                &key.to_ascii_lowercase()
            };
            assert!(error.message.contains(refused), "{key}: {error}");
            assert!(
                error
                    .next
                    .contains(&format!("git config --local --unset-all {refused}")),
                "{key}: {error}"
            );
            assert!(error.next.contains("includeIf"), "{key}: {error}");
            assert!(!marker.exists(), "{key}: the clone signer must not run");
            assert_eq!(read_chain(&top, TICKET).unwrap(), before, "{key}");
            git(&top, &["config", scope, "--unset-all", key]);
        }
        // A bare program name resolves on the filtered PATH and stays allowed.
        git(&top, &["config", "gpg.ssh.program", "ssh-keygen"]);
        let commit = append(&top, TICKET, statement(&top, "build"), &Signer::Git).unwrap();
        assert!(has_signature(&top, &commit).unwrap());
        // Unsigned writes never run a signing program, so clone config does not block them.
        git(&top, &["config", "gpg.program", path]);
        append(&top, TICKET, statement(&top, "review"), &Signer::Unsigned).unwrap();
        assert!(!marker.exists());
        return;
    }
    let repo = Repo::new();
    let Some(_) = key(&repo.0) else {
        return;
    };
    let signing_key = git(&repo.0, &["config", "user.signingkey"]);
    for key in ["gpg.format", "user.signingkey"] {
        git(&repo.0, &["config", "--unset", key]);
    }
    let global = repo.0.join("global config");
    std::fs::write(
        &global,
        format!("[user]\n\tsigningkey = {signing_key}\n[gpg]\n\tformat = ssh\n"),
    )
    .unwrap();
    reexec(
        name,
        &repo.0,
        &[
            ("GIT_CONFIG_GLOBAL", global.as_os_str()),
            ("HOME", repo.0.as_os_str()),
        ],
    );
}
