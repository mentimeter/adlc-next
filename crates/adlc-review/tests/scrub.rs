mod support;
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
            "gateway_key_value_is_scrubbed_without_mutating_the_test_process_environment",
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
