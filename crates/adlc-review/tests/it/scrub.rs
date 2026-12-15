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
