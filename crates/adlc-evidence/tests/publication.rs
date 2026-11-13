mod support;
use adlc_evidence::*;
use support::*;

fn prepared() -> (Repo, std::path::PathBuf) {
    let repo = Repo::new();
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    let remote = repo.bare();
    (repo, remote)
}

#[cfg(unix)]
#[test]
fn publication_path_omits_group_writable_folders() {
    use std::os::unix::fs::PermissionsExt;
    let name = "publication_path_omits_group_writable_folders";
    if let Some(top) = std::env::var_os("ADLC_PUBLICATION_PERMISSIONS") {
        let command = git_publish_command(std::path::Path::new(&top)).unwrap();
        let path = command
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .unwrap()
            .1
            .unwrap();
        let tools = std::path::PathBuf::from(std::env::var_os("ADLC_WRITABLE_TOOLS").unwrap());
        assert!(!std::env::split_paths(path).any(|folder| folder == tools));
        return;
    }
    let repo = Repo::new();
    let tools = Repo(repo.0.with_extension("tools"));
    std::fs::create_dir(&tools.0).unwrap();
    std::fs::set_permissions(&tools.0, std::fs::Permissions::from_mode(0o775)).unwrap();
    let marker = tools.0.join("planted-program-ran");
    write_executable(
        &tools.0.join("planted-helper"),
        &format!("#!/bin/sh\n: > '{}'\n", marker.display()),
        0o755,
    );
    let path = std::env::join_paths(
        std::iter::once(tools.0.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_PUBLICATION_PERMISSIONS", &repo.0)
        .env("ADLC_WRITABLE_TOOLS", tools.0.canonicalize().unwrap())
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!marker.exists());
}

#[test]
fn close_preserves_commit_and_program_key_action() {
    let (repo, remote) = prepared();
    git(
        &repo.0,
        &["config", "credential.helper", "! : > planted-program-ran"],
    );
    let report = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
    });
    assert!(!repo.0.join("planted-program-ran").exists());
    assert_eq!(report.event, "certificate", "{report:?}");
    assert_eq!(
        report.commit.as_deref(),
        Some(git(&repo.0, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]).as_str())
    );
    assert!(!report.pushed);
    assert!(report.message.contains("credential.helper"));
    assert!(report.next.contains("--global"));
    assert!(report.next.contains("Then run `git push origin"));
    assert!(git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[cfg(unix)]
#[test]
fn local_destination_hooks_do_not_run() {
    for custom in [false, true] {
        let (repo, remote) = prepared();
        let hooks = remote.join(if custom { "planted-hooks" } else { "hooks" });
        std::fs::create_dir_all(&hooks).unwrap();
        let marker = remote.join("planted-program-ran");
        write_executable(
            &hooks.join("pre-receive"),
            &format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
            0o755,
        );
        if custom {
            git(
                &remote,
                &["config", "core.hooksPath", hooks.to_str().unwrap()],
            );
        }
        let result = publish(&repo.0, TICKET);
        assert!(!marker.exists(), "destination hook ran: custom={custom}");
        result.unwrap();
        assert!(!git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn local_destination_alternate_refs_program_does_not_run() {
    let (repo, remote) = prepared();
    let marker = remote.join("planted-program-ran");
    let program = remote.join("planted-alternate-refs");
    write_executable(
        &program,
        &format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
        0o755,
    );
    git(
        &remote,
        &[
            "config",
            "core.alternateRefsCommand",
            program.to_str().unwrap(),
        ],
    );
    std::fs::write(
        remote.join("objects/info/alternates"),
        format!("{}\n", repo.0.join(".git/objects").display()),
    )
    .unwrap();
    let result = publish(&repo.0, TICKET);
    assert!(!marker.exists());
    result.unwrap();
    assert!(!git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn mixed_local_and_network_push_urls_refuse() {
    let (repo, remote) = prepared();
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "--add",
            "--push",
            "origin",
            remote.to_str().unwrap(),
        ],
    );
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "--add",
            "--push",
            "origin",
            "https://127.0.0.1:1/synthetic",
        ],
    );
    for result in [publish(&repo.0, TICKET), push(&repo.0, "origin", TICKET)] {
        let error = result.unwrap_err();
        assert_eq!(
            error.message,
            "Cannot publish: origin mixes local and network push URLs."
        );
        assert_eq!(
            error.next,
            "Use one kind of push URL for origin, then retry."
        );
    }
    assert!(git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn publication_refuses_clone_tls_and_proxy_keys() {
    for (i, key) in [
        "http.sslVerify",
        "http.sslCAInfo",
        "http.sslCAPath",
        "http.proxy",
        "http.curloptResolve",
        "http.https://example.org.sslVerify",
        "http.https://example.org.proxy",
        "remote.origin.proxy",
    ]
    .iter()
    .enumerate()
    {
        let (repo, remote) = prepared();
        if i == 0 {
            let config = repo.0.join(".git/transport");
            git(
                &repo.0,
                &["config", "--file", config.to_str().unwrap(), key, "false"],
            );
            git(&repo.0, &["config", "include.path", "transport"]);
        } else {
            git(&repo.0, &["config", key, "false"]);
        }
        let error = publish(&repo.0, TICKET).unwrap_err();
        assert!(
            error.message.to_lowercase().contains(&key.to_lowercase()),
            "{error:?}"
        );
        assert!(
            error
                .message
                .contains("changes TLS or proxy handling for your credentials")
        );
        assert!(error.next.contains("--global"));
        assert!(git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
    }
    let (repo, _) = prepared();
    git(
        &repo.0,
        &[
            "config",
            "http.https://example.org.extraHeader",
            "X-Fixture: synthetic",
        ],
    );
    publish(&repo.0, TICKET).unwrap();
}

#[cfg(unix)]
#[test]
fn publication_ignores_planted_git_and_ssh_on_path() {
    let name = "publication_ignores_planted_git_and_ssh_on_path";
    if let Some(top) = std::env::var_os("ADLC_PUBLICATION_PATH") {
        let top = std::path::Path::new(&top);
        publish(top, TICKET).unwrap();
        let output = git_read_command(top)
            .unwrap()
            .args(["remote", "set-url", "origin", "ssh://127.0.0.1:1/x"])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(publish(top, TICKET).is_err());
        assert!(!top.join("planted-program-ran").exists());
        return;
    }
    let (repo, _) = prepared();
    let bin = repo.0.join("bin");
    std::fs::create_dir(&bin).unwrap();
    for name in ["git", "ssh"] {
        write_executable(
            &bin.join(name),
            &format!(
                "#!/bin/sh\n: > '{}'\nexit 1\n",
                repo.0.join("planted-program-ran").display()
            ),
            0o755,
        );
    }
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .current_dir(&repo.0)
        .env("ADLC_PUBLICATION_PATH", &repo.0)
        .env("PATH", path)
        .env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=1",
        )
        .env_remove("GIT_SSH")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!repo.0.join("planted-program-ran").exists());
}

#[cfg(unix)]
#[test]
fn publish_refuses_remote_helper_vcs() {
    let name = "publish_refuses_remote_helper_vcs";
    if let Some(top) = std::env::var_os("ADLC_PUBLICATION_VCS") {
        let top = std::path::Path::new(&top);
        let error = publish(top, TICKET).unwrap_err();
        assert!(error.message.contains("remote.origin.vcs"));
        assert!(error.next.contains("--global"));
        assert!(!top.join("planted-program-ran").exists());
        return;
    }
    let (repo, _) = prepared();
    let marker = repo.0.join("planted-program-ran");
    write_executable(
        &repo.0.join("git-remote-planted"),
        &format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
        0o755,
    );
    git(&repo.0, &["config", "remote.origin.vcs", "planted"]);
    let path = std::env::join_paths(
        std::iter::once(repo.0.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_PUBLICATION_VCS", &repo.0)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!marker.exists());
}

#[test]
fn publish_refuses_clone_program_keys() {
    for (i, key) in [
        "credential.helper",
        "credential.https://example.org.helper",
        "core.sshCommand",
        "core.gitProxy",
        "core.askPass",
        "remote.origin.uploadpack",
        "remote.origin.receivepack",
        "remote.origin.vcs",
    ]
    .iter()
    .enumerate()
    {
        let (repo, remote) = prepared();
        let program = repo.0.join("planted-program");
        let marker = repo.0.join("planted-program-ran");
        write_executable(
            &program,
            &format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
            0o755,
        );
        match i {
            0 => {
                let included = repo.0.join(".git/programs");
                git(
                    &repo.0,
                    &[
                        "config",
                        "--file",
                        included.to_str().unwrap(),
                        key,
                        program.to_str().unwrap(),
                    ],
                );
                git(&repo.0, &["config", "include.path", "programs"]);
            }
            1 => {
                git(&repo.0, &["config", "extensions.worktreeConfig", "true"]);
                git(
                    &repo.0,
                    &["config", "--worktree", key, program.to_str().unwrap()],
                );
            }
            _ => {
                git(&repo.0, &["config", key, program.to_str().unwrap()]);
            }
        }
        let result = publish(&repo.0, TICKET);
        assert!(!marker.exists(), "{key} ran");
        // Refusal is the real check for keys that a file push never runs.
        let error = result.unwrap_err();
        assert!(
            error.message.to_lowercase().contains(&key.to_lowercase()),
            "{key}: {error:?}"
        );
        assert!(error.next.contains("--global"), "{key}: {error:?}");
        assert!(git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn publication_skips_clone_hooks_and_push_signing() {
    let (repo, _) = prepared();
    let hooks = repo.0.join(".git/planted-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let marker = repo.0.join("planted-program-ran");
    let script = format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display());
    for name in ["reference-transaction", "pre-push"] {
        write_executable(&hooks.join(name), &script, 0o755);
    }
    let gpg = repo.0.join(".git/planted-gpg");
    write_executable(&gpg, &script, 0o755);
    git(
        &repo.0,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    git(&repo.0, &["config", "push.gpgSign", "true"]);
    git(&repo.0, &["config", "gpg.program", gpg.to_str().unwrap()]);
    let result = publish(&repo.0, TICKET);
    assert!(!marker.exists());
    result.unwrap();
}

#[cfg(unix)]
#[test]
fn publish_blocks_ext_and_fd_through_insteadof() {
    for protocol in ["ext", "fd"] {
        let (repo, _) = prepared();
        let marker = repo.0.join("planted-program-ran");
        let url = if protocol == "ext" {
            format!("ext::sh -c ': > {}'", marker.display())
        } else {
            "fd::0".into()
        };
        git(
            &repo.0,
            &["config", &format!("protocol.{protocol}.allow"), "always"],
        );
        git(
            &repo.0,
            &["config", &format!("url.{url}.insteadOf"), "synthetic:"],
        );
        git(&repo.0, &["remote", "set-url", "origin", "synthetic:x"]);
        git(
            &repo.0,
            &["remote", "set-url", "--push", "origin", "synthetic:x"],
        );
        for result in [publish(&repo.0, TICKET), push(&repo.0, "origin", TICKET)] {
            assert!(!marker.exists());
            assert!(result.unwrap_err().message.contains("not allowed"));
        }
    }
}

#[test]
fn publish_allows_global_program_keys() {
    let name = "publish_allows_global_program_keys";
    if let Some(top) = std::env::var_os("ADLC_PUBLICATION_GLOBAL") {
        publish(std::path::Path::new(&top), TICKET).unwrap();
        return;
    }
    let (repo, _) = prepared();
    let config = repo.0.join(".git/person-config");
    let marker = repo.0.join("planted-program-ran");
    let program = repo.0.join("planted-program");
    write_executable(
        &program,
        &format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
        0o755,
    );
    // A file push never runs these keys; success checks that preflight allows them.
    for key in ["credential.helper", "core.sshCommand"] {
        git(
            &repo.0,
            &[
                "config",
                "--file",
                config.to_str().unwrap(),
                key,
                program.to_str().unwrap(),
            ],
        );
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_PUBLICATION_GLOBAL", &repo.0)
        .env("GIT_CONFIG_GLOBAL", &config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!marker.exists());
}
