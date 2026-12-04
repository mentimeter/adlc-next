use super::support::{RUN, Repo};
use adlc_review::packet::{DATA_HEADER, Packet};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The stub that the packet shows for a binary file that is not a code file.
fn binary_stub(path: &str) -> String {
    format!(
        "{path} is a binary file: its changed lines hold a NUL byte or bytes that are not UTF-8."
    )
}

#[test]
fn a_binary_image_gets_a_stub_and_an_anchor_line() {
    let repo = Repo::default();
    std::fs::write(
        repo.top.join("src/image.png"),
        [0x89, 0x50, 0x4e, 0x47, 0x00, 0xff, 0xfe, 0x0a, 0x80, 0x81],
    )
    .unwrap();
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    assert_eq!(packet.files.len(), 1);
    let file = &packet.files[0];
    assert!(
        file.diff.starts_with(&binary_stub("src/image.png")),
        "{}",
        file.diff
    );
    assert!(file.diff.ends_with("cite line 1.\n"), "{}", file.diff);
    assert_eq!(file.changed_lines, [1].into());
    let rebuilt = Packet::between(
        &repo.top, &repo.base, &repo.base, &packet.to, RUN, 1, &packet.to,
    )
    .unwrap();
    assert_eq!(rebuilt.render().unwrap(), packet.render().unwrap());
}

#[test]
fn binary_marked_non_utf8_text_gets_a_stub_and_the_attributes_file_keeps_its_diff() {
    let repo = Repo::default();
    repo.write(".gitattributes", "*.txt -diff\n");
    std::fs::write(repo.top.join("src/notes.txt"), b"caf\xe9").unwrap();
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let paths: Vec<_> = packet.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, [".gitattributes", "src/notes.txt"]);
    assert!(packet.files[0].diff.contains("+*.txt -diff"));
    assert!(
        packet.files[1]
            .diff
            .starts_with(&binary_stub("src/notes.txt"))
    );
    assert_eq!(packet.files[1].changed_lines, [1].into());
}

#[test]
fn forced_diff_color_does_not_change_packet_lines_or_lint_entries() {
    for binary_marked in [false, true] {
        let repo = Repo::default();
        if binary_marked {
            repo.write(".gitattributes", "*.ts -diff\n");
        }
        repo.write("src/sample.ts", "// adlc-lint-ignore code-from-string -- This fixture exercises trusted generated expressions\neval(source);\n");
        let plain = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
        super::support::git(&repo.top, &["config", "color.diff", "always"]);
        let colored = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
        assert_eq!(
            serde_json::to_value(&colored.files).unwrap(),
            serde_json::to_value(&plain.files).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&colored.lint).unwrap(),
            serde_json::to_value(&plain.lint).unwrap()
        );
        assert_eq!(colored.render().unwrap(), plain.render().unwrap());
    }
}

#[test]
fn lint_ignore_rule_lists_are_scrubbed() {
    let repo = Repo::default();
    let secret = ["ghp_", &"a".repeat(36)].concat();
    repo.write("src/sample.ts", &format!("// adlc-lint-ignore {secret} -- This fixture exercises trusted generated expressions\nrun();\n"));
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(packet).unwrap();
    let lint = value["lint"].to_string();
    assert!(!lint.contains(&secret));
    assert!(lint.contains("<redacted:token>"));
}

