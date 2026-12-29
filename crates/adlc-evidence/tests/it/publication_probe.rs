//! Origin may refuse pushes to `refs/adlc/*` while it accepts the run branch.
//! The probe must find that before a run starts, and a failed publication must
//! name the refused refs.
use crate::support;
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
///
/// `git daemon` runs the program `git-daemon` as its own child. The daemon
/// writes its pid to `pid_file`, so `Drop` can stop it and not only `git`.
#[cfg(unix)]
struct Daemon {
    child: std::process::Child,
    url: String,
    pid_file: std::path::PathBuf,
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
        let pid_file = base.join("git-daemon.pid");
        // Another process can take the free port before the daemon binds it.
        // Then the daemon exits, and the next attempt picks a new port.
        let mut daemon = None;
        for _ in 0..5 {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            // A pid from an earlier attempt must never name this daemon.
            let _ = std::fs::remove_file(&pid_file);
            let child = adlc_conformance::test_env::git()
                .args([
                    "daemon",
                    "--export-all",
                    "--enable=receive-pack",
                    "--reuseaddr",
                    "--listen=127.0.0.1",
                    &format!("--port={port}"),
                    &format!("--base-path={}", base.display()),
                    &format!("--pid-file={}", pid_file.display()),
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
            let mut started = Self {
                child,
                url,
                pid_file: pid_file.clone(),
            };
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
            adlc_conformance::test_env::skip(
                name,
                "a git daemon that starts; it did not start in five attempts",
                "Install git-daemon, or free local ports for it.",
            );
            return None;
        };
        git(&repo.0, &["remote", "set-url", "origin", &daemon.url]);
        Some(daemon)
    }

    /// The pid of the `git-daemon` process, which is not the pid of `git`.
    fn pid(&self) -> Option<u32> {
        std::fs::read_to_string(&self.pid_file)
            .ok()?
            .trim()
            .parse()
            .ok()
    }
}

/// Whether a process with `pid` exists. `kill -0` sends no signal; it only
/// checks the pid, without `unsafe` code.
#[cfg(unix)]
fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(unix)]
impl Drop for Daemon {
    /// Stops `git-daemon` first, so that `git` reaps it and exits. A kill of
    /// `git` alone leaves `git-daemon` running, with the port and every file
    /// descriptor that it inherited.
    fn drop(&mut self) {
        let daemon = self.pid();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        if let Some(pid) = daemon {
            let _ = std::process::Command::new("kill")
                .arg(pid.to_string())
                .stderr(std::process::Stdio::null())
                .status();
            while self.child.try_wait().is_ok_and(|exit| exit.is_none())
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        // If `git` died first, init reaps `git-daemon`; wait for that too.
        while daemon.is_some_and(alive) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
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
    let pid = daemon.pid().expect("git daemon wrote its pid file");
    assert!(alive(pid), "the pid names the running git-daemon");
    drop(daemon);
    assert!(!alive(pid), "git-daemon {pid} still runs after drop");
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

fn remote_mirror_refs(remote: &std::path::Path) -> String {
    git(
        remote,
        &["for-each-ref", "--format=%(refname)", "refs/heads/adlc/"],
    )
}

#[test]
fn mirror_probe_runs_only_after_refs_adlc_is_refused_and_leaves_no_branch() {
    let repo = Repo::new();
    let remote = repo.bare();
    // Accepted refs/adlc/*: the mirror is never probed.
    assert!(matches!(
        probe_publication_with(&repo.0, true, true, None).unwrap().0,
        PublicationProbe::Accepted
    ));
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    match probe_publication_with(&repo.0, true, true, None).unwrap().0 {
        PublicationProbe::Mirror(error, None) => assert!(
            error
                .message
                .starts_with("Origin refused a probe push to refs/adlc/probe/"),
            "{error:?}"
        ),
        other => panic!("expected the branch mirror: {other:?}"),
    }
    assert_eq!(remote_mirror_refs(&remote), "");
    assert_eq!(remote_adlc_refs(&remote), "");
    // Without the mirror, the refusal stays.
    assert!(matches!(
        probe_publication_with(&repo.0, true, false, None)
            .unwrap()
            .0,
        PublicationProbe::Refused(_)
    ));
    assert_eq!(remote_mirror_refs(&remote), "", "no mirror probe ran");
    git(
        &remote,
        &["config", "--add", "receive.hideRefs", "refs/heads/adlc/"],
    );
    match probe_publication_with(&repo.0, true, true, None).unwrap().0 {
        PublicationProbe::Refused(error) => {
            assert!(
                error
                    .message
                    .contains("Origin also refused the branch mirror probe refs/heads/adlc/probe/"),
                "{error:?}"
            );
            assert!(
                error.next.starts_with(
                    "Make origin accept pushes to refs/adlc/* or to the branch mirror refs/heads/adlc/*"
                ),
                "{error:?}"
            );
        }
        other => panic!("expected a refusal: {other:?}"),
    }
}

#[test]
fn branch_mirror_publication_only_fast_forwards() {
    let repo = Repo::new();
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    publish_to(&repo.0, TICKET, Namespace::Branches).unwrap();
    let cert = format!("refs/adlc/cert/{TICKET}");
    let mirror = mirror_name(&cert);
    assert_eq!(mirror, format!("refs/heads/adlc/cert/{TICKET}"));
    let first = git(&repo.0, &["rev-parse", &cert]);
    assert_eq!(git(&remote, &["rev-parse", &mirror]), first);
    assert_eq!(remote_adlc_refs(&remote), "");

    // A later statement fast-forwards the mirror.
    append_local(
        &repo.0,
        TICKET,
        statement(&repo.0, "review"),
        &Signer::Unsigned,
    )
    .unwrap();
    publish_to(&repo.0, TICKET, Namespace::Branches).unwrap();
    let second = git(&repo.0, &["rev-parse", &cert]);
    assert_eq!(git(&remote, &["rev-parse", &mirror]), second);

    // Someone rewinds the local chain: ADLC refuses before it pushes.
    git(&repo.0, &["update-ref", &cert, &first]);
    let error = publish_to(&repo.0, TICKET, Namespace::Branches).unwrap_err();
    assert!(
        error.message.starts_with(&format!(
            "origin's branch mirror `{mirror}` is at `{second}`, which the local `{cert}` at `{first}` does not contain."
        )),
        "{error:?}"
    );
    assert!(error.message.contains("never forces it"), "{error:?}");
    assert!(
        error.next.contains(&format!("`git push origin :{mirror}`")),
        "{error:?}"
    );
    assert_eq!(git(&remote, &["rev-parse", &mirror]), second);
}

#[test]
fn mirror_probe_pushes_an_empty_tree_and_keeps_the_mirror_when_origin_keeps_it() {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    // Like a ruleset that blocks deletion: origin keeps the probe branch.
    git(&remote, &["config", "receive.denyDeletes", "true"]);
    match probe_publication_with(&repo.0, true, true, None).unwrap().0 {
        PublicationProbe::Mirror(_, Some(text)) => {
            assert!(
                text.starts_with("Origin kept the probe ref refs/heads/adlc/probe/"),
                "{text}"
            );
            assert!(text.contains("No action is needed."), "{text}");
            assert!(!text.contains("git push origin :"), "{text}");
            assert_eq!(
                adlc_evidence::kept_probe_ref(&text),
                Some(remote_mirror_refs(&remote).trim()),
                "{text}"
            );
        }
        other => panic!("expected the branch mirror with a kept probe ref: {other:?}"),
    }
    let kept = remote_mirror_refs(&remote);
    assert_eq!(kept.lines().count(), 1, "{kept}");
    let empty_tree = git(&repo.0, &["hash-object", "-t", "tree", "/dev/null"]);
    assert_eq!(
        git(
            &remote,
            &["rev-parse", &format!("{}^{{tree}}", kept.trim())]
        ),
        empty_tree,
        "the mirror probe never pushes the working tree"
    );
    assert_eq!(
        git(&remote, &["rev-list", "--count", kept.trim()]),
        "1",
        "the mirror probe commit has no parent"
    );
    assert_eq!(
        git(&repo.0, &["for-each-ref", "refs/adlc/", "refs/heads/adlc/"]),
        "",
        "the probe writes no local ref"
    );
}

#[cfg(unix)]
#[test]
fn refused_probe_still_tries_one_delete_of_its_ref() {
    let repo = Repo::new();
    let remote = repo.bare();
    let Some(daemon) = Daemon::start(
        "refused_probe_still_tries_one_delete_of_its_ref",
        &repo,
        &remote,
    ) else {
        return;
    };
    let log = remote.join("probe-updates.log");
    // Log every update the hook sees, then refuse it.
    write_executable(
        &remote.join("hooks/pre-receive"),
        &format!(
            "#!/bin/sh\nwhile read old new name; do\n  echo \"$new $name\" >> '{}'\ndone\necho \"synthetic policy\" >&2\nexit 1\n",
            log.display()
        ),
        0o755,
    );
    let _ = refused(&repo.0);
    drop(daemon);
    let seen = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = seen.lines().collect();
    assert_eq!(lines.len(), 2, "{seen}");
    assert!(!lines[0].starts_with("0000"), "{seen}");
    assert!(lines[1].starts_with("0000"), "{seen}");
    let name = |line: &str| line.split_once(' ').unwrap().1.to_owned();
    assert_eq!(name(lines[0]), name(lines[1]), "{seen}");
    assert_eq!(remote_adlc_refs(&remote), "");
}

fn cache_file(repo: &std::path::Path) -> std::path::PathBuf {
    repo.join(".git/adlc-next/publication-probe.json")
}

fn cached(repo: &std::path::Path, mirror: bool) -> PublicationProbe {
    probe_publication_cache(repo, true, mirror, None, true)
        .unwrap()
        .0
}

#[cfg(unix)]
#[test]
fn a_kept_probe_ref_is_updated_by_the_next_probe_and_never_doubled() {
    let repo = Repo::new();
    let remote = repo.bare();
    let Some(daemon) = Daemon::start(
        "a_kept_probe_ref_is_updated_by_the_next_probe_and_never_doubled",
        &repo,
        &remote,
    ) else {
        return;
    };
    // Like a proxy that refuses deletes: origin takes the ref and keeps it.
    // A delete has an all-zero new id; match only that, never a real id that starts with 0.
    write_executable(
        &remote.join("hooks/pre-receive"),
        "#!/bin/sh\nwhile read old new name; do\n  case \"$new\" in\n    *[!0]*) ;;\n    *) echo \"synthetic policy: no deletes\" >&2; exit 1 ;;\n  esac\ndone\n",
        0o755,
    );
    for round in 0..3 {
        if round > 0 {
            repo.commit(&format!("round-{round}.txt"), "more\n");
        }
        let probe = probe_publication(&repo.0, true).unwrap();
        let PublicationProbe::Left(text) = &probe else {
            panic!("{probe:?}");
        };
        assert!(text.contains("is harmless"), "{text}");
        assert!(text.contains("No action is needed."), "{text}");
        assert!(
            !text.contains("git push origin :"),
            "no manual step: {text}"
        );
        let kept = remote_adlc_refs(&remote);
        assert_eq!(kept.lines().count(), 1, "round {round}: {kept}");
        assert!(kept.starts_with("refs/adlc/probe/"), "{kept}");
        assert_eq!(
            git(&remote, &["rev-parse", kept.trim()]),
            git(&repo.0, &["rev-parse", "HEAD"]),
            "the kept ref follows HEAD"
        );
    }
    drop(daemon);
}

#[test]
fn a_kept_mirror_probe_ref_is_updated_by_the_next_probe_and_never_doubled() {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    git(&remote, &["config", "receive.denyDeletes", "true"]);
    for _ in 0..3 {
        assert!(matches!(
            probe_publication_with(&repo.0, true, true, None).unwrap().0,
            PublicationProbe::Mirror(_, Some(_))
        ));
        assert_eq!(remote_mirror_refs(&remote).lines().count(), 1);
    }
}

#[test]
fn the_probe_ref_is_named_by_the_push_urls_of_origin() {
    let repo = Repo::new();
    let remote = repo.bare();
    let other = repo.0.join(".git/other.git");
    git(
        &repo.0,
        &["init", "--quiet", "--bare", other.to_str().unwrap()],
    );
    let mut names = Vec::new();
    for bare in [&remote, &other, &remote] {
        git(bare, &["config", "receive.hideRefs", "refs/adlc/"]);
        git(bare, &["config", "receive.denyDeletes", "true"]);
        git(
            &repo.0,
            &["remote", "set-url", "origin", bare.to_str().unwrap()],
        );
        let _ = probe_publication_with(&repo.0, true, true, None).unwrap();
        names.push(remote_mirror_refs(bare));
    }
    assert_ne!(names[0], names[1], "another URL, another ref");
    assert_eq!(names[0], names[2], "the same URL, the same ref");
}

#[test]
fn a_fresh_accepted_probe_is_reused_without_a_push() {
    let repo = Repo::new();
    let remote = repo.bare();
    assert!(matches!(
        probe_publication_cache(&repo.0, true, false, None, true)
            .unwrap()
            .0,
        PublicationProbe::Accepted
    ));
    assert!(cache_file(&repo.0).exists());
    // Origin now refuses. A full probe sees it; a cache hit does not push.
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    assert!(matches!(cached(&repo.0, false), PublicationProbe::Accepted));
    assert!(matches!(
        probe_publication_with(&repo.0, true, false, None)
            .unwrap()
            .0,
        PublicationProbe::Refused(_)
    ));
}

#[test]
fn a_cache_hit_still_reads_origin() {
    let repo = Repo::new();
    let remote = repo.bare();
    let _ = cached(&repo.0, false);
    let missing = repo.0.join(".git/gone.git");
    std::fs::rename(&remote, &missing).unwrap();
    assert!(
        matches!(cached(&repo.0, false), PublicationProbe::Unreachable(_)),
        "an unreadable origin is never assumed fine"
    );
}

#[test]
fn a_missing_stale_or_unreadable_cache_means_a_full_probe() {
    let repo = Repo::new();
    let remote = repo.bare();
    let _ = cached(&repo.0, false);
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    let path = cache_file(&repo.0);
    let good = std::fs::read_to_string(&path).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&good).unwrap();
    let broken = [
        // Older than the TTL.
        {
            value["at"] = serde_json::json!(1);
            value.to_string()
        },
        // From the future.
        {
            value["at"] = serde_json::json!(u64::MAX / 2);
            value.to_string()
        },
        "not json".to_owned(),
        "{}".to_owned(),
    ];
    for text in broken {
        std::fs::write(&path, &text).unwrap();
        assert!(
            matches!(cached(&repo.0, false), PublicationProbe::Refused(_)),
            "{text}"
        );
    }
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        cached(&repo.0, false),
        PublicationProbe::Refused(_)
    ));
}

