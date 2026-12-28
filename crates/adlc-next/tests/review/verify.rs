use crate::fixture as evidence_support;
use crate::support;
use adlc_evidence::*;
use evidence_support::*;

mod usage_local_check {
    use super::*;

    const TICKET: &str = "T-usage-local";
    const BYTES: &[u8] = br#"{"schema":"adlc.usage/1","usage":"synthetic"}"#;

    fn fixture(usage: Option<&str>) -> Repo {
        let repo = Repo::new();
        let evidence = usage.map(|digest| EvidenceRef {
            name: "usage".into(),
            digest: digest.into(),
        });
        let statement = Statement {
            _type: STATEMENT_TYPE.into(),
            predicate_type: PREDICATE_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: subject(&repo.0, "HEAD", None).unwrap(),
            }],
            predicate: Predicate {
                eval: false,
                ticket: TICKET.into(),
                step: "minimal".into(),
                result: StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: evidence.into_iter().collect(),
                tool: Tool {
                    version: "0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-01-01T00:00:00Z".into(),
            },
        };
        append(&repo.0, TICKET, statement, &Signer::Unsigned).unwrap();
        repo
    }

    fn evidence_ref() -> String {
        format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET))
    }

    fn command(repo: &Repo, mode: &str) -> std::process::Output {
        support::command()
            .current_dir(&repo.0)
            .args(["verify", "--chain", TICKET, "--mode", mode])
            .output()
            .unwrap()
    }

    fn report(repo: &Repo) -> Vec<u8> {
        let repo = adlc::git::discover(&repo.0).unwrap();
        let report = adlc::signing::chain_report(&repo, TICKET, &Verify::Unsigned).unwrap();
        format!("{}\n", serde_json::to_string(&report.signatures).unwrap()).into_bytes()
    }

    fn rewrite_evidence(repo: &Repo, hex: &str, bytes: Option<&[u8]>) {
        let listing = if let Some(bytes) = bytes {
            let out = evidence_support::output(&repo.0, &["hash-object", "-w", "--stdin"], bytes);
            assert!(out.status.success());
            let blob = String::from_utf8(out.stdout).unwrap();
            format!("100644 blob {}\t{hex}\n", blob.trim())
        } else {
            String::new()
        };
        let tree = evidence_support::output(&repo.0, &["mktree"], listing.as_bytes());
        assert!(tree.status.success());
        let subtree = String::from_utf8(tree.stdout).unwrap();
        let root = evidence_support::output(
            &repo.0,
            &["mktree"],
            format!("040000 tree {}\tsha256\n", subtree.trim()).as_bytes(),
        );
        assert!(root.status.success());
        let root = String::from_utf8(root.stdout).unwrap();
        let commit = evidence_support::output(
            &repo.0,
            &["commit-tree", root.trim(), "-m", "test evidence"],
            b"",
        );
        assert!(commit.status.success());
        let commit = String::from_utf8(commit.stdout).unwrap();
        git(&repo.0, &["update-ref", &evidence_ref(), commit.trim()]);
    }

    fn make_tree(repo: &Repo, listing: &str) -> String {
        let out = evidence_support::output(&repo.0, &["mktree"], listing.as_bytes());
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn literal_tree(repo: &Repo, entries: &[(&str, &str, &str)]) -> String {
        let mut bytes = Vec::new();
        for (mode, name, oid) in entries {
            bytes.extend_from_slice(format!("{mode} {name}\0").as_bytes());
            for pair in oid.as_bytes().chunks_exact(2) {
                bytes.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap());
            }
        }
        let out = evidence_support::output(
            &repo.0,
            &["hash-object", "-t", "tree", "-w", "--literally", "--stdin"],
            &bytes,
        );
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn point_at_tree(repo: &Repo, tree: &str) {
        let commit =
            evidence_support::output(&repo.0, &["commit-tree", tree, "-m", "test evidence"], b"");
        assert!(commit.status.success());
        let commit = String::from_utf8(commit.stdout).unwrap();
        git(&repo.0, &["update-ref", &evidence_ref(), commit.trim()]);
    }

    fn assert_usage_failure(repo: &Repo) {
        for mode in ["warn", "enforce"] {
            let out = command(repo, mode);
            assert_eq!(out.status.code(), Some(1), "{mode}: {out:?}");
            assert_eq!(out.stdout, report(repo));
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains("usage")
                    && (err.contains("fetch") || err.contains("close") || err.contains("ref")),
                "{err}"
            );
        }
    }

    #[test]
    fn usage_local_check_corrupt_loose_ref_fails() {
        let repo = fixture(Some(&sha256(BYTES)));
        let path = repo.0.join(".git").join(evidence_ref());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "invalid ref\n").unwrap();
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_symlink_entry_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let blob = git(
            &repo.0,
            &[
                "rev-parse",
                &format!("{}:sha256/{}", evidence_ref(), &digest[7..]),
            ],
        );
        let subtree = make_tree(&repo, &format!("120000 blob {blob}\t{}\n", &digest[7..]));
        let root = make_tree(&repo, &format!("040000 tree {subtree}\tsha256\n"));
        point_at_tree(&repo, &root);
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_tree_ref_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let tree = git(
            &repo.0,
            &["rev-parse", &format!("{}^{{tree}}", evidence_ref())],
        );
        git(&repo.0, &["update-ref", &evidence_ref(), &tree]);
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_extra_root_entry_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let subtree = git(
            &repo.0,
            &["rev-parse", &format!("{}:sha256", evidence_ref())],
        );
        let blob = git(
            &repo.0,
            &[
                "rev-parse",
                &format!("{}:sha256/{}", evidence_ref(), &digest[7..]),
            ],
        );
        let root = make_tree(
            &repo,
            &format!("100644 blob {blob}\textra\n040000 tree {subtree}\tsha256\n"),
        );
        point_at_tree(&repo, &root);
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_out_of_order_tree_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let good = git(
            &repo.0,
            &[
                "rev-parse",
                &format!("{}:sha256/{}", evidence_ref(), &digest[7..]),
            ],
        );
        let high = "f".repeat(64);
        assert!(high.as_str() > &digest[7..]);
        let subtree = literal_tree(
            &repo,
            &[("100644", &high, &good), ("100644", &digest[7..], &good)],
        );
        let root = make_tree(&repo, &format!("040000 tree {subtree}\tsha256\n"));
        point_at_tree(&repo, &root);
        let listing = git(&repo.0, &["ls-tree", &format!("{}:sha256", evidence_ref())]);
        let names: Vec<_> = listing
            .lines()
            .map(|line| line.split_once('\t').unwrap().1)
            .collect();
        assert_eq!(names, [high.as_str(), &digest[7..]]);
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_noncanonical_blob_mode_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let good = git(
            &repo.0,
            &[
                "rev-parse",
                &format!("{}:sha256/{}", evidence_ref(), &digest[7..]),
            ],
        );
        let subtree = literal_tree(&repo, &[("100664", &digest[7..], &good)]);
        let root = make_tree(&repo, &format!("040000 tree {subtree}\tsha256\n"));
        point_at_tree(&repo, &root);
        let listing = git(&repo.0, &["ls-tree", &format!("{}:sha256", evidence_ref())]);
        assert!(listing.starts_with("100644 blob "), "{listing}");
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_noncanonical_root_mode_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let subtree = git(
            &repo.0,
            &["rev-parse", &format!("{}:sha256", evidence_ref())],
        );
        let root = literal_tree(&repo, &[("040000", "sha256", &subtree)]);
        point_at_tree(&repo, &root);
        let listing = git(&repo.0, &["ls-tree", &evidence_ref()]);
        assert!(listing.starts_with("040000 tree "), "{listing}");
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_duplicate_digest_entries_fail() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let good = git(
            &repo.0,
            &[
                "rev-parse",
                &format!("{}:sha256/{}", evidence_ref(), &digest[7..]),
            ],
        );
        let out = evidence_support::output(&repo.0, &["hash-object", "-w", "--stdin"], b"changed");
        assert!(out.status.success());
        let bad = String::from_utf8(out.stdout).unwrap();
        let subtree = literal_tree(
            &repo,
            &[
                ("100644", &digest[7..], bad.trim()),
                ("100644", &digest[7..], &good),
            ],
        );
        let root = make_tree(&repo, &format!("040000 tree {subtree}\tsha256\n"));
        point_at_tree(&repo, &root);
        assert_eq!(
            git(
                &repo.0,
                &[
                    "show",
                    &format!("{}:sha256/{}", evidence_ref(), &digest[7..])
                ]
            ),
            "changed"
        );
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_duplicate_root_entries_fail() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let good = git(
            &repo.0,
            &["rev-parse", &format!("{}:sha256", evidence_ref())],
        );
        let empty = make_tree(&repo, "");
        let root = literal_tree(
            &repo,
            &[("40000", "sha256", &empty), ("40000", "sha256", &good)],
        );
        point_at_tree(&repo, &root);
        assert_eq!(
            git(&repo.0, &["ls-tree", &evidence_ref()]).lines().count(),
            2
        );
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_other_invalid_subtree_entry_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let blob = git(
            &repo.0,
            &[
                "rev-parse",
                &format!("{}:sha256/{}", evidence_ref(), &digest[7..]),
            ],
        );
        let subtree = make_tree(
            &repo,
            &format!(
                "100644 blob {blob}\t{}\n100644 blob {blob}\tbad-name\n",
                &digest[7..]
            ),
        );
        let root = make_tree(&repo, &format!("040000 tree {subtree}\tsha256\n"));
        point_at_tree(&repo, &root);
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_other_missing_blob_object_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let blob = git(
            &repo.0,
            &[
                "rev-parse",
                &format!("{}:sha256/{}", evidence_ref(), &digest[7..]),
            ],
        );
        let missing = evidence_support::output(
            &repo.0,
            &["hash-object", "--stdin"],
            b"other missing object",
        );
        assert!(missing.status.success());
        let missing = String::from_utf8(missing.stdout).unwrap();
        let listing = format!(
            "100644 blob {blob}\t{}\n100644 blob {}\t{}\n",
            &digest[7..],
            missing.trim(),
            "f".repeat(64)
        );
        let subtree =
            evidence_support::output(&repo.0, &["mktree", "--missing"], listing.as_bytes());
        assert!(subtree.status.success(), "{subtree:?}");
        let subtree = String::from_utf8(subtree.stdout).unwrap();
        let root = make_tree(&repo, &format!("040000 tree {}\tsha256\n", subtree.trim()));
        point_at_tree(&repo, &root);
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_earlier_statement_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        let entries = read_chain(&repo.0, TICKET).unwrap();
        let closing: Statement = serde_json::from_slice(&entries[0].1).unwrap();
        git(
            &repo.0,
            &["update-ref", "-d", &format!("refs/adlc/cert/{TICKET}")],
        );
        let mut earlier = closing.clone();
        earlier.predicate.step = "build".into();
        earlier.predicate.evidence[0].digest = "sha256:bad".into();
        append(&repo.0, TICKET, earlier, &Signer::Unsigned).unwrap();
        append(&repo.0, TICKET, closing, &Signer::Unsigned).unwrap();
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        assert_usage_failure(&repo);
    }

    #[test]
    fn usage_local_check_conformance_reports_missing_blob_specifically() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        rewrite_evidence(&repo, &digest[7..], None);
        let statement = read_chain(&repo.0, TICKET).unwrap();
        let input = serde_json::json!({"id":"missing", "ticket":TICKET, "statements":[std::str::from_utf8(&statement[0].1).unwrap().trim_end()], "usageRepo":repo.0});
        let mut out = Vec::new();
        adlc::conformance::run("statements", format!("{input}\n").as_bytes(), &mut out).unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(reply["usageOutcome"], "usage-missing", "{reply}");
    }

    #[test]
    fn usage_local_check_conformance_distinguishes_mismatch_from_other_errors() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        rewrite_evidence(&repo, &digest[7..], Some(b"changed"));
        let statement = read_chain(&repo.0, TICKET).unwrap();
        let input = serde_json::json!({"id":"check", "ticket":TICKET, "statements":[std::str::from_utf8(&statement[0].1).unwrap().trim_end()], "usageRepo":repo.0});
        let run = || {
            let mut out = Vec::new();
            adlc::conformance::run("statements", format!("{input}\n").as_bytes(), &mut out)
                .unwrap();
            serde_json::from_slice::<serde_json::Value>(&out).unwrap()
        };
        let reply = run();
        assert_eq!(reply["usageOutcome"], "usage-mismatch", "{reply}");
        git(
            &repo.0,
            &[
                "update-ref",
                &evidence_ref(),
                &git(&repo.0, &["rev-parse", "HEAD"]),
            ],
        );
        let reply = run();
        assert_eq!(reply["usageOutcome"], "error", "{reply}");
    }

    #[test]
    fn usage_local_check_conformance_vector_runs_through_binary() {
        let vector: serde_json::Value =
            include_str!("../../../../conformance/vectors/evidence/statements.jsonl")
                .lines()
                .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                .find(|v| v["id"] == "statements.usage-missing-local-blob")
                .unwrap();
        let repo = Repo::new();
        let ticket = vector["ticket"].as_str().unwrap();
        let statement: Statement =
            serde_json::from_str(vector["statements"][0].as_str().unwrap()).unwrap();
        append(&repo.0, ticket, statement, &Signer::Unsigned).unwrap();
        assert_eq!(vector["usageFixture"]["ref"], "present-empty");
        let empty = make_tree(&repo, "");
        let tree = make_tree(&repo, &format!("040000 tree {empty}\tsha256\n"));
        let commit = evidence_support::output(
            &repo.0,
            &["commit-tree", &tree, "-m", "fixture evidence"],
            b"",
        );
        assert!(commit.status.success());
        let commit = String::from_utf8(commit.stdout).unwrap();
        let reference = format!("refs/adlc/evidence/{}/{ticket}", shard(ticket));
        git(&repo.0, &["update-ref", &reference, commit.trim()]);
        let mut input = vector.clone();
        input["usageRepo"] = serde_json::json!(repo.0);
        let mut command = support::command();
        command
            .current_dir(&repo.0)
            .args(["conformance", "statements"]);
        let output = evidence_support::run_command(
            &mut command,
            format!("{input}\n").as_bytes(),
            evidence_support::COMMAND_TIMEOUT,
        )
        .unwrap();
        assert!(output.status.success(), "{output:?}");
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            reply["usageOutcome"], vector["usageFixture"]["expect"],
            "{reply}"
        );
    }

    #[test]
    fn usage_local_check_matching_blob() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        for (mode, code) in [("warn", 0), ("enforce", 1)] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(code));
            assert_eq!(out.stdout, report(&repo));
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("usage: checked"),
                "{:?}",
                out
            );
        }
    }

    #[test]
    fn usage_local_check_missing_blob_fails_both_modes() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        rewrite_evidence(&repo, &digest[7..], None);
        for mode in ["warn", "enforce"] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(1), "{mode}: {out:?}");
            assert_eq!(out.stdout, report(&repo));
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains("usage") && (err.contains("fetch") || err.contains("close")),
                "{err}"
            );
        }
    }

    #[test]
    fn usage_local_check_changed_blob_fails() {
        let digest = sha256(BYTES);
        let repo = fixture(Some(&digest));
        rewrite_evidence(&repo, &digest[7..], Some(b"changed"));
        for mode in ["warn", "enforce"] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(1), "{mode}: {out:?}");
            assert_eq!(out.stdout, report(&repo));
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                err.contains("usage") && (err.contains("fetch") || err.contains("close")),
                "{err}"
            );
        }
    }

    #[test]
    fn usage_local_check_absent_ref() {
        let repo = fixture(Some(&sha256(BYTES)));
        for (mode, code) in [("warn", 0), ("enforce", 1)] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(code));
            assert_eq!(out.stdout, report(&repo));
            assert!(
                String::from_utf8_lossy(&out.stderr)
                    .contains("usage: not checked (no local evidence ref)"),
                "{out:?}"
            );
        }
    }

    #[test]
    fn usage_local_check_old_certificate_is_unchanged() {
        let repo = fixture(None);
        for (mode, code) in [("warn", 0), ("enforce", 1)] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(code));
            assert_eq!(out.stdout, report(&repo));
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("usage: no entries"),
                "{out:?}"
            );
        }
    }

    #[test]
    fn usage_local_check_malformed_digest_fails_closed() {
        for digest in [
            "sha256:abc".to_string(),
            format!("sha256:{}", "A".repeat(64)),
            format!("sha256:{}", "g".repeat(64)),
            format!("sha256:{}", "a".repeat(65)),
            format!("sha1:{}", "a".repeat(64)),
        ] {
            let repo = fixture(Some(&digest));
            for local in [false, true] {
                if local {
                    rewrite_evidence(&repo, &"a".repeat(64), None);
                }
                for mode in ["warn", "enforce"] {
                    let out = command(&repo, mode);
                    assert_eq!(
                        out.status.code(),
                        Some(1),
                        "{digest} {local} {mode}: {out:?}"
                    );
                    assert_eq!(out.stdout, report(&repo));
                    assert!(
                        String::from_utf8_lossy(&out.stderr).contains("usage"),
                        "{out:?}"
                    );
                }
            }
        }
    }

    /// A `build` statement without usage, then the closing `minimal` with usage.
    fn closed_with_usage() -> (Repo, String) {
        let digest = sha256(BYTES);
        let repo = Repo::new();
        let closing = read_chain(&fixture(Some(&digest)).0, TICKET).unwrap();
        let closing: Statement = serde_json::from_slice(&closing[0].1).unwrap();
        let mut build = closing.clone();
        build.predicate.step = "build".into();
        build.predicate.evidence.clear();
        let head = subject(&repo.0, "HEAD", None).unwrap();
        for mut st in [build, closing] {
            st.subject[0].digest = head.clone();
            append(&repo.0, TICKET, st, &Signer::Unsigned).unwrap();
        }
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        (repo, digest)
    }

    /// Moves the certificate ref back by one statement, as the issue's probe did.
    fn move_tip_back(repo: &Repo) {
        let cert = format!("refs/adlc/cert/{TICKET}");
        let parent = git(&repo.0, &["rev-parse", &format!("{cert}^")]);
        git(&repo.0, &["update-ref", &cert, &parent]);
    }

    #[test]
    fn truncated_chain_is_incomplete_and_fails_enforce() {
        let (repo, _) = closed_with_usage();
        let out = command(&repo, "warn");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let closed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(closed["summary"], "unsigned", "{closed}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("incomplete"));
        move_tip_back(&repo);
        for (mode, code) in [("warn", 0), ("enforce", 1)] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(code), "{mode}: {out:?}");
            assert_eq!(out.stdout, report(&repo));
            let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(value["summary"], "incomplete", "{value}");
            assert_eq!(value["commits"][0]["outcome"], "unsigned", "{value}");
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(err.contains("chain: incomplete"), "{err}");
            assert!(err.contains("`certificate` or `minimal`"), "{err}");
        }
    }

    #[test]
    fn truncated_chain_reports_its_unreferenced_usage_blob() {
        let (repo, digest) = closed_with_usage();
        let out = command(&repo, "warn");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("usage: checked"),
            "{out:?}"
        );
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("unreferenced"),
            "{out:?}"
        );
        move_tip_back(&repo);
        for (mode, code) in [("warn", 0), ("enforce", 1)] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(code), "{mode}: {out:?}");
            assert_eq!(out.stdout, report(&repo));
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(err.contains("usage: no entries"), "{err}");
            assert!(
                err.contains(&format!("usage: unreferenced blob {digest}")),
                "{err}"
            );
        }
    }

    #[test]
    fn unreferenced_usage_blob_fails_enforce_on_a_closed_chain() {
        let repo = fixture(Some(&sha256(BYTES)));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        let other = br#"{"schema":"adlc.usage/1","usage":"left by a failed close"}"#;
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, other).unwrap();
        let entries = read_chain(&repo.0, TICKET).unwrap();
        assert_eq!(
            unreferenced_usage(&repo.0, TICKET, &entries).unwrap(),
            [sha256(other)]
        );
        let out = command(&repo, "warn");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("usage: checked"), "{err}");
        assert!(
            err.contains(&format!("usage: unreferenced blob {}", sha256(other))),
            "{err}"
        );
    }

    #[test]
    fn other_unreferenced_evidence_is_not_a_usage_blob() {
        let repo = fixture(Some(&sha256(BYTES)));
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, BYTES).unwrap();
        for bytes in [
            b"plain test output".as_slice(),
            br#"{"schema":"adlc.other/1"}"#,
            br#"["adlc.usage/1"]"#,
        ] {
            put_evidence(&repo.0, TICKET, EvidenceKind::Transcript, bytes).unwrap();
        }
        let entries = read_chain(&repo.0, TICKET).unwrap();
        assert!(
            unreferenced_usage(&repo.0, TICKET, &entries)
                .unwrap()
                .is_empty()
        );
        let out = command(&repo, "warn");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("unreferenced"),
            "{out:?}"
        );
    }

    #[test]
    fn empty_chain_is_incomplete() {
        let repo = Repo::new();
        for (mode, code) in [("warn", 0), ("enforce", 1)] {
            let out = command(&repo, mode);
            assert_eq!(out.status.code(), Some(code), "{mode}: {out:?}");
            let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(value["summary"], "incomplete", "{value}");
        }
    }
}

