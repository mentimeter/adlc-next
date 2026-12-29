use crate::support;
use adlc_evidence::*;
use sha2::{Digest as _, Sha256};
use support::*;

#[test]
fn removed_statement_object_fails_outside_a_scope() {
    let repo = Repo::new();
    for step in ["build", "review"] {
        append_local(&repo.0, TICKET, statement(&repo.0, step), &Signer::Unsigned).unwrap();
    }
    let entries = reuse_object_reads(|| read_chain(&repo.0, TICKET).unwrap());
    assert_eq!(entries.len(), 2);
    let tip = &entries.last().unwrap().0;
    let object = repo.0.join(".git/objects").join(&tip[..2]).join(&tip[2..]);
    #[cfg(windows)]
    {
        let mut permissions = object.metadata().unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&object, permissions).unwrap();
    }
    std::fs::remove_file(object).unwrap();
    let error = read_chain(&repo.0, TICKET).unwrap_err();
    assert!(
        error
            .message
            .starts_with(&format!("Certificate commit {tip}:")),
        "Unexpected error: {}",
        error.message
    );
    reuse_object_reads(|| {
        let error = read_chain(&repo.0, TICKET).unwrap_err();
        assert!(
            error
                .message
                .starts_with(&format!("Certificate commit {tip}:")),
            "Unexpected error: {}",
            error.message
        );
    });
}

#[test]
fn chain_signals_deduplicates_ids() {
    let repo = Repo::new();
    for (step, ids) in [
        ("build", vec!["behavior-change", "behavior-change"]),
        ("review", vec!["future-signal", "behavior-change"]),
    ] {
        let mut st = statement(&repo.0, step);
        st.predicate.signals = ids.into_iter().map(String::from).collect();
        append_local(&repo.0, TICKET, st, &Signer::Unsigned).unwrap();
    }
    assert_eq!(
        chain_signals(&repo.0, TICKET).unwrap(),
        ["behavior-change", "future-signal"]
    );
}

#[test]
fn chain_signals_refuses_broken_chain() {
    let repo = Repo::new();
    let entries = chain(&repo.0, &Signer::Unsigned);
    rewrite(&repo.0, &entries, 0, false);
    let expected = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap_err();
    let error = chain_signals(&repo.0, TICKET).unwrap_err();
    assert_eq!(error.message, expected.message);
    assert_eq!(error.next, expected.next);
}

