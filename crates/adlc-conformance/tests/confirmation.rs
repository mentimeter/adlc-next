//! Contract 7.2: only an exact, current confirmation option acts once.
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio, time::Duration};
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

fn chat(bin: &Path, repo: &Path, settings: &Path, input: &Value, answer: &str) -> Value {
    let mut child = core::isolated_command(bin)
        .current_dir(repo)
        .env("ADLC_NEXT_SETTINGS", settings)
        .args(["approve", "--chat"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            json!({"session":"owner","tool":"question","input":input,"answers":[[answer]]})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn confirmation_accepts_the_exact_form_label_once() {
    let Some(bin) = core::bin_or_skip("confirmation_accepts_the_exact_form_label_once") else {
        return;
    };
    let repo = fixture::Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/config.json", r#"{"signing":{"mode":"unsigned"}}"#);
    let settings = repo.0.join(".git/personal/settings.json");
    let mut serve = Serve::start_with_env(
        &bin,
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let ask = |serve: &mut Serve, request: Value| {
        serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    };
    let start = ask(
        &mut serve,
        json!({"id":"start","session":"owner","op":"start","request":"Add a note"}),
    );
    let run = start["run"].as_str().unwrap();
    let prompt = ask(
        &mut serve,
        json!({"id":"confirm","session":"owner","op":"confirm","kind":"stop","params":{"run":run},"reason":"Restart"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let input = &prompt["confirmPrompt"]["args"];
    for answer in ["stop the run", "Yes, stop this run.", " Yes, stop this run"] {
        let reply = chat(&bin, &repo.0, &settings, input, answer);
        assert_eq!(reply["ok"], false, "{answer}: {reply}");
    }
    let reply = chat(&bin, &repo.0, &settings, input, "Yes, stop this run");
    assert_eq!(reply["status"], "stopped", "{reply}");
    let replay = chat(&bin, &repo.0, &settings, input, "Yes, stop this run");
    assert_eq!(replay["ok"], false, "{replay}");
}
