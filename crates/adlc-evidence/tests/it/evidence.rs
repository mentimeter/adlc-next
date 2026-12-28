use crate::support;
use adlc_evidence::*;
use sha2::{Digest as _, Sha256};
use support::*;

fn stored(repo: &Repo, evidence: &EvidenceRef) -> Vec<u8> {
    let hex = evidence.digest.strip_prefix("sha256:").unwrap();
    git_bytes(
        &repo.0,
        &[
            "show",
            &format!("refs/adlc/evidence/{}/{TICKET}:sha256/{hex}", shard(TICKET)),
        ],
        &[],
    )
}

#[test]
fn token_is_scrubbed_before_write() {
    let repo = Repo::new();
    let token = ["gh", "p_", &"A".repeat(36)].concat();
    let input = format!("Synthetic output: {token}\n");
    let expected = b"Synthetic output: [redacted]\n";
    let evidence =
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, input.as_bytes()).unwrap();
    let bytes = stored(&repo, &evidence);
    assert!(!String::from_utf8_lossy(&bytes).contains(&token));
    assert_eq!(bytes, expected);
    assert_eq!(
        evidence.digest,
        format!(
            "sha256:{}",
            adlc_evidence::lower_hex(&Sha256::digest(expected))
        )
    );
}

#[test]
fn private_key_block_is_scrubbed() {
    let repo = Repo::new();
    for label in [
        "PRIVATE KEY",
        "RSA PRIVATE KEY",
        "EC PRIVATE KEY",
        "OPENSSH PRIVATE KEY",
    ] {
        let input = [
            "before\n-----BEGIN ",
            label,
            "-----\nsynthetic-body\n-----END ",
            label,
            "-----\nafter\n",
        ]
        .concat();
        let evidence =
            put_evidence(&repo.0, TICKET, EvidenceKind::Transcript, input.as_bytes()).unwrap();
        assert_eq!(stored(&repo, &evidence), b"before\n[redacted]\nafter\n");
    }
}

#[test]
fn plain_text_is_unchanged() {
    let input = "Synthetic test summary\nNo findings. Unicode: café 🦀\n";
    assert_eq!(scrub(input, &[]), input);
    let repo = Repo::new();
    let evidence = put_evidence(&repo.0, TICKET, EvidenceKind::Lesson, input.as_bytes()).unwrap();
    assert_eq!(stored(&repo, &evidence), input.as_bytes());
}

#[test]
fn text_kinds_refuse_non_utf8_before_writing() {
    let repo = Repo::new();
    for kind in [
        EvidenceKind::ReviewPacket,
        EvidenceKind::ReviewerAnswer,
        EvidenceKind::Transcript,
        EvidenceKind::TestOutput,
        EvidenceKind::Lesson,
    ] {
        let error = put_evidence(&repo.0, TICKET, kind, &[0xff, 0xfe]).unwrap_err();
        assert!(error.message.contains("UTF-8"), "{error}");
        assert!(!error.next.is_empty());
    }
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
    let evidence = put_evidence(&repo.0, TICKET, EvidenceKind::Screenshot, &[0xff, 0xfe]).unwrap();
    assert_eq!(stored(&repo, &evidence), [0xff, 0xfe]);
}

#[test]
fn known_values_are_scrubbed_and_screenshots_refused() {
    let name = "known_values_are_scrubbed_and_screenshots_refused";
    let keys = ["AI_GATEWAY_API_KEY", "GITHUB_TOKEN", "GH_TOKEN"];
    let values: Vec<String> = (0..3)
        .map(|i| format!("synthetic-private-value-{i}"))
        .collect();
    if std::env::var("ADLC_SCRUB_TEST").as_deref() != Ok(name) {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", &format!("evidence::{name}"), "--nocapture"])
            .env("ADLC_SCRUB_TEST", name);
        for (key, value) in keys.iter().zip(&values) {
            command.env(key, value);
        }
        let output = run_command(&mut command, &[], COMMAND_TIMEOUT).unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed;"));
        return;
    }
    let repo = Repo::new();
    for value in values {
        let image = [b"\xff\x00".as_slice(), value.as_bytes(), b"\x00\xfe"].concat();
        let error = put_evidence(&repo.0, TICKET, EvidenceKind::Screenshot, &image).unwrap_err();
        assert!(!error.message.contains(&value));
        assert!(!error.next.is_empty());
        assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
    }
    let text = keys
        .iter()
        .map(|key| std::env::var(key).unwrap())
        .collect::<Vec<_>>()
        .join(" / ");
    let evidence =
        put_evidence(&repo.0, TICKET, EvidenceKind::ReviewPacket, text.as_bytes()).unwrap();
    assert_eq!(
        stored(&repo, &evidence),
        b"[redacted] / [redacted] / [redacted]"
    );
}

