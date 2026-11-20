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
fn gh_auth_reports_the_config_folder_and_fix() {
    let cases = [
        (
            Some("/isolated"),
            None,
            "gh-auth: missing: gh is missing, not signed in or did not answer within 5 seconds; gh reads its login from $XDG_CONFIG_HOME/gh (/isolated/gh) and is not signed in there. Fix: gh auth login, or set GH_CONFIG_DIR to the folder that holds your gh login (often ~/.config/gh) in the shell or app that starts OpenCode",
        ),
        (
            Some("/isolated"),
            Some("/login"),
            "gh-auth: missing: gh is missing, not signed in or did not answer within 5 seconds; gh reads its login from GH_CONFIG_DIR (/login) and is not signed in there. Fix: point GH_CONFIG_DIR at the folder that holds your gh login, or run gh auth login",
        ),
        (
            None,
            Some("/login"),
            "gh-auth: missing: gh is missing, not signed in or did not answer within 5 seconds; gh reads its login from GH_CONFIG_DIR (/login) and is not signed in there. Fix: point GH_CONFIG_DIR at the folder that holds your gh login, or run gh auth login",
        ),
        (
            Some(""),
            Some(""),
            "gh-auth: missing: gh is missing, not signed in or did not answer within 5 seconds. Fix: gh auth login",
        ),
        (
            None,
            None,
            "gh-auth: missing: gh is missing, not signed in or did not answer within 5 seconds. Fix: gh auth login",
        ),
    ];
    for (xdg, gh, expected) in cases {
        let env = |name: &str| match name {
            "XDG_CONFIG_HOME" => xdg.map(str::to_owned),
            "GH_CONFIG_DIR" => gh.map(str::to_owned),
            _ => None,
        };
        let lines = prerequisite_checks(env, |_, _| None);
        assert!(lines.iter().any(|line| line == expected), "{lines:?}");
        let lines = prerequisite_checks(env, |program, _| (program == "gh").then(String::new));
        assert!(lines.iter().any(|line| line == "gh-auth: ok"), "{lines:?}");
    }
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