#[test]
fn binary_marked_source_shows_its_text_diff_and_lists_lint_ignores() {
    let repo = Repo::default();
    repo.write(".gitattributes", "*.ts -diff\n");
    repo.write("src/sample.ts", "// adlc-lint-ignore code-from-string -- This fixture exercises trusted generated expressions\neval(source);\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let file = packet
        .files
        .iter()
        .find(|f| f.path == "src/sample.ts")
        .unwrap();
    assert!(
        !file
            .diff
            .lines()
            .any(|line| line.starts_with("Binary files "))
    );
    assert!(file.diff.lines().any(|line| line == "+eval(source);"));
    assert_eq!(file.changed_lines, [1, 2].into());
    let value = serde_json::to_value(packet).unwrap();
    assert!(
        value["lint"]["ignores"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "adlc-lint" && i["path"] == "src/sample.ts" && i["target"] == 2)
    );
}

#[test]
fn replaced_pack_advice_still_reaches_the_packet() {
    let repo = Repo::default();
    repo.write(".adlc/config.json", r#"{"signing":{"mode":"unsigned"},"staticChecks":{"typescript/security-lint":"git --version"}}"#);
    repo.write("src/sample.ts", "const pattern = new RegExp(source);\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(packet).unwrap();
    assert!(
        value["lint"]["advice"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["rule"] == "regex-from-input" && a["path"] == "src/sample.ts")
    );
}

#[test]
fn lint_listing_is_rebuilt_from_the_reviewed_tree_and_scrubbed() {
    let repo = Repo::default();
    let secret = ["ghp_", &"a".repeat(36)].concat();
    repo.write("src/sample.ts", &format!("// adlc-lint-ignore code-from-string -- This fixture exercises trusted generated expressions {secret}\neval(source);\n// eslint-disable-next-line x\nrun();\n"));
    std::fs::write(repo.dir.join("lint.json"), "{}").unwrap();
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(&packet).unwrap();
    let entries = value["lint"]["ignores"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["kind"], "adlc-lint");
    assert_eq!(entries[0]["target"], 2);
    assert!(!entries[0]["reason"].as_str().unwrap().contains(&secret));
    assert!(
        entries[0]["reason"]
            .as_str()
            .unwrap()
            .contains("<redacted:token>")
    );
    assert_eq!(entries[1]["kind"], "other-tool");
    assert!(
        value["lint"]["advice"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["rule"] == "lint-off-comment")
    );
    repo.write("src/sample.ts", "run();\n");
    let rebuilt = Packet::between(
        &repo.top, &repo.base, &repo.base, &packet.to, RUN, 1, &packet.to,
    )
    .unwrap();
    assert_eq!(rebuilt.render().unwrap(), packet.render().unwrap());
}

#[test]
fn empty_lint_keeps_packet_bytes_and_hash() {
    let repo = Repo::default();
    repo.write("src/a.rs", "fn changed() {}\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let mut value = serde_json::to_value(&packet).unwrap();
    assert!(value.get("lint").is_none());
    value.as_object_mut().unwrap().remove("lint");
    let original = format!("{DATA_HEADER}\n{value}");
    assert_eq!(packet.render().unwrap(), original);
    assert_eq!(
        packet.manifest().unwrap()["packetHash"],
        format!(
            "sha256:{}",
            adlc_evidence::lower_hex(&Sha256::digest(original.as_bytes()))
        )
    );
    let old: Packet = serde_json::from_value::<Value>(value)
        .and_then(serde_json::from_value)
        .unwrap();
    assert_eq!(old.render().unwrap(), original);
}

#[test]
fn lint_lists_are_capped_and_count_the_remaining_entries() {
    let repo = Repo::default();
    repo.write(
        "notes.txt",
        &"// eslint-disable-next-line x\ncall();\n".repeat(205),
    );
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(packet).unwrap();
    assert_eq!(value["lint"]["ignores"].as_array().unwrap().len(), 200);
    assert_eq!(value["lint"]["advice"].as_array().unwrap().len(), 200);
    assert_eq!(value["lint"]["ignoresMore"], 5);
    assert_eq!(value["lint"]["adviceMore"], 5);
}

#[test]
fn run_data_ignores_survive_padding_with_scrubbed_reasons_and_multiple_rules() {
    for count in [1, 201] {
        let repo = Repo::default();
        repo.write(
            "notes.txt",
            &"// eslint-disable-next-line x\ncall();\n".repeat(205),
        );
        let secret = ["ghp_", &"a".repeat(36)].concat();
        let reason = format!("This fixture documents the recorded folder {secret}");
        let text = format!(
            "// adlc-lint-ignore-file run-data-reference,secret-token-format -- {reason}\n.adlc/changes/T-1/spec.md\n"
        );
        repo.write("z-notes.txt", &text.repeat(count));
        let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
        let value = serde_json::to_value(&packet).unwrap();
        let entries = value["lint"]["ignores"].as_array().unwrap();
        assert_eq!(entries.len(), count.max(200));
        for entry in &entries[..count] {
            assert_eq!(entry["path"], "z-notes.txt");
            assert_eq!(entry["scope"], "file");
            assert_eq!(
                entry["rules"],
                serde_json::json!(["run-data-reference", "secret-token-format"])
            );
            assert_eq!(
                entry["reason"],
                "This fixture documents the recorded folder <redacted:token>"
            );
        }
        assert_eq!(
            value["lint"]["ignoresMore"],
            205 - 200usize.saturating_sub(count)
        );
        assert!(!packet.render().unwrap().contains(&secret));
        let rebuilt = Packet::between(
            &repo.top, &repo.base, &repo.base, &packet.to, RUN, 1, &packet.to,
        )
        .unwrap();
        assert_eq!(packet.render().unwrap(), rebuilt.render().unwrap());
    }
}

fn synthetic_value() -> String {
    let alphabet: Vec<char> = ('a'..='z').chain('A'..='Z').chain('0'..='9').collect();
    (0..24)
        .map(|i| alphabet[(i * 17 + 5) % alphabet.len()])
        .collect()
}

#[test]
fn config_lint_ignore_is_listed_with_its_globs_and_reason() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &serde_json::json!({"signing":{"mode":"unsigned"},"lint":{"ignore":[{"rules":["secret-assigned-value"],"paths":["fixtures/*.json"],"reason":"Fixture keys here are synthetic test data"}]}}).to_string(),
    );
    repo.write(
        "fixtures/keys.json",
        &format!("{{\"api_key\":\"{}\"}}\n", synthetic_value()),
    );
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(packet).unwrap();
    let ignores = value["lint"]["ignores"].as_array().unwrap();
    assert!(
        ignores.contains(&serde_json::json!({
            "kind":"config",
            "path":"fixtures/keys.json",
            "paths":["fixtures/*.json"],
            "rules":["secret-assigned-value"],
            "reason":"Fixture keys here are synthetic test data"
        })),
        "{ignores:?}"
    );
}

#[test]
fn config_lint_ignore_without_a_reason_refuses_the_packet() {
    let repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        &serde_json::json!({"signing":{"mode":"unsigned"},"lint":{"ignore":[{"rules":["secret-assigned-value"],"paths":["fixtures/*.json"],"reason":"fine"}]}}).to_string(),
    );
    repo.write("fixtures/keys.json", "{}\n");
    let error = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap_err();
    assert!(error.contains("lint.ignore[0].reason"), "{error}");
}

#[test]
fn long_lint_reasons_are_cut_after_the_scrub_with_a_marker() {
    let repo = Repo::default();
    let secret = ["ghp_", &"a".repeat(36)].concat();
    let limit = adlc_review::packet::LINT_REASON_CHARS;
    // The secret starts before the cut and ends after it.
    let padding = "é".repeat(limit - 63);
    let reason =
        format!("This fixture exercises trusted generated expressions {padding} {secret} tail");
    repo.write(
        "src/sample.ts",
        &format!("// adlc-lint-ignore code-from-string -- {reason}\neval(source);\n"),
    );
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(&packet).unwrap();
    let listed = value["lint"]["ignores"][0]["reason"].as_str().unwrap();
    let marker = adlc_review::packet::LINT_REASON_CUT;
    let kept = listed.strip_suffix(marker).expect("a visible cut marker");
    assert_eq!(kept.chars().count(), limit);
    assert!(!packet.render().unwrap().contains("ghp_"));
    assert!(!listed.contains("tail"));

    let repo = Repo::default();
    let short = "This fixture exercises trusted generated expressions";
    repo.write(
        "src/sample.ts",
        &format!("// adlc-lint-ignore code-from-string -- {short}\neval(source);\n"),
    );
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(&packet).unwrap();
    assert_eq!(value["lint"]["ignores"][0]["reason"], short);
}

#[test]
fn files_the_lint_could_not_finish_are_named_in_the_packet() {
    let mut repo = Repo::default();
    // The base holds the line that is not UTF-8, so the reviewed change adds only text.
    std::fs::write(
        repo.top.join("src/sample.ts"),
        b"run();\nconst name = 'caf\xe9';\n",
    )
    .unwrap();
    super::support::git(&repo.top, &["add", "."]);
    super::support::git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Old file"],
    );
    repo.base = super::support::git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write(".gitattributes", "*.ts -diff\n");
    std::fs::write(
        repo.top.join("src/sample.ts"),
        b"eval(source);\nconst name = 'caf\xe9';\n",
    )
    .unwrap();
    repo.write("src/clean.ts", "run();\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(&packet).unwrap();
    assert_eq!(
        value["lint"]["incomplete"],
        serde_json::json!(["src/sample.ts"])
    );
    let rebuilt = Packet::between(
        &repo.top, &repo.base, &repo.base, &packet.to, RUN, 1, &packet.to,
    )
    .unwrap();
    assert_eq!(rebuilt.render().unwrap(), packet.render().unwrap());
}

/// Commit `.adlc/config.json` with `packs` and make that commit the run base.
fn base_packs(repo: &mut Repo, packs: Value) {
    repo.write(
        ".adlc/config.json",
        &serde_json::json!({ "packs": packs }).to_string(),
    );
    super::support::git(&repo.top, &["add", "."]);
    super::support::git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Pack choice"],
    );
    repo.base = super::support::git(&repo.top, &["rev-parse", "HEAD"]);
}

