mod support;
use adlc_packs::config::test_command;

#[test]
fn config_reads_only_test_command_and_rejects_wrong_shapes() {
    let top = support::scratch("config");
    assert_eq!(test_command(&top).unwrap(), None);
    std::fs::create_dir_all(top.join(".adlc")).unwrap();
    let file = top.join(".adlc/config.json");
    for text in ["{}", r#"{"test":{"command":null}}"#] {
        std::fs::write(&file, text).unwrap();
        assert_eq!(test_command(&top).unwrap(), None);
    }
    std::fs::write(
        &file,
        r#"{"test":{"command":"cargo test --offline"},"other":true}"#,
    )
    .unwrap();
    assert_eq!(
        test_command(&top).unwrap().as_deref(),
        Some("cargo test --offline")
    );
    for text in [
        "[]",
        "{",
        r#"{"test":1}"#,
        r#"{"test":{"command":5}}"#,
        r#"{"test":{"command":"  "}}"#,
    ] {
        std::fs::write(&file, text).unwrap();
        let error = test_command(&top).unwrap_err();
        assert!(error.message.contains(".adlc/config.json"));
        assert!(!error.next.is_empty());
    }
}
