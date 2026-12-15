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
fn git_line_names_the_version_and_requires_git_2_39() {
    use adlc_core::doctor::git_line;
    for (version, expected) in [
        ("git version 2.39.0", "git: 2.39.0"),
        ("git version 2.47.1", "git: 2.47.1"),
        ("git version 3.0.0", "git: 3.0.0"),
        (
            "git version 2.45.2 (Apple Git-151)",
            "git: 2.45.2 (Apple Git-151)",
        ),
        ("git version 2.46.0.windows.1", "git: 2.46.0.windows.1"),
    ] {
        assert_eq!(git_line(Some(version)), expected);
    }
    let fix =
        "Fix: install git 2.39 or later and put it first on PATH, then run adlc-next doctor again";
    assert_eq!(
        git_line(Some("git version 2.38.5")),
        format!(
            "git: missing: git 2.38.5 is older than 2.39, so start and the build steps fail at git patch-id --verbatim. {fix}"
        )
    );
    assert_eq!(
        git_line(None),
        format!(
            "git: missing: doctor found no trusted git on PATH, or git --version did not answer within 5 seconds. {fix}"
        )
    );
    assert_eq!(
        git_line(Some("not a version")),
        format!("git: missing: doctor cannot read the git version from `not a version`. {fix}")
    );
}

#[test]
fn pack_tools_need_the_rust_components_and_node_24() {
    use adlc_core::doctor::{Probe, pack_tools_with};
    use std::path::Path;
    let lines = |probe: &dyn Fn(&str) -> Probe| {
        pack_tools_with(Path::new("/fixture"), |_| true, |_| true, probe).unwrap()
    };
    let line = |lines: &[String], pack: &str| {
        lines
            .iter()
            .find(|line| line.starts_with(&format!("pack-tools {pack}:")))
            .cloned()
            .unwrap()
    };
    let version = |text: &str| Probe::Version(text.into());
    let ready = lines(&|program| match program {
        "node" => version("v24.1.0"),
        _ => version("fixture 1.0.0"),
    });
    assert_eq!(line(&ready, "rust"), "pack-tools rust: ok");
    assert_eq!(line(&ready, "typescript"), "pack-tools typescript: ok");
    // A program that doctor did not run says nothing either way.
    let not_run = lines(&|_| Probe::NotRun);
    assert_eq!(line(&not_run, "rust"), "pack-tools rust: ok");
    assert_eq!(line(&not_run, "typescript"), "pack-tools typescript: ok");

    let missing = lines(&|program| match program {
        "node" => version("v22.11.0"),
        _ => Probe::Failed,
    });
    assert_eq!(
        line(&missing, "rust"),
        "pack-tools rust: missing: the rustfmt component, the clippy component. Fix: Run rustup component add rustfmt. Run rustup component add clippy."
    );
    assert_eq!(
        line(&missing, "typescript"),
        "pack-tools typescript: missing: Node 24 or newer (node on PATH is v22.11.0). Fix: Install Node 24 or newer and put it first on PATH."
    );
    // Only the component that fails is named.
    let clippy = lines(&|program| match program {
        "cargo-clippy" => Probe::Failed,
        _ => version("v24.0.0"),
    });
    assert_eq!(
        line(&clippy, "rust"),
        "pack-tools rust: missing: the clippy component. Fix: Run rustup component add clippy."
    );
}

#[test]
fn origin_line_warns_only_without_origin() {
    use adlc_core::doctor::origin_line;
    use adlc_evidence::PublicationProbe;
    assert_eq!(
        origin_line(&Ok(PublicationProbe::NoOrigin)).as_deref(),
        Some(
            "origin: warning: this clone has no remote named origin, so a run cannot publish its evidence and the pull request step refuses. Fix: git remote add origin <url of the GitHub repository>, then git fetch origin and git remote set-head origin --auto"
        )
    );
    for probe in [
        PublicationProbe::Accepted,
        PublicationProbe::NoCommit,
        PublicationProbe::SkippedSsh,
    ] {
        assert_eq!(origin_line(&Ok(probe)), None);
    }
}

