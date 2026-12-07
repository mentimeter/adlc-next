#[cfg(unix)]
use crate::groups;
use crate::support;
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
fn branch_publication_runs_no_hooks() {
    let (repo, remote) = prepared();
    git(&repo.0, &["checkout", "-q", "-b", "feature"]);
    let source_marker = repo.0.join(".git/planted-source-hook-ran");
    let destination_marker = remote.join("planted-destination-hook-ran");
    write_executable(
        &repo.0.join(".git/hooks/pre-push"),
        &format!("#!/bin/sh\n: > '{}'\nexit 1\n", source_marker.display()),
        0o755,
    );
    for hook in ["pre-receive", "update"] {
        write_executable(
            &remote.join("hooks").join(hook),
            &format!(
                "#!/bin/sh\n: > '{}'\nexit 1\n",
                destination_marker.display()
            ),
            0o755,
        );
    }
    let report = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: Some("feature"),
        signals: &[],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert!(!source_marker.exists(), "source hook ran");
    assert!(!destination_marker.exists(), "destination hook ran");
    assert!(report.pushed, "{report:?}");
    assert_eq!(
        git(&remote, &["rev-parse", "refs/heads/feature"]),
        git(&repo.0, &["rev-parse", "HEAD"])
    );
    assert!(
        !git(
            &remote,
            &["for-each-ref", &format!("refs/adlc/cert/{TICKET}")]
        )
        .is_empty()
    );
}

fn config_hooks_supported(test: &str, repo: &std::path::Path) -> bool {
    let output = output(
        repo,
        &[
            "-c",
            "hook.probe.command=true",
            "-c",
            "hook.probe.event=pre-commit",
            "hook",
            "list",
            "pre-commit",
        ],
        b"",
    );
    let supported =
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("probe");
    if !supported {
        adlc_conformance::test_env::skip_for_missing_git_feature(
            test,
            "run `hook.<name>.command` hooks",
        );
    }
    supported
}

#[test]
fn publication_skips_source_config_hooks() {
    let (repo, remote) = prepared();
    if !config_hooks_supported("publication_skips_source_config_hooks", &repo.0) {
        return;
    }
    let marker = repo.0.join(".git/planted-source-hook-ran");
    git(
        &repo.0,
        &[
            "config",
            "hook.planted.one.command",
            &format!(": > '{}'", marker.display()),
        ],
    );
    git(
        &repo.0,
        &["config", "hook.planted.one.event", "reference-transaction"],
    );
    git(
        &repo.0,
        &["config", "remote.origin.fetch", "+refs/adlc/*:refs/adlc/*"],
    );
    publish(&repo.0, TICKET).unwrap();
    push(&repo.0, "origin", TICKET).unwrap();
    assert!(!git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
    assert!(!marker.exists(), "source config-defined hook ran");
}

#[test]
fn publication_skips_destination_config_hooks() {
    let (repo, remote) = prepared();
    if !config_hooks_supported("publication_skips_destination_config_hooks", &repo.0) {
        return;
    }
    let marker = remote.join("planted-destination-hook-ran");
    let source_marker = repo.0.join(".git/planted-source-hook-ran");
    git(
        &repo.0,
        &[
            "config",
            "hook.source.one.command",
            &format!(": > '{}'", source_marker.display()),
        ],
    );
    git(
        &repo.0,
        &["config", "hook.source.one.event", "reference-transaction"],
    );
    git(
        &repo.0,
        &["config", "remote.origin.fetch", "+refs/adlc/*:refs/adlc/*"],
    );
    git(
        &remote,
        &[
            "config",
            "hook.planted.one.command",
            &format!(": > '{}'", marker.display()),
        ],
    );
    for event in [
        "pre-receive",
        "update",
        "post-receive",
        "post-update",
        "reference-transaction",
    ] {
        git(
            &remote,
            &["config", "--add", "hook.planted.one.event", event],
        );
    }
    publish(&repo.0, TICKET).unwrap();
    push(&repo.0, "origin", TICKET).unwrap();
    assert!(!git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
    assert!(!marker.exists(), "destination config-defined hook ran");
    assert!(!source_marker.exists(), "source config-defined hook ran");
}

#[test]
fn publication_disables_hooks_at_every_local_push_url() {
    let (repo, remote) = prepared();
    if !config_hooks_supported(
        "publication_disables_hooks_at_every_local_push_url",
        &repo.0,
    ) {
        return;
    }
    let second = repo.0.join(".git/second destination.git");
    git(
        &repo.0,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            second.to_str().unwrap(),
        ],
    );
    let mut path = second.to_str().unwrap().replace('\\', "/");
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    let host = if cfg!(windows) { "" } else { "localhost" };
    let second_url = format!("file://{host}{path}").replace(' ', "%20");
    git(
        &repo.0,
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            remote.to_str().unwrap(),
        ],
    );
    git(
        &repo.0,
        &["config", "--add", "remote.origin.pushurl", &second_url],
    );
    for (destination, hook) in [(&remote, "first.one"), (&second, "second.one'quoted")] {
        let marker = destination.join("planted-hook-ran");
        git(
            destination,
            &[
                "config",
                &format!("hook.{hook}.command"),
                &format!(": > '{}'", marker.display()),
            ],
        );
        git(
            destination,
            &[
                "config",
                &format!("hook.{hook}.event"),
                "reference-transaction",
            ],
        );
    }
    publish(&repo.0, TICKET).unwrap();
    push(&repo.0, "origin", TICKET).unwrap();
    let refs = [
        "for-each-ref",
        "--format=%(refname) %(objectname)",
        "refs/adlc/",
    ];
    let expected = git(&repo.0, &refs);
    assert!(!expected.is_empty());
    for destination in [&remote, &second] {
        assert_eq!(git(destination, &refs), expected);
        assert!(!destination.join("planted-hook-ran").exists());
    }
}