#[test]
fn verify_chain_only_allows_express_from_the_run_base() {
    for allowed in [false, true] {
        check_express_policy(Some(allowed), None, allowed);
    }
}

#[test]
fn verify_chain_honors_the_trusted_base_policy_override() {
    check_express_policy(None, Some(true), true);
    check_express_policy(Some(true), Some(false), false);
}

fn check_express_policy(config: Option<bool>, policy: Option<bool>, allowed: bool) {
    use serde_json::{Value, json};
    let repo = Repo::new();
    std::fs::create_dir(repo.0.join(".adlc")).unwrap();
    let mut base = json!({"signing":{"mode":"unsigned"}});
    if let Some(config) = config {
        base["gate"] = json!({"allowExpress":config});
    }
    if let Some(policy) = policy {
        base["policy"] = json!(".adlc/policy.json");
        repo.commit(
            ".adlc/policy.json",
            &json!({"gate":{"allowExpress":policy}}).to_string(),
        );
    }
    repo.commit(".adlc/config.json", &base.to_string());
    let started = support::command()
        .current_dir(&repo.0)
        .args(["start", "Export rows"])
        .output()
        .unwrap();
    let started: Value = serde_json::from_slice(&started.stdout).unwrap();
    let run = started["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{started}"));
    support::planning::write_plan(&repo.0, run);
    let covered = adlc::planning::covered_plan(&repo.0, run).unwrap();
    let statement = adlc::planning::approval_statement(&repo.0, run, &covered).unwrap();
    append_express(&repo.0, run, statement, &Signer::Unsigned).unwrap();
    repo.commit(
        ".adlc/config.json",
        &json!({"signing":{"mode":"unsigned"},"gate":{"allowExpress":!allowed}}).to_string(),
    );
    let out = support::command()
        .current_dir(&repo.0)
        .args(["verify", "--chain", run])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let local = adlc::signing::chain_report(
        &adlc::git::discover(&repo.0).unwrap(),
        run,
        &Verify::Unsigned,
    )
    .unwrap();
    assert_eq!(report, serde_json::to_value(local.signatures).unwrap());
    let entry = &report["commits"][0];
    if allowed {
        assert_eq!(entry["outcome"], "unsigned", "{report}");
        assert!(entry.get("reason").is_none(), "{report}");
    } else {
        assert_eq!(entry["outcome"], "evidence-only", "{report}");
        assert_eq!(entry["reason"], "approval-by-express", "{report}");
    }
}

