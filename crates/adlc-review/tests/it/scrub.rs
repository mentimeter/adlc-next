use crate::support;
use adlc_review::packet::Packet;
use support::{RUN, Repo};
#[test]
fn scrubbed_packet_is_repeatable_and_token_free() {
    let repo = Repo::default();
    let token = ["gh", "p_", &"a".repeat(36)].concat();
    let bearer = ["synthetic", "bearer", "value"].join("-");
    repo.write(
        "src/a.rs",
        &format!("{token}\nAuthorization: Bearer {bearer}\npassword = '{token}'\n"),
    );
    let first = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1)
        .unwrap()
        .render()
        .unwrap();
    let second = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1)
        .unwrap()
        .render()
        .unwrap();
    assert_eq!(first, second);
    assert!(!first.contains(&token));
    assert!(!first.contains(&bearer));
    assert!(first.contains("<redacted:"));
}

#[test]
fn private_keys_bearers_and_secret_assignments_are_scrubbed_without_hashes() {
    let private_key = [
        "-----BEGIN ",
        "PRIVATE KEY-----\n",
        "synthetic private body\n",
        "-----END ",
        "PRIVATE KEY-----",
    ]
    .concat();
    let public_key = [
        "-----BEGIN ",
        "PUBLIC KEY-----\npublic\n-----END ",
        "PUBLIC KEY-----\n",
    ]
    .concat();
    let bearer = ["synthetic", "bearer", "value"].join("-");
    let password = ["synthetic", "password", "value"].join("-");
    let input = format!(
        "{public_key}{private_key}\nAuthorization: bEaReR {bearer}\n{{\"api_key\":\"{password}\"}}\nPASSWORD='{password}'\n"
    );
    let scrubbed = adlc_review::scrub::scrub(&input);
    assert_eq!(scrubbed, adlc_review::scrub::scrub(&input));
    assert!(!scrubbed.contains("synthetic private body"));
    assert!(!scrubbed.contains(&bearer));
    assert!(!scrubbed.contains(&password));
    assert!(scrubbed.contains("<redacted:private-key>"));
    assert!(scrubbed.contains("<redacted:bearer>"));
    assert!(scrubbed.contains("<redacted:assignment>"));
    assert!(!scrubbed.contains("sha256"));
}

#[test]
fn gateway_key_value_is_scrubbed_without_mutating_the_test_process_environment() {
    const CHILD: &str = "ADLC_REVIEW_SCRUB_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let value = std::env::var(adlc_models::ApiKey::ENV).unwrap();
        assert_eq!(
            adlc_review::scrub::scrub(&format!("echo {value} <redacted>")),
            "echo <redacted:gateway-key> <redacted>"
        );
        return;
    }
    let value = ["synthetic", "gateway", "value"].join("-");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "scrub::gateway_key_value_is_scrubbed_without_mutating_the_test_process_environment",
        ])
        .env(CHILD, "1")
        .env(adlc_models::ApiKey::ENV, value)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[test]
fn ordinary_code_and_distinct_paths_survive_scrubbing() {
    for input in [
        "task-a",
        "EURASIA_CODE",
        "if password == stored_hash {",
        "if password != stored_hash {",
        "password => action",
        "let tokens: Vec<Token> = x;",
        "src/task-a.rs",
        "src/task-b.rs",
        "literal <redacted>\n",
    ] {
        assert_eq!(adlc_review::scrub::scrub(input), input);
    }
    let repo = Repo::default();
    repo.write("src/task-a.rs", "task-a\n");
    repo.write("src/task-b.rs", "task-b\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    assert_eq!(
        packet
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["src/task-a.rs", "src/task-b.rs"]
    );
    assert!(packet.guides.contains_key("REVIEW.md"));
    let token = ["gh", "p_", &"a".repeat(36)].concat();
    for prefix in ["x", "_", "-"] {
        let embedded = format!("{prefix}{token}");
        assert_eq!(adlc_review::scrub::scrub(&embedded), embedded);
    }
    assert_eq!(adlc_review::scrub::scrub(&token), "<redacted:token>");
    let short = ["gh", "p_", &"a".repeat(15)].concat();
    assert_eq!(adlc_review::scrub::scrub(&short), short);
    let minimum = ["gh", "p_", &"a".repeat(16)].concat();
    assert_eq!(adlc_review::scrub::scrub(&minimum), "<redacted:token>");
}

