use crate::support;
use serde_json::json;
use support::model::{Call, Model};

#[test]
fn hook_confirmation_outside_minimal_refuses_without_a_record() {
    let mut model = Model::new("hooks-confirm-step").with_personal_settings();
    let hook = model.repo.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\ntrue\n").unwrap();
    let started = model.one(Call::send_with("start", json!({"request":"Add a note"})));
    let run = started["run"].as_str().unwrap();
    let reply = model.one(Call::send_with("confirm", json!({"kind":"commit-with-hooks","params":{"command":"git commit -m 'Change'","run":run},"reason":"Run hooks"})));
    assert_eq!(reply["refusal"]["code"], "confirmation-step", "{reply}");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("minimal"),
        "{reply}"
    );
    let confirmations = model.repo.join(".git/adlc-next/confirmations");
    let pending = std::fs::read_dir(&confirmations).map_or(0, |entries| {
        entries
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .path()
                    .file_name()
                    .is_some_and(|name| !name.to_string_lossy().starts_with("generation"))
            })
            .count()
    });
    assert_eq!(pending, 0, "no pending confirmation is saved");
}