/// The last value keeps the eval folder until the caller drops it.
fn eval_chain(
    approval: bool,
) -> (
    Repo,
    &'static str,
    std::path::PathBuf,
    adlc_conformance::fixture::Scratch,
) {
    let repo = Repo::new();
    let ticket = "T-00000000000000000000000001";
    support::planning::write_plan(&repo.0, ticket);
    if approval {
        let covered = adlc::planning::covered_plan(&repo.0, ticket).unwrap();
        let st = adlc::planning::approval_statement(&repo.0, ticket, &covered).unwrap();
        append(&repo.0, ticket, st, &Signer::Eval { key: None }).unwrap();
    }
    let st = Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: subject(&repo.0, "HEAD", None).unwrap(),
        }],
        predicate: Predicate {
            eval: false,
            ticket: ticket.into(),
            step: "minimal".into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: "0".into(),
                policy: None,
                build: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    };
    append(&repo.0, ticket, st, &Signer::Eval { key: None }).unwrap();
    let folder = adlc_conformance::fixture::Scratch::temp("verify-eval");
    let path = folder.canonicalize().unwrap().join("config.json");
    std::fs::write(
        &path,
        r#"{"schema":"adlc.eval/1","planApproval":{"policy":"approve"}}"#,
    )
    .unwrap();
    (repo, ticket, path, folder)
}
#[test]
fn verify_refuses_an_eval_chain_in_warn_and_enforce() {
    let (repo, ticket, _, _eval) = eval_chain(true);
    for mode in ["warn", "enforce"] {
        let out = support::command()
            .current_dir(&repo.0)
            .args(["verify", "--chain", ticket, "--mode", mode])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("--allow-eval"));
    }
}
#[test]
fn verify_allow_eval_reports_eval() {
    let (repo, ticket, config, _eval) = eval_chain(true);
    for mode in ["warn", "enforce"] {
        let out = support::command()
            .current_dir(&repo.0)
            .env("ADLC_NEXT_EVAL", &config)
            .args(["verify", "--allow-eval", "--chain", ticket, "--mode", mode])
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["summary"], "eval");
        assert_eq!(report["commits"][0]["outcome"], "eval");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("certified"));
    }
}
#[test]
fn verify_allow_eval_fails_a_truncated_eval_chain() {
    let (repo, ticket, config, _eval) = eval_chain(true);
    let run = |mode: &str| {
        support::command()
            .current_dir(&repo.0)
            .env("ADLC_NEXT_EVAL", &config)
            .args(["verify", "--allow-eval", "--chain", ticket, "--mode", mode])
            .output()
            .unwrap()
    };
    assert_eq!(run("enforce").status.code(), Some(0));
    let cert = format!("refs/adlc/cert/{ticket}");
    let parent = evidence_support::git(&repo.0, &["rev-parse", &format!("{cert}^")]);
    evidence_support::git(&repo.0, &["update-ref", &cert, &parent]);
    for (mode, code) in [("warn", 0), ("enforce", 1)] {
        let out = run(mode);
        assert_eq!(out.status.code(), Some(code), "{mode}: {out:?}");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["summary"], "incomplete", "{report}");
        assert_eq!(report["commits"][0]["outcome"], "eval", "{report}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("chain: incomplete"));
    }
}
#[test]
fn allow_eval_does_not_change_a_real_chain() {
    let (repo, ticket, _, _eval) = eval_chain(true);
    let entries = read_chain(&repo.0, ticket).unwrap();
    let st: Statement = serde_json::from_slice(&entries.last().unwrap().1).unwrap();
    evidence_support::git(
        &repo.0,
        &["update-ref", "-d", &format!("refs/adlc/cert/{ticket}")],
    );
    append(&repo.0, ticket, st, &Signer::Unsigned).unwrap();
    for mode in ["warn", "enforce"] {
        let run = |allow| {
            let mut command = support::command();
            command
                .current_dir(&repo.0)
                .args(["verify", "--chain", ticket, "--mode", mode]);
            if allow {
                command.arg("--allow-eval");
            }
            command.output().unwrap()
        };
        let without = run(false);
        let with = run(true);
        assert_eq!(without.status.code(), with.status.code());
        assert_eq!(without.stdout, with.stdout);
    }
}

