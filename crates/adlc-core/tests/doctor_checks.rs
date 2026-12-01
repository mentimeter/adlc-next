use adlc_core::doctor::{GitHubAccess, prerequisite_checks};

#[test]
fn ready_checks_and_commit_signing_note() {
    let lines = prerequisite_checks(
        |name| (name == "AI_GATEWAY_API_KEY").then(|| ["synthetic", "value"].join("-")),
        |program, args| {
            assert_eq!(program, "git");
            match args.last().copied().unwrap() {
                "user.signingkey" => Some("fixture@example.test".into()),
                "gpg.format" => Some("ssh".into()),
                "commit.gpgsign" => Some("false".into()),
                other => panic!("unexpected {other}"),
            }
        },
        &GitHubAccess::Reads("acme/widget".into()),
    );
    for name in ["git-signing", "gateway"] {
        assert!(
            lines.iter().any(|line| line == &format!("{name}: ok")),
            "{lines:?}"
        );
    }
    assert!(
        lines
            .iter()
            .any(|line| line == "gh-auth: ok (reads acme/widget)"),
        "{lines:?}"
    );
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
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh gave no token for github.com (gh auth token failed; check gh authentication); gh reads its login from $XDG_CONFIG_HOME/gh (/isolated/gh) and is not signed in there. Fix: gh auth login, or set GH_CONFIG_DIR to the folder that holds your gh login (often ~/.config/gh) in the shell or app that starts OpenCode",
        ),
        (
            Some("/isolated"),
            Some("/login"),
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh gave no token for github.com (gh auth token failed; check gh authentication); gh reads its login from GH_CONFIG_DIR (/login) and is not signed in there. Fix: point GH_CONFIG_DIR at the folder that holds your gh login, or run gh auth login",
        ),
        (
            None,
            Some("/login"),
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh gave no token for github.com (gh auth token failed; check gh authentication); gh reads its login from GH_CONFIG_DIR (/login) and is not signed in there. Fix: point GH_CONFIG_DIR at the folder that holds your gh login, or run gh auth login",
        ),
        (
            Some(""),
            Some(""),
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh gave no token for github.com (gh auth token failed; check gh authentication). Fix: gh auth login, or set GH_TOKEN",
        ),
        (
            None,
            None,
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh gave no token for github.com (gh auth token failed; check gh authentication). Fix: gh auth login, or set GH_TOKEN",
        ),
    ];
    for (xdg, gh, expected) in cases {
        let env = |name: &str| match name {
            "XDG_CONFIG_HOME" => xdg.map(str::to_owned),
            "GH_CONFIG_DIR" => gh.map(str::to_owned),
            _ => None,
        };
        let no_token = GitHubAccess::NoToken {
            host: "github.com".into(),
            reason: "gh auth token failed; check gh authentication".into(),
        };
        let lines = prerequisite_checks(env, |_, _| None, &no_token);
        assert!(lines.iter().any(|line| line == expected), "{lines:?}");
        let reads = GitHubAccess::Reads("acme/widget".into());
        let lines = prerequisite_checks(env, |_, _| None, &reads);
        assert!(
            lines
                .iter()
                .any(|line| line == "gh-auth: ok (reads acme/widget)"),
            "{lines:?}"
        );
    }
}

#[test]
fn missing_checks_name_fixes_and_default_gpg_format_is_supported() {
    let lines = prerequisite_checks(|_| None, |_, _| None, &GitHubAccess::NoGh);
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
            &GitHubAccess::NoGh,
        );
        assert_eq!(
            lines[0] == "git-signing: ok",
            format != Some("x509"),
            "{lines:?}"
        );
    }
}

#[test]
fn gh_auth_names_each_cause() {
    let repository = "acme/widget".to_owned();
    let cases = [
        (
            GitHubAccess::NoGh,
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh is not on PATH. Fix: install gh and run gh auth login, or set GH_TOKEN to a token that can read the repository",
        ),
        (
            GitHubAccess::TokenTimeout,
            "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh auth token did not answer within 3 seconds. Fix: check gh with gh auth status, or set GH_TOKEN",
        ),
        (
            GitHubAccess::Rejected { status: 401 },
            "gh-auth: missing: GitHub refused the token (HTTP 401). Fix: renew the token in GH_TOKEN or GITHUB_TOKEN, or run gh auth login",
        ),
        (
            GitHubAccess::CannotRead {
                repository: repository.clone(),
                status: 404,
            },
            "gh-auth: missing: the token cannot read acme/widget (HTTP 404). Fix: use a token with read access to acme/widget, in GH_TOKEN or through gh auth login",
        ),
        (
            GitHubAccess::Timeout {
                repository: repository.clone(),
            },
            "gh-auth: missing: GitHub did not answer within 10 seconds when doctor read acme/widget. Fix: check the network and the proxy, then run doctor again",
        ),
        (
            GitHubAccess::Unreachable {
                api: "https://api.example.test".into(),
                reason: "GitHub request failed; check access and retry.".into(),
            },
            "gh-auth: missing: the read of https://api.example.test failed: GitHub request failed; check access and retry. Fix: check the network, the proxy and GITHUB_API_URL, then run doctor again",
        ),
        (
            GitHubAccess::TokenOnly("no origin"),
            "gh-auth: ok (token found; no origin)",
        ),
    ];
    for (access, expected) in cases {
        let lines = prerequisite_checks(|_| None, |_, _| None, &access);
        assert!(lines.iter().any(|line| line == expected), "{lines:?}");
    }
}