#[test]
fn secret_shaped_paths_are_refused_instead_of_renamed() {
    let repo = Repo::default();
    let component = ["gh", "p_", &"a".repeat(36)].concat();
    repo.write(&format!("src/{component}/a.rs"), "changed\n");
    let error = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap_err();
    assert!(error.contains("Rename"), "{error}");
    assert!(
        !error.contains(&component),
        "do not echo the secret in the error"
    );
}

#[test]
fn multiline_identity_preserves_lf_and_crlf_bytes() {
    for input in [
        "a\nb\nc",
        "a\nb\nc\n",
        "a\r\nb\r\nc",
        "a\r\nb\r\nc\r\n",
        "a\n\r\nb\n\nc\r\n",
    ] {
        assert_eq!(
            adlc_review::scrub::scrub(input).as_bytes(),
            input.as_bytes()
        );
    }
}

#[test]
fn secret_lines_and_unterminated_quotes_preserve_every_line_ending() {
    let value = ["synthetic", "private", "value"].join("-");
    for ending in ["\n", "\r\n"] {
        for (before, after) in [
            (
                format!("password=\"{value}\""),
                "password=\"<redacted:assignment>\"",
            ),
            (
                format!("password=\"{value}"),
                "password=\"<redacted:assignment>",
            ),
            (
                format!("password='{value}"),
                "password='<redacted:assignment>",
            ),
        ] {
            let input = format!("first{ending}{ending}{before}{ending}third{ending}last{ending}");
            let expected = format!("first{ending}{ending}{after}{ending}third{ending}last{ending}");
            assert_eq!(
                adlc_review::scrub::scrub(&input).as_bytes(),
                expected.as_bytes()
            );
        }
    }
}

#[test]
fn packet_diff_line_count_is_unchanged_by_scrubbing() {
    let repo = Repo::default();
    let value = ["synthetic", "private", "value"].join("-");
    repo.write("src/a.rs", &format!("first\npassword=\"{value}\"\nlast\n"));
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let original =
        adlc_review::snapshot::unified_diff(&repo.top, &packet.from, &packet.to).unwrap();
    assert_eq!(packet.files.len(), 1);
    let scrubbed = &packet.files[0].diff;
    assert_eq!(scrubbed.lines().count(), original.lines().count());
    assert_eq!(scrubbed, &original.replace(&value, "<redacted:assignment>"));
}

#[test]
fn unquoted_yaml_headers_and_diff_assignments_redact_but_types_survive() {
    let value = ["synthetic", "private", "value"].join("-");
    for key in ["password", "  api_key", "X-Api-Key", "+password"] {
        let input = format!("{key}: {value}\n");
        assert_eq!(
            adlc_review::scrub::scrub(&input),
            format!("{key}: <redacted:assignment>\n")
        );
    }
    for input in [
        "let tokens: Vec<Token> = x;",
        "fn f(password: &str)",
        "let tokens: Token = x;",
        "let password: &Secret = x;",
        "token: string;",
        "password: bool,",
        "token: Option<String>",
        "password: number |",
        "api_key: u128)",
    ] {
        assert_eq!(adlc_review::scrub::scrub(input), input);
    }
    // Primitive-looking prefixes are not types unless the next byte is a type delimiter.
    for value in ["string-secret", "u8/path", "boolean_value", "Vec.value"] {
        assert_eq!(
            adlc_review::scrub::scrub(&format!("password: {value}")),
            "password: <redacted:assignment>"
        );
    }
    assert_eq!(
        adlc_review::scrub::scrub("\"password\": string"),
        "\"password\": <redacted:assignment>"
    );
}