#[test]
fn verify_allow_eval_requires_an_approval_even_for_a_minimal_chain() {
    let (repo, ticket, config, _eval) = eval_chain(false);
    for mode in ["warn", "enforce"] {
        let output = support::command()
            .current_dir(&repo.0)
            .env("ADLC_NEXT_EVAL", &config)
            .args(["verify", "--chain", ticket, "--allow-eval", "--mode", mode])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("approval"));
    }
}

#[test]
fn verify_allow_eval_names_a_missing_approval() {
    let (repo, ticket, config, _eval) = eval_chain(false);
    for plan_exists in [false, true] {
        if !plan_exists {
            std::fs::remove_dir_all(repo.0.join(format!(".adlc/changes/{ticket}"))).unwrap();
        } else {
            support::planning::write_plan(&repo.0, ticket);
        }
        assert_eval_refusal(
            &repo,
            ticket,
            &config,
            "This eval chain has no passing eval plan approval. Run the eval again; a run with a plan step records one.",
        );
    }
}

#[test]
fn verify_allow_eval_names_an_approval_for_other_text() {
    let (repo, ticket, config, _eval) = eval_chain(true);
    std::fs::write(
        repo.0.join(format!(".adlc/changes/{ticket}/spec.md")),
        support::planning::SPEC.replace("Rows export as plain text.", "Rows export as CSV."),
    )
    .unwrap();
    assert_eval_refusal(
        &repo,
        ticket,
        &config,
        "The eval approval covers other text than the current plan. Restore the approved spec and decisions, or run the eval again.",
    );
}