#[test]
fn scrub_vectors_match_the_pure_function() {
    let mut failures = vec![];
    for line in include_str!("../../../../conformance/vectors/evidence/scrub.jsonl").lines() {
        let vector: serde_json::Value = serde_json::from_str(line).unwrap();
        let join = |parts: &serde_json::Value| {
            parts
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap())
                .collect::<String>()
        };
        let input = join(&vector["input"]);
        let expected = join(&vector["output"]);
        let known: Vec<String> = vector["known"]
            .as_array()
            .into_iter()
            .flatten()
            .map(join)
            .collect();
        let known: Vec<&str> = known.iter().map(String::as_str).collect();
        let first = scrub(&input, &known);
        if first != expected {
            failures.push(format!(
                "{}: got {first:?}, expected {expected:?}",
                vector["id"]
            ));
        }
        if scrub(&first, &known) != first {
            failures.push(format!("{}: scrubbing is not idempotent", vector["id"]));
        }
        let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).is_ok();
        if input.trim_start().starts_with(['{', '[']) && json(&input) && !json(&first) {
            failures.push(format!("{}: scrubbed JSON is not JSON", vector["id"]));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn content_addressed_and_preserves_previous_files() {
    let repo = Repo::new();
    let data = b"synthetic test summary\n";
    let evidence = put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, data).unwrap();
    assert_eq!(evidence.name, "test-output");
    let hex = adlc_evidence::lower_hex(&Sha256::digest(data));
    assert_eq!(evidence.digest, format!("sha256:{hex}"));
    let reference = format!("refs/adlc/evidence/{}/{TICKET}", shard(TICKET));
    let tip = git(&repo.0, &["rev-parse", &reference]);
    assert_eq!(
        put_evidence(&repo.0, TICKET, EvidenceKind::TestOutput, data).unwrap(),
        evidence
    );
    assert_eq!(git(&repo.0, &["rev-parse", &reference]), tip);
    put_evidence(
        &repo.0,
        TICKET,
        EvidenceKind::ReviewerAnswer,
        b"No findings.\n",
    )
    .unwrap();
    assert_eq!(
        git_bytes(
            &repo.0,
            &["show", &format!("{reference}:sha256/{hex}")],
            &[]
        ),
        data
    );
    assert_eq!(
        git(&repo.0, &["ls-tree", "-r", "--name-only", &reference])
            .lines()
            .count(),
        2
    );
    assert!(git(&repo.0, &["status", "--porcelain"]).is_empty());
}

#[test]
fn diff_copy_is_refused() {
    let repo = Repo::new();
    for data in [
        b"diff --git a/a b/a\n".as_slice(),
        b"summary\r\ndiff --git a/a b/a\r\n",
    ] {
        let error = put_evidence(&repo.0, TICKET, EvidenceKind::Transcript, data).unwrap_err();
        assert!(error.message.contains("diff"));
        assert!(!error.next.is_empty());
    }
    assert!(git(&repo.0, &["for-each-ref", "refs/adlc/"]).is_empty());
}

#[test]
fn close_is_idempotent_and_signal_selects_certificate() {
    let repo = Repo::new();
    let signals = vec!["behavior-change".into()];
    let req = CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &signals,
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    };
    let first = close_run(&req);
    assert_eq!(first.event, "certificate");
    assert!(!first.pushed);
    assert!(first.next.contains("git push origin"));
    let second = close_run(&req);
    assert_eq!(first.commit, second.commit);
    let entries = read_chain(&repo.0, TICKET).unwrap();
    assert_eq!(entries.len(), 1);
    let st: Statement = serde_json::from_slice(&entries[0].1).unwrap();
    assert_eq!(st.predicate.step, "certificate");
    assert_eq!(st.predicate.signals, signals);
    assert_eq!(st.predicate.time.len(), 20);
    assert!(st.predicate.time.ends_with('Z'));
    assert_eq!(
        st.predicate.tool.version,
        env!("CARGO_PKG_VERSION"),
        "the certificate records the writing version"
    );
    assert_eq!(
        st.predicate.tool.build.as_deref(),
        Some(adlc_evidence::binary_version()),
        "the certificate records the writing build"
    );
}

#[test]
fn close_union_keeps_request_order_and_dedupes() {
    let repo = Repo::new();
    let mut plan = statement(&repo.0, "plan");
    plan.predicate.signals = vec!["a".into(), "b".into()];
    append(&repo.0, TICKET, plan, &Signer::Unsigned).unwrap();
    let report = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &["b".into(), "c".into()],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert_eq!(report.event, "certificate", "{report:?}");
    let entries = read_chain(&repo.0, TICKET).unwrap();
    let st: Statement = serde_json::from_slice(&entries.last().unwrap().1).unwrap();
    assert_eq!(st.predicate.step, "certificate");
    assert_eq!(st.predicate.signals, ["b", "c", "a"]);
}

