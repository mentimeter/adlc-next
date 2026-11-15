use adlc_core::doctor::prerequisite_checks;

#[test]
fn ready_checks_and_commit_signing_note() {
    let lines = prerequisite_checks(
        |name| (name == "AI_GATEWAY_API_KEY").then(|| ["synthetic", "value"].join("-")),
        |program, args| {
            if program == "gh" {
                assert_eq!(args, ["auth", "status"]);
                return Some(String::new());
            }
            assert_eq!(program, "git");
            match args.last().copied().unwrap() {
                "user.signingkey" => Some("fixture@example.test".into()),
                "gpg.format" => Some("ssh".into()),
                "commit.gpgsign" => Some("false".into()),
                other => panic!("unexpected {other}"),
            }
        },
    );
    for name in ["git-signing", "gateway", "gh-auth"] {
        assert!(
            lines.iter().any(|line| line == &format!("{name}: ok")),
            "{lines:?}"
        );
    }
    assert!(
        lines
            .iter()
            .any(|line| line.contains("commit.gpgsign") && line.contains("note:"))
    );
    assert!(!lines.join("\n").contains(&["synthetic", "value"].join("-")));
}

#[test]
fn missing_checks_name_fixes_and_default_gpg_format_is_supported() {
    let lines = prerequisite_checks(|_| None, |_, _| None);
    for (name, fix) in [
        ("git-signing", "user.signingkey"),
        ("gateway", "AI_GATEWAY_API_KEY"),
        ("gh-auth", "gh auth login"),
    ] {
        let line = lines
            .iter()
            .find(|line| line.starts_with(&format!("{name}:")))
            .unwrap();
        assert!(
            line.contains("missing:") && line.contains("Fix:") && line.contains(fix),
            "{line}"
        );
    }
    for format in [None, Some("openpgp"), Some("ssh"), Some("x509")] {
        let lines = prerequisite_checks(
            |_| None,
            |program, args| {
                if program != "git" {
                    return None;
                }
                match args.last().copied().unwrap() {
                    "user.signingkey" => Some("fixture@example.test".into()),
                    "gpg.format" => format.map(str::to_owned),
                    _ => None,
                }
            },
        );
        assert_eq!(
            lines[0] == "git-signing: ok",
            format != Some("x509"),
            "{lines:?}"
        );
    }
}