#[test]
fn a_rule_turned_off_at_the_base_is_listed_first_for_reviewers_of_its_pack() {
    let mut repo = Repo::default();
    let reason = "This fixture evaluates trusted generated expressions only";
    base_packs(
        &mut repo,
        serde_json::json!({"use": ["accessibility", "rust-lint", "typescript-lint"],
            "off": [{"rule": "typescript-lint/code-from-string", "reason": reason}]}),
    );
    repo.write("src/sample.ts", "// adlc-lint-ignore raw-html-prop -- This fixture exercises trusted generated expressions\neval(source);\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let lint = serde_json::to_value(&packet.lint).unwrap();
    let ignores = lint["ignores"].as_array().unwrap();
    assert_eq!(
        ignores[0],
        serde_json::json!({"kind": "pack-off", "rule": "typescript-lint/code-from-string", "reason": reason})
    );
    assert!(ignores[1..].iter().all(|entry| entry["kind"] != "pack-off"));
    // A change without a file of that pack does not list the rule.
    let mut rust = Repo::default();
    base_packs(
        &mut rust,
        serde_json::json!({"use": ["accessibility", "rust-lint", "typescript-lint"],
            "off": [{"rule": "typescript-lint/code-from-string", "reason": reason}]}),
    );
    rust.write("src/lib.rs", "pub fn run() {}\n");
    let packet = Packet::build(&rust.top, &rust.base, &rust.base, RUN, 1).unwrap();
    assert!(
        !serde_json::to_string(&packet.lint)
            .unwrap()
            .contains("pack-off")
    );
}

#[test]
fn a_lint_pack_left_out_at_the_base_adds_no_review_lint() {
    let mut repo = Repo::default();
    base_packs(
        &mut repo,
        serde_json::json!({"use": ["accessibility", "rust-lint"]}),
    );
    // An ignore that only a typescript-lint rule would use is unused when the pack is off.
    repo.write("src/sample.ts", "// adlc-lint-ignore code-from-string -- This fixture exercises trusted generated expressions\neval(source);\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let lint = serde_json::to_value(&packet.lint).unwrap();
    assert!(
        lint["advice"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["rule"] == "ignore-unused"),
        "{lint}"
    );
}