#[test]
fn close_pushes_without_running_pre_push_hook() {
    let repo = Repo::new();
    let remote = repo.bare();
    let hooks = repo.0.join(".git/hooks");
    git(
        &repo.0,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    let hook = hooks.join("pre-push");
    write_executable(&hook, "#!/bin/sh\nexit 1\n", 0o755);
    assert!(
        !output(&repo.0, &["push", "origin", "main"], &[])
            .status
            .success(),
        "the hook must reject a normal push"
    );
    let report = close_run(&CloseRun {
        repo: &repo.0,
        ticket: TICKET,
        branch: None,
        signals: &[],
        signer: &Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    assert!(report.pushed, "{report:?}");
    assert_eq!(
        git(&remote, &["rev-parse", &format!("refs/adlc/cert/{TICKET}")]),
        report.commit.unwrap()
    );
}

#[test]
fn scrub_redacts_tokens_split_by_formatting() {
    let prefix = ["gh", "p", "_"].concat();
    let tail = "z".repeat(36);
    let known = ["fixture", "opaque", "value"].join("-");
    let text = format!("Label: {prefix}\r\n{tail}, fixture-`opaque-\nvalue.");
    assert_eq!(
        adlc_evidence::scrub_wrapped(&text, &[&known]),
        "Label: [redacted], [redacted]."
    );
}

#[test]
fn wrapped_scrub_redacts_indented_continuations_without_joining_prose() {
    let prefix = ["gh", "p", "_"].concat();
    let left = "v".repeat(18);
    let right = "z".repeat(18);
    let first = ["fixture", "opaque"].join("-");
    let second = ["tail", "value"].join("-");
    let known = format!("{first}{second}");
    for wrap in ["\n  ", "\n\t", "\r\n  "] {
        let text = format!("{prefix}{left}{wrap}{right}, {first}{wrap}{second}.");
        assert_eq!(
            adlc_evidence::scrub_wrapped(&text, &[&known]),
            "[redacted], [redacted]."
        );
        let prose = format!("ordinary line{wrap}approve");
        assert_eq!(adlc_evidence::scrub_wrapped(&prose, &[&known]), prose);
        let finished = format!("{prefix}{left}{right}{wrap}approve");
        assert_eq!(
            adlc_evidence::scrub_wrapped(&finished, &[&known]),
            format!("[redacted]{wrap}approve")
        );
        // The ordinary scrubber still treats an indented line as a boundary.
        assert_eq!(
            adlc_evidence::scrub(&text, &[&known]),
            format!("[redacted]{wrap}{right}, {first}{wrap}{second}.")
        );
    }
    let same_line = format!("{prefix}{left} {right}, {first} {second}.");
    assert_eq!(
        adlc_evidence::scrub_wrapped(&same_line, &[&known]),
        format!("[redacted] {right}, {first} {second}.")
    );
}

#[test]
fn kind_markers_use_the_same_rules_and_stay_opaque() {
    let token = ["gh", "p_", &"A".repeat(36)].concat();
    let known = ["synthetic", "known", "value"].join("-");
    let input = format!("{token} {known} password={known}x");
    let plain = adlc_evidence::scrub(&input, &[&known]);
    assert_eq!(plain, "[redacted] [redacted] password=[redacted]x");
    let kinds = adlc_evidence::scrub_with_kinds(&input, &[("gateway-key", &known)]);
    assert_eq!(
        kinds,
        "<redacted:token> <redacted:gateway-key> password=<redacted:gateway-key>x"
    );
    assert_eq!(
        adlc_evidence::scrub_with_kinds(&kinds, &[("gateway-key", &known)]),
        kinds
    );
    assert_eq!(adlc_evidence::scrub(&kinds, &[]), kinds);
    assert_eq!(adlc_evidence::scrub_with_kinds(&plain, &[]), plain);
    // A JSON record that the text rules would break keeps the kind of each marker.
    let header = ["Author", "ization"].concat();
    let json =
        format!(r#"{{"password":"{known}","{header}":"Bearer y","log":"{header}: Basic y"}}"#);
    let kinds = adlc_evidence::scrub_with_kinds(&json, &[("gateway-key", &known)]);
    assert_eq!(
        kinds,
        format!(
            r#"{{"password":"<redacted:gateway-key>","{header}":"<redacted:bearer>","log":"{header}: <redacted:authorization>"}}"#
        )
    );
    assert_eq!(
        adlc_evidence::scrub_with_kinds(&kinds, &[("gateway-key", &known)]),
        kinds
    );
}
