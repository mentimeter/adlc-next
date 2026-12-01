//! Origin may refuse pushes to `refs/adlc/*` while it accepts the run branch.
//! The probe must find that before a run starts, and a failed publication must
//! name the refused refs.
mod support;
use adlc_evidence::*;
use support::*;

fn remote_adlc_refs(remote: &std::path::Path) -> String {
    git(
        remote,
        &["for-each-ref", "--format=%(refname)", "refs/adlc/"],
    )
}

fn refused(repo: &std::path::Path) -> Error {
    match probe_publication(repo, true).unwrap() {
        PublicationProbe::Refused(error) => error,
        other => panic!("expected a refusal: {other:?}"),
    }
}

#[test]
fn probe_of_an_unreadable_origin_pushes_nothing() {
    let repo = Repo::new();
    let missing = repo.0.join(".git/missing.git");
    git(
        &repo.0,
        &["remote", "add", "origin", missing.to_str().unwrap()],
    );
    assert!(matches!(
        probe_publication(&repo.0, true).unwrap(),
        PublicationProbe::Unreachable(_)
    ));
    assert!(!missing.exists());
}

#[test]
fn probe_can_skip_ssh_origins() {
    let repo = Repo::new();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            "git@example.test:example/project.git",
        ],
    );
    for url in [
        "git@example.test:example/project.git",
        "ssh://example.test/example/project.git",
        "git+ssh://example.test/example/project.git",
    ] {
        git(&repo.0, &["remote", "set-url", "origin", url]);
        assert!(matches!(
            probe_publication(&repo.0, false).unwrap(),
            PublicationProbe::SkippedSsh
        ));
    }
}

#[test]
fn probe_without_origin_pushes_nothing() {
    let repo = Repo::new();
    assert!(matches!(
        probe_publication(&repo.0, true).unwrap(),
        PublicationProbe::NoOrigin
    ));
}

#[test]
fn probe_accepted_by_origin_leaves_no_ref_behind() {
    let repo = Repo::new();
    let remote = repo.bare();
    assert!(matches!(
        probe_publication(&repo.0, true).unwrap(),
        PublicationProbe::Accepted
    ));
    assert_eq!(remote_adlc_refs(&remote), "");
    assert_eq!(
        git(&repo.0, &["for-each-ref", "refs/adlc/"]),
        "",
        "the probe writes no local ref"
    );
}

#[test]
fn probe_refused_by_origin_names_refs_adlc() {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let error = refused(&repo.0);
    assert!(
        error
            .message
            .starts_with("Origin refused a probe push to refs/adlc/probe/"),
        "{error:?}"
    );
    assert!(error.message.contains("refs/adlc/*"), "{error:?}");
    assert!(
        error.next.contains("accept pushes to refs/adlc/*"),
        "{error:?}"
    );
    assert_eq!(remote_adlc_refs(&remote), "");
}

#[test]
fn refused_publication_names_the_refused_ref_family() {
    let repo = Repo::new();
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    put_evidence(&repo.0, TICKET, EvidenceKind::Lesson, b"Synthetic lesson\n").unwrap();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/cert/"]);
    let error = publish(&repo.0, TICKET).unwrap_err();
    let cert = format!("refs/adlc/cert/{TICKET}");
    assert!(error.message.starts_with("git push failed:"), "{error:?}");
    assert!(
        error.message.contains(&format!(
            "origin refused the push of {cert} (ref family refs/adlc/cert/*)."
        )),
        "{error:?}"
    );
    assert!(
        error
            .message
            .ends_with("origin must accept pushes to refs/adlc/*."),
        "{error:?}"
    );
    assert!(
        error
            .next
            .starts_with("Make origin accept pushes to refs/adlc/*"),
        "{error:?}"
    );
    assert!(!remote_adlc_refs(&remote).contains(&cert));
}

/// A `git daemon` that serves one bare repository whose `pre-receive` hook
/// refuses `refs/adlc/*`. Publication disables the hooks of a local remote, so
/// only a network remote runs the hook, like a hosting server or git proxy.
#[cfg(unix)]
struct Daemon {
    child: std::process::Child,
    url: String,
}