#[test]
fn vectors_match_check_statements() {
    for line in include_str!("../../../../conformance/vectors/evidence/statements.jsonl").lines() {
        let vector: serde_json::Value = serde_json::from_str(line).unwrap();
        let entries: Vec<Vec<u8>> = vector["statements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| format!("{}\n", s.as_str().unwrap()).into_bytes())
            .collect();
        let head: Option<Digest> = vector
            .get("head")
            .map(|head| serde_json::from_value(head.clone()).unwrap());
        let result = check_statements(vector["ticket"].as_str().unwrap(), &entries, head.as_ref());
        let outcome = result
            .as_ref()
            .map_or_else(|e| e.message.split(':').next().unwrap(), |_| "valid");
        assert_eq!(
            outcome,
            vector["expect"].as_str().unwrap(),
            "{}: {result:?}",
            vector["id"]
        );
        if let Some(tip) = vector.get("chainTip") {
            let closed = adlc_evidence::closed_tip(&entries);
            assert_eq!(
                if closed { "closed" } else { "incomplete" },
                tip,
                "{}",
                vector["id"]
            );
        }
    }
}

fn newer_writer_bytes(entries: &[(String, Vec<u8>)], previous: Option<&str>) -> Vec<u8> {
    let mut text = String::from_utf8(entries[2].1.clone()).unwrap();
    text.pop();
    if let Some(previous) = previous {
        let marker = "\"previous\":";
        let start = text.find(marker).unwrap() + marker.len();
        let end = text[start..].find(",\"time\":").unwrap() + start;
        text.replace_range(start..end, &serde_json::to_string(previous).unwrap());
    }
    text = text.replacen("\"version\":\"0.0.0\"", "\"version\":\"999.0.0\"", 1);
    text = text.replacen("\"predicate\":{", "\"predicate\":{\"futureField\":true,", 1);
    text.push('\n');
    text.into_bytes()
}

fn tree_for_statement(repo: &std::path::Path, bytes: &[u8]) -> String {
    let blob =
        String::from_utf8(git_bytes(repo, &["hash-object", "-w", "--stdin"], bytes)).unwrap();
    let listing = format!("100644 blob {}\tstatement.json\n", blob.trim());
    String::from_utf8(git_bytes(repo, &["mktree"], listing.as_bytes()))
        .unwrap()
        .trim()
        .to_string()
}

fn commit_statement(repo: &std::path::Path, parent: &str, bytes: &[u8], sign: bool) -> String {
    let tree = tree_for_statement(repo, bytes);
    let commit = if sign {
        git(
            repo,
            &[
                "commit-tree",
                "-S",
                &tree,
                "-p",
                parent,
                "-m",
                "Record certificate",
            ],
        )
    } else {
        git(
            repo,
            &[
                "commit-tree",
                "--no-gpg-sign",
                &tree,
                "-p",
                parent,
                "-m",
                "Record certificate",
            ],
        )
    };
    git(
        repo,
        &["update-ref", &format!("refs/adlc/cert/{TICKET}"), &commit],
    );
    commit
}

fn commit_with_old_signature(
    repo: &std::path::Path,
    original: &str,
    parent: &str,
    bytes: &[u8],
) -> String {
    let tree = tree_for_statement(repo, bytes);
    let raw = String::from_utf8(git_bytes(repo, &["cat-file", "commit", original], &[])).unwrap();
    let (headers, message) = raw.split_once("\n\n").unwrap();
    let mut rebuilt = String::new();
    for line in headers.lines() {
        if line.starts_with("tree ") {
            rebuilt.push_str(&format!("tree {tree}\n"));
        } else if line.starts_with("parent ") {
            rebuilt.push_str(&format!("parent {parent}\n"));
        } else {
            rebuilt.push_str(line);
            rebuilt.push('\n');
        }
    }
    rebuilt.push('\n');
    rebuilt.push_str(message);
    let commit = String::from_utf8(git_bytes(
        repo,
        &["hash-object", "-w", "-t", "commit", "--stdin"],
        rebuilt.as_bytes(),
    ))
    .unwrap()
    .trim()
    .to_string();
    git(
        repo,
        &["update-ref", &format!("refs/adlc/cert/{TICKET}"), &commit],
    );
    commit
}

#[test]
fn newer_writer_keeps_signature_and_link_checks() {
    if isolated("chain::newer_writer_keeps_signature_and_link_checks") {
        return;
    }
    for case in ["good signature", "changed byte", "broken previous"] {
        let repo = Repo::new();
        let Some((signer, verify)) = key(&repo.0) else {
            return;
        };
        let entries = chain(&repo.0, &signer);
        let parent = &entries[1].0;
        match case {
            "good signature" => {
                let bytes = newer_writer_bytes(&entries, None);
                commit_statement(&repo.0, parent, &bytes, true);
                let error = check_chain(&repo.0, TICKET, &verify).unwrap_err();
                assert!(
                    error.message.starts_with("newer-writer:"),
                    "{case}: {error:?}"
                );
                assert!(!error.next.is_empty());
            }
            "changed byte" => {
                let bytes = newer_writer_bytes(&entries, None);
                let original = commit_statement(&repo.0, parent, &bytes, true);
                let mut tampered = bytes;
                tampered.insert(0, b' ');
                let changed = commit_with_old_signature(&repo.0, &original, parent, &tampered);
                let error = check_chain(&repo.0, TICKET, &verify).unwrap_err();
                assert!(error.message.contains(&changed), "{case}: {error:?}");
                assert!(
                    !error.message.starts_with("newer-writer:"),
                    "{case}: {error:?}"
                );
            }
            "broken previous" => {
                let bytes = newer_writer_bytes(&entries, Some("sha256:wrong"));
                commit_statement(&repo.0, parent, &bytes, true);
                let error = check_chain(&repo.0, TICKET, &verify).unwrap_err();
                assert!(
                    error.message.starts_with("broken-chain:"),
                    "{case}: {error:?}"
                );
                assert!(!error.next.is_empty());
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn subject_digest_shapes_and_head_binding() {
    let repo = Repo::new();
    let mut st = statement(&repo.0, "build");
    for width in [40, 64] {
        st.subject[0].digest = Digest {
            git_commit: "a".repeat(width),
            git_tree: "b".repeat(width),
            patch_id: Some("c".repeat(width)),
        };
        let head = st.subject[0].digest.clone();
        check_statements(TICKET, &[bytes(&st)], Some(&head)).unwrap();
        let mut mutation = st.clone();
        mutation.predicate.step = "mutation".into();
        mutation.predicate.result = StepResult::NotRun {
            reason: MUTATION_TOOL_ERROR_REASON.into(),
        };
        mutation.predicate.evidence = vec![EvidenceRef {
            name: MUTATION_TOOL_ERROR_EVIDENCE.into(),
            digest: format!("sha256:{}", "a".repeat(64)),
        }];
        let record = serde_json::json!({
            "schema":"adlc.mutation-tool-error/1","kind":"builtin-mutator-init",
            "stage":"pack-asset","pack":"rust","attempts":2,"reason":MUTATION_TOOL_ERROR_REASON,
            "tree":head.git_tree,"restorationVerified":true,"priorCompleted":0,"priorPending":1
        });
        for (case, field, value, valid) in [
            ("pack asset", "stage", serde_json::json!("pack-asset"), true),
            (
                "mutator load",
                "stage",
                serde_json::json!("mutator-load"),
                true,
            ),
            ("unknown stage", "stage", serde_json::json!("run"), false),
            ("unknown kind", "kind", serde_json::json!("timeout"), false),
            ("schema", "schema", serde_json::json!("other"), false),
            ("reason", "reason", serde_json::json!("other"), false),
            ("unknown field", "extra", serde_json::json!(true), false),
            ("attempts", "attempts", serde_json::json!(3), false),
            (
                "unsafe",
                "restorationVerified",
                serde_json::json!(false),
                false,
            ),
            ("path", "pack", serde_json::json!("../rust"), false),
            ("empty", "pack", serde_json::json!(""), false),
            ("long", "pack", serde_json::json!("a".repeat(65)), false),
            ("tree", "tree", serde_json::json!("a".repeat(width)), false),
        ] {
            let mut edited = record.clone();
            edited[field] = value;
            let accepted = serde_json::from_value::<MutationToolError>(edited)
                .is_ok_and(|error| error.matches_statement(&mutation));
            assert_eq!(accepted, valid, "{case} ({width})");
        }
        for case in ["duplicate", "mixed", "wrong reason"] {
            let mut bad = mutation.clone();
            let mut extra = bad.predicate.evidence[0].clone();
            if case == "wrong reason" {
                bad.predicate.result = StepResult::NotRun {
                    reason: "other".into(),
                };
            } else {
                if case == "mixed" {
                    extra.name = "mutation".into();
                }
                bad.predicate.evidence.push(extra);
            }
            assert!(
                check_statements(TICKET, &[bytes(&bad)], None).is_err(),
                "{case}"
            );
        }
        for field in ["commit", "tree", "patch"] {
            let mut bad = st.clone();
            let digest = &mut bad.subject[0].digest;
            match field {
                "commit" => digest.git_commit = "z".repeat(width),
                "tree" => digest.git_tree = "b".repeat(39),
                _ => digest.patch_id = Some("not-hex".into()),
            }
            assert!(
                check_statements(TICKET, &[bytes(&bad)], None)
                    .unwrap_err()
                    .message
                    .starts_with("bad-subject:")
            );
        }
        let mut other = head.clone();
        other.git_tree = "d".repeat(width);
        assert!(
            check_statements(TICKET, &[bytes(&st)], Some(&other))
                .unwrap_err()
                .message
                .starts_with("wrong-subject:")
        );
        other = head;
        other.patch_id = None;
        assert!(
            check_statements(TICKET, &[bytes(&st)], Some(&other))
                .unwrap_err()
                .message
                .starts_with("wrong-subject:")
        );
    }
}

#[test]
fn three_statements_round_trip() {
    let repo = Repo::new();
    let entries = chain(&repo.0, &Signer::Unsigned);
    assert_eq!(entries.len(), 3);
    let report = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
    assert_eq!(
        report.commits,
        entries.iter().map(|e| e.0.clone()).collect::<Vec<_>>()
    );
    for (i, (commit, stored)) in entries.iter().enumerate() {
        assert_eq!(
            *stored,
            git_bytes(&repo.0, &["show", &format!("{commit}:statement.json")], &[])
        );
        let st: Statement = serde_json::from_slice(stored).unwrap();
        assert_eq!(*stored, bytes(&st));
        assert_eq!(st._type, STATEMENT_TYPE);
        assert!(st.predicate_type.starts_with(env!("CARGO_PKG_REPOSITORY")));
        let previous = i.checked_sub(1).map(|j| {
            format!(
                "sha256:{}",
                adlc_evidence::lower_hex(&Sha256::digest(&entries[j].1))
            )
        });
        assert_eq!(st.predicate.previous, previous);
        assert_eq!(
            git(&repo.0, &["ls-tree", "--name-only", commit]),
            "statement.json"
        );
        assert!(
            git(&repo.0, &["show", "-s", "--format=%B", commit]).ends_with("Adlc-Signer: unsigned")
        );
    }
}

#[test]
fn changed_byte_in_first_or_middle_fails() {
    for index in [0, 1] {
        let repo = Repo::new();
        let entries = chain(&repo.0, &Signer::Unsigned);
        let changed = rewrite(&repo.0, &entries, index, false);
        let error = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap_err();
        assert!(error.message.contains(&changed[1]), "{error}");
        assert!(!error.next.is_empty());
    }
}

#[test]
fn changed_byte_in_last_fails_in_key_mode() {
    if isolated("chain::changed_byte_in_last_fails_in_key_mode") {
        return;
    }
    let repo = Repo::new();
    let Some((signer, verify)) = key(&repo.0) else {
        return;
    };
    let entries = chain(&repo.0, &signer);
    assert!(check_chain(&repo.0, TICKET, &verify).unwrap().signed);
    for (commit, _) in &entries {
        assert!(git(&repo.0, &["show", "-s", "--format=%B", commit]).ends_with("Adlc-Signer: git"));
    }
    let changed = rewrite(&repo.0, &entries, 2, false);
    let error = check_chain(&repo.0, TICKET, &verify).unwrap_err();
    assert!(error.message.contains(&changed[0]), "{error}");
}

#[test]
fn unsigned_tip_reports_unsigned() {
    if isolated("chain::unsigned_tip_reports_unsigned") {
        return;
    }
    let repo = Repo::new();
    let Some(_) = key(&repo.0) else {
        return;
    };
    git(&repo.0, &["config", "commit.gpgsign", "true"]);
    let entries = chain(&repo.0, &Signer::Unsigned);
    for (commit, _) in &entries {
        let raw = git(&repo.0, &["cat-file", "commit", commit]);
        assert!(
            !raw.split("\n\n")
                .next()
                .unwrap()
                .lines()
                .any(|line| line.starts_with("gpgsig "))
        );
    }
    assert!(
        !check_chain(&repo.0, TICKET, &Verify::Unsigned)
            .unwrap()
            .signed
    );
    let changed = rewrite(&repo.0, &entries, 2, false);
    assert!(
        !check_chain(&repo.0, TICKET, &Verify::Unsigned)
            .unwrap()
            .signed,
        "unsigned value rewrites cannot be authenticated"
    );
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let whitespace = rewrite(&repo.0, &entries, 2, true);
    let error = check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap_err();
    assert!(
        error.message.contains(&whitespace[0]),
        "{error}; prior tip {}",
        changed[0]
    );
}

fn resign_tip(repo: &std::path::Path, args: &[&str]) -> String {
    let entries = read_chain(repo, TICKET).unwrap();
    let tampered = rewrite(repo, &entries, 2, false);
    let tree = git(repo, &["rev-parse", &format!("{}^{{tree}}", tampered[0])]);
    let mut command = args.to_vec();
    command.extend([
        "commit-tree",
        "-S",
        &tree,
        "-p",
        &entries[1].0,
        "-m",
        "Re-signed altered statement",
    ]);
    let commit = git(repo, &command);
    git(
        repo,
        &[
            "update-ref",
            &format!("refs/adlc/cert/{TICKET}"),
            &commit,
            &tampered[0],
        ],
    );
    commit
}

fn plumbing_statement(
    repo: &std::path::Path,
    st: &Statement,
    parents: &[&str],
    mode: &str,
    extra: bool,
) -> String {
    let blob = String::from_utf8(git_bytes(
        repo,
        &["hash-object", "-w", "--stdin"],
        &bytes(st),
    ))
    .unwrap();
    let mut listing = format!("{mode} blob {}\tstatement.json\n", blob.trim());
    if extra {
        listing.push_str(&format!("100644 blob {}\textra.txt\n", blob.trim()));
    }
    let tree = String::from_utf8(git_bytes(repo, &["mktree"], listing.as_bytes())).unwrap();
    let mut args = vec![
        "commit-tree",
        "--no-gpg-sign",
        tree.trim(),
        "-m",
        "Synthetic statement",
    ];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    git(repo, &args)
}

fn point_and_check_fails(repo: &std::path::Path, commit: &str) {
    git(
        repo,
        &["update-ref", &format!("refs/adlc/cert/{TICKET}"), commit],
    );
    let error = check_chain(repo, TICKET, &Verify::Unsigned).unwrap_err();
    assert!(!error.next.is_empty());
}

#[test]
fn closing_statement_must_be_last() {
    let repo = Repo::new();
    let root = append(
        &repo.0,
        TICKET,
        statement(&repo.0, "minimal"),
        &Signer::Unsigned,
    )
    .unwrap();
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let mut st = statement(&repo.0, "build");
    st.predicate.previous = Some(format!(
        "sha256:{}",
        adlc_evidence::lower_hex(&Sha256::digest(&entries[0].1))
    ));
    let commit = plumbing_statement(&repo.0, &st, &[&root], "100644", false);
    point_and_check_fails(&repo.0, &commit);
}

#[test]
fn append_refuses_a_closed_run() {
    let repo = Repo::new();
    let closed = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert!(closed.commit.is_some(), "{closed:?}");
    assert!(
        append(
            &repo.0,
            TICKET,
            statement(&repo.0, "build"),
            &Signer::Unsigned
        )
        .is_err()
    );
}

#[test]
fn statement_tree_refuses_extra_file() {
    let repo = Repo::new();
    let commit = plumbing_statement(&repo.0, &statement(&repo.0, "build"), &[], "100644", true);
    point_and_check_fails(&repo.0, &commit);
}

#[test]
fn statement_tree_refuses_executable_mode() {
    let repo = Repo::new();
    let commit = plumbing_statement(&repo.0, &statement(&repo.0, "build"), &[], "100755", false);
    point_and_check_fails(&repo.0, &commit);
}

#[test]
fn statement_commit_refuses_two_parents() {
    let repo = Repo::new();
    let root = append(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let mut st = statement(&repo.0, "review");
    st.predicate.previous = Some(format!(
        "sha256:{}",
        adlc_evidence::lower_hex(&Sha256::digest(&entries[0].1))
    ));
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    let commit = plumbing_statement(&repo.0, &st, &[&root, &head], "100644", false);
    point_and_check_fails(&repo.0, &commit);
}

fn wrong_identity(ticket: bool) {
    let repo = Repo::new();
    let root = append(
        &repo.0,
        TICKET,
        statement(&repo.0, "build"),
        &Signer::Unsigned,
    )
    .unwrap();
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let mut st = statement(&repo.0, "review");
    st.predicate.previous = Some(format!(
        "sha256:{}",
        adlc_evidence::lower_hex(&Sha256::digest(&entries[0].1))
    ));
    if ticket {
        st.predicate.ticket = "T-00000000000000000000000002".into();
    } else {
        st._type = "https://example.invalid/other-statement".into();
    }
    let commit = plumbing_statement(&repo.0, &st, &[&root], "100644", false);
    git(
        &repo.0,
        &["update-ref", &format!("refs/adlc/cert/{TICKET}"), &commit],
    );
    let row = if ticket {
        "another ticket"
    } else {
        "another type"
    };
    let error = check_chain(&repo.0, TICKET, &Verify::Unsigned)
        .err()
        .unwrap_or_else(|| panic!("{row}: the chain must be refused"));
    assert!(!error.next.is_empty(), "{row}: {error:?}");
}

#[test]
fn statement_refuses_another_ticket_or_type() {
    wrong_identity(true);
    wrong_identity(false);
}

#[test]
fn second_ssh_key_cannot_resign_a_tampered_tip() {
    if isolated("chain::second_ssh_key_cannot_resign_a_tampered_tip") {
        return;
    }
    let repo = Repo::new();
    let Some((signer, verify)) = key(&repo.0) else {
        return;
    };
    chain(&repo.0, &signer);
    assert!(check_chain(&repo.0, TICKET, &verify).unwrap().signed);
    let other = Repo::new();
    let Some((_, second_verify)) = key(&other.0) else {
        return;
    };
    let second_key = other.0.join("test signing key");
    let signing_key = format!(
        "user.signingkey={}",
        second_key.to_str().unwrap().replace('\\', "/")
    );
    let commit = resign_tip(&repo.0, &["-c", "gpg.format=ssh", "-c", &signing_key]);
    let Verify::AllowedSigners(second_allowed) = second_verify else {
        unreachable!()
    };
    let allowed = format!(
        "gpg.ssh.allowedSignersFile={}",
        second_allowed.to_str().unwrap().replace('\\', "/")
    );
    // The replacement signature is good, but not authorized by the original list.
    git(&repo.0, &["-c", &allowed, "verify-commit", &commit]);
    let error = check_chain(&repo.0, TICKET, &verify).unwrap_err();
    assert!(error.message.contains(&commit), "{error}");
}

#[cfg(unix)]
struct GpgHome(std::path::PathBuf);
#[cfg(unix)]
impl Drop for GpgHome {
    fn drop(&mut self) {
        let _ = std::process::Command::new("gpgconf")
            .env("GNUPGHOME", &self.0)
            .args(["--kill", "gpg-agent"])
            .output();
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[cfg(unix)]
#[test]
#[should_panic(expected = "Install gpg")]
fn missing_gpg_fails_on_linux_ci() {
    missing_gpg(true);
}

#[cfg(unix)]
fn missing_gpg(required: bool) {
    assert!(
        !required,
        "Install gpg to run the signature regression on Linux CI."
    );
    eprintln!("Skipping GPG regression: gpg is not on PATH.");
}

#[cfg(unix)]
#[test]
fn gpg_signature_cannot_bypass_allowed_ssh_signers() {
    if isolated("chain::gpg_signature_cannot_bypass_allowed_ssh_signers") {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    let available = Command::new("gpg").arg("--version").output();
    match available {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            missing_gpg(cfg!(target_os = "linux") && std::env::var_os("CI").is_some());
            return;
        }
        Err(e) => panic!("Cannot run gpg: {e}"),
        Ok(out) => assert!(out.status.success(), "gpg --version failed"),
    }
    let repo = Repo::new();
    // Without ssh-keygen, `key` has printed why this test skips.
    let Some((signer, verify)) = key(&repo.0) else {
        return;
    };
    chain(&repo.0, &signer);
    assert!(check_chain(&repo.0, TICKET, &verify).unwrap().signed);
    // Unix-domain agent sockets have a short path limit, including on macOS.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    // scratch: allow: a short path for the agent socket; GpgHome removes it.
    let home = std::env::temp_dir().join(format!("ag-{}-{}", std::process::id(), stamp % 100000));
    std::fs::create_dir(&home).unwrap();
    let _cleanup = GpgHome(home.clone());
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let out = Command::new("gpg")
        .env("GNUPGHOME", &home)
        .args([
            "--batch",
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--quick-generate-key",
            "Synthetic <test@example.org>",
            "ed25519",
            "sign",
            "0",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "gpg key generation: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Use the same isolated keyring for signing AND verify-commit.
    let wrapper = repo.0.join("gpg-wrapper");
    let quoted = home.to_str().unwrap().replace('\'', "'\\''");
    write_executable(
        &wrapper,
        &format!("#!/bin/sh\nexport GNUPGHOME='{quoted}'\nexec gpg \"$@\"\n"),
        0o700,
    );
    git(
        &repo.0,
        &["config", "gpg.program", wrapper.to_str().unwrap()],
    );
    let commit = resign_tip(
        &repo.0,
        &[
            "-c",
            "gpg.format=openpgp",
            "-c",
            "user.signingkey=test@example.org",
        ],
    );
    let Verify::AllowedSigners(file) = &verify else {
        unreachable!()
    };
    let allowed = format!("gpg.ssh.allowedSignersFile={}", file.display());
    // Demonstrate that Git itself accepts this GPG signature even in SSH mode.
    git(
        &repo.0,
        &[
            "-c",
            "gpg.format=ssh",
            "-c",
            &allowed,
            "verify-commit",
            &commit,
        ],
    );
    let checked = check_chain(&repo.0, TICKET, &verify);
    let error = checked.unwrap_err();
    assert!(error.message.contains(&commit), "{error}");
    assert!(!error.next.is_empty());
    let raw = git_bytes(&repo.0, &["cat-file", "commit", &commit], &[]);
    let raw = String::from_utf8(raw).unwrap();
    let (headers, message) = raw.split_once("\n\n").unwrap();
    for fake_header in ["gpgsig", "gpgsig-sha256"] {
        let forged =
            format!("{headers}\n{fake_header} -----BEGIN SSH SIGNATURE-----\n junk\n\n{message}");
        let forged = String::from_utf8(git_bytes(
            &repo.0,
            &[
                "hash-object",
                "-t",
                "commit",
                "-w",
                "--stdin",
                "--literally",
            ],
            forged.as_bytes(),
        ))
        .unwrap()
        .trim()
        .to_string();
        git(
            &repo.0,
            &["update-ref", &format!("refs/adlc/cert/{TICKET}"), &forged],
        );
        // The real GPG signature still verifies, so rejection must come from
        // the certificate's header check, not an unrelated verification error.
        git(
            &repo.0,
            &[
                "-c",
                "gpg.format=ssh",
                "-c",
                &allowed,
                "verify-commit",
                &forged,
            ],
        );
        let error = check_chain(&repo.0, TICKET, &verify).unwrap_err();
        assert!(error.message.contains(&forged), "{error}");
        assert!(!error.next.is_empty());
    }
}

#[test]
fn ssh_chain_verifies_in_sha256_repository() {
    if isolated("chain::ssh_chain_verifies_in_sha256_repository") {
        return;
    }
    let owner = Repo::empty();
    let path = owner.0.join("sha256");
    let initialized = output(
        &owner.0,
        &[
            "init",
            "--quiet",
            "--initial-branch=main",
            "--object-format=sha256",
            path.to_str().unwrap(),
        ],
        &[],
    );
    if !initialized.status.success() {
        adlc_conformance::test_env::skip_for_missing_git_feature(
            "ssh_chain_verifies_in_sha256_repository",
            &format!(
                "initialize a SHA-256 repository ({})",
                String::from_utf8_lossy(&initialized.stderr).trim()
            ),
        );
        return;
    }
    for (key, value) in [
        ("user.name", "Test Author"),
        ("user.email", "author@example.org"),
        ("commit.gpgsign", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(&path, &["config", key, value]);
    }
    git(
        &path,
        &[
            "commit",
            "--quiet",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "base",
        ],
    );
    let Some((signer, verify)) = key(&path) else {
        return;
    };
    let entries = chain(&path, &signer);
    assert_eq!(git(&path, &["rev-parse", "--show-object-format"]), "sha256");
    for (commit, _) in &entries {
        assert!(
            git(&path, &["cat-file", "commit", commit])
                .lines()
                .any(|line| line == "gpgsig-sha256 -----BEGIN SSH SIGNATURE-----")
        );
    }
    assert!(check_chain(&path, TICKET, &verify).unwrap().signed);
}

#[test]
fn not_run_has_reason_and_other_results_do_not() {
    let repo = Repo::new();
    let mut st = statement(&repo.0, "second-opinion");
    st.predicate.result = StepResult::NotRun {
        reason: "No provider configured; configure a provider.".into(),
    };
    append(&repo.0, TICKET, st, &Signer::Unsigned).unwrap();
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&entries[0].1).unwrap();
    assert_eq!(value["predicate"]["result"], "not-run");
    assert!(value["predicate"]["reason"].is_string());
    check_chain(&repo.0, TICKET, &Verify::Unsigned).unwrap();
    assert!(
        serde_json::to_value(statement(&repo.0, "build")).unwrap()["predicate"]
            .get("reason")
            .is_none()
    );
}

#[test]
fn not_run_retry_publishes_existing_statement() {
    let repo = Repo::new();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            repo.0.join("missing.git").to_str().unwrap(),
        ],
    );
    let request = NotRun {
        repo: &repo.0,
        ticket: TICKET,
        step: "review",
        reason: "No reviewer configured; configure one.",
        signals: &[],
        signer: &Signer::Unsigned,
    };
    not_run(&request).unwrap();
    assert!(publish(&repo.0, TICKET).is_err());
    let entries = read_chain(&repo.0, TICKET).unwrap();
    assert_eq!(entries.len(), 1);
    let st: Statement = serde_json::from_slice(&entries[0].1).unwrap();
    assert_eq!(
        st.predicate.tool.build.as_deref(),
        Some(adlc_evidence::binary_version()),
        "a not-run statement records the writing build"
    );
    not_run(&request).unwrap();
    assert!(
        publish(&repo.0, TICKET).is_err(),
        "publication retry must report the failed push"
    );
    git(&repo.0, &["remote", "remove", "origin"]);
    let remote = repo.bare();
    not_run(&request).unwrap();
    publish(&repo.0, TICKET).unwrap();
    assert_eq!(read_chain(&repo.0, TICKET).unwrap(), entries);
    assert_eq!(
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        entries[0].0
    );
}
