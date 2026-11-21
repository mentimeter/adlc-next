//! Contract 7.2: only an exact, current confirmation page button acts once.
use adlc_conformance::core::{self, Serve};
use serde_json::{Value, json};
use std::{io::Write, path::Path, process::Stdio, time::Duration};
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

fn chat(bin: &Path, repo: &Path, settings: &Path, request: Value) -> Value {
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
        .write_all(request.to_string().as_bytes())
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn confirmation_requires_the_exact_page_button_once() {
    let Some(bin) = core::bin_or_skip("confirmation_requires_the_exact_page_button_once") else {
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
    let form = json!({"session":"owner","tool":"question","input":prompt["confirmPrompt"]["args"],"answers":[["Yes, stop this run"]]});
    let reply = chat(&bin, &repo.0, &settings, form);
    assert!(
        reply["text"]
            .as_str()
            .is_some_and(|text| text.contains("Nothing was confirmed")),
        "{reply}"
    );
    let input = &prompt["confirmPage"];
    assert!(prompt["forward"].is_string(), "{prompt}");
    for nonces in [json!([]), json!([format!("wrong-{run}")])] {
        let request = json!({"session":"owner","tool":"openchamber_render","input":input,"data":{"button":"Yes, stop this run"},"nonces":nonces});
        let reply = chat(&bin, &repo.0, &settings, request);
        assert_eq!(
            reply["text"],
            "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation."
        );
        let state = ask(
            &mut serve,
            json!({"id":"status","session":"owner","op":"status","run":run}),
        );
        assert_eq!(state["status"], "open", "{state}");
    }
    for answer in ["stop the run", "Yes, stop this run.", " Yes, stop this run"] {
        let request = json!({"session":"owner","tool":"openchamber_render","input":input,"data":{"button":answer},"nonces":[prompt["forward"]]});
        let reply = chat(&bin, &repo.0, &settings, request);
        assert_eq!(reply["ok"], false, "{answer}: {reply}");
    }
    let request = json!({"session":"owner","tool":"openchamber_render","input":input,"data":{"button":"Yes, stop this run"},"nonces":[prompt["forward"]]});
    let reply = chat(&bin, &repo.0, &settings, request.clone());
    assert_eq!(reply["status"], "stopped", "{reply}");
    let replay = chat(&bin, &repo.0, &settings, request);
    assert_eq!(replay["ok"], false, "{replay}");
    assert_eq!(
        replay["text"],
        "Nothing was signed or confirmed. Call adlc_next with action next for the current request, or request a new confirmation."
    );
}
