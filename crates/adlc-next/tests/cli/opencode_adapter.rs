use crate::support;
use adlc_conformance::shim;
use serde_json::{Value, json};
use std::path::Path;
use support::{BIN, scratch_repo};

fn drive(name: &str, bin: &Path, repo: &Path, actions: &[Value]) -> Option<Vec<Value>> {
    let actions: Vec<_> = actions
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let mut a = a.clone();
            a["id"] = json!(i);
            a
        })
        .collect();
    shim::run(name, bin, repo, &actions)
}
#[test]
fn opencode_shim_is_under_100_lines() {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/index.ts"),
    )
    .unwrap();
    assert_eq!(text, adlc_core::doctor::OPENCODE_PLUGIN);
    let lifecycle = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/lifecycle.mjs"),
    )
    .unwrap();
    assert_eq!(lifecycle, adlc_core::doctor::OPENCODE_LIFECYCLE);
    assert!(text.lines().count() < 100);
    for (index, line) in text.lines().enumerate() {
        assert!(
            line.chars().count() <= 160,
            "shim line {} exceeds 160 columns",
            index + 1
        );
    }
    assert!(text.contains("execute.before"), "a stub is not a shim");
}

#[test]
fn opencode_plugin_undo_reports() {
    let test =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/test/undo.test.mjs");
    let output = match std::process::Command::new("node")
        .arg("--test")
        .arg(test)
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_undo_reports",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn opencode_plugin_undo_integration() {
    let repo = scratch_repo("shim-undo");
    let test = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../adapters/opencode/test/undo-integration.test.mjs");
    let output = match adlc_conformance::core::isolated_command("node")
        .arg("--test")
        .arg(test)
        .current_dir(&repo)
        .env("ADLC_NEXT_BIN", BIN)
        .env("XDG_STATE_HOME", repo.join(".git/isolated-state"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_CEILING_DIRECTORIES")
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_undo_integration",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn opencode_plugin_binary_selection() {
    let test =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/test/binary.test.mjs");
    let output = match std::process::Command::new("node")
        .arg("--test")
        .arg(test)
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_binary_selection",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn opencode_plugin_shared_turn_identity() {
    let repo = scratch_repo("shim-turn-identity");
    let test = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../adapters/opencode/test/turn-identity.test.mjs");
    let output = match adlc_conformance::core::isolated_command("node")
        .arg("--test")
        .arg(test)
        .current_dir(&repo)
        .env("ADLC_NEXT_BIN", BIN)
        .env("XDG_STATE_HOME", repo.join(".git/isolated-state"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_CEILING_DIRECTORIES")
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_shared_turn_identity",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn opencode_plugin_phased_budgets() {
    let test = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../adapters/opencode/test/phased-budget.test.mjs");
    let output = match std::process::Command::new("node")
        .arg("--test")
        .arg(test)
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_phased_budgets",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn opencode_plugin_failure_causes() {
    let test = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../adapters/opencode/test/failure-cause.test.mjs");
    let output = match std::process::Command::new("node")
        .arg("--test")
        .arg(test)
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_failure_causes",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn opencode_plugin_reloads_changed_code() {
    let test =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/test/reload.test.mjs");
    let output = match std::process::Command::new("node")
        .arg("--test")
        .arg(test)
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_reloads_changed_code",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn opencode_plugin_usage_reporting() {
    let test =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../adapters/opencode/test/usage.test.mjs");
    let output = match std::process::Command::new("node")
        .arg("--test")
        .arg(test)
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            adlc_conformance::test_env::skip(
                "opencode_plugin_usage_reporting",
                "the program `node`",
                "Install Node 24.",
            );
            return;
        }
        Err(err) => panic!("could not run the OpenCode plugin test: {err}"),
    };
    assert!(output.status.success(), "{output:?}");
}

// Plugin tests that start only the fake core. Each row is a file by its path from the repository root.
#[test]
fn opencode_plugin_tests_with_the_fake_core() {
    for name in [
        "adapters/opencode/test/confirmation-forward.test.mjs",
        "adapters/opencode/test/judge-dispatch.test.mjs",
        "adapters/opencode/test/leader-notice.test.mjs",
        "adapters/opencode/test/model-base.test.mjs",
        "adapters/opencode/test/nonce-capacity.test.mjs",
        "adapters/opencode/test/nonce-forward.test.mjs",
    ] {
        let test = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(name);
        let output = match std::process::Command::new("node")
            .arg("--test")
            .arg(test)
            .output()
        {
            Ok(output) => output,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                adlc_conformance::test_env::skip(
                    "opencode_plugin_tests_with_the_fake_core",
                    "the program `node`",
                    "Install Node 24.",
                );
                return;
            }
            Err(err) => panic!("{name}: could not run the OpenCode plugin test: {err}"),
        };
        assert!(
            output.status.success(),
            "{name}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn opencode_command_preserves_request_over_a_paraphrase() {
    for (name, args) in [
        (
            "paraphrase",
            json!({"action":"start","request":"A paraphrase"}),
        ),
        // The agent's context of the chat stays beside the command's request (contract §7.2,
        // "The start context").
        (
            "context",
            json!({"action":"start","request":"A paraphrase","context":"Agreed: export every column.\nD1 Owner: keep the header row."}),
        ),
    ] {
        command_request_is_saved(name, args);
    }
}

fn command_request_is_saved(name: &str, args: Value) {
    let repo = scratch_repo(&format!("shim-command-{name}"));
    let request = "  Export rows.\n\nKeep every column, including café.\r\n\t";
    let Some(replies) = drive(
        name,
        Path::new(BIN),
        &repo,
        &[
            json!({"kind":"tool-schema"}),
            json!({"kind":"command","text":request}),
            json!({"args":args,"judge":"add"}),
        ],
    ) else {
        return;
    };
    // The tool schema accepts the field, so OpenCode passes it on.
    assert_eq!(
        replies[0]["properties"]["context"]["type"], "string",
        "{name}"
    );
    let reply = &replies[2]["result"];
    assert_eq!(reply["ok"], true, "{name}: {replies:?}");
    let dir = repo
        .join(".git/adlc-next/runs")
        .join(reply["run"].as_str().unwrap());
    assert_eq!(
        std::fs::read(dir.join("request.txt")).unwrap(),
        request.as_bytes(),
        "{name}"
    );
    let saved = std::fs::read_to_string(dir.join("context.md")).ok();
    match args["context"].as_str() {
        Some(context) => assert!(saved.unwrap().contains(context), "{name}"),
        None => assert_eq!(saved, None, "{name}"),
    }
}

/// The run settings that an `overrides` description lists, each with its values: the text between
/// `Settings: ` and the first `. ` after it, as `key (value, value); key (value)`.
fn listed_settings(description: &str) -> Vec<(String, Vec<String>)> {
    let list = description
        .split_once("Settings: ")
        .and_then(|(_, rest)| rest.split_once(". "))
        .unwrap_or_else(|| panic!("no settings list: {description}"))
        .0;
    list.split("; ")
        .map(|entry| {
            let (key, values) = entry
                .split_once(" (")
                .and_then(|(key, values)| Some((key, values.strip_suffix(')')?)))
                .unwrap_or_else(|| panic!("not `key (values)`: {entry}"));
            (
                key.to_owned(),
                values.split(", ").map(str::to_owned).collect(),
            )
        })
        .collect()
}

/// The settings that the core lists for one run, each with its values, from the schema that the
/// Claude Code server shows.
fn core_run_settings() -> Vec<(String, Vec<String>)> {
    let tool = adlc_core::claude_mcp::tool();
    listed_settings(
        tool[adlc_core::claude_mcp::INPUT_SCHEMA]["properties"]["overrides"]["description"]
            .as_str()
            .unwrap(),
    )
}

#[test]
fn opencode_overrides_list_every_run_setting() {
    let settings = core_run_settings();
    assert!(
        settings.len() > 1 && settings.iter().any(|(key, _)| key == "pullRequest.hold"),
        "{settings:?}"
    );
    let repo = scratch_repo("shim-overrides");
    let Some(replies) = drive(
        "overrides",
        Path::new(BIN),
        &repo,
        &[json!({"kind":"tool-schema"})],
    ) else {
        return;
    };
    let shown = replies[0]["properties"]["overrides"]["description"]
        .as_str()
        .unwrap();
    // The OpenCode list holds exactly the core's keys, each with exactly its values.
    assert_eq!(listed_settings(shown), settings, "{shown}");
}

#[test]
fn opencode_resume_clears_only_its_sessions_pending_request() {
    let request = "  Export rows.\nKeep every column.\n";
    for (session, expected) in [("s-1", "Agent request"), ("other", request)] {
        let repo = scratch_repo("shim-command-resume");
        let Some(replies) = drive(
            "resume-request",
            Path::new(BIN),
            &repo,
            &[
                json!({"kind":"command","text":request}),
                json!({"kind":"command","session":session,"text":"Other request"}),
                json!({"kind":"command","session":session,"text":""}),
                json!({"judge":"add","args":{"action":"start","request":"Agent request"}}),
            ],
        ) else {
            return;
        };
        let reply = &replies[3]["result"];
        assert_eq!(reply["ok"], true, "{replies:?}");
        let path = repo
            .join(".git/adlc-next/runs")
            .join(reply["run"].as_str().unwrap())
            .join("request.txt");
        assert_eq!(std::fs::read(path).unwrap(), expected.as_bytes());
    }
}

#[test]
fn opencode_command_keeps_request_after_a_retryable_start_refusal() {
    let repo = scratch_repo("shim-command-retry");
    std::fs::create_dir_all(repo.join(".adlc/.gitignore")).unwrap();
    let exclude = repo.join(".git/info/exclude");
    std::fs::write(&exclude, ".adlc/changes/\n").unwrap();
    let request = "  Export rows.\nKeep every column.\n";
    let Some(replies) = drive(
        "retry-request",
        Path::new(BIN),
        &repo,
        &[
            json!({"kind":"command","text":request}),
            json!({"judge":"add","args":{"action":"start","request":"First paraphrase"}}),
            json!({"tool":"read","args":{"filePath":"README.md"},"write":exclude,"content":""}),
            json!({"judge":"add","args":{"action":"start","request":"Retry paraphrase"}}),
        ],
    ) else {
        return;
    };
    support::model::assert_refusal(&replies[1]["result"], "run-documents-check");
    assert_saved_request(&repo, &replies[3]["result"], request);
}

#[test]
fn opencode_command_consumes_request_after_a_successful_start() {
    let repo = request_lifecycle_repo("shim-command-consumed");
    let request = "  Export rows.\nKeep every column.\n";
    let Some(replies) = drive(
        "consumed-request",
        Path::new(BIN),
        &repo,
        &[
            json!({"kind":"command","text":request}),
            json!({"judge":"add","args":{"action":"start","request":"First paraphrase"}}),
            json!({"kind":"switch-branch","branch":"next-request"}),
            json!({"judge":"add","args":{"action":"start","request":"Independent request"}}),
        ],
    ) else {
        return;
    };
    assert_saved_request(&repo, &replies[1]["result"], request);
    assert_eq!(replies[2], "next-request", "{replies:?}");
    assert_saved_request(&repo, &replies[3]["result"], "Independent request");
    assert_ne!(replies[1]["result"]["run"], replies[3]["result"]["run"]);
}

fn request_lifecycle_repo(name: &str) -> adlc_conformance::fixture::Scratch {
    let repo = scratch_repo(name);
    let output = adlc_conformance::test_env::git()
        .args(["commit", "--allow-empty", "-qm", "Synthetic base"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    repo
}

fn assert_saved_request(repo: &Path, reply: &Value, expected: &str) {
    assert_eq!(reply["ok"], true, "{reply}");
    let path = repo
        .join(".git/adlc-next/runs")
        .join(reply["run"].as_str().unwrap())
        .join("request.txt");
    assert_eq!(std::fs::read_to_string(path).unwrap(), expected);
}

#[test]
fn opencode_shim_registers_tool_and_command() {
    let repo = scratch_repo("shim-register");
    let Some(r) = drive(
        "register",
        Path::new(BIN),
        &repo,
        &[json!({"kind":"registered"})],
    ) else {
        return;
    };
    assert_eq!(
        r[0],
        json!({"tools":["adlc_next"],"commands":["adlc-next", "adlc-next-update"]})
    );
}
#[test]
fn settings_command_points_to_the_skill_without_starting_a_run() {
    let repo = scratch_repo("shim-settings");
    let Some(replies) = drive(
        "settings",
        Path::new(BIN),
        &repo,
        &[
            json!({"kind":"command","text":"settings"}),
            json!({"args":{"action":"next"}}),
        ],
    ) else {
        return;
    };
    let text = replies[0][0]["text"].as_str().unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("adlc-next-user-config"), "{text}");
    assert!(!text.contains("\"questions\""), "{text}");
    assert_eq!(replies[1]["result"]["refusal"]["code"], "no-run");
}
#[test]
fn opencode_sets_the_session_title_once_when_start_and_next_agree() {
    let repo = scratch_repo("shim-session-title");
    let Some(replies) = drive(
        "session-title",
        Path::new(BIN),
        &repo,
        &[
            json!({"judge":"add","session":"title-session","args":{"action":"start","request":"Export rows in all supported formats today"}}),
            json!({"session":"title-session","args":{"action":"next"}}),
            json!({"kind":"session-updates"}),
            json!({"kind":"prompts"}),
        ],
    ) else {
        return;
    };
    assert_eq!(
        replies[0]["result"]["sessionTitle"],
        "P1 Plan · Export rows in all supported formats"
    );
    assert_eq!(
        replies[1]["result"]["sessionTitle"],
        replies[0]["result"]["sessionTitle"]
    );
    assert_eq!(
        replies[2],
        json!([{"sessionID":"title-session","title":"P1 Plan · Export rows in all supported formats"}])
    );
    assert_eq!(replies[3], json!([]));
}

#[test]
fn opencode_invalid_provider_option_names_the_config_repair() {
    for action in ["start", "next"] {
        let repo = scratch_repo(&format!("shim-invalid-provider-{action}"));
        if action == "next" {
            let Some(started) = drive(
                "seed-provider-repair",
                Path::new(BIN),
                &repo,
                &[json!({"judge":"add","args":{"action":"start","request":"Synthetic request"}})],
            ) else {
                return;
            };
            assert_eq!(started[0]["result"]["ok"], true, "{started:?}");
        }
        let Some(replies) = drive(
            "invalid-provider-option",
            Path::new(BIN),
            &repo,
            &[
                json!({"harness":{"config":{"modelProvider":""}},"args":{"action":action,"request":"Synthetic request"}}),
            ],
        ) else {
            return;
        };
        let reply = &replies[0]["result"];
        support::model::assert_refusal(reply, "bad-request");
        let next = reply["refusal"]["next"].as_str().unwrap();
        for text in [
            "adapter",
            "modelProvider option",
            "without spaces or slashes",
            "remove it",
        ] {
            assert!(next.contains(text), "{action}: {reply}");
        }
    }
}

#[test]
fn opencode_reports_session_provider_and_default_agent() {
    for (name, options, provider) in [
        (
            "session",
            json!({"sessionModel":{"providerID":"session-provider"},"config":{"modelProvider":"config-provider"}}),
            Some("session-provider"),
        ),
        (
            "config",
            json!({"config":{"modelProvider":"config-provider"}}),
            Some("config-provider"),
        ),
        ("missing", json!({}), None),
    ] {
        let repo = scratch_repo(&format!("shim-harness-{name}"));
        let Some(r) = drive(
            name,
            Path::new(BIN),
            &repo,
            &[
                json!({"judge":"add","harness":options,"args":{"action":"start","request":"Synthetic request"}}),
                json!({"args":{"action":"next"}}),
            ],
        ) else {
            return;
        };
        for reply in &r {
            assert_eq!(reply["decision"], "allow", "{r:?}");
            assert_eq!(reply["result"]["dispatch"]["agent"], "general", "{r:?}");
            let dispatch = &reply["result"]["dispatch"];
            if let Some(provider) = provider {
                assert_eq!(
                    dispatch["model"],
                    format!("{provider}/{}", dispatch["gatewayModel"].as_str().unwrap()),
                    "{r:?}"
                );
            } else {
                assert!(dispatch["model"].is_null(), "{r:?}");
                assert_eq!(dispatch["unmapped"][0]["field"], "model", "{r:?}");
            }
        }
        let path = repo
            .join(".git/adlc-next/runs")
            .join(r[0]["result"]["run"].as_str().unwrap())
            .join("state.json");
        let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(saved["harness"]["modelProvider"], json!(provider));
        assert_eq!(saved["harness"]["defaultAgent"], "general");
        assert_eq!(saved["harness"]["modelNaming"], "provider-prefix");
    }
}
#[test]
fn opencode_shim_drives_a_run() {
    let repo = scratch_repo("shim-run");
    let Some(r) = drive(
        "run",
        Path::new(BIN),
        &repo,
        &[
            json!({"kind":"command","text":"Synthetic request","harness":{"availableTools":["openchamber_render"]}}),
            json!({"judge":"add","args":{"action":"start","request":"Synthetic request"}}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs","content":"x"}}),
            json!({"tool":"write","session":"child","parentSession":"s-1","args":{"filePath":"src/lib.rs","content":"x"}}),
            json!({"tool":"read","args":{"filePath":"README.md"}}),
            json!({"kind":"turn"}),
            json!({"kind":"turn","session":"unrelated"}),
            json!({"session":"s-2","args":{"action":"next"}}),
            json!({"kind":"turn","session":"s-1"}),
            json!({"kind":"turn","session":"s-2"}),
            json!({"kind":"command"}),
        ],
    ) else {
        return;
    };
    assert!(r[0].is_array(), "command was not registered: {r:?}");
    assert_eq!(
        r[0][0]["text"],
        adlc_core::engine::adapter::command_text("Synthetic request")
    );
    assert!(
        r[0][0]["text"]
            .as_str()
            .unwrap()
            .contains("adlc_next with action start")
    );
    assert!(
        r[0][0]["text"]
            .as_str()
            .unwrap()
            .contains("Synthetic request"),
        "{r:?}"
    );
    assert_eq!(r[1]["result"]["step"], "plan", "{r:?}");
    let engine = adlc_core::engine::Engine::new(repo.path.clone(), adlc_core::steps::builtin());
    let denied = support::handle(
        &engine,
        &json!({"session":"s-2","op":"tool-before","tool":"write","args":{"filePath":"src/lib.rs","content":"x"}}),
    );
    assert_eq!(denied["decision"], "deny");
    for i in [2, 3] {
        assert_eq!(r[i]["decision"], "deny", "{r:?}");
        assert!(!r[i]["message"].as_str().unwrap().is_empty());
        for field in ["reason", "next"] {
            assert!(
                r[i]["message"]
                    .as_str()
                    .unwrap()
                    .contains(denied[field].as_str().unwrap()),
                "{r:?}"
            );
        }
    }
    assert_eq!(r[4]["decision"], "allow");
    assert_eq!(r[5][0]["sessionID"], "s-1");
    assert_eq!(r[5][0]["resume"], true);
    assert_eq!(r[6], json!([]));
    assert_eq!(r[7]["result"]["run"], r[1]["result"]["run"]);
    assert_eq!(r[8], json!([]));
    assert_eq!(r[9][0]["sessionID"], "s-2");
    assert_eq!(
        r[10][0]["text"],
        adlc_core::engine::adapter::command_text("")
    );
    assert!(
        r[10][0]["text"]
            .as_str()
            .unwrap()
            .contains("adlc_next with action next")
    );
    let state: Value = serde_json::from_str(
        &std::fs::read_to_string(
            repo.join(".git/adlc-next/runs")
                .join(
                    r[1]["result"]["run"]
                        .as_str()
                        .unwrap_or_else(|| panic!("{r:?}")),
                )
                .join("state.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["capabilities"]["toolHook"], true);
    assert_eq!(state["capabilities"]["notifications"], false);
    assert_eq!(state["capabilities"]["approvalPrompt"], true);
    assert_eq!(state["capabilities"]["approvalPage"], true);
    assert_eq!(state["capabilities"]["confirmPrompt"], true);
    assert!(state["capabilities"].get("innerToolHooks").is_none());
}
#[test]
fn opencode_confirms_a_stop_on_the_question_form_or_the_page() {
    for (kind, expected) in [
        ("confirmed-stop", "stopped"),
        ("confirmed-stop-page", "stopped"),
    ] {
        let repo = scratch_repo("shim-confirm-stop");
        let Some(replies) = drive(
            "confirm-stop",
            Path::new(BIN),
            &repo,
            &[
                json!({"judge":"add","args":{"action":"start","request":"Synthetic change"}}),
                json!({"kind":kind}),
            ],
        ) else {
            return;
        };
        let run = replies[0]["result"]["run"].as_str().unwrap();
        assert_eq!(
            replies[1]["pending"]["result"]["ok"], true,
            "{kind}: {replies:?}"
        );
        let state: Value = serde_json::from_slice(
            &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run}/state.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(state["status"], expected, "{kind}: {replies:?}");
    }
}

/// A core-issued stop confirmation in an install where another plugin's question guard refuses
/// questions that name retroactive mode. The reason holds the guarded words. Each row: whether
/// the guard is installed, what the owner does, the run's status after, and whether the native
/// question ran. A refused question is reported with `promptRefused`: the core relays it to the
/// owner without the guard's code, keeps the confirmation pending and shows no page by itself.
#[test]
fn opencode_confirmation_survives_a_question_guard_refusal() {
    let reason = "Stop the retroactive run, then start again retroactively on the newest base.";
    let rows = [
        (false, json!({"then":"native"}), "stopped", true),
        (false, json!({"then":"dismiss"}), "open", true),
        (true, json!({"then":"relay"}), "stopped", false),
        (
            true,
            json!({"then":"page","buttons":["Keep the run going"]}),
            "open",
            false,
        ),
        (
            true,
            json!({"then":"page","buttons":["Yes, stop this run"]}),
            "stopped",
            false,
        ),
        (
            true,
            json!({"then":"page","buttons":["Keep the run going","Yes, stop this run"]}),
            "open",
            false,
        ),
        (true, json!({"then":"none"}), "open", false),
    ];
    // Each row has its own repository and processes, so the rows run at the same time.
    std::thread::scope(|s| {
        for (guard, mut owner, expected, native) in rows {
            s.spawn(move || {
                let repo = scratch_repo("shim-guarded-confirm");
                owner["kind"] = json!("guarded-confirm");
                owner["guard"] = json!(guard);
                owner["reason"] = json!(reason);
                let Some(replies) = drive(
                    "guarded-confirm",
                    Path::new(BIN),
                    &repo,
                    &[
                        json!({"judge":"add","args":{"action":"start","request":"Synthetic retroactive change"}}),
                        owner.clone(),
                    ],
                ) else {
                    return;
                };
                let run = replies[0]["result"]["run"].as_str().unwrap();
                let reply = &replies[1];
                let prompt = &reply["pending"]["result"]["confirmPrompt"]["args"]["questions"][0];
                assert!(
                    prompt["question"].as_str().unwrap().contains(reason),
                    "{owner}: {reply}"
                );
                assert!(
                    prompt["question"]
                        .as_str()
                        .unwrap()
                        .contains("Stopping clears pending questions"),
                    "{owner}: {reply}"
                );
                assert_eq!(reply["asked"]["ok"], native, "{owner}: {reply}");
                if !native {
                    assert!(
                        reply["asked"]["error"]
                            .as_str()
                            .unwrap()
                            .starts_with("RETRO_QUESTION:"),
                        "{owner}: {reply}"
                    );
                    let refused = &reply["refused"]["result"];
                    assert_eq!(refused["ok"], true, "{owner}: {reply}");
                    let text = refused["ownerText"].as_str().unwrap();
                    assert!(text.contains("Another installed plugin blocked"), "{text}");
                    assert!(text.contains("\"Yes, stop this run\""), "{text}");
                    assert!(!text.contains("RETRO_QUESTION"), "{text}");
                    assert!(refused.get("confirmPage").is_none(), "{refused}");
                }
                let state: Value = serde_json::from_slice(
                    &std::fs::read(repo.join(format!(".git/adlc-next/runs/{run}/state.json"))).unwrap(),
                )
                .unwrap();
                assert_eq!(state["status"], expected, "{owner}: {replies:?}");
            });
        }
    });
}

#[test]
fn opencode_done_waits_for_the_turns_other_calls() {
    let repo = scratch_repo("shim-done");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"test":{"command":"git status --short"}}"#,
    )
    .unwrap();
    support::planning::commit(&repo, ".adlc/config.json");
    // Start first to learn the synthetic run id; keep the same run across plugin processes.
    let Some(r) = drive(
        "done-start",
        Path::new(BIN),
        &repo,
        &[json!({"judge":"add","args":{"action":"start","request":"x"}})],
    ) else {
        return;
    };
    assert_eq!(r[0]["result"]["ok"], true, "{r:?}");
    let run = r[0]["result"]["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{r:?}"));
    let run_folder = adlc_evidence::run_folder::name(run, None);
    assert_eq!(r[0]["result"]["step"], "plan");
    support::planning::write_ticket(&repo, run);
    let spec_path = format!(".adlc/changes/{run_folder}/spec.md");
    let Some(r) = drive(
        "done-waits",
        Path::new(BIN),
        &repo,
        &[
            json!({"args":{"action":"done"}}),
            json!({"kind":"parallel","actions":[
                {"tool":"write","args":{"filePath":spec_path,"content":support::planning::SPEC},"delay":150,"write":repo.join(&spec_path),"content":support::planning::SPEC},
                {"args":{"action":"done"}}
            ]}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["result"]["refusal"]["code"], "not-ready", "{r:?}");
    assert_eq!(r[1][0]["decision"], "allow", "{r:?}");
    assert!(
        support::planning::commit_after_refusal(&repo, &r[1][1]["result"]),
        "{r:?}"
    );
    let r = drive(
        "done-committed",
        Path::new(BIN),
        &repo,
        &[json!({"args":{"action":"done"}})],
    )
    .unwrap();
    assert_eq!(r[0]["result"]["ok"], true, "{r:?}");
    assert_eq!(r[0]["result"]["step"], "questions", "{r:?}");
}
/// A core that exits, crashes, refuses at start, prints junk, replies with an unknown or a
/// null id, or stays silent lets writes pass and names its cause in the notice.
#[test]
fn opencode_broken_core_lets_writes_pass_and_names_its_cause() {
    // Each mode has its own repository and processes, so the modes run at the same time.
    std::thread::scope(|s| {
        for mode in [
            "exit",
            "crash",
            "refuse-start",
            "junk",
            "unknown-id",
            "null-id",
            "silent",
        ] {
            s.spawn(move || broken_core(mode));
        }
    });
}
#[test]
fn opencode_start_that_misses_its_limit_says_the_core_is_still_running() {
    let Some(r) = fake_scaled_with(
        "silent-start",
        0.01,
        json!({}),
        &[json!({"args":{"action":"start","request":"Edit README.md"},"deadline":3000})],
    ) else {
        return;
    };
    let message = r[0]["message"].as_str().unwrap();
    assert!(
        message.contains("missed the start time limit and is still running"),
        "{r:?}"
    );
    assert_failure_cause(message, None);
}

fn fake(mode: &str, actions: &[Value]) -> Option<Vec<Value>> {
    fake_scaled(mode, 1.0, actions)
}

#[test]
fn opencode_session_titles_follow_tool_replies_and_skip_unchanged_titles() {
    let Some(replies) = fake(
        "session-titles",
        &[
            json!({"args":{"action":"start"}}),
            json!({"args":{"action":"next"}}),
            json!({"args":{"action":"status"}}),
            json!({"args":{"action":"done"}}),
            json!({"args":{"action":"answer"}}),
            json!({"args":{"action":"why"}}),
            json!({"kind":"session-updates"}),
        ],
    ) else {
        return;
    };
    assert_eq!(
        replies[6],
        json!([
            {"sessionID":"s-1","title":"#123 · plan"},
            {"sessionID":"s-1","title":"#123 · build"},
            {"sessionID":"s-1","title":"#123 · review"},
            {"sessionID":"s-1","title":"#123 · verify"}
        ]),
        "{replies:?}"
    );
}

#[test]
fn opencode_session_titles_keep_hand_set_titles() {
    let Some(replies) = fake_scaled_with(
        "session-titles",
        1.0,
        json!({}),
        &[
            json!({"args":{"action":"start"}}),
            json!({"kind":"set-title","title":"My title"}),
            json!({"args":{"action":"next"}}),
            json!({"kind":"current-title"}),
            json!({"kind":"set-title","title":"#123 · plan"}),
            json!({"args":{"action":"done"}}),
            json!({"kind":"session-updates"}),
        ],
    ) else {
        return;
    };
    assert_eq!(replies[3], "My title", "{replies:?}");
    assert_eq!(
        replies[6],
        json!([{"sessionID":"s-1","title":"#123 · plan"}])
    );
}

#[test]
fn opencode_calls_turn_ended_again_after_the_wake_time() {
    for fallback in [false, true] {
        let Some(replies) = fake_scaled_with(
            "away-wake",
            0.01,
            json!({"syntheticFails":fallback,"realTimeouts":[10000]}),
            &[
                json!({"kind":"turn-and-wake"}),
                json!({"kind":"core"}),
                json!({"kind":"timers"}),
            ],
        ) else {
            return;
        };
        assert_eq!(replies[0][0]["sessionID"], "s-1", "{replies:?}");
        assert_eq!(
            replies[0][0]["kind"],
            if fallback { "prompt" } else { "synthetic" }
        );
        assert!(replies[0][0]["text"].as_str().unwrap().contains("D1: CSV"));
        let requests = replies[1].as_array().unwrap();
        assert_eq!(requests.len(), 2, "{replies:?}");
        assert!(requests.iter().all(|r| r["op"] == "turn-ended"));
        assert_eq!(requests[0]["wake"], false);
        assert_eq!(requests[1]["wake"], true);
        assert!(
            requests[1]["sent"].as_u64().unwrap()
                >= requests[0]["answered"].as_u64().unwrap() + 5000,
            "{replies:?}"
        );
        assert!(replies[2].as_array().unwrap().contains(&json!(5000)));
    }
}

#[test]
fn opencode_relays_a_real_planning_question_without_blocking_the_wake() {
    let (model, run, _) = support::planning::waiting_away("relay-real-question", "5m");
    let Some(replies) = drive(
        "relay-real-question",
        Path::new(BIN),
        &model.repo,
        &[
            json!({"kind":"relay-questions","statePath":model.repo.join(format!(".git/adlc-next/runs/{run}/state.json")),
            "harness":{"clockScale":0.001,"realTimeouts":[10000,600000],"realFirst":1,
                "coreEnv":{"ADLC_NEXT_SETTINGS":model.repo.join(".git/personal/settings.json"),"ADLC_NEXT_STEP_TABLE":"planning"}}}),
        ],
    ) else {
        return;
    };
    assert_eq!(replies[0]["shown"][0]["recommended"], "CSV", "{replies:?}");
    assert!(
        replies[0]["prompts"][0]["text"]
            .as_str()
            .unwrap()
            .contains("D1: CSV"),
        "{replies:?}"
    );
    let state: Value = serde_json::from_slice(
        &std::fs::read(
            model
                .repo
                .join(format!(".git/adlc-next/runs/{run}/state.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["answers"][0]["by"], "away");
    assert_eq!(state["nudges"], json!({}));
}

fn fake_scaled(mode: &str, scale: f64, actions: &[Value]) -> Option<Vec<Value>> {
    fake_scaled_with(mode, scale, json!({}), actions)
}

fn fake_scaled_with(mode: &str, scale: f64, extra: Value, actions: &[Value]) -> Option<Vec<Value>> {
    let repo = scratch_repo("fake-core");
    fake_scaled_in(mode, scale, extra, &repo, actions)
}

fn fake_scaled_in(
    mode: &str,
    scale: f64,
    extra: Value,
    repo: &Path,
    actions: &[Value],
) -> Option<Vec<Value>> {
    let mut actions = actions.to_vec();
    let mut options = json!({"core":mode,"clockScale":scale});
    options
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    actions[0]["harness"] = options;
    drive(mode, Path::new(BIN), repo, &actions)
}

fn run_state(repo: &Path) -> std::path::PathBuf {
    repo.join(".git/adlc-next/runs/T-01J0000000000000000000000A/state.json")
}

fn write_state(repo: &Path, state: &str) {
    let path = run_state(repo);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, state).unwrap();
}

fn open_run_repo() -> adlc_conformance::fixture::Scratch {
    let repo = scratch_repo("shim-open-run");
    write_state(&repo, r#"{"status":"open"}"#);
    repo
}

fn broken_core(mode: &str) {
    // The shared checks below do not name the mode; the log line does.
    eprintln!("broken core mode: {mode}");
    // Small scales only for tests measuring the timeout or immediate bad-id rejection.
    let scale = match mode {
        "silent" => 0.01,
        "unknown-id" | "null-id" => 0.1,
        _ => 1.0,
    };
    let Some(r) = fake_scaled_in(
        mode,
        scale,
        json!({}),
        &open_run_repo(),
        &[
            json!({"kind":"clock"}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs"}}),
            json!({"kind":"clock"}),
            json!({"tool":"read","args":{}}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs"}}),
            json!({"kind":"prompts"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[3]["decision"], "allow", "{mode}: {r:?}");
    // A core that is down lets every call pass, with one notice for the session. A core that
    // still runs but missed its limit is late, not down: the call is refused.
    let notices = r[5].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{mode}: {r:?}");
    let notice = notices[0]["text"].as_str().unwrap();
    assert_recovery_message(&json!({"message": notice}));
    if mode == "silent" {
        // The missed limit keeps the core; 60 s of silence then stops it (#510).
        assert_eq!(r[1]["decision"], "deny", "{mode}: {r:?}");
        let first = r[1]["message"].as_str().unwrap();
        assert!(first.contains("still running"), "{mode}: {r:?}");
        assert_failure_cause(first, None);
        assert_eq!(r[4]["decision"], "allow", "{mode}: {r:?}");
        assert!(notice.contains("stopped"), "{mode}: {notice}");
        assert_failure_cause(notice, Some(TIMEOUT));
    } else {
        for i in [1, 4] {
            assert_eq!(r[i]["decision"], "allow", "{mode}: {r:?}");
        }
        let cause = match mode {
            "exit" | "crash" => EXITED,
            "refuse-start" => REFUSED,
            _ => BAD_REPLY,
        };
        assert_failure_cause(notice, Some(cause));
    }
    if mode == "crash" {
        assert!(notice.contains("exited with code 101"), "{mode}: {notice}");
    }
    if mode == "refuse-start" {
        // The core's own text reaches the reader, not only the cause (contract §7.3).
        assert!(
            notice.starts_with(
                "adlc-next refused to serve: Synthetic launch refusal. Start OpenCode from a clean shell."
            ),
            "{mode}: {notice}"
        );
    }
    if matches!(mode, "unknown-id" | "null-id") {
        assert!(
            r[2].as_u64().unwrap() - r[0].as_u64().unwrap() < 10000,
            "bad reply id was handled by the request timeout, not the id check: {r:?}"
        );
    }
}

const TIMEOUT: &str = "did not answer after its time limit";
const EXITED: &str = "adlc-next exited";
const BAD_REPLY: &str = "sent a reply that is not JSON or breaks the protocol";
const REFUSED: &str = "adlc-next refused to serve:";

/// Each way the core fails has its own message. `None` is a missed limit while the core still runs.
fn assert_failure_cause(message: &str, cause: Option<&str>) {
    for known in [TIMEOUT, EXITED, REFUSED, BAD_REPLY] {
        assert_eq!(
            message.contains(known),
            cause == Some(known),
            "expected only {cause:?}: {message}"
        );
    }
}

fn assert_recovery_message(reply: &Value) {
    let message = reply["message"].as_str().unwrap();
    assert!(
        message.contains("adlc-next doctor")
            && message.contains("restart")
            && message.contains("OpenCode"),
        "{message}"
    );
    assert!(
        !message.contains("install") && !message.contains("PATH"),
        "a running core needs recovery, not installation: {message}"
    );
}

fn assert_outage_notice(notice: &Value, session: &str) {
    assert_eq!(notice["kind"], "synthetic", "{notice}");
    assert_eq!(notice["sessionID"], session, "{notice}");
    assert_eq!(notice["resume"], false, "{notice}");
    assert!(
        notice["text"]
            .as_str()
            .unwrap()
            .contains("the guard cannot check them")
    );
}

fn assert_install_message(text: &Value) {
    let text = text.as_str().unwrap();
    for part in ["adlc-next", "install", "PATH"] {
        assert!(text.contains(part), "{text}");
    }
}

#[test]
fn opencode_broken_core_allows_tools_without_a_run() {
    let mut replies = Vec::new();
    // A silent core is late, not down, so its calls are denied; see
    // `opencode_late_check_without_a_run_is_denied`.
    for mode in ["exit", "junk", "unknown-id", "null-id"] {
        let Some(r) = fake_scaled(
            mode,
            1.0,
            &[
                json!({"tool":"write"}),
                json!({"tool":"read"}),
                json!({"tool":"bash"}),
                json!({"tool":"unknown"}),
                json!({"tool":"write","session":"s-2"}),
                json!({"tool":"write","session":"s-2"}),
                json!({"kind":"prompts"}),
            ],
        ) else {
            return;
        };
        replies.push((mode, r));
    }
    assert!(
        replies
            .iter()
            .all(|(_, r)| r[..6].iter().all(|reply| reply["decision"] == "allow")),
        "{replies:?}"
    );
    for (mode, r) in replies {
        let notices = r[6].as_array().unwrap();
        assert_eq!(notices.len(), 2, "{r:?}");
        let cause = if mode == "exit" { EXITED } else { BAD_REPLY };
        for (notice, session) in notices.iter().zip(["s-1", "s-2"]) {
            assert_outage_notice(notice, session);
            assert_recovery_message(&json!({"message":notice["text"]}));
            assert_failure_cause(notice["text"].as_str().unwrap(), Some(cause));
        }
    }
}

#[test]
fn opencode_outage_allows_writes_whatever_the_run_entry_says() {
    let repo = scratch_repo("shim-changing-run");
    write_state(&repo, r#"{"status":"finished"}"#);
    let path = run_state(&repo);
    let Some(r) = drive(
        "changing-run",
        &repo.join("missing"),
        &repo,
        &[
            json!({"tool":"write"}),
            json!({"kind":"write-file","path":path,"content":r#"{"status":"open"}"#}),
            json!({"tool":"write"}),
            json!({"kind":"write-file","path":path,"content":"invalid json"}),
            json!({"tool":"write"}),
            json!({"tool":"read"}),
            json!({"kind":"remove-path","path":path.parent().unwrap()}),
            json!({"tool":"write"}),
        ],
    ) else {
        return;
    };
    for i in [0, 2, 4, 5, 7] {
        assert_eq!(r[i]["decision"], "allow", "{r:?}");
    }
}

#[cfg(unix)]
#[test]
fn opencode_outage_allows_writes_from_a_symlinked_project_path() {
    let repo = open_run_repo();
    let subdir = repo.join("nested");
    std::fs::create_dir(&subdir).unwrap();
    let outside = adlc_conformance::fixture::Scratch::temp("shim-project-link");
    let Some(real_outside) = shim::outside_git("symlinked-project", &outside.path) else {
        return;
    };
    let link = real_outside.join("project");
    std::os::unix::fs::symlink(&subdir, &link).unwrap();
    let Some(r) = drive(
        "symlinked-project",
        &repo.join("missing"),
        &link,
        &[json!({"harness":{"directory":link},"tool":"write"})],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "open run behind symlink: {r:?}");
}

#[test]
fn opencode_outage_allows_writes_when_git_directories_are_overridden() {
    let repo = scratch_repo("shim-git-overrides");
    for name in ["GIT_DIR", "GIT_COMMON_DIR"] {
        for value in ["other-git-directory", ""] {
            let Some(r) = drive(
                "git-directory-override",
                &repo.join("missing"),
                &repo,
                &[
                    json!({"harness":{"pluginEnv":{(name):value}},"tool":"write"}),
                    json!({"tool":"read"}),
                ],
            ) else {
                return;
            };
            for reply in &r {
                assert_eq!(reply["decision"], "allow", "{name}: {r:?}");
            }
        }
    }
}

#[test]
fn opencode_outage_allows_writes_in_a_linked_worktree_with_an_open_run() {
    let repo = request_lifecycle_repo("shim-common-dir");
    write_state(&repo, r#"{"status":"open"}"#);
    let checkout = repo.join("linked");
    let output = adlc_conformance::test_env::git()
        .args(["worktree", "add", "--detach"])
        .arg(&checkout)
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let subdir = checkout.join("nested");
    std::fs::create_dir(&subdir).unwrap();
    let Some(r) = drive(
        "linked-worktree",
        &repo.join("missing"),
        &subdir,
        &[
            json!({"tool":"write"}),
            json!({"tool":"list"}),
            json!({"kind":"prompts"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "{r:?}");
    assert_eq!(r[1]["decision"], "allow", "{r:?}");
    let notices = r[2].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{r:?}");
    assert_install_message(&notices[0]["text"]);
}

#[test]
fn opencode_outage_allows_writes_beside_a_run_of_another_worktrees_branch() {
    // scratch_repo starts on `master`; a linked worktree on `other` has its own HEAD.
    let repo = scratch_repo("shim-run-branch");
    let other = repo.join("other");
    let other_arg = other.to_str().unwrap();
    for args in [
        vec!["commit", "--allow-empty", "--quiet", "-m", "base"],
        vec!["worktree", "add", "--quiet", "-b", "other", other_arg],
    ] {
        let output = adlc_conformance::test_env::git()
            .args(&args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    write_state(
        &repo,
        r#"{"status":"open","branch":"master","session":"other-session","sessions":[]}"#,
    );
    let Some(r) = drive(
        "run-branch",
        &repo.join("missing"),
        &other,
        &[json!({"tool":"write"})],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "{r:?}");
}

#[test]
fn opencode_missing_binary_notices_once_but_adlc_still_requires_the_core() {
    let repo = scratch_repo("shim-missing-core");
    let Some(r) = drive(
        "missing-core",
        &repo.join("missing"),
        &repo,
        &[
            json!({"tool":"read"}),
            json!({"kind":"prompts"}),
            json!({"tool":"write"}),
            json!({"tool":"write"}),
            json!({"args":{"action":"status"}}),
            json!({"kind":"command"}),
            json!({"kind":"prompts"}),
        ],
    ) else {
        return;
    };
    for i in [0, 2, 3] {
        assert_eq!(r[i]["decision"], "allow", "{r:?}");
    }
    assert_eq!(r[1], json!([]), "reads should not notify: {r:?}");
    for i in [4, 5] {
        assert_eq!(r[i]["decision"], "deny", "{r:?}");
        assert_install_message(&r[i]["message"]);
    }
    let notices = r[6].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{r:?}");
    assert_outage_notice(&notices[0], "s-1");
    assert_install_message(&notices[0]["text"]);
}

#[test]
fn opencode_eval_mode_outage_denies_reads_and_calls_without_a_run() {
    // Without the core the plugin cannot check the eval boundary, so nothing passes.
    let repo = scratch_repo("shim-eval-outage");
    let Some(r) = drive(
        "eval-outage",
        &repo.join("missing"),
        &repo,
        &[
            json!({"harness":{"pluginEnv":{"ADLC_NEXT_EVAL":"eval.json"}},"tool":"read"}),
            json!({"tool":"write"}),
            json!({"kind":"prompts"}),
        ],
    ) else {
        return;
    };
    for i in [0, 1] {
        assert_eq!(r[i]["decision"], "deny", "{r:?}");
        assert_install_message(&r[i]["message"]);
    }
    assert_eq!(r[2], json!([]), "a denial needs no outage notice: {r:?}");
}

#[test]
fn opencode_outage_allows_writes_at_an_empty_git_folder() {
    let repo = scratch_repo("shim-empty-git");
    let nested = repo.join("nested");
    std::fs::create_dir_all(nested.join(".git")).unwrap();
    let Some(r) = drive(
        "empty-git",
        &repo.join("missing"),
        &nested,
        &[json!({"harness":{"directory":nested},"tool":"write"})],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "{r:?}");
}

/// A core older than the run allows each call with a warning. Each session sees it once, and the
/// calls pass.
#[test]
fn opencode_shows_a_stale_core_warning_once_per_session() {
    let Some(r) = fake(
        "stale-warning",
        &[
            json!({"tool":"write"}),
            json!({"tool":"bash"}),
            json!({"tool":"write","session":"s-2"}),
            json!({"kind":"prompts"}),
        ],
    ) else {
        return;
    };
    for reply in &r[..3] {
        assert_eq!(reply["decision"], "allow", "{r:?}");
    }
    let notices = r[3].as_array().unwrap();
    assert_eq!(notices.len(), 2, "{r:?}");
    for (notice, session) in notices.iter().zip(["s-1", "s-2"]) {
        assert_eq!(notice["kind"], "synthetic", "{notice}");
        assert_eq!(notice["sessionID"], session, "{notice}");
        assert_eq!(notice["resume"], false, "{notice}");
        assert_eq!(
            notice["text"],
            "Synthetic run of a newer core. Update adlc-next."
        );
    }
}

#[test]
fn opencode_retries_a_failed_core_and_notices_again_after_recovery() {
    let repo = scratch_repo("shim-restore-core");
    let Some(r) = fake_scaled_in(
        "exit",
        0.1,
        json!({"coreRetries":["exit-on-bash"],"manualClock":true}),
        &repo,
        &[
            json!({"tool":"write"}),
            json!({"kind":"prompts"}),
            json!({"kind":"write-file","path":run_state(&repo),"content":r#"{"status":"open"}"#}),
            json!({"tool":"write"}),
            json!({"kind":"serve-spawns"}),
            json!({"kind":"advance-clock","ms":6000}),
            json!({"kind":"parallel","actions":[{"tool":"write"},{"tool":"write"}]}),
            json!({"kind":"core"}),
            json!({"kind":"remove-path","path":run_state(&repo).parent().unwrap()}),
            json!({"tool":"bash"}),
            json!({"kind":"prompts"}),
            json!({"kind":"serve-spawns"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[4], 1, "must not respawn before the backoff: {r:?}");
    assert_eq!(
        r[3]["decision"], "allow",
        "write inside the open run: {r:?}"
    );
    for reply in r[6].as_array().unwrap() {
        assert_eq!(reply["decision"], "allow", "retry in an open run: {r:?}");
    }
    assert_eq!(
        r[7].as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["answered"].is_number())
            .count(),
        2,
        "{r:?}"
    );
    assert_eq!(r[11], 2, "parallel calls should share one respawn: {r:?}");
    for i in [0, 9] {
        assert_eq!(r[i]["decision"], "allow", "{r:?}");
    }
    for i in [1, 10] {
        assert_eq!(r[i].as_array().unwrap().len(), 1, "{r:?}");
        assert_outage_notice(&r[i][0], "s-1");
        assert_recovery_message(&json!({"message":r[i][0]["text"]}));
    }
}

#[test]
fn opencode_slow_check_is_refused_without_stopping_the_core() {
    // The core answers the first check at once, so the second check runs its own 10 s limit. Its reply comes
    // 2.5 s late, after the scaled 10 s limit (1 s) and before the 60 s stall (6 s).
    let Some(r) = fake_scaled_in(
        "valid",
        0.1,
        json!({"slowReply":[1,2500]}),
        &open_run_repo(),
        &[
            json!({"tool":"write","args":{"filePath":"src/lib.rs"}}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs"}}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs"},"deadline":5000}),
            json!({"kind":"serve-spawns"}),
            json!({"kind":"core"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "{r:?}");
    assert_eq!(r[1]["decision"], "deny", "{r:?}");
    let message = r[1]["message"].as_str().unwrap();
    assert!(
        message.contains("still running") && message.contains("tool-before"),
        "{message}"
    );
    assert_recovery_message(&r[1]);
    assert_eq!(
        r[2]["decision"], "allow",
        "the late reply must not stop the core: {r:?}"
    );
    assert_eq!(r[3], 1, "{r:?}");
    let core = r[4].as_array().unwrap();
    assert_eq!(core.len(), 3, "{r:?}");
    assert!(core.iter().all(|r| r["answered"].is_number()), "{r:?}");
    assert!(
        core[2]["sent"].as_u64() < core[1]["answered"].as_u64(),
        "the third check was sent while the second was late: {r:?}"
    );
}

#[test]
fn opencode_core_that_never_answers_stops_as_a_timeout_within_two_minutes() {
    // A new core that sends no line: the first request waits 60 s for the first answer and then misses its
    // limit. The core gets 60 s more and then stops with the timeout cause, not as an exit. The second
    // request waits behind the late one, so the stop fails it.
    let Some(r) = fake_scaled_in(
        "silent",
        0.01,
        json!({}),
        &open_run_repo(),
        &[
            json!({"kind":"clock"}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs"}}),
            json!({"kind":"clock"}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs"}}),
            json!({"kind":"clock"}),
            json!({"kind":"serve-spawns"}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[1]["decision"], "deny", "{r:?}");
    let first = r[1]["message"].as_str().unwrap();
    assert!(
        first.contains("still running") && first.contains("tool-before"),
        "{first}"
    );
    assert_failure_cause(first, None);
    let missed = r[2].as_u64().unwrap() - r[0].as_u64().unwrap();
    assert!(
        (60000..70000).contains(&missed),
        "the first request must miss its limit when the 60 s first-answer wait ends: {r:?}"
    );
    // The core has stopped, so it is down: the call passes.
    assert_eq!(r[3]["decision"], "allow", "{r:?}");
    let stopped = r[4].as_u64().unwrap() - r[0].as_u64().unwrap();
    assert!(
        (120000..135000).contains(&stopped),
        "a core that never answers must stop about 120 s after the first request: {r:?}"
    );
    assert_eq!(r[5], 1, "{r:?}");
    // No request limit runs before the first answer: the first-answer wait, then the stall.
    let limits: Vec<_> = r[6]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| [json!(10000), json!(60000)].contains(t))
        .collect();
    assert_eq!(limits, [&json!(60000), &json!(60000)], "{r:?}");
}

#[test]
fn opencode_late_check_without_a_run_is_denied() {
    // A late core is still running, so the outage rule does not apply. With no run entry the
    // call is still denied, and it says why; the late reply keeps the core.
    // The core answers the first check at once, so the second check runs its own 10 s limit.
    let Some(r) = fake_scaled_with(
        "valid",
        0.1,
        json!({"slowReply":[1,2500]}),
        &[
            json!({"tool":"write"}),
            json!({"tool":"write"}),
            json!({"kind":"prompts"}),
            json!({"tool":"write","deadline":5000}),
            json!({"kind":"serve-spawns"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "{r:?}");
    assert_eq!(r[1]["decision"], "deny", "{r:?}");
    let message = r[1]["message"].as_str().unwrap();
    assert!(
        message.contains("still running") && message.contains("tool-before"),
        "{message}"
    );
    assert_eq!(r[2], json!([]), "a denial needs no outage notice: {r:?}");
    assert_eq!(r[3]["decision"], "allow", "{r:?}");
    assert_eq!(r[4], 1, "{r:?}");
}

#[test]
fn opencode_waits_for_a_late_done_instead_of_asking_for_a_retry() {
    let Some(r) = fake_scaled_with(
        "late-done",
        0.01,
        json!({}),
        &[
            json!({"args":{"action":"done"},"deadline":2000}),
            json!({"kind":"core"}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["result"]["step"], "fixture-step", "{r:?}");
    assert_eq!(
        r[1].as_array()
            .unwrap()
            .iter()
            .filter(|call| call["op"] == "done")
            .count(),
        1,
        "{r:?}"
    );
    assert!(r[2].as_array().unwrap().contains(&json!(60000)), "{r:?}");
}

fn assert_unknown_outcome(reply: &Value, op: &str) {
    assert_eq!(reply["decision"], "deny", "{reply}");
    let message = reply["message"].as_str().unwrap();
    for needle in [
        op,
        "may still take effect",
        "Do not repeat",
        "action status",
    ] {
        assert!(message.contains(needle), "{needle:?} missing: {message}");
    }
    assert!(
        !message.contains("Retry"),
        "an unknown outcome must not invite a retry: {message}"
    );
}

fn late_start(mode: &str) -> Option<Vec<Value>> {
    fake_scaled_with(
        mode,
        0.01,
        json!({}),
        &[
            json!({"kind":"command","text":"First request"}),
            json!({"args":{"action":"start"}}),
            // Queued behind the late start, so its reply has arrived when this returns.
            json!({"tool":"read","args":{}}),
            json!({"args":{"action":"start"}}),
            json!({"kind":"core"}),
            json!({"kind":"serve-spawns"}),
        ],
    )
}

fn assert_late_start(r: &[Value], second_request: Value) {
    assert_unknown_outcome(&r[1], "start");
    assert_eq!(r[2]["decision"], "allow", "{r:?}");
    assert_eq!(r[3]["result"]["request"], second_request, "{r:?}");
    let starts: Vec<_> = r[4]
        .as_array()
        .unwrap()
        .iter()
        .filter(|call| call["op"] == "start")
        .collect();
    assert_eq!(
        starts.len(),
        2,
        "the adapter must not retry on its own: {r:?}"
    );
    assert_eq!(r[5], 1, "a late start must not stop the core: {r:?}");
}

#[test]
fn opencode_late_start_success_uses_up_its_request() {
    let Some(r) = late_start("late-start-ok") else {
        return;
    };
    assert_late_start(&r, Value::Null);
}

#[test]
fn opencode_late_start_refusal_keeps_its_request() {
    let Some(r) = late_start("late-start-refused") else {
        return;
    };
    assert_late_start(&r, json!("First request"));
}

#[test]
fn opencode_late_answer_reports_an_unknown_outcome() {
    let Some(r) = fake_scaled_with(
        "late-answer",
        0.01,
        json!({}),
        &[
            json!({"args":{"action":"answer","question":"D2","text":"CSV"}}),
            json!({"args":{"action":"status"}}),
            json!({"kind":"core"}),
            json!({"kind":"serve-spawns"}),
        ],
    ) else {
        return;
    };
    assert_unknown_outcome(&r[0], "answer");
    assert_eq!(r[1]["result"]["ok"], true, "{r:?}");
    let answers = r[2]
        .as_array()
        .unwrap()
        .iter()
        .filter(|call| call["op"] == "answer")
        .count();
    assert_eq!(answers, 1, "{r:?}");
    assert_eq!(r[3], 1, "{r:?}");
}

fn assert_lookup_timeout(reply: &Value) {
    assert_eq!(reply["decision"], "deny", "{reply}");
    let message = reply["message"].as_str().unwrap();
    assert!(
        message.contains("did not return the session within 5 s") && message.contains("Retry"),
        "{message}"
    );
}

#[test]
fn opencode_stalled_session_lookup_denies_a_tool_call_without_the_core() {
    let Some(r) = fake_scaled_with(
        "valid",
        0.1,
        json!({"stallLookups":true,"scaleSignals":true}),
        &[
            json!({"tool":"write","args":{"filePath":"src/lib.rs"},"deadline":8000}),
            json!({"kind":"core"}),
        ],
    ) else {
        return;
    };
    assert_lookup_timeout(&r[0]);
    assert_eq!(r[1], json!([]), "nothing reaches the core: {r:?}");
}

#[test]
fn opencode_honors_a_valid_budget_announced_after_timeout() {
    let Some(r) = fake_scaled_with(
        "late-budget",
        0.01,
        json!({}),
        &[
            json!({"args":{"action":"done"},"deadline":3000}),
            json!({"kind":"timers"}),
            json!({"kind":"serve-spawns"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["result"]["step"], "fixture-step", "{r:?}");
    assert!(r[1].as_array().unwrap().contains(&json!(600000)), "{r:?}");
    assert_eq!(r[2], 1, "{r:?}");
}

#[test]
fn opencode_rejects_an_invalid_budget_announced_after_timeout() {
    let Some(r) = fake_scaled_with(
        "late-invalid-budget",
        0.01,
        json!({}),
        &[json!({"args":{"action":"done"},"deadline":2000})],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "deny", "{r:?}");
    assert_recovery_message(&r[0]);
}

#[test]
fn opencode_delivers_a_late_wake_and_its_late_nudge_once() {
    let Some(r) = fake_scaled_with(
        "late-away-wake",
        0.01,
        json!({}),
        &[
            json!({"kind":"turn-and-wake","deadline":3000}),
            json!({"kind":"core"}),
        ],
    ) else {
        return;
    };
    let prompts = r[0].as_array().unwrap();
    assert_eq!(prompts.len(), 1, "{r:?}");
    assert!(
        prompts[0]["text"].as_str().unwrap().contains("D1: CSV"),
        "{r:?}"
    );
    assert_eq!(
        r[1].as_array()
            .unwrap()
            .iter()
            .filter(|call| call["op"] == "turn-ended")
            .count(),
        2,
        "{r:?}"
    );
}

#[test]
fn opencode_requires_an_explicit_allow() {
    for mode in [
        "missing-decision",
        "unknown-decision",
        "truthy-ok",
        "missing-ok",
    ] {
        let Some(r) = fake(
            mode,
            &[json!({"tool":"write","args":{"filePath":"src/lib.rs"}})],
        ) else {
            return;
        };
        assert_eq!(r[0]["decision"], "deny", "{mode}: {r:?}");
        assert!(!r[0]["message"].as_str().unwrap().is_empty());
    }
}
#[test]
fn opencode_command_and_turn_requests_time_out() {
    let repo = open_run_repo();
    let Some(r) = fake_scaled_in(
        "silent-command",
        0.01,
        json!({"manualClock":true}),
        &repo,
        &[json!({"kind":"command"}), json!({"tool":"write","args":{}})],
    ) else {
        return;
    };
    assert_recovery_message(&r[0]);
    assert_eq!(r[1]["decision"], "allow", "a stopped core is down: {r:?}");
    let Some(r) = fake_scaled_in(
        "silent-turn-ended",
        0.01,
        json!({"manualClock":true}),
        &repo,
        &[json!({"kind":"turn"}), json!({"tool":"write","args":{}})],
    ) else {
        return;
    };
    assert_eq!(r[0], json!([]));
    assert_eq!(r[1]["decision"], "allow", "a stopped core is down: {r:?}");
}
#[test]
fn opencode_rejects_invalid_or_repeated_reply_budget_lines() {
    for mode in [
        "double-budget",
        "double-publication-budget",
        "work-after-publication",
        "unknown-budget-phase",
        "budget-zero",
        "budget-fraction",
        "budget-overflow",
        "budget-string",
    ] {
        let Some(r) = fake(
            mode,
            &[json!({"args":{"action":"start","request":"Edit README.md"}})],
        ) else {
            return;
        };
        assert_recovery_message(&r[0]);
    }
}

#[test]
fn opencode_unannounced_done_uses_the_standard_preflight_limit() {
    let Some(r) = fake_scaled_with(
        "silent-done",
        0.01,
        json!({"realFirst":1}),
        &[
            json!({"args":{"action":"done"},"deadline":9000}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_recovery_message(&r[0]);
    assert!(
        r[0]["message"]
            .as_str()
            .unwrap()
            .contains("next before retrying done"),
        "{r:?}"
    );
    assert_failure_cause(r[0]["message"].as_str().unwrap(), Some(TIMEOUT));
    assert_eq!(r[1], json!([60000, 0, 10000, 60000]), "{r:?}");
}

#[test]
fn opencode_done_has_a_longer_but_finite_request_deadline() {
    let Some(r) = fake_scaled_with(
        "budgeted-silent-done",
        0.01,
        json!({"coreLatency":200,"realTimeouts":[10000],"realFirst":1}),
        &[
            json!({"args":{"action":"done"},"deadline":12000}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_recovery_message(&r[0]);
    // The last limit is the first answer of the second process: while done runs its checks, the
    // plugin asks it for status to show the running check in the session title.
    assert_eq!(
        r[1],
        json!([60000, 0, 10000, 600000, 60000, 60000]),
        "{r:?}"
    );
}

/// A git on PATH that sleeps once, on the first call after repository discovery.
/// It lives outside every checkout, so the core's trusted lookup keeps it.
#[cfg(unix)]
fn slow_preflight_git(
    label: &str,
    delay: &str,
) -> (adlc_conformance::fixture::Scratch, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let real = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
    let dir = adlc_conformance::fixture::Scratch::temp(&format!("adlc-slow-git-{label}"));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let marker = dir.join("delay-once");
    std::fs::write(&marker, []).unwrap();
    let script = format!(
        "#!/bin/sh\ncase \" $* \" in *\" rev-parse \"*|*\" symbolic-ref \"*) ;; *)\n  if /bin/rm \"{}\" 2>/dev/null; then /bin/sleep {delay}; fi ;;\nesac\nexec \"{real}\" \"$@\"\n",
        marker.display()
    );
    let git = dir.join("git");
    support::write_executable(&git, &script, 0o755);
    (dir, marker)
}

#[cfg(unix)]
fn slow_preflight_start(label: &str, repo: &Path, request: &str) -> Option<(Vec<Value>, bool)> {
    let (dir, marker) = slow_preflight_git(label, "1");
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    // Start's first timer scales to one second; the phased Git window scales to two. The
    // judge subagent answers through the harness.
    let replies = drive(
        label,
        Path::new(BIN),
        repo,
        &[
            json!({"judge":"add","args":{"action":"start","request":request},"harness":{
                "clockScale":0.1,"realFirst":1,"realTimeouts":[20000],"coreEnv":{
                    "PATH":path,
                    "ADLC_NEXT_STEP_TABLE":"signals-fixture"
                }
            }}),
            json!({"kind":"timers"}),
        ],
    );
    let delayed = !marker.exists();
    drop(dir);
    Some((replies?, delayed))
}

#[cfg(unix)]
#[test]
fn opencode_start_with_a_slow_git_preflight_gets_its_budget_before_the_first_timer() {
    let repo = scratch_repo("shim-slow-preflight");
    let Some((replies, delayed)) = slow_preflight_start("slow-preflight", &repo, "Edit README.md")
    else {
        return;
    };
    assert!(delayed, "the git preflight was not delayed: {replies:?}");
    assert_eq!(replies[0]["result"]["ok"], true, "{replies:?}");
    let timers = replies[1].as_array().unwrap();
    assert!(timers.contains(&json!(20_000)), "{timers:?}");
    // The core makes no model call at start, so it sends no judge window.
    assert!(!timers.contains(&json!(155_000)), "{timers:?}");
}

#[cfg(unix)]
struct StuckGit {
    dir: adlc_conformance::fixture::Scratch,
}

#[cfg(unix)]
impl StuckGit {
    fn new(discovery: bool) -> Self {
        let (dir, marker) = slow_preflight_git("stuck", "1");
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_owned();
        let trigger = if discovery {
            // The plugin first sends tool-before, which discovers the repo too.
            // Stall the following discovery, belonging to start itself. Trusted git runs with
            // only the PATH folders that hold git, which on macOS do not hold rm or sleep.
            format!(
                "*\" rev-parse --show-toplevel --git-common-dir \"*)\n if test ! -e \"{}\"; then : > \"{}\"; else if /bin/rm \"{}\" 2>/dev/null; then echo $$ > \"{}\"; exec /bin/sleep 20; fi; fi ;;",
                dir.join("seen").display(),
                dir.join("seen").display(),
                marker.display(),
                dir.join("pid").display()
            )
        } else {
            format!(
                "*\" rev-parse \"*|*\" symbolic-ref \"*) ;; *)\n if /bin/rm \"{}\" 2>/dev/null; then echo $$ > \"{}\"; exec /bin/sleep 20; fi ;;",
                marker.display(),
                dir.join("pid").display()
            )
        };
        let script =
            format!("#!/bin/sh\ncase \" $* \" in {trigger}\nesac\nexec \"{real}\" \"$@\"\n");
        support::write_executable(&dir.join("git"), &script, 0o755);
        Self { dir }
    }
    fn after_run_dir() -> Self {
        let (dir, marker) = slow_preflight_git("stuck-after-run", "1");
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_owned();
        let script = format!(
            r##"#!/bin/sh
printf '%s\n' "$*" >> "{}"
case " $* " in
 *" cat-file -t "*)
  if /bin/rm "{}" 2>/dev/null; then
   for folder in "$PWD"/.git/adlc-next/runs/T-*; do
    test -d "$folder" || exit 3
    run=${{folder##*/}}
    "{real}" update-ref "refs/adlc/cert/$run" HEAD || exit 4
    echo "refs/adlc/cert/$run" > "{}"
    echo $$ > "{}"
    exec /bin/sleep 20
   done
  fi ;;
esac
exec "{real}" "$@"
"##,
            dir.join("calls").display(),
            marker.display(),
            dir.join("created-ref").display(),
            dir.join("pid").display()
        );
        support::write_executable(&dir.join("git"), &script, 0o755);
        Self { dir }
    }
    fn after_repair(late: bool) -> Self {
        let (dir, marker) = slow_preflight_git("stuck-after-repair", "1");
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_owned();
        let trigger = if late {
            "rev-parse --verify -q HEAD^{commit}"
        } else {
            "status --porcelain"
        };
        let script = format!(
            r##"#!/bin/sh
case " $* " in
 *" commit "*)
  "{real}" "$@"
  code=$?
  if test "$code" -eq 0; then : > "{}"; fi
  exit "$code" ;;
 *" {trigger} "*)
  if test -e "{}" && /bin/rm "{}" 2>/dev/null; then
   echo $$ > "{}"
   exec /bin/sleep 20
  fi ;;
esac
exec "{real}" "$@"
"##,
            dir.join("repaired").display(),
            dir.join("repaired").display(),
            marker.display(),
            dir.join("pid").display()
        );
        support::write_executable(&dir.join("git"), &script, 0o755);
        Self { dir }
    }
    fn abort_read(trigger: &str, signal: bool) -> Self {
        let (dir, marker) = slow_preflight_git("abort-read", "1");
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_owned();
        let abort = if signal {
            "kill -KILL $$"
        } else {
            "exec /bin/sleep 20"
        };
        let script = format!(
            "#!/bin/sh\ncase \" $* \" in *\" rev-parse \"*|*\" config --includes \"*) printf '%s\\n' \"$*\" >> \"{}\" ;; esac\ncase \" $* \" in\n *\" {trigger} \"*)\n  if /bin/rm \"{}\" 2>/dev/null; then echo $$ > \"{}\"; {abort}; fi ;;\nesac\nexec \"{real}\" \"$@\"\n",
            dir.join("calls").display(),
            marker.display(),
            dir.join("pid").display()
        );
        support::write_executable(&dir.join("git"), &script, 0o755);
        Self { dir }
    }
    fn alive(&self) -> bool {
        let pid =
            std::fs::read_to_string(self.dir.join("pid")).expect("wrapper must write its pid");
        std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .output()
            .unwrap()
            .status
            .success()
    }
}

#[cfg(unix)]
impl Drop for StuckGit {
    fn drop(&mut self) {
        if let Ok(pid) = std::fs::read_to_string(self.dir.join("pid")) {
            let process = std::process::Command::new("ps")
                .args(["-p", pid.trim(), "-o", "args="])
                .output();
            if process.is_ok_and(|out| {
                let args = String::from_utf8_lossy(&out.stdout);
                matches!(args.trim(), "sleep 20" | "/bin/sleep 20")
            }) {
                let _ = std::process::Command::new("kill")
                    .args(["-9", pid.trim()])
                    .output();
            }
        }
    }
}

#[cfg(unix)]
fn assert_stuck_git_is_stopped(discovery: bool) {
    let repo = scratch_repo(if discovery {
        "stuck-discovery"
    } else {
        "stuck-preflight"
    });
    let wrapper = StuckGit::new(discovery);
    let path = format!(
        "{}:{}",
        wrapper.dir.display(),
        std::env::var("PATH").unwrap()
    );
    let started = std::time::Instant::now();
    let Some(replies) = drive(
        "stuck-git",
        Path::new(BIN),
        &repo,
        &[
            json!({"judge":"add","args":{"action":"start","request":"Edit README.md"},"harness":{"coreEnv":{"PATH":path}}}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{replies:?}"
    );
    assert!(!wrapper.alive(), "the stuck git child is still running");
    assert_eq!(
        replies[0]["result"]["refusal"]["code"], "start-git-timeout",
        "{replies:?}"
    );
    assert!(
        replies[1].as_array().unwrap().contains(&json!(20_000)),
        "{replies:?}"
    );
    let runs = repo.join(".git/adlc-next/runs");
    assert!(!runs.exists() || std::fs::read_dir(runs).unwrap().next().is_none());
    let refs = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["for-each-ref", "refs/adlc"])
        .output()
        .unwrap();
    assert!(refs.status.success());
    assert!(refs.stdout.is_empty(), "new refs remain: {refs:?}");
    drop(wrapper);
    if !discovery {
        let Some(retry) = drive(
            "after-stuck-git",
            Path::new(BIN),
            &repo,
            &[json!({"judge":"add","args":{"action":"start","request":"Edit README.md"}})],
        ) else {
            return;
        };
        assert_eq!(retry[0]["result"]["ok"], true, "{retry:?}");
    }
}

#[cfg(unix)]
fn committed_start_repo(label: &str) -> adlc_conformance::fixture::Scratch {
    let repo = scratch_repo(label);
    // A successful start records evidence; keep it independent of any signing key.
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"}}"#,
    )
    .unwrap();
    for args in [
        &["add", ".adlc/config.json"][..],
        &["commit", "--quiet", "-m", "Synthetic base"],
    ] {
        let out = adlc_conformance::test_env::git()
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    repo
}

#[cfg(unix)]
#[test]
fn opencode_start_refuses_a_signaled_head_read() {
    let repo = committed_start_repo("signaled-head");
    let wrapper = StuckGit::abort_read("rev-parse --verify --quiet HEAD", true);
    let path = format!(
        "{}:{}",
        wrapper.dir.display(),
        std::env::var("PATH").unwrap()
    );
    // A request answers this read from its object batch, with no git process to signal. A core that
    // runs with a variable that steers git's ref reads leaves the read to its own git process.
    let Some(replies) = drive(
        "signaled-head",
        Path::new(BIN),
        &repo,
        &[
            json!({"args":{"action":"start","request":"Edit README.md"},"harness":{"coreEnv":{"PATH":path,"ADLC_NEXT_STEP_TABLE":"signals-fixture","GIT_REF_PARANOIA":"1"}}}),
        ],
    ) else {
        return;
    };
    assert!(
        wrapper.dir.join("pid").exists(),
        "HEAD read was not reached: {replies:?}; wrapper {} calls: {}",
        wrapper.dir.display(),
        std::fs::read_to_string(wrapper.dir.join("calls")).unwrap_or_default()
    );
    assert_eq!(replies[0]["result"]["ok"], false, "{replies:?}");
    assert_eq!(
        replies[0]["result"]["refusal"]["code"], "signals-diff",
        "{replies:?}"
    );
    let message = replies[0]["result"]["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("starting commit"), "{message}");
    let runs = repo.join(".git/adlc-next/runs");
    assert!(!runs.exists() || std::fs::read_dir(runs).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn opencode_start_kills_stuck_discovery_and_leaves_no_run() {
    assert_stuck_git_is_stopped(true);
}

#[cfg(unix)]
#[test]
fn opencode_start_preserves_completed_repair_after_a_clean_read_timeout() {
    assert_repair_timeout(false);
}

#[cfg(unix)]
fn assert_repair_timeout(late: bool) {
    let repo = scratch_repo("stuck-after-repair");
    std::fs::create_dir(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"}}"#,
    )
    .unwrap();
    std::fs::write(repo.join(".gitignore"), ".adlc/*\n").unwrap();
    for args in [
        &["add", ".gitignore"][..],
        &["add", "-f", ".adlc/config.json"],
        &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic base"],
    ] {
        let out = adlc_conformance::test_env::git()
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let original = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap()
        .stdout;
    let wrapper = StuckGit::after_repair(late);
    let path = format!(
        "{}:{}",
        wrapper.dir.display(),
        std::env::var("PATH").unwrap()
    );
    let Some(replies) = drive(
        "stuck-after-repair",
        Path::new(BIN),
        &repo,
        &[
            json!({"judge":"add","args":{"action":"start","request":"Edit README.md"},"harness":{"coreEnv":{"PATH":path,"ADLC_NEXT_STEP_TABLE":"signals-fixture"}}}),
        ],
    ) else {
        return;
    };
    assert!(
        wrapper.dir.join("pid").exists(),
        "clean read was not reached: {replies:?}"
    );
    assert!(!wrapper.alive(), "the stuck git child is still running");
    let marker = repo.join(".git/adlc-next-run-documents-repair.pending");
    assert!(marker.is_file(), "the repair marker must remain pending");
    let runs = repo.join(".git/adlc-next/runs");
    assert!(!runs.exists() || std::fs::read_dir(runs).unwrap().next().is_none());
    let refs = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["for-each-ref", "refs/adlc"])
        .output()
        .unwrap();
    assert!(refs.status.success());
    assert!(refs.stdout.is_empty(), "{refs:?}");
    assert_eq!(
        replies[0]["result"]["refusal"]["code"], "start-git-timeout",
        "{replies:?}"
    );
    let message = replies[0]["result"]["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("repaired and committed .gitignore"),
        "{message}"
    );
    let next = replies[0]["result"]["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("pending"), "{next}");
    let repaired = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap()
        .stdout;
    assert_ne!(original, repaired);
    drop(wrapper);
    let Some(retry) = drive(
        "after-stuck-repair",
        Path::new(BIN),
        &repo,
        &[
            json!({"judge":"add","args":{"action":"start","request":"Edit README.md"},"harness":{"coreEnv":{"ADLC_NEXT_STEP_TABLE":"signals-fixture"}}}),
        ],
    ) else {
        return;
    };
    assert_eq!(retry[0]["result"]["ok"], true, "{retry:?}");
    assert!(!marker.exists(), "retry must clear the repair marker");
    let after = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap()
        .stdout;
    assert_eq!(repaired, after, "retry must not commit the repair again");
}

#[cfg(unix)]
#[test]
fn opencode_start_cleans_new_run_and_refs_after_a_stuck_base_read() {
    let repo = scratch_repo("stuck-start-base");
    let commit = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["commit", "--quiet", "--allow-empty", "-m", "Synthetic base"])
        .output()
        .unwrap();
    assert!(commit.status.success(), "{commit:?}");
    let wrapper = StuckGit::after_run_dir();
    let path = format!(
        "{}:{}",
        wrapper.dir.display(),
        std::env::var("PATH").unwrap()
    );
    let Some(replies) = drive(
        "stuck-start-base",
        Path::new(BIN),
        &repo,
        &[
            json!({"judge":"add","args":{"action":"start","request":"Edit README.md"},"harness":{"coreEnv":{"PATH":path}}}),
        ],
    ) else {
        return;
    };
    assert!(
        wrapper.dir.join("pid").exists(),
        "wrapper did not reach the base read: {replies:?}; calls: {}",
        std::fs::read_to_string(wrapper.dir.join("calls")).unwrap_or_default()
    );
    assert!(!wrapper.alive(), "the stuck git child is still running");
    let created = std::fs::read_to_string(wrapper.dir.join("created-ref"))
        .expect("the wrapper must create a ref after the run folder");
    assert_eq!(
        replies[0]["result"]["refusal"]["code"], "start-git-timeout",
        "{replies:?}"
    );
    let runs = repo.join(".git/adlc-next/runs");
    assert!(
        !runs.exists() || std::fs::read_dir(runs).unwrap().next().is_none(),
        "run folder or state remains"
    );
    let refs = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args(["for-each-ref", "refs/adlc"])
        .output()
        .unwrap();
    assert!(refs.status.success());
    assert!(
        refs.stdout.is_empty(),
        "new ref {created} remains: {refs:?}"
    );
    drop(wrapper);
    let Some(retry) = drive(
        "after-stuck-base",
        Path::new(BIN),
        &repo,
        &[json!({"judge":"add","args":{"action":"start","request":"Edit README.md"}})],
    ) else {
        return;
    };
    assert_eq!(retry[0]["result"]["ok"], true, "{retry:?}");
}

#[test]
fn opencode_fast_start_without_judge_gets_only_git_window() {
    let repo = scratch_repo("fast-start-no-judge");
    let Some(replies) = drive(
        "fast-start-no-judge",
        Path::new(BIN),
        &repo,
        &[
            // The plugin option off keeps the conservative path: no judge at all, not even through the harness.
            json!({"args":{"action":"start","request":"Edit README.md"},"harness":{"config":{"judgeDispatch":false}}}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_eq!(replies[0]["result"]["ok"], true, "{replies:?}");
    let signals: Value = serde_json::from_slice(
        &std::fs::read(
            repo.join(".git/adlc-next/runs")
                .join(replies[0]["result"]["run"].as_str().unwrap())
                .join("signals.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let reasons: Vec<_> = signals["signals"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["reason"].as_str())
        .collect();
    assert!(
        reasons.iter().any(|r| r.contains("judge not configured")),
        "{signals}"
    );
    assert!(signals.get("startJudge").is_none(), "{signals}");
    let timers = replies[1].as_array().unwrap();
    assert_eq!(
        timers.iter().filter(|t| **t == json!(20_000)).count(),
        1,
        "{timers:?}"
    );
    assert!(!timers.contains(&json!(25_000)), "{timers:?}");
    assert!(!timers.contains(&json!(155_000)), "{timers:?}");
    assert!(!timers.contains(&json!(600_000)), "{timers:?}");
}

#[test]
fn opencode_queued_write_and_turn_get_deadlines_after_slow_done() {
    let Some(r) = fake_scaled_with(
        "slow-done-short",
        0.01,
        json!({"firstReplyLatency":500,"realTimeouts":[60000]}),
        &[
            json!({"kind":"queued-behind-done","turn":true,"deadline":12000}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["done"]["result"]["ok"], true, "{r:?}");
    assert_eq!(r[0]["write"]["decision"], "allow", "{r:?}");
    assert!(r[0]["elapsed"].as_u64().unwrap() >= 30000, "{r:?}");
    assert_eq!(r[0]["prompts"][0]["sessionID"], "turn-session", "{r:?}");
    assert_eq!(r[0]["prompts"][0]["text"], "Queued turn answered.", "{r:?}");
    assert_eq!(r[1][0], 60000, "{r:?}");
    assert_eq!(r[1][2], 10000, "{r:?}");
    assert_eq!(r[1][3], 600000, "{r:?}");
}

#[test]
fn opencode_later_hook_rejections_do_not_stall_done() {
    let Some(r) = fake_scaled_with(
        "valid",
        0.01,
        json!({"realTimeouts":[10000,600000],"coreLatency":200}),
        &[
            json!({"tool":"read","args":{"rejectAfterCheck":true}}),
            json!({"args":{"action":"done"},"deadline":10000}),
            json!({"kind":"core"}),
            json!({"kind":"timers"}),
            json!({"args":{"action":"done"}}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert!(r[0]["message"].as_str().unwrap().contains("later hook"));
    for reply in [&r[1], &r[4]] {
        assert_eq!(reply["result"]["step"], "fixture-step", "{r:?}");
    }
    let core = r[2].as_array().unwrap();
    assert_eq!(core.len(), 3, "{r:?}");
    assert!(core.iter().all(|r| r["replyBudget"] == true), "{r:?}");
    assert_eq!(core[1]["op"], "tool-before", "{r:?}");
    assert_eq!(core[2]["op"], "done", "{r:?}");
    // Include the done's before-hook wait, but exclude its fake-core round trip.
    let held = core[2]["sent"].as_u64().unwrap()
        - core[0]["answered"].as_u64().unwrap()
        - (core[1]["answered"].as_u64().unwrap() - core[1]["sent"].as_u64().unwrap());
    assert!(
        held < 150000,
        "orphaned admission outlived the 120 s done cap: {r:?}"
    );
    assert!(
        !r[5].as_array().unwrap().contains(&json!(10)),
        "a stale entry stalled a second done: {r:?}"
    );
}

#[test]
fn opencode_done_waits_past_ten_seconds_for_an_admitted_write() {
    // The write takes 40 scaled seconds. Only the first timer, the first-answer wait, uses real time.
    let Some(r) = fake_scaled_with(
        "valid",
        0.01,
        json!({"firstReplyLatency":500,"realFirst":1}),
        &[
            json!({"kind":"slow-admitted-write","delay":400,"deadline":7000}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["order"], json!(["write", "done"]), "{r:?}");
    assert!(
        r[0]["elapsed"].as_u64().unwrap() >= 30000,
        "done stopped waiting at the 10 s prune: {r:?}"
    );
    assert_eq!(r[0]["done"]["result"]["step"], "fixture-step", "{r:?}");
    assert_eq!(r[1][0], 60000, "{r:?}");
    assert!(r[1].as_array().unwrap().contains(&json!(600000)), "{r:?}");
}

#[test]
fn opencode_execute_wrappers_do_not_deadlock_nested_done() {
    let Some(r) = fake(
        "valid",
        &[
            json!({"kind":"nested"}),
            json!({"kind":"tool-options"}),
            json!({"kind":"timers"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["result"]["result"]["step"], "fixture-step", "{r:?}");
    assert_eq!(r[1]["codemode"], false, "{r:?}");
    assert!(
        !r[2].as_array().unwrap().contains(&json!(10)),
        "done waited on its execute wrapper: {r:?}"
    );
}
#[test]
fn opencode_allows_a_write_inside_the_core_packet() {
    let repo = scratch_repo("allowed-write");
    let Some(r) = drive(
        "allowed-start",
        Path::new(BIN),
        &repo,
        &[json!({"judge":"add","args":{"action":"start","request":"Synthetic change"}})],
    ) else {
        return;
    };
    let run = r[0]["result"]["run"]
        .as_str()
        .unwrap_or_else(|| panic!("{r:?}"));
    let run_folder = adlc_evidence::run_folder::name(run, None);
    let path = format!(".adlc/changes/{run_folder}/spec.md");
    let Some(r) = drive(
        "allowed-write",
        Path::new(BIN),
        &repo,
        &[
            json!({"tool":"write","args":{"filePath":path,"content":"done"},"write":repo.join(&path)}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "{r:?}");
    assert_eq!(std::fs::read_to_string(repo.join(path)).unwrap(), "done\n");
}
#[test]
fn opencode_queues_a_prompt_when_synthetic_delivery_fails() {
    let repo = scratch_repo("nudge-fallback");
    let Some(r) = drive(
        "nudge-fallback",
        Path::new(BIN),
        &repo,
        &[
            json!({"judge":"add","harness":{"syntheticFails":true},"args":{"action":"start","request":"Synthetic change"}}),
            json!({"kind":"turn"}),
            json!({"kind":"turn","session":"unrelated"}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[1][0]["kind"], "prompt", "{r:?}");
    assert_eq!(r[1][0]["sessionID"], "s-1");
    assert_eq!(r[1][0]["delivery"], "queue");
    assert!(r[1][0]["text"].as_str().unwrap().contains("`plan`"));
    assert_eq!(r[2], json!([]));
}

fn approval_prompt() -> Value {
    json!({"questions":[{"question":"Approve the plan?","header":"Plan approval",
        "options":[{"label":"Approve"},{"label":"Change"}]}]})
}
fn answered(answer: &str) -> Value {
    json!({"output":{"answers":[[answer]]},"content":[{"type":"text","text":"harness text"}]})
}
#[test]
fn opencode_forwards_an_answered_approval_prompt_and_shows_the_core_text() {
    let other = json!({"questions":[{"question":"Which name?","header":"Owner question","options":[{"label":"A"}]}]});
    let Some(r) = fake_scaled_with(
        "ok",
        1.0,
        json!({"chatLatency":1200}),
        // Each approval child takes longer than the action's limit; its time is not counted.
        &[
            json!({"tool":"question","args":approval_prompt(),"result":answered("Approve"),"deadline":1000}),
            json!({"tool":"question","args":other,"result":answered("A"),"deadline":1000}),
            json!({"tool":"question","args":approval_prompt(),"result":answered("Approve"),"status":"error","deadline":1000}),
            json!({"tool":"read","args":{"filePath":"notes.md"},"result":answered("Approve"),"deadline":1000}),
        ],
    ) else {
        return;
    };
    assert_eq!(
        r[0]["result"]["content"],
        json!([{"type":"text","text":"chat s-1 [[\"Approve\"]]"}]),
        "{}",
        r[0]
    );
    for reply in &r[1..] {
        assert_eq!(
            reply["result"]["content"][0]["text"], "harness text",
            "{reply}"
        );
    }
}
#[test]
fn opencode_keeps_the_harness_result_when_approve_chat_fails() {
    let Some(r) = fake_scaled_with(
        "chat-junk",
        1.0,
        json!({"chatLatency":2500}),
        &[json!({"tool":"question","args":approval_prompt(),"result":answered("Approve")})],
    ) else {
        return;
    };
    assert_eq!(r[0]["decision"], "allow", "{}", r[0]);
    assert_eq!(r[0]["result"]["content"][0]["text"], "harness text");
}