#[cfg(unix)]
impl Daemon {
    fn start(name: &str, repo: &Repo, remote: &std::path::Path) -> Option<Self> {
        write_executable(
            &remote.join("hooks/pre-receive"),
            "#!/bin/sh\nwhile read old new name; do\n  case \"$name\" in\n    refs/adlc/*) echo \"synthetic policy: refs/adlc/* is not allowed\" >&2; exit 1 ;;\n  esac\ndone\n",
            0o755,
        );
        let base = remote.parent().unwrap();
        // Another process can take the free port before the daemon binds it.
        // Then the daemon exits, and the next attempt picks a new port.
        let mut daemon = None;
        for _ in 0..5 {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let child = std::process::Command::new("git")
                .args([
                    "daemon",
                    "--export-all",
                    "--enable=receive-pack",
                    "--reuseaddr",
                    "--listen=127.0.0.1",
                    &format!("--port={port}"),
                    &format!("--base-path={}", base.display()),
                ])
                .arg(base)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let url = format!(
                "git://127.0.0.1:{port}/{}",
                remote.file_name().unwrap().to_str().unwrap()
            );
            let mut started = Self { child, url };
            let ready = std::time::Instant::now() + std::time::Duration::from_secs(30);
            let up = loop {
                if output(&repo.0, &["ls-remote", &started.url], b"")
                    .status
                    .success()
                {
                    break true;
                }
                if started.child.try_wait().unwrap().is_some() {
                    break false;
                }
                assert!(
                    std::time::Instant::now() < ready,
                    "git daemon did not answer within 30 s"
                );
                std::thread::sleep(std::time::Duration::from_millis(50));
            };
            if up {
                daemon = Some(started);
                break;
            }
        }
        let Some(daemon) = daemon else {
            assert!(
                std::env::var_os("CI").is_none(),
                "git daemon did not start in five attempts"
            );
            eprintln!("skipped: git daemon did not start ({name})");
            return None;
        };
        git(&repo.0, &["remote", "set-url", "origin", &daemon.url]);
        Some(daemon)
    }
}

#[cfg(unix)]
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
#[test]
fn pre_receive_hook_refusal_is_found_by_the_probe_and_named_by_publication() {
    let repo = Repo::new();
    let remote = repo.bare();
    let Some(daemon) = Daemon::start(
        "pre_receive_hook_refusal_is_found_by_the_probe_and_named_by_publication",
        &repo,
        &remote,
    ) else {
        return;
    };
    // The run branch itself is accepted.
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/run"],
    );
    // A dry run never reaches the hook, so it cannot be the probe.
    git(
        &repo.0,
        &[
            "push",
            "--dry-run",
            "origin",
            "HEAD:refs/adlc/probe/dry-run",
        ],
    );
    let error = refused(&repo.0);
    assert!(
        error
            .message
            .starts_with("Origin refused a probe push to refs/adlc/probe/"),
        "{error:?}"
    );
    assert!(
        error.message.contains("pre-receive hook declined"),
        "{error:?}"
    );
    assert!(error.next.contains("refs/adlc/*"), "{error:?}");

    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    let error = publish(&repo.0, TICKET).unwrap_err();
    assert!(
        error.message.contains(&format!(
            "origin refused the push of refs/adlc/cert/{TICKET} (ref family refs/adlc/cert/*)."
        )),
        "{error:?}"
    );
    assert!(
        error
            .message
            .contains("origin must accept pushes to refs/adlc/*."),
        "{error:?}"
    );
    drop(daemon);
    assert_eq!(remote_adlc_refs(&remote), "");
}

#[test]
fn probe_reads_one_more_ref_in_its_ls_remote() {
    let repo = Repo::new();
    let missing = repo.0.join(".git/missing.git");
    git(
        &repo.0,
        &["remote", "add", "origin", missing.to_str().unwrap()],
    );
    let (probe, tips) = probe_publication_reading(&repo.0, true, Some("refs/heads/main")).unwrap();
    assert!(
        matches!(probe, PublicationProbe::Unreachable(_)),
        "{probe:?}"
    );
    assert!(tips.is_empty());

    git(&repo.0, &["remote", "remove", "origin"]);
    let remote = repo.bare();
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
    );
    git(
        &repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/other/main"],
    );
    let (probe, tips) = probe_publication_reading(&repo.0, true, Some("refs/heads/main")).unwrap();
    assert!(matches!(probe, PublicationProbe::Accepted), "{probe:?}");
    assert_eq!(tips, [head]);
    let (_, tips) = probe_publication_reading(&repo.0, true, Some("refs/heads/absent")).unwrap();
    assert!(tips.is_empty());
    assert_eq!(remote_adlc_refs(&remote), "");
}
