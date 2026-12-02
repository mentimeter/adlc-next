#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod repo;
use adlc_gate::policy::BasePolicy;
use repo::Repo;

fn refusal(config: &str, policy: Option<&str>) -> String {
    let repo = Repo::new();
    if let Some(policy) = policy {
        repo.commit("policy.json", policy);
    }
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    let base = repo.commit(".adlc/config.json", config);
    let error = match BasePolicy::read(&repo.0, &base, None) {
        Ok(_) => panic!("a duplicate key must be refused"),
        Err(error) => error,
    };
    error.message
}

#[test]
fn a_repeated_key_inside_human_gates_is_refused() {
    let message = refusal(
        r#"{"humanGates":{"level":"strict","level":"standard"}}"#,
        None,
    );
    assert!(message.contains("Duplicate `level` key"), "{message}");
}

#[test]
fn two_human_gates_sections_in_the_config_are_refused() {
    let message = refusal(
        r#"{"humanGates":{"level":"strict"},"humanGates":{"level":"standard"}}"#,
        None,
    );
    assert!(message.contains("Duplicate `humanGates` key"), "{message}");
}

#[test]
fn a_repeated_key_in_the_policy_file_is_refused() {
    let message = refusal(
        r#"{"policy":"policy.json"}"#,
        Some(r#"{"humanGates":{"level":"strict"},"humanGates":{"level":"standard"}}"#),
    );
    assert!(message.contains("Duplicate `humanGates` key"), "{message}");
    let message = refusal(
        r#"{"policy":"policy.json"}"#,
        Some(r#"{"humanGates":{"level":"strict","level":"standard"}}"#),
    );
    assert!(message.contains("Duplicate `level` key"), "{message}");
}
