mod support;
use serde_json::json;
use support::model::{Call, Model};

#[test]
fn unavailable_hook_confirmation_preserves_the_terminal_fallback() {
    let mut model = Model::new("hooks-confirm-fallback").with_personal_settings();
    let reply = model.one(Call::send_with("confirm", json!({"kind":"commit-with-hooks","params":{"command":"git commit -m 'Change'"},"reason":"Run hooks"})));
    assert_eq!(reply["refusal"]["code"], "confirmation-kind", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("owner to commit in a terminal"),
        "{reply}"
    );
    assert!(!model.repo.join(".git/adlc-next/confirmations").exists());
}