#[test]
fn a_changed_push_url_invalidates_the_cache() {
    let repo = Repo::new();
    let _ = repo.bare();
    let _ = cached(&repo.0, false);
    let other = repo.0.join(".git/other.git");
    git(
        &repo.0,
        &["init", "--quiet", "--bare", other.to_str().unwrap()],
    );
    git(&other, &["config", "receive.hideRefs", "refs/adlc/"]);
    git(
        &repo.0,
        &["remote", "set-url", "origin", other.to_str().unwrap()],
    );
    assert!(matches!(
        cached(&repo.0, false),
        PublicationProbe::Refused(_)
    ));
}

#[test]
fn a_refusal_is_never_cached() {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    assert!(matches!(
        cached(&repo.0, false),
        PublicationProbe::Refused(_)
    ));
    assert!(!cache_file(&repo.0).exists());
    git(&remote, &["config", "--unset", "receive.hideRefs"]);
    assert!(matches!(cached(&repo.0, false), PublicationProbe::Accepted));
}

#[test]
fn a_cached_mirror_result_does_not_apply_when_the_mirror_is_off() {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&remote, &["config", "receive.hideRefs", "refs/adlc/"]);
    assert!(matches!(
        cached(&repo.0, true),
        PublicationProbe::Mirror(..)
    ));
    assert!(matches!(
        cached(&repo.0, true),
        PublicationProbe::Mirror(..)
    ));
    assert!(matches!(
        cached(&repo.0, false),
        PublicationProbe::Refused(_)
    ));
}