#[test]
fn gh_auth_reports_the_config_folder_and_fix() {
    // The folder that gh reads under XDG_CONFIG_HOME, in this platform's spelling.
    let xdg_gh = std::path::Path::new("/isolated").join("gh");
    let xdg_line = format!(
        "gh-auth: missing: no GH_TOKEN or GITHUB_TOKEN is set, and gh gave no token for github.com (gh auth token failed; check gh authentication); gh reads its login from $XDG_CONFIG_HOME/gh ({}) and is not signed in there. Fix: gh auth login, or set GH_CONFIG_DIR to the folder that holds your gh login (often ~/.config/gh) in the shell or app that starts OpenCode",
        xdg_gh.display()
    );
    let cases = [
        (Some("/isolated"), None, xdg_line.as_str()),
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

#[test]
fn signing_note_names_the_key_and_what_doctor_can_tell() {
    use adlc_core::doctor::{SIGNING_KEY_NOTE, signing_key_note};
    use std::path::{Path, PathBuf};
    // Synthetic public key text, built at run time.
    let body = ["AAAA", "fixture", "body"].join("");
    let plain = format!("ssh-ed25519 {body} fixture");
    let security = format!("{}-ssh-ed25519@openssh.com {body} fixture", "sk");
    let private = ["-----BEGIN", "FIXTURE", "KEY-----"].join(" ");
    // Compare paths, not text: on Windows, `~/` joins the home folder with `\`.
    let files = |path: &Path| -> Option<String> {
        [
            ("/home/fixture/.ssh/plain.pub", &plain),
            ("/keys/security.pub", &security),
            ("/keys/private", &private),
            ("/keys/private.pub", &plain),
        ]
        .into_iter()
        .find(|(file, _)| path == Path::new(file))
        .map(|(_, text)| text.clone())
    };
    let home = PathBuf::from("/home/fixture");
    let note = |key: Option<&str>, format: Option<&str>| {
        let line = signing_key_note(key, format, Some(&home), files);
        assert!(line.starts_with(SIGNING_KEY_NOTE), "{line}");
        assert!(line.ends_with(" See docs/signing-keys.md."), "{line}");
        assert!(!line.contains(&body), "{line}");
        line
    };
    let unknown = "doctor cannot tell whether it needs a touch or a passphrase for each signature";

    assert!(note(None, None).contains("Git has no signing key."));
    assert!(note(Some("  "), Some("ssh")).contains("Git has no signing key."));

    let line = note(Some("~/.ssh/plain.pub"), Some("ssh"));
    assert!(
        line.contains(&format!(
            "Git signs with ~/.ssh/plain.pub (ssh-ed25519); {unknown}."
        )),
        "{line}"
    );

    let line = note(Some("/keys/private"), Some("ssh"));
    assert!(
        line.contains(&format!(
            "Git signs with /keys/private (ssh-ed25519); {unknown}."
        )),
        "{line}"
    );

    let line = note(Some("/keys/security.pub"), Some("ssh"));
    assert!(line.contains("It is a security key: it needs a touch for each signature, unless it was made with no-touch-required."), "{line}");
    assert!(!line.contains(unknown), "{line}");

    let line = note(Some(&format!("key::{plain}")), Some("ssh"));
    assert!(
        line.contains(&format!(
            "Git signs with a literal key (ssh-ed25519); {unknown}."
        )),
        "{line}"
    );

    let line = note(Some("/keys/missing.pub"), Some("ssh"));
    assert!(
        line.contains("(ssh; doctor cannot read the public key)"),
        "{line}"
    );

    let line = note(Some("0FIXTURE"), None);
    assert!(
        line.contains(&format!("Git signs with openpgp key 0FIXTURE; {unknown}.")),
        "{line}"
    );
}

#[test]
fn signing_email_warns_when_the_email_cannot_sign_owner_approvals() {
    use adlc_core::doctor::signing_email_line;
    let git = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;
    let warning = |config, email| signing_email_line(Some(config), email, false);
    assert_eq!(warning(git, Some("dev@example.org")), None);
    assert_eq!(warning(git, Some("dev@EXAMPLE.org")), None);
    for email in [
        Some("123+dev@users.noreply.github.com"),
        Some("dev@other.test"),
        Some(""),
        None,
    ] {
        let line = warning(git, email).expect("a mismatch warns");
        assert!(line.starts_with("git-signing: warning: "), "{line}");
        assert!(
            line.contains("Fix: git config user.email <name>@example.org"),
            "{line}"
        );
    }
    let line = warning(git, Some("dev@other.test")).unwrap();
    assert!(
        line.contains("dev@other.test") && line.contains("example.org"),
        "{line}"
    );
    assert!(warning(git, None).unwrap().contains("is not set"));
    // No line when signing is off, no domain is set, or the config cannot be read.
    for config in [
        r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"}}"#,
        r#"{"signing":{"mode":"git"}}"#,
        "{}",
        "not json",
    ] {
        assert_eq!(warning(config, Some("dev@other.test")), None, "{config}");
    }
    assert_eq!(
        signing_email_line(None, Some("dev@other.test"), false),
        None
    );
}

#[test]
fn signing_email_line_in_a_cloud_session_says_prompt_approvals_are_evidence_only() {
    use adlc_core::doctor::signing_email_line;
    let git = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;
    let note = |config, email| signing_email_line(Some(config), email, true);
    assert_eq!(note(git, Some("dev@example.org")), None);
    assert_eq!(
        note(git, Some("agent@container.test")).as_deref(),
        Some(
            "git-signing: note: git user.email agent@container.test is not in signing.emailDomain example.org. In a cloud session, the gate records plan approvals through the prompt as evidence-only. For a certified approval, sign it from your own clone, with a key that humanGates.grantKeys lists: on the core's remote-decision page in an OpenCode chat there, or with adlc-next approve --remote <run branch> --run <id>. That approval also delegates the run's signer key, which lets the key certify the run's statements. For an express or policy plan approval, delegate it right after the run starts: on the same page with action delegate, or with adlc-next delegate --remote --run <id>"
        )
    );
    // A repository that turns delegated run signers off names no delegation.
    let off = r#"{"signing":{"mode":"git","emailDomain":"example.org","delegatedSigners":"off"}}"#;
    let line = note(off, Some("agent@container.test")).expect("a note");
    assert!(
        line.ends_with("This repository sets signing.delegatedSigners to off, so the run's other statements stay evidence-only"),
        "{line}"
    );
    let unset = note(git, None).expect("an unset email notes");
    assert!(
        unset.starts_with("git-signing: note: git user.email is not set. "),
        "{unset}"
    );
    // The local fix does not help in a cloud session, and the warning stays outside one.
    assert!(!unset.contains("Fix: git config user.email"), "{unset}");
    assert_eq!(
        signing_email_line(Some(git), Some("dev@other.test"), false).as_deref(),
        Some(
            "git-signing: warning: git user.email dev@other.test is not in signing.emailDomain example.org, so the gate refuses your approvals of owner gates. Fix: git config user.email <name>@example.org, with an email that is verified on your GitHub account"
        )
    );
    for config in [
        r#"{"signing":{"mode":"unsigned","emailDomain":"example.org"}}"#,
        r#"{"signing":{"mode":"git"}}"#,
    ] {
        assert_eq!(note(config, Some("dev@other.test")), None, "{config}");
    }
}

#[test]
fn gh_auth_warns_when_github_says_the_token_cannot_push() {
    use adlc_core::doctor::push_denied;
    let access = GitHubAccess::ReadsWithoutPush("acme/widget".into());
    let lines = prerequisite_checks(|_| None, |_, _| None, &access);
    let line = lines
        .iter()
        .find(|line| line.starts_with("gh-auth:"))
        .unwrap();
    assert_eq!(
        line,
        "gh-auth: warning: the token reads acme/widget, but GitHub says it cannot push to it, so a run cannot push its branch or open its pull request. Fix: use a token with write access to acme/widget, in GH_TOKEN or through gh auth login"
    );
    let answer = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    assert!(push_denied(&answer(
        r#"{"permissions":{"pull":true,"push":false}}"#
    )));
    // A token that can push, or an answer without the field, keeps the ok line.
    for text in [
        r#"{"permissions":{"pull":true,"push":true}}"#,
        r#"{"permissions":{"pull":true}}"#,
        r#"{"full_name":"acme/widget"}"#,
    ] {
        assert!(!push_denied(&answer(text)), "{text}");
    }
}

#[test]
fn signing_problems_name_a_missing_key_file_and_a_clone_signing_program() {
    use adlc_core::doctor::{signing_problems, with_signing_problems};
    use std::path::{Path, PathBuf};
    let home = PathBuf::from("/home/fixture");
    let exists = |path: &Path| path == Path::new("/home/fixture/.ssh/present");
    let problems = |key: &str, format: Option<&str>| {
        signing_problems(Some(key), format, Some(&home), exists, None)
    };
    assert_eq!(
        problems("~/.ssh/gone", Some("ssh")),
        [
            "git-signing: missing: user.signingkey names the file ~/.ssh/gone, which does not exist, so git cannot sign. Fix: git config user.signingkey <path of your SSH key file>, or create the key with ssh-keygen"
        ]
    );
    assert!(problems("/keys/gone", Some("ssh"))[0].contains("/keys/gone"));
    // An existing file, a literal key or an openpgp key id names no missing file.
    let literal = format!("key::ssh-ed25519 {}", ["AAAA", "fixture"].join(""));
    for (key, format) in [
        ("~/.ssh/present", Some("ssh")),
        (literal.as_str(), Some("ssh")),
        ("0FIXTURE", None),
        ("0FIXTURE", Some("openpgp")),
    ] {
        assert!(problems(key, format).is_empty(), "{key}");
    }

    let refusal = adlc_evidence::Error {
        message: "Cannot sign the evidence: this clone's git config sets gpg.ssh.program to a program path.".into(),
        next: "Move gpg.ssh.program to your global git config, then retry.".into(),
    };
    let lines = signing_problems(
        Some("~/.ssh/present"),
        Some("ssh"),
        Some(&home),
        exists,
        Some(&refusal),
    );
    assert_eq!(
        lines,
        [
            "git-signing: missing: Cannot sign the evidence: this clone's git config sets gpg.ssh.program to a program path. Fix: Move gpg.ssh.program to your global git config, then retry."
        ]
    );

    // A problem takes the place of the ok line, so doctor never says ok for it.
    let lines = prerequisite_checks(
        |_| None,
        |program, args| match (program, args.last().copied()) {
            ("git", Some("user.signingkey")) => Some("~/.ssh/gone".into()),
            ("git", Some("gpg.format")) => Some("ssh".into()),
            _ => None,
        },
        &GitHubAccess::NoGh,
    );
    assert_eq!(lines[0], "git-signing: ok");
    let merged = with_signing_problems(lines.clone(), problems("~/.ssh/gone", Some("ssh")));
    assert!(merged[0].starts_with("git-signing: missing: user.signingkey names the file"));
    assert!(!merged.iter().any(|line| line == "git-signing: ok"));
    assert_eq!(merged.len(), lines.len());
    // Without a problem, the lines stay as they are.
    assert_eq!(with_signing_problems(lines.clone(), Vec::new()), lines);
    // With no key, the missing line stays and the problem follows it.
    let none = prerequisite_checks(|_| None, |_, _| None, &GitHubAccess::NoGh);
    let merged = with_signing_problems(none.clone(), vec!["git-signing: missing: extra".into()]);
    assert_eq!(merged[0], none[0]);
    assert_eq!(merged[1], "git-signing: missing: extra");
}

#[test]
fn doctor_names_the_missing_judge_only_in_a_cloud_session() {
    let judge_line = |vars: &[(&str, &str)]| {
        let vars: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        prerequisite_checks(
            move |name| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()),
            |_, _| None,
            &GitHubAccess::NoGh,
        )
        .into_iter()
        .filter(|line| line.starts_with("judge:"))
        .collect::<Vec<_>>()
    };
    let cloud = [("CLAUDECODE", "1"), ("CLAUDE_CODE_REMOTE", "true")];
    let lines = judge_line(&cloud);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert!(
        line.starts_with("judge: missing: no signal judge in this cloud session"),
        "{line}"
    );
    for text in [
        "AI_GATEWAY_API_KEY is not set",
        "ADLC_JUDGE_URL with ADLC_JUDGE_API_KEY is not set",
        "without a judgment",
        "Fix: add AI_GATEWAY_API_KEY to the cloud environment",
    ] {
        assert!(line.contains(text), "{text}: {line}");
    }
    // The line follows the gateway line.
    let all = prerequisite_checks(
        |name| {
            cloud
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        },
        |_, _| None,
        &GitHubAccess::NoGh,
    );
    let gateway = all.iter().position(|l| l.starts_with("gateway:")).unwrap();
    assert!(all[gateway + 1].starts_with("judge: missing:"), "{all:?}");

    let key = ["synthetic", "value"].join("-");
    let with_gateway = [cloud[0], cloud[1], ("AI_GATEWAY_API_KEY", key.as_str())];
    assert!(judge_line(&with_gateway).is_empty());
    let with_endpoint = [
        cloud[0],
        cloud[1],
        ("ADLC_JUDGE_URL", "https://judge.example.test/v1"),
        ("ADLC_JUDGE_API_KEY", key.as_str()),
    ];
    assert!(judge_line(&with_endpoint).is_empty());
    // A URL without its key is not a judge.
    let url_only = [
        cloud[0],
        cloud[1],
        ("ADLC_JUDGE_URL", "https://judge.example.test/v1"),
    ];
    assert_eq!(judge_line(&url_only).len(), 1);
    // Outside a cloud session, the gateway line is enough.
    assert!(judge_line(&[("CLAUDECODE", "1")]).is_empty());
    assert!(judge_line(&[]).is_empty());
}

#[test]
fn node_line_names_the_version_found_and_the_version_needed() {
    use adlc_core::node_version::{Found, line};
    let version = |text: &str| Found::Version(text.into());
    assert_eq!(
        line(24, &version("v24.1.0")),
        "node: ok (node on PATH is v24.1.0; the tests need Node 24 or newer (engines.node in package.json))"
    );
    assert_eq!(
        line(24, &version("v22.11.0")),
        "node: warning: node on PATH is v22.11.0, and the tests need Node 24 or newer (engines.node in package.json). Tests that run node can fail for that reason. Fix: install Node 24 or newer and put it first on PATH, then run adlc-next doctor again"
    );
    assert_eq!(
        line(24, &Found::Absent),
        "node: missing: PATH holds no node, and the tests need Node 24 or newer (engines.node in package.json). Fix: install Node 24 or newer and put it first on PATH, then run adlc-next doctor again"
    );
    assert!(
        line(24, &version("node")).starts_with("node: warning: node --version printed \"node\"")
    );
    assert!(line(24, &Found::NoAnswer).starts_with("node: missing: node on PATH did not answer"));
    assert!(line(24, &Found::NotRun).starts_with("node: warning: doctor cannot tell"));
}

#[test]
fn base_test_run_names_a_too_old_node_before_it_starts_and_points_to_a_newer_one() {
    use adlc_core::node_version::{Found, base_tests_line};
    use std::path::PathBuf;
    let old = Found::Version("v22.11.0".into());
    let newer = vec![
        (PathBuf::from("/opt/node24/bin/node"), "v24.2.0".to_string()),
        (PathBuf::from("/usr/local/bin/node"), "v24.0.0".to_string()),
    ];
    assert_eq!(
        base_tests_line(24, &old, &newer).unwrap(),
        "base-tests: warning: node on PATH is v22.11.0, and the tests need Node 24 or newer (engines.node in package.json). Adapter tests and other tests that run node can fail for that reason and not for the code. A newer Node is at /opt/node24/bin/node (v24.2.0). Doctor also found /usr/local/bin/node (v24.0.0). Fix: put /opt/node24/bin first on PATH, then run adlc-next doctor --run-base-tests again"
    );
    assert_eq!(
        base_tests_line(24, &old, &[]).unwrap(),
        "base-tests: warning: node on PATH is v22.11.0, and the tests need Node 24 or newer (engines.node in package.json). Adapter tests and other tests that run node can fail for that reason and not for the code. Doctor found no newer Node in the usual install folders. Fix: install Node 24 or newer and put it first on PATH, then run adlc-next doctor --run-base-tests again"
    );
    // A new enough Node, or none at all, adds no line: tests that need node then skip or run.
    assert_eq!(
        base_tests_line(24, &Found::Version("v24.0.0".into()), &newer),
        None
    );
    assert_eq!(base_tests_line(24, &Found::Absent, &newer), None);
    assert_eq!(base_tests_line(24, &Found::NotRun, &newer), None);
}

/// Doctor reads the minimum and the version with the rule of the tests that run `node`.
#[test]
fn node_check_uses_the_rule_of_the_tests() {
    use adlc_conformance::test_env::{NODE_MINIMUM_MAJOR, node_version_problem};
    use adlc_core::node_version::{minimum_major, new_enough};
    let root = adlc_conformance::vectors::repo_root();
    let package = std::fs::read_to_string(root.join("package.json")).unwrap();
    assert_eq!(minimum_major(&package), Some(NODE_MINIMUM_MAJOR));
    for version in [
        "v24.0.0",
        "v24.11.1\n",
        "v25.2.0",
        "v100.0.0",
        "v23.9.1",
        "v22.11.0",
        "v0.12.0",
        "",
        "node",
        "vX.1.0",
        "24abc",
        "24.1.0",
    ] {
        assert_eq!(
            new_enough(version, NODE_MINIMUM_MAJOR),
            node_version_problem("a node test", version).is_none(),
            "{version:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn newer_node_installs_are_found_in_install_folders_and_probed() {
    use adlc_core::node_version::{candidates, newer_installs};
    use std::os::unix::fs::PermissionsExt;
    let dir = adlc_conformance::fixture::Scratch::temp("doctor-node-installs");
    for (folder, version) in [("node22", "v22.11.0"), ("node24", "v24.2.0")] {
        let bin = dir.join(folder).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("node"), format!("#!/bin/sh\necho {version}\n")).unwrap();
        std::fs::set_permissions(bin.join("node"), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let on_path = dir.join("node22/bin/node");
    let found = newer_installs(
        candidates(&[dir.join("*/bin/node")]),
        Some(&on_path),
        24,
        |path| {
            // The fake installs are shell scripts.
            let output = std::process::Command::new("sh")
                .arg(path)
                .arg("--version")
                .output()
                .ok()?;
            Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
        },
    );
    assert_eq!(
        found,
        vec![(dir.join("node24/bin/node"), "v24.2.0".to_string())]
    );
}

#[test]
fn an_unreadable_engines_node_gives_a_warning_that_names_it() {
    use adlc_core::node_version::{Requirement, requirement, unreadable_line};
    let Some(Requirement::Unreadable(raw)) = requirement(r#"{"engines":{"node":"latest"}}"#) else {
        panic!("latest has no lower bound");
    };
    assert_eq!(
        unreadable_line(&raw),
        "node: warning: doctor cannot read a minimum Node version from engines.node \"latest\" in package.json, so it cannot check the node on PATH. Fix: set engines.node to a range with a lower bound, such as >=24, then run adlc-next doctor again"
    );
}

#[test]
fn serve_orphans_names_serve_processes_whose_parent_is_gone() {
    use adlc_core::serve_orphans::{Process, line, orphans, parse_ps};
    let process = |pid: u32, ppid: u32, command: &str| Process {
        pid,
        ppid,
        args: command.split(' ').map(str::to_owned).collect(),
    };
    let harness = process(500, 1, "opencode");
    for (name, table, expected) in [
        ("no serve process", vec![harness.clone()], vec![]),
        (
            "serve under a live harness",
            vec![harness.clone(), process(501, 500, "adlc-next serve")],
            vec![],
        ),
        (
            "serve adopted by process 1",
            vec![
                harness.clone(),
                process(502, 1, "/usr/local/bin/adlc-next serve"),
            ],
            vec![502],
        ),
        (
            "serve whose parent id names no process",
            vec![process(503, 777, "adlc-next.exe serve")],
            vec![503],
        ),
        (
            "other verbs and programs",
            vec![
                process(504, 1, "adlc-next doctor"),
                process(505, 1, "adlc-next serve-x"),
                process(506, 1, "npm run serve"),
                process(507, 1, "adlc-next"),
            ],
            vec![],
        ),
        (
            "process 1 itself",
            vec![process(1, 0, "adlc-next serve")],
            vec![],
        ),
    ] {
        assert_eq!(orphans(&table), expected, "{name}");
    }

    let table = parse_ps(
        "  1     0 /sbin/launchd\n 42     1 /opt/bin/adlc-next serve\n 9 1 adlc-next serve\nbad row\n",
    );
    assert_eq!(orphans(&table), vec![9, 42]);
    assert_eq!(
        line(Ok(&table)),
        "serve-orphans: warning: 2 adlc-next serve processes have no parent process, so no harness uses them: 9, 42. They hold memory and CPU and can slow the hooks. Fix: kill 9 42"
    );
    assert!(
        line(Ok(&table[..2])).contains(": 42. ") && line(Ok(&table[..2])).contains("process has")
    );
    assert_eq!(
        line(Ok(&[harness])),
        "serve-orphans: none (no adlc-next serve process whose parent process is gone)"
    );
    assert!(line(Err("no answer within 5 seconds")).starts_with("serve-orphans: unknown: "));

    // The real list holds this test process with its real parent.
    #[cfg(unix)]
    {
        let processes = adlc_core::serve_orphans::list().unwrap();
        let me = processes
            .iter()
            .find(|process| process.pid == std::process::id())
            .expect("the list holds this process");
        assert_eq!(me.ppid, std::os::unix::process::parent_id());
        assert!(!me.args.is_empty());
    }
}