#[test]
fn verify_allow_eval_names_a_policy_that_does_not_approve() {
    let (repo, ticket, config, _eval) = eval_chain(true);
    std::fs::write(
        &config,
        r#"{"schema":"adlc.eval/1","planApproval":{"policy":"stop"}}"#,
    )
    .unwrap();
    assert_eval_refusal(
        &repo,
        ticket,
        &config,
        "The eval config's `planApproval` policy is not `approve`, so no eval approval counts. Point `ADLC_NEXT_EVAL` at the config the run used, or set `planApproval` to `approve` and run the eval again.",
    );
}

fn assert_eval_refusal(repo: &Repo, ticket: &str, config: &std::path::Path, expected: &str) {
    let output = support::command()
        .current_dir(&repo.0)
        .env("ADLC_NEXT_EVAL", config)
        .args([
            "verify",
            "--chain",
            ticket,
            "--allow-eval",
            "--mode",
            "enforce",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(expected), "{stderr}");
    assert!(
        !stderr.contains("The eval approval does not cover the current plan."),
        "{stderr}"
    );
}

#[test]
fn verify_chain_mode_off_remains_a_usage_error() {
    let (repo, ticket, _, _eval) = eval_chain(false);
    let output = support::command()
        .current_dir(&repo.0)
        .args(["verify", "--chain", ticket, "--mode", "off"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn verify_chain_accepts_retroactive_statement_kind() {
    let repo = Repo::new();
    let ticket = "T-00000000000000000000000001";
    for step in ["base-proof", "certificate"] {
        let st = Statement {
            _type: STATEMENT_TYPE.into(),
            predicate_type: PREDICATE_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: subject(&repo.0, "HEAD", None).unwrap(),
            }],
            predicate: Predicate {
                eval: false,
                ticket: ticket.into(),
                step: step.into(),
                result: StepResult::Pass,
                signals: vec!["retroactive".into()],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: Tool {
                    version: "0.0.0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-01-01T00:00:00Z".into(),
            },
        };
        append(&repo.0, ticket, st, &Signer::Unsigned).unwrap();
    }
    for (mode, code) in [("warn", 0), ("enforce", 1)] {
        let output = support::command()
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_TOKEN")
            .args(["verify", "--chain", ticket, "--mode", mode])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["summary"], "unsigned", "{report}");
    }
}

#[cfg(not(unix))]
#[test]
fn verify_notes_write_access_check_is_unix_only() {
    let repo = Repo::new();
    for mode in ["warn", "enforce"] {
        let output = support::command()
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .args([
                "verify",
                "--chain",
                "T-00000000000000000000000001",
                "--mode",
                mode,
            ])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("trusted-program write-access check is Unix-only"),
            "{stderr}"
        );
    }
}

#[cfg(unix)]
#[test]
fn verify_chain_never_prints_token() {
    if isolated("verify::verify_chain_never_prints_token") {
        return;
    }
    let repo = Repo::new();
    if !support::signing::ssh(&repo.0) {
        return;
    }
    let ticket = "T-00000000000000000000000001";
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    )
    .unwrap();
    let st = Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: subject(&repo.0, "HEAD", None).unwrap(),
        }],
        predicate: Predicate {
            eval: false,
            ticket: ticket.into(),
            step: "build".into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: "0.0.0".into(),
                policy: None,
                build: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    };
    append(&repo.0, ticket, st, &Signer::Git).unwrap();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/project.git",
        ],
    );
    // verify --chain writes no run log. Its observable output is stdout/stderr.
    // A sibling scratch repository is outside the checkout under verification.
    let transport = Repo::empty();
    assert!(!transport.0.starts_with(&repo.0));
    let curl = transport.0.join("curl");
    let marker = transport.0.join("called");
    let token = ["gh", "p_", &"v".repeat(36)].concat();
    let path = std::env::join_paths(
        std::iter::once(transport.0.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for status in [500, 200] {
        let _ = std::fs::remove_file(&marker);
        write_executable(
            &curl,
            &format!(
                "#!/bin/sh\ncat > /dev/null\nprintf called > '{}'\nprintf '%s\\n' \"$GITHUB_TOKEN\" >&2\nprintf '{{\"echo\":\"%s\"}}\\n{status}' \"$GITHUB_TOKEN\"\n",
                marker.display()
            ),
            0o700,
        );
        let output = support::command()
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .env_remove("GH_TOKEN")
            .env("GITHUB_TOKEN", &token)
            .env("PATH", &path)
            .args([
                "verify",
                "--chain",
                ticket,
                "--mode",
                "enforce",
                "--repo",
                "example/project",
            ])
            .output()
            .unwrap();
        assert!(
            marker.is_file(),
            "fake curl must be called for HTTP {status}"
        );
        for bytes in [&output.stdout, &output.stderr] {
            assert!(
                !String::from_utf8_lossy(bytes).contains(&token),
                "token leaked for HTTP {status}"
            );
        }
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(if status == 500 {
                "GitHub returned HTTP 500"
            } else {
                "GitHub returned authorization data"
            }),
            "{stderr}"
        );
    }
}
#[cfg(unix)]
#[test]
fn signed_chain_uses_the_selected_api_and_host_bound_credential() {
    if isolated("verify::signed_chain_uses_the_selected_api_and_host_bound_credential") {
        return;
    }
    let repo = Repo::new();
    if !support::signing::ssh(&repo.0) {
        return;
    }
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    )
    .unwrap();
    let ticket = "T-00000000000000000000000001";
    let st = Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: subject(&repo.0, "HEAD", None).unwrap(),
        }],
        predicate: Predicate {
            eval: false,
            ticket: ticket.into(),
            step: "build".into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: "0.0.0".into(),
                policy: None,
                build: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    };
    append(&repo.0, ticket, st, &Signer::Git).unwrap();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            "enterprise.example:example/project.git",
        ],
    );
    let transport = Repo::empty();
    let curl = transport.0.join("curl");
    let curl_marker = transport.0.join("curl-called");
    let gh = transport.0.join("gh");
    let gh_marker = transport.0.join("gh-called");
    write_executable(
        &curl,
        r##"#!/bin/sh
matched=no
for arg in "$@"; do
  case "$arg" in "$EXPECTED_API"/repos/*) matched=yes ;; esac
done
IFS= read -r header
while IFS= read -r ignored; do :; done
if [ "$matched" != yes ] || [ "$header" != "Authorization: Bearer $EXPECTED_TOKEN" ]; then exit 8; fi
printf called > "$CURL_MARKER"
printf '{}\n500'
"##,
        0o700,
    );
    write_executable(
        &gh,
        r##"#!/bin/sh
if [ "$1" != auth ] || [ "$2" != token ] || [ "$3" != --hostname ] || [ "$4" != "$EXPECTED_HOST" ]; then exit 9; fi
printf called > "$GH_MARKER"
printf '%s\n' "$FALLBACK_TOKEN"
"##,
        0o700,
    );
    let path = std::env::join_paths(
        std::iter::once(transport.0.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let first = ["synthetic", "first", "credential"].join("-");
    let second = ["synthetic", "second", "credential"].join("-");
    let fallback = ["synthetic", "fallback", "credential"].join("-");
    for (origin, api, gh_token, github_token, expected, host, gh_called) in [
        (
            "enterprise.example:example/project.git",
            Some("https://enterprise.example/api/v3"),
            Some(first.as_str()),
            Some(second.as_str()),
            first.as_str(),
            "enterprise.example",
            false,
        ),
        (
            "enterprise.example:example/project.git",
            Some("https://enterprise.example/api/v3"),
            Some(""),
            Some(second.as_str()),
            second.as_str(),
            "enterprise.example",
            false,
        ),
        (
            "enterprise.example:example/project.git",
            Some("https://enterprise.example/api/v3"),
            None,
            None,
            fallback.as_str(),
            "enterprise.example",
            true,
        ),
        (
            "github.com:example/project.git",
            None,
            None,
            None,
            fallback.as_str(),
            "github.com",
            true,
        ),
        (
            "github.com:example/project.git",
            Some("https://api.github.com:8443"),
            None,
            None,
            fallback.as_str(),
            "api.github.com:8443",
            true,
        ),
        (
            "github.com:example/project.git",
            Some("https://api.github.com:8443"),
            Some(first.as_str()),
            Some(second.as_str()),
            first.as_str(),
            "api.github.com:8443",
            false,
        ),
        (
            "file:///local/name@example/project.git",
            Some("https://enterprise.example/api/v3"),
            Some(first.as_str()),
            None,
            first.as_str(),
            "enterprise.example",
            false,
        ),
    ] {
        git(&repo.0, &["remote", "set-url", "origin", origin]);
        let _ = std::fs::remove_file(&curl_marker);
        let _ = std::fs::remove_file(&gh_marker);
        let mut command = support::command();
        command
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GITHUB_API_URL")
            .env("PATH", &path)
            .env("ADLC_NEXT_GH", &gh)
            .env("CURL_MARKER", &curl_marker)
            .env("GH_MARKER", &gh_marker)
            .env("EXPECTED_API", api.unwrap_or("https://api.github.com"))
            .env("EXPECTED_HOST", host)
            .env("EXPECTED_TOKEN", expected)
            .env("FALLBACK_TOKEN", &fallback)
            .args([
                "verify",
                "--chain",
                ticket,
                "--mode",
                "enforce",
                "--repo",
                "example/project",
            ]);
        if let Some(api) = api {
            command.env("GITHUB_API_URL", api);
        }
        if let Some(token) = gh_token {
            command.env("GH_TOKEN", token);
        }
        if let Some(token) = github_token {
            command.env("GITHUB_TOKEN", token);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(
            curl_marker.is_file(),
            "fake curl did not receive the expected URL and credential: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(gh_marker.exists(), gh_called);
        assert!(String::from_utf8_lossy(&output.stderr).contains("GitHub returned HTTP 500"));
        for bytes in [&output.stdout, &output.stderr] {
            for secret in [&first, &second, &fallback] {
                assert!(!String::from_utf8_lossy(bytes).contains(secret.as_str()));
            }
        }
    }
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "origin",
            "enterprise.example:example/project.git",
        ],
    );
    let _ = std::fs::remove_file(&curl_marker);
    let _ = std::fs::remove_file(&gh_marker);
    let output = support::command()
        .current_dir(&repo.0)
        .env_remove("ADLC_NEXT_BIN")
        .env_remove("GITHUB_API_URL")
        .env("GH_TOKEN", &first)
        .env("PATH", &path)
        .env("ADLC_NEXT_GH", &gh)
        .env("CURL_MARKER", &curl_marker)
        .env("GH_MARKER", &gh_marker)
        .args([
            "verify",
            "--chain",
            ticket,
            "--mode",
            "enforce",
            "--repo",
            "example/project",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("GITHUB_API_URL"));
    assert!(!curl_marker.exists() && !gh_marker.exists());
    assert!(!String::from_utf8_lossy(&output.stderr).contains(&first));

    let invalid_api = support::command()
        .current_dir(&repo.0)
        .env_remove("ADLC_NEXT_BIN")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env("GITHUB_API_URL", "https://api.github.com:65536")
        .env("PATH", &path)
        .env("ADLC_NEXT_GH", &gh)
        .env("CURL_MARKER", &curl_marker)
        .env("GH_MARKER", &gh_marker)
        .args([
            "verify",
            "--chain",
            ticket,
            "--mode",
            "enforce",
            "--repo",
            "example/project",
        ])
        .output()
        .unwrap();
    assert_eq!(invalid_api.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&invalid_api.stderr).contains("Invalid GitHub API URL"));
    assert!(!curl_marker.exists() && !gh_marker.exists());

    let fake_git = transport.0.join("git");
    write_executable(
        &fake_git,
        "#!/bin/sh\ncase \" $* \" in *\" remote \"*) if [ \"$FAIL_ORIGIN\" = yes ]; then exit 17; fi ;; esac\nexec /usr/bin/git \"$@\"\n",
        0o700,
    );
    for (missing, expected) in [(false, "Cannot read origin"), (true, "No origin")] {
        if missing {
            git(&repo.0, &["remote", "remove", "origin"]);
        }
        let mut command = support::command();
        command
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .env("GITHUB_API_URL", "https://api.github.com")
            .env("GH_TOKEN", &first)
            .env("PATH", &path)
            .env("ADLC_NEXT_GH", &gh)
            .env("CURL_MARKER", &curl_marker)
            .env("GH_MARKER", &gh_marker)
            .args([
                "verify",
                "--chain",
                ticket,
                "--mode",
                "enforce",
                "--repo",
                "example/project",
            ]);
        if !missing {
            command.env("FAIL_ORIGIN", "yes");
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "expected {expected}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!curl_marker.exists() && !gh_marker.exists());
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&first));
    }
}

#[test]
fn unparsable_config_verify_refuses_in_both_modes() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(repo.0.join(".adlc/config.json"), "{").unwrap();
    for mode in ["warn", "enforce"] {
        let output = support::command()
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_TOKEN")
            .args([
                "verify",
                "--chain",
                "T-00000000000000000000000001",
                "--mode",
                mode,
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{mode}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(".adlc/config.json") && stderr.contains("Set signing"),
            "{stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "a setup error must not emit a report"
        );
    }
}

#[test]
fn warn_verify_invalid_config_fails_with_next_action() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(repo.0.join(".adlc/config.json"), "not JSON").unwrap();
    let output = support::command()
        .current_dir(&repo.0)
        .env_remove("ADLC_NEXT_BIN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args([
            "verify",
            "--chain",
            "T-00000000000000000000000001",
            "--mode",
            "warn",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains(".adlc/config.json"), "{error}");
    assert!(error.contains("Set signing"), "{error}");
    assert!(
        output.stdout.is_empty(),
        "a setup error must not emit a certification report"
    );
}

#[test]
fn unsigned_verify_warn_succeeds_enforce_fails_without_token() {
    let repo = Repo::new();
    let ticket = "T-00000000000000000000000001";
    let st = Statement {
        _type: STATEMENT_TYPE.into(),
        predicate_type: PREDICATE_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: subject(&repo.0, "HEAD", None).unwrap(),
        }],
        predicate: Predicate {
            eval: false,
            ticket: ticket.into(),
            step: "minimal".into(),
            result: StepResult::Pass,
            signals: vec![],
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: "0.0.0".into(),
                policy: None,
                build: None,
            },
            previous: None,
            time: "2026-01-01T00:00:00Z".into(),
        },
    };
    append(&repo.0, ticket, st, &Signer::Unsigned).unwrap();
    for (mode, code) in [("warn", 0), ("enforce", 1)] {
        let output = support::command()
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_BIN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GH_TOKEN")
            .args(["verify", "--chain", ticket, "--mode", mode])
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["summary"], "unsigned");
    }
}
