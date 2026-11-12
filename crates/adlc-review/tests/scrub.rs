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
            adlc_review::scrub::scrub(&format!("echo {value}")),
            "echo <redacted:gateway-key>"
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