#[test]
fn mirror_clash_cases() {
    let cases = [
        ("adlc", true),
        ("adlc/cert/T-1", true),
        ("adlc/evidence/x/T-1", true),
        ("adlc/reviewed/T-1", true),
        ("adlc/probe/key", true),
        ("adlc/remote/T-1/name", true),
        ("adlc/signer/T-1", true),
        ("adlc/grants/id", true),
        ("adlc/countersign/T-1/abc", true),
        ("adlc/review-snapshots/x", true),
        ("adlc/repository-checks", false),
        ("adlc/work", false),
        ("adlc/cert-ish", false),
        ("feature/adlc/cert/T-1", false),
        ("ADLC/cert/T-1", false),
        ("adlc/", false),
    ];
    for (branch, expected) in cases {
        assert_eq!(mirror_clash(branch), expected, "{branch}");
    }
}

#[test]
fn mirror_branch_vectors_pass() {
    use adlc_conformance::{schema, vectors};
    const FILE: &str = "evidence/mirror-branch.jsonl";
    let cases = vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/evidence/mirror-branch.jsonl"),
    )
    .expect("read mirror branch vectors");
    assert!(!cases.is_empty());
    for case in cases {
        schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        assert_eq!(
            in_branch_mirror(case.str("branch")),
            case.value["expect"].as_bool().unwrap(),
            "{}",
            case.at()
        );
    }
}