#[test]
fn escaped_and_percent_encoded_boundaries_do_not_hide_tokens() {
    for prefix in [["gh", "p_"], ["xox", "b-"]] {
        let token = [prefix.concat(), "a".repeat(36)].concat();
        for boundary in [
            r"\n", r"\t", r"\r", r#"\""#, r"\\", "%3D", "%22", "%20", "%3d",
        ] {
            let input = format!(r#"{{"text":"before{boundary}{token}"}}"#);
            let scrubbed = adlc_review::scrub::scrub(&input);
            assert!(!scrubbed.contains(&token));
            assert_eq!(scrubbed, input.replace(&token, "<redacted:token>"));
        }
        for non_boundary in ["x", "_", "-", "%3G"] {
            let input = format!("{non_boundary}{token}");
            assert_eq!(adlc_review::scrub::scrub(&input), input);
        }
    }
    for input in ["task-a", "EURASIA_CODE"] {
        assert_eq!(adlc_review::scrub::scrub(input), input);
    }
}

#[test]
fn every_formerly_review_only_form_is_scrubbed_by_the_shared_rules() {
    let payload = ["Synthetic", "Value", "0123456789", "abcdef"].concat();
    for prefix in [
        ["gh", "p_"],
        ["github", "_pat_"],
        ["gh", "o_"],
        ["gh", "u_"],
        ["gh", "s_"],
        ["gh", "r_"],
        ["s", "k-"],
        ["xox", "b-"],
        ["xox", "p-"],
        ["xox", "a-"],
        ["xox", "r-"],
        ["xox", "s-"],
        ["AK", "IA"],
        ["AS", "IA"],
        ["AI", "za"],
        ["np", "m_"],
        ["gl", "pat-"],
    ] {
        // Review tokens took `_`, `-` and `.` inside the payload.
        let token = [prefix.concat(), payload.clone(), "-x.y_z".into()].concat();
        let input = format!("value {token} after");
        let scrubbed = adlc_review::scrub::scrub(&input);
        assert_eq!(scrubbed, "value <redacted:token> after", "{token}");
        assert_eq!(adlc_review::scrub::scrub(&scrubbed), scrubbed);
    }
    let value = ["synthetic", "private", "value"].join("-");
    for key in [
        "secret",
        "token",
        "password",
        "passwd",
        "api_key",
        "apikey",
        "private_key",
        "credential",
        "credentials",
        "X-Api-Key",
        "CLIENT_SECRET",
    ] {
        for separator in ["=", ": ", " = "] {
            let input = format!("{key}{separator}{value}\n");
            assert_eq!(
                adlc_review::scrub::scrub(&input),
                format!("{key}{separator}<redacted:assignment>\n"),
            );
        }
    }
    for label in [
        "PRIVATE KEY",
        "RSA PRIVATE KEY",
        "OPENSSH PRIVATE KEY",
        "ENCRYPTED PRIVATE KEY",
        "PGP PRIVATE KEY BLOCK",
    ] {
        let block = [
            "-----BEGIN ",
            label,
            "-----\nsynthetic body\n-----END ",
            label,
            "-----",
        ]
        .concat();
        assert_eq!(
            adlc_review::scrub::scrub(&format!("a\n{block}\nb")),
            "a\n<redacted:private-key>\nb"
        );
    }
    let bearer = ["synthetic", "bearer", "value"].join("-");
    assert_eq!(
        adlc_review::scrub::scrub(&format!("curl -H 'Bearer {bearer}'")),
        "curl -H 'Bearer <redacted:bearer>'"
    );
}

#[test]
fn every_credential_value_in_the_environment_is_scrubbed() {
    const CHILD: &str = "ADLC_REVIEW_SCRUB_KNOWN_CHILD";
    let names = [
        ("AI_GATEWAY_API_KEY", "gateway-key"),
        ("ADLC_JUDGE_API_KEY", "gateway-key"),
        ("GITHUB_TOKEN", "github-token"),
        ("GH_TOKEN", "github-token"),
    ];
    if std::env::var_os(CHILD).is_some() {
        for (name, label) in names {
            let value = std::env::var(name).unwrap();
            assert_eq!(
                adlc_review::scrub::scrub(&format!("echo {value}")),
                format!("echo <redacted:{label}>")
            );
            // A value read with outer whitespace also scrubs in trimmed form.
            assert_eq!(
                adlc_review::scrub::scrub(&format!("echo {}", value.trim())),
                format!("echo <redacted:{label}>")
            );
        }
        return;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "scrub::every_credential_value_in_the_environment_is_scrubbed",
        ])
        .env(CHILD, "1");
    for (index, (name, _)) in names.into_iter().enumerate() {
        let value = ["synthetic", "known", &index.to_string(), "value"].join("-");
        let value = if index == 0 {
            format!(" {value} ")
        } else {
            value
        };
        command.env(name, value);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

/// Review markers name a kind. Compare them with the evidence form.
fn plain_markers(text: &str) -> String {
    let mut output = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<redacted:") {
        output.push_str(&rest[..start]);
        let tail = &rest[start + "<redacted:".len()..];
        let kind = tail
            .bytes()
            .take_while(|b| b.is_ascii_lowercase() || *b == b'-')
            .count();
        assert_eq!(tail.as_bytes().get(kind), Some(&b'>'), "{text}");
        output.push_str("[redacted]");
        rest = &tail[kind + 1..];
    }
    output.push_str(rest);
    output
}

#[test]
fn evidence_scrub_vectors_give_the_same_result_in_review_packets() {
    let mut checked = 0;
    for line in include_str!("../../../../conformance/vectors/evidence/scrub.jsonl").lines() {
        let vector: serde_json::Value = serde_json::from_str(line).unwrap();
        // Known values come from the environment in review; the evidence tests run those.
        if vector.get("known").is_some() {
            continue;
        }
        let join = |field: &str| {
            vector[field]
                .as_array()
                .unwrap()
                .iter()
                .map(|piece| piece.as_str().unwrap())
                .collect::<String>()
        };
        let scrubbed = adlc_review::scrub::scrub(&join("input"));
        assert_eq!(plain_markers(&scrubbed), join("output"), "{}", vector["id"]);
        assert_eq!(adlc_review::scrub::scrub(&scrubbed), scrubbed);
        checked += 1;
    }
    assert!(checked >= 40, "{checked}");
}

#[test]
fn payment_provider_keys_are_scrubbed_but_ordinary_code_stays() {
    let payload = ["Synthetic", "Value", "0123456789", "abcdef"].concat();
    for prefix in [
        ["sk", "_live_"],
        ["sk", "_test_"],
        ["rk", "_live_"],
        ["rk", "_test_"],
    ] {
        let token = [prefix.concat(), payload.clone()].concat();
        let input = format!("let key = {token}; // {token}.");
        let scrubbed = adlc_review::scrub::scrub(&input);
        assert_eq!(
            scrubbed, "let key = <redacted:token>; // <redacted:token>.",
            "{token}"
        );
        assert_eq!(adlc_review::scrub::scrub(&scrubbed), scrubbed);
        // A prefix inside a longer word is code.
        for before in ["x", "_", "-", "ri"] {
            let embedded = format!("{before}{token}");
            assert_eq!(adlc_review::scrub::scrub(&embedded), embedded);
        }
        // A short name that starts like a key is code.
        let short = [prefix.concat(), "a".repeat(15)].concat();
        assert_eq!(adlc_review::scrub::scrub(&short), short);
    }
    for input in [
        "let sk_live_mode = true;",
        "fn rk_test_setup() {}",
        "risk_live_total += 1;",
        "disk_test_runner",
        "mask_live_",
    ] {
        assert_eq!(adlc_review::scrub::scrub(input), input);
    }
}

/// Builds the fixture packet named by the environment and writes its rendered
/// bytes and manifest. The child processes of the two-process test run this.
fn write_packet_from_env(out: &str) {
    let top = std::env::var("ADLC_REVIEW_PACKET_TOP").unwrap();
    let base = std::env::var("ADLC_REVIEW_PACKET_BASE").unwrap();
    let packet = Packet::build(std::path::Path::new(&top), &base, &base, RUN, 1).unwrap();
    let manifest = packet.manifest().unwrap();
    let rendered = packet.render().unwrap();
    std::fs::write(out, format!("{manifest}\n{rendered}")).unwrap();
}

#[test]
fn packet_bytes_are_the_same_in_two_processes_with_different_environments() {
    const TEST: &str =
        "scrub::packet_bytes_are_the_same_in_two_processes_with_different_environments";
    const OUT: &str = "ADLC_REVIEW_PACKET_OUT";
    if let Ok(out) = std::env::var(OUT) {
        write_packet_from_env(&out);
        return;
    }
    let repo = Repo::default();
    let stripe = [["sk", "_live_"].concat(), "a".repeat(24)].concat();
    let jwt = [
        "ey",
        "JhbGciOiJIUzI1NiJ9",
        ".",
        "ey",
        "JzdWIiOiJzeW50aGV0aWMifQ",
        ".",
        "c3ludGhldGlj",
    ]
    .concat();
    let gateway = ["synthetic", "gateway", "value", "for", "packets"].join("-");
    repo.write(
        "src/a.rs",
        &format!("let key = \"{stripe}\";\nlet jwt = {jwt};\nlet gateway = {gateway};\n"),
    );
    let credentials = [
        "AI_GATEWAY_API_KEY",
        "ADLC_JUDGE_API_KEY",
        "GITHUB_TOKEN",
        "GH_TOKEN",
    ];
    let run = |name: &str, env: &[(&str, &str)]| {
        let out = repo.dir.join(format!("packet-{name}"));
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", TEST])
            .env(OUT, &out)
            .env("ADLC_REVIEW_PACKET_TOP", &repo.top)
            .env("ADLC_REVIEW_PACKET_BASE", &repo.base);
        for name in credentials {
            command.env_remove(name);
        }
        command.envs(env.iter().copied());
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        let bytes = std::fs::read_to_string(out).unwrap();
        let (manifest, rendered) = bytes.split_once('\n').unwrap();
        let manifest: serde_json::Value = serde_json::from_str(manifest).unwrap();
        (manifest, rendered.to_string())
    };
    // An unrelated credential value and other variables do not change the packet.
    let unrelated = ["synthetic", "unrelated", "value"].join("-");
    let (first_manifest, first) = run("first", &[("LC_ALL", "C"), ("TZ", "UTC")]);
    let (second_manifest, second) = run(
        "second",
        &[
            ("AI_GATEWAY_API_KEY", &unrelated),
            ("GITHUB_TOKEN", &unrelated),
            ("TZ", "Pacific/Auckland"),
            ("ADLC_REVIEW_UNRELATED", "1"),
        ],
    );
    assert_eq!(first.as_bytes(), second.as_bytes());
    assert_eq!(first_manifest, second_manifest);
    assert_eq!(first_manifest["gatewayKeyScrubbed"], false);
    assert_eq!(
        first_manifest["scrubVersion"],
        adlc_review::scrub::SCRUB_VERSION
    );
    for secret in [&stripe, &jwt] {
        assert!(!first.contains(secret.as_str()));
    }
    assert!(first.contains(&gateway));

    // A gateway key value in the packet changes its bytes, and the manifest says so.
    let (keyed_manifest, keyed) = run("keyed", &[("AI_GATEWAY_API_KEY", &gateway)]);
    assert!(!keyed.contains(&gateway));
    assert!(keyed.contains("<redacted:gateway-key>"));
    assert_eq!(keyed_manifest["gatewayKeyScrubbed"], true);
    assert_ne!(keyed_manifest["packetHash"], first_manifest["packetHash"]);
    let (again_manifest, again) = run("again", &[("AI_GATEWAY_API_KEY", &gateway)]);
    assert_eq!(keyed.as_bytes(), again.as_bytes());
    assert_eq!(keyed_manifest, again_manifest);
}
