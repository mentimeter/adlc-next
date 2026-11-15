//! Settings work without a repository; only the core supplies the questions.
use adlc_conformance::{core, fixture::Scratch};
use serde_json::Value;

#[test]
fn personal_settings_questions_and_round_trip() {
    let Some(bin) = core::bin_or_skip("personal_settings_questions_and_round_trip") else {
        return;
    };
    let scratch = Scratch::new(
        &std::env::temp_dir().join("opencode"),
        "personal-settings",
    )
    .unwrap();
    let file = scratch.path.join("personal/settings.json");
    let run = |args: &[&str]| {
        let output = core::isolated_command(&bin)
            .current_dir(&scratch.path)
            .env("ADLC_NEXT_SETTINGS", &file)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let reply = run(&["settings"]);
    assert_eq!(reply["settings"].as_array().unwrap().len(), 2);
    assert_eq!(reply["settings"][1]["key"], "worktree.mode");
    assert_eq!(reply["settings"][1]["current"], "reuse");
    assert_eq!(reply["settings"][1]["source"], "default");
    assert_eq!(
        reply["questions"]["select"]["questions"][0]["multiple"],
        true
    );
    for setting in reply["settings"].as_array().unwrap() {
        let key = setting["key"].as_str().unwrap();
        assert!(reply["questions"]["ask"][key]["questions"][0]["options"].is_array());
    }
    assert_eq!(
        run(&["settings", "set", "worktree.mode", "NEW"])["to"],
        "new"
    );
    assert_eq!(run(&["settings"])["settings"][1]["source"], "personal");
    assert_eq!(
        run(&["settings", "set", "worktree.mode", "new"])["unchanged"],
        true
    );
}