#[test]
fn publication_refuses_hook_names_that_cannot_be_pinned() {
    for at_destination in [false, true] {
        let (repo, remote) = prepared();
        let target = if at_destination { &remote } else { &repo.0 };
        git(target, &["config", "hook.planted=one.command", "true"]);
        git(
            target,
            &["config", "hook.planted=one.event", "reference-transaction"],
        );
        for result in [publish(&repo.0, TICKET), push(&repo.0, "origin", TICKET)] {
            let error = result.unwrap_err();
            assert!(
                error.message.contains("hook.planted=one.command"),
                "{error:?}"
            );
            assert!(
                error.next.contains("Rename or remove the hook key"),
                "{error:?}"
            );
        }
        assert!(git(&remote, &["for-each-ref", "refs/adlc/"]).is_empty());
    }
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
    assert!(
        groups::refused_group(&tools.0),
        "ADLC-FIXTURE-NOT-RUN: {} needs a group that the lookup refuses; add the user to a shared group.",
        tools.0.display()
    );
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
        .args(["--exact", &format!("publication::{name}"), "--nocapture"])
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
    adlc_conformance::test_env::assert_ran_one_test(&output);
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
        namespace: adlc_evidence::Namespace::Adlc,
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
    assert!(
        report
            .next
            .starts_with("Ask the owner to run `git push origin")
    );
    assert!(report.next.contains("`, then retry done."));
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
        .args(["--exact", &format!("publication::{name}"), "--nocapture"])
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
    adlc_conformance::test_env::assert_ran_one_test(&output);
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
        .args(["--exact", &format!("publication::{name}"), "--nocapture"])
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
    adlc_conformance::test_env::assert_ran_one_test(&output);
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
        .args(["--exact", &format!("publication::{name}"), "--nocapture"])
        .env("ADLC_PUBLICATION_GLOBAL", &repo.0)
        .env("GIT_CONFIG_GLOBAL", &config)
        .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    assert!(!marker.exists());
}

/// The checkout command writes files, so a clone filter driver must not run, and a replace ref
/// must not change the commit it reads.
#[cfg(unix)]
#[test]
fn checkout_command_runs_no_clone_filter_and_reads_no_replace_ref() {
    let repo = Repo::new();
    let marker = repo.0.join("planted-filter-ran");
    let script = repo.0.with_extension("filter.sh");
    write_executable(
        &script,
        &format!("#!/bin/sh\n: > '{}'\ncat\n", marker.display()),
        0o755,
    );
    std::fs::write(repo.0.join(".gitattributes"), "*.txt filter=planted\n").unwrap();
    let good = repo.commit("file.txt", "checked\n");
    let other = repo.commit("file.txt", "unchecked\n");
    git(&repo.0, &["reset", "-q", "--hard", &good]);
    git(
        &repo.0,
        &["config", "filter.planted.smudge", &script.to_string_lossy()],
    );
    git(&repo.0, &["config", "filter.planted.required", "true"]);
    git(&repo.0, &["replace", &good, &other]);
    let reset = |target: &str| {
        let moved = git_checkout_command(&repo.0)
            .unwrap()
            .args(["reset", "--quiet", "--hard", target])
            .output()
            .unwrap();
        assert!(
            moved.status.success(),
            "{}",
            String::from_utf8_lossy(&moved.stderr)
        );
        std::fs::read_to_string(repo.0.join("file.txt")).unwrap()
    };
    // The file changes, so a live smudge filter would run.
    assert_eq!(reset(&other), "unchecked\n");
    assert!(!marker.exists(), "the clone filter ran");
    // The replace ref names the other commit, but the checkout reads the real one.
    assert_eq!(reset(&good), "checked\n");
    assert!(!marker.exists(), "the clone filter ran");
    let fsmonitor = git_checkout_command(&repo.0)
        .unwrap()
        .args(["config", "--bool", "core.fsmonitor"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&fsmonitor.stdout).trim(), "false");
}
