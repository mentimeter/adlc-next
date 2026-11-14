mod support;

use adlc_evidence::Signer;
use adlc_models::{ModelsConfig, Role, resolve, resolve_reviewer};
use adlc_packs::config::{select_test_command, static_checks, test_command};
use std::{collections::BTreeSet, path::Path, process::Command};

#[test]
fn repository_config_is_accepted_by_every_reader() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".adlc/config.json"))
        .expect("restore the repository's .adlc/config.json");
    let full_command = "cargo test --workspace --offline";
    assert_eq!(test_command(&root).unwrap().as_deref(), Some(full_command));

    let scoped = select_test_command(
        &root,
        &[
            "crates/adlc-gate/src/git.rs".into(),
            "crates/adlc-gate/tests/gate.rs".into(),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(scoped.command, "cargo test --offline -p adlc-gate");
    assert_eq!(scoped.paths.unwrap(), ["crates/adlc-gate/**"]);
    for files in [
        vec![
            "crates/adlc-gate/src/git.rs".into(),
            "crates/adlc-core/src/main.rs".into(),
        ],
        vec!["Cargo.toml".into()],
        vec![".adlc/config.json".into()],
    ] {
        let selected = select_test_command(&root, &files).unwrap().unwrap();
        assert_eq!(selected.command, full_command);
        assert!(selected.paths.is_none());
    }
    assert!(static_checks(&root, &[]).unwrap().is_empty());

    let signing = adlc_evidence::signing_settings(&text).unwrap();
    assert!(matches!(signing.signer, Signer::Git));
    assert!(signing.domain.is_some());

    let models = ModelsConfig::from_config_json(Some(&text)).unwrap();
    assert_eq!(
        models.families(),
        BTreeSet::from(["anthropic".into(), "openai".into()])
    );
    let builder = resolve(&models, &Role::Builder);
    assert_eq!(builder.model.as_str(), "openai/gpt-6.1-sol");
    let reviewer = resolve_reviewer(&models, &Role::Reviewer("correctness".into()), &builder);
    assert_eq!(reviewer.family, "anthropic");
    assert!(!reviewer.same_family);

    let value = serde_json::from_str(&text).unwrap();
    adlc_review::config::parse(&value).unwrap();
    adlc_signals::RepoRules::from_config_json(Some(&text)).unwrap();
    assert!(
        adlc_paths::config::harness_owned(Some(&text))
            .unwrap()
            .is_empty()
    );

    let snapshot = support::scratch_repo("repo-config");
    std::fs::create_dir(snapshot.join(".adlc")).unwrap();
    std::fs::write(snapshot.join(".adlc/config.json"), &text).unwrap();
    for args in [
        vec!["add", ".adlc/config.json"],
        vec!["commit", "--quiet", "-m", "Repository config fixture"],
    ] {
        assert!(
            Command::new("git")
                .current_dir(&snapshot)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let policy = adlc_gate::policy::BasePolicy::read(&snapshot, "HEAD", None).unwrap();
    assert!(matches!(policy.signing.signer, Signer::Git));
    assert!(policy.signing.domain.is_some());
}