fn remote_refs(remote: &std::path::Path) -> Vec<String> {
    git(
        remote,
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

/// A repository on the run branch `run/push`, with origin a local bare repository that holds
/// `main`. Returns the repository, the remote and the run branch's head.
fn run_branch_repo() -> (Repo, std::path::PathBuf, String) {
    let repo = Repo::new();
    let remote = repo.bare();
    git(&repo.0, &["push", "--quiet", "origin", "main"]);
    git(&repo.0, &["checkout", "--quiet", "-b", "run/push"]);
    let head = repo.commit("work.txt", "one\n");
    (repo, remote, head)
}

#[test]
fn the_run_branch_push_moves_only_that_branch_and_only_forward() {
    let (repo, remote, head) = run_branch_repo();
    let main = git(&remote, &["rev-parse", "refs/heads/main"]);
    assert_eq!(
        push_run_branch(&repo.0, "run/push", &head).unwrap(),
        RunBranchPush::Pushed
    );
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/run/push"]), head);
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/main"]), main);
    let mut refs = remote_refs(&remote);
    refs.sort();
    assert_eq!(
        refs,
        vec![
            format!("refs/heads/main {main}"),
            format!("refs/heads/run/push {head}")
        ]
    );
    // Nothing new: no push.
    assert_eq!(
        push_run_branch(&repo.0, "run/push", &head).unwrap(),
        RunBranchPush::Current
    );
    // A new commit fast-forwards the branch.
    let next = repo.commit("work.txt", "two\n");
    assert_eq!(
        push_run_branch(&repo.0, "run/push", &next).unwrap(),
        RunBranchPush::Pushed
    );
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/run/push"]), next);
}

#[test]
fn a_diverged_remote_run_branch_is_never_forced() {
    let (repo, remote, head) = run_branch_repo();
    assert_eq!(
        push_run_branch(&repo.0, "run/push", &head).unwrap(),
        RunBranchPush::Pushed
    );
    // Rewrite local history so origin's branch is no longer contained.
    git(&repo.0, &["reset", "--quiet", "--hard", "HEAD~1"]);
    let other = repo.commit("other.txt", "other\n");
    let error = push_run_branch(&repo.0, "run/push", &other).unwrap_err();
    assert!(
        error.message.contains("does not contain"),
        "{}",
        error.message
    );
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/run/push"]), head);
}

#[test]
fn the_run_branch_push_skips_without_origin_and_refuses_the_default_branch_or_a_moved_head() {
    let repo = Repo::new();
    git(&repo.0, &["checkout", "--quiet", "-b", "run/push"]);
    let head = repo.commit("work.txt", "one\n");
    assert_eq!(
        push_run_branch(&repo.0, "run/push", &head).unwrap(),
        RunBranchPush::Current
    );

    let (repo, remote, head) = run_branch_repo();
    // HEAD is not the head that ADLC checked.
    let base = git(&repo.0, &["rev-parse", "HEAD~1"]);
    assert!(push_run_branch(&repo.0, "run/push", &base).is_err());
    // The default branch is never pushed.
    git(&repo.0, &["checkout", "--quiet", "main"]);
    let main = repo.commit("main.txt", "main\n");
    let error = push_run_branch(&repo.0, "main", &main).unwrap_err();
    assert!(
        error.message.contains("default branch"),
        "{}",
        error.message
    );
    assert_ne!(git(&remote, &["rev-parse", "refs/heads/main"]), main);
    assert!(
        !remote_refs(&remote)
            .iter()
            .any(|line| line.starts_with("refs/heads/run/push ")),
        "{head}"
    );
}

#[cfg(unix)]
#[test]
fn a_run_branch_push_that_origin_refuses_moves_nothing() {
    let (repo, remote, head) = run_branch_repo();
    let Some(daemon) = Daemon::start(
        "a_run_branch_push_that_origin_refuses_moves_nothing",
        &repo,
        &remote,
    ) else {
        return;
    };
    write_executable(
        &remote.join("hooks/pre-receive"),
        "#!/bin/sh\necho \"synthetic policy: no pushes\" >&2\nexit 1\n",
        0o755,
    );
    let error = push_run_branch(&repo.0, "run/push", &head).unwrap_err();
    drop(daemon);
    assert!(
        error.message.contains("pre-receive hook declined")
            || error.message.contains("synthetic policy"),
        "{}",
        error.message
    );
    assert!(
        !remote_refs(&remote)
            .iter()
            .any(|line| line.starts_with("refs/heads/run/push ")),
    );
}

/// Origin's `run/push` after a person's change on the host, at the run's pushed head `head`,
/// with `main` one commit ahead. `kind` names the change. The local objects of the new tip are
/// pruned, so ADLC fetches them.
fn update_origin(repo: &Repo, kind: &str) -> String {
    let on = |args: &[&str]| git(&repo.0, args);
    on(&["checkout", "--quiet", "main"]);
    repo.commit("main.txt", "main\n");
    on(&["push", "--quiet", "origin", "main"]);
    if kind == "update merge over update merge" {
        on(&["checkout", "--quiet", "--detach", "run/push"]);
        on(&["merge", "--quiet", "--no-edit", "--no-ff", "main"]);
        let first = on(&["rev-parse", "HEAD"]);
        on(&["checkout", "--quiet", "main"]);
        repo.commit("main.txt", "main two\n");
        on(&["push", "--quiet", "origin", "main"]);
        on(&["checkout", "--quiet", "--detach", &first]);
        on(&["merge", "--quiet", "--no-edit", "--no-ff", "main"]);
        let tip = on(&["rev-parse", "HEAD"]);
        on(&[
            "push",
            "--quiet",
            "--force",
            "origin",
            "HEAD:refs/heads/run/push",
        ]);
        on(&["checkout", "--quiet", "run/push"]);
        on(&["reflog", "expire", "--expire=now", "--all"]);
        on(&["gc", "--quiet", "--prune=now"]);
        return tip;
    }
    on(&["checkout", "--quiet", "--detach", "run/push"]);
    match kind {
        "update merge" | "hand-edited merge" => {
            on(&["merge", "--quiet", "--no-edit", "--no-ff", "main"]);
            if kind == "hand-edited merge" {
                repo.commit("edit.txt", "edit\n");
                on(&["reset", "--quiet", "--soft", "HEAD~1"]);
                on(&["commit", "--quiet", "--amend", "--no-edit"]);
            }
        }
        "merge of another branch" => {
            on(&["checkout", "--quiet", "-b", "side", "main~1"]);
            repo.commit("side.txt", "side\n");
            on(&["checkout", "--quiet", "--detach", "run/push"]);
            on(&["merge", "--quiet", "--no-edit", "--no-ff", "side"]);
            on(&["branch", "--quiet", "-D", "side"]);
        }
        "rewritten" => {
            on(&["checkout", "--quiet", "--detach", "main"]);
            on(&["cherry-pick", "run/push"]);
        }
        other => panic!("unknown kind {other}"),
    }
    let tip = on(&["rev-parse", "HEAD"]);
    on(&[
        "push",
        "--quiet",
        "--force",
        "origin",
        "HEAD:refs/heads/run/push",
    ]);
    on(&["checkout", "--quiet", "run/push"]);
    on(&["reflog", "expire", "--expire=now", "--all"]);
    on(&["gc", "--quiet", "--prune=now"]);
    tip
}

#[test]
fn an_update_merge_on_origin_defers_the_push_and_other_changes_keep_a_refusal() {
    for (kind, deferred) in [
        ("update merge", true),
        ("update merge over update merge", true),
        ("hand-edited merge", false),
        ("merge of another branch", false),
        ("rewritten", false),
    ] {
        let (repo, remote, head) = run_branch_repo();
        assert_eq!(
            push_run_branch(&repo.0, "run/push", &head).unwrap(),
            RunBranchPush::Pushed,
            "{kind}"
        );
        let tip = update_origin(&repo, kind);
        let next = repo.commit("work.txt", "two\n");
        let pushed = push_run_branch(&repo.0, "run/push", &next);
        if deferred {
            assert_eq!(pushed.unwrap(), RunBranchPush::UpdateMerge, "{kind}");
        } else {
            let error = pushed.unwrap_err();
            if kind == "rewritten" {
                assert!(
                    error.message.contains("Update with rebase"),
                    "{kind}: {error}"
                );
            }
        }
        assert_eq!(
            git(&remote, &["rev-parse", "refs/heads/run/push"]),
            tip,
            "{kind}"
        );
    }
}

#[test]
fn close_merges_the_certified_commit_with_an_update_merge_and_never_a_conflict() {
    for (name, conflict) in [("clean", false), ("conflict", true)] {
        let (repo, remote, head) = run_branch_repo();
        push_run_branch(&repo.0, "run/push", &head).unwrap();
        let tip = update_origin(&repo, "update merge");
        // The certified commit: a conflict adds the file that the default branch added.
        let certified = if conflict {
            repo.commit("main.txt", "run\n")
        } else {
            repo.commit("work.txt", "two\n")
        };
        append_local(
            &repo.0,
            TICKET,
            statement(&repo.0, "build"),
            &Signer::Unsigned,
        )
        .unwrap();
        let report = close_run(&CloseRun {
            repo: &repo.0,
            ticket: TICKET,
            branch: Some("run/push"),
            signals: &[],
            signer: &Signer::Unsigned,
            namespace: adlc_evidence::Namespace::Adlc,
        });
        let origin = git(&remote, &["rev-parse", "refs/heads/run/push"]);
        if conflict {
            assert!(!report.pushed, "{name}: {report:?}");
            assert_eq!(origin, tip, "{name}");
            continue;
        }
        assert!(report.pushed, "{name}: {report:?}");
        assert_eq!(
            git(&remote, &["rev-parse", "refs/heads/run/push^1"]),
            certified,
            "{name}"
        );
        assert_eq!(
            git(&remote, &["rev-parse", "refs/heads/run/push^2"]),
            tip,
            "{name}"
        );
        assert_eq!(git(&repo.0, &["rev-parse", "HEAD"]), certified, "{name}");
    }
}
