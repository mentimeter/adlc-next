mod support;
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
    assert!(text.lines().count() < 100);
    assert!(text.contains("execute.before"), "a stub is not a shim");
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
        json!({"tools":["adlc_next"],"commands":["adlc-next"]})
    );
}
#[test]
fn opencode_shim_drives_a_run() {
    let repo = scratch_repo("shim-run");
    let Some(r) = drive(
        "run",
        Path::new(BIN),
        &repo,
        &[
            json!({"kind":"command","text":"Synthetic request"}),
            json!({"args":{"action":"start","request":"Synthetic request"}}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs","content":"x"}}),
            json!({"tool":"write","session":"child","parentSession":"s-1","args":{"filePath":"src/lib.rs","content":"x"}}),
            json!({"tool":"read","args":{"filePath":"README.md"}}),
            json!({"kind":"turn"}),
            json!({"kind":"turn","session":"unrelated"}),
            json!({"session":"s-2","args":{"action":"next"}}),
            json!({"kind":"turn","session":"s-1"}),
            json!({"kind":"turn","session":"s-2"}),
        ],
    ) else {
        return;
    };
    assert!(r[0].is_array(), "command was not registered: {r:?}");
    assert!(
        r[0][0]["text"]
            .as_str()
            .unwrap()
            .contains("Synthetic request"),
        "{r:?}"
    );
    assert_eq!(r[1]["result"]["step"], "stub-one", "{r:?}");
    for i in [2, 3] {
        assert_eq!(r[i]["decision"], "deny", "{r:?}");
        assert!(!r[i]["message"].as_str().unwrap().is_empty());
    }
    assert_eq!(r[4]["decision"], "allow");
    assert_eq!(r[5][0]["sessionID"], "s-1");
    assert_eq!(r[5][0]["resume"], true);
    assert_eq!(r[6], json!([]));
    assert_eq!(r[7]["result"]["run"], r[1]["result"]["run"]);
    assert_eq!(r[8], json!([]));
    assert_eq!(r[9][0]["sessionID"], "s-2");
    let state: Value = serde_json::from_str(
        &std::fs::read_to_string(
            repo.join(".git/adlc-next/runs")
                .join(r[1]["result"]["run"].as_str().unwrap())
                .join("state.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["capabilities"]["toolHook"], true);
    assert_eq!(state["capabilities"]["notifications"], false);
}
#[test]
fn opencode_done_waits_for_the_turns_other_calls() {
    let repo = scratch_repo("shim-done");
    // Start first to learn the synthetic run id; keep the same run across plugin processes.
    let Some(r) = drive(
        "done-start",
        Path::new(BIN),
        &repo,
        &[json!({"args":{"action":"start","request":"x"}})],
    ) else {
        return;
    };
    assert_eq!(r[0]["result"]["ok"], true, "{r:?}");
    let run = r[0]["result"]["run"].as_str().unwrap();
    let Some(r) = drive(
        "done-waits",
        Path::new(BIN),
        &repo,
        &[
            json!({"args":{"action":"done"}}),
            json!({"kind":"parallel","actions":[
                {"tool":"read","args":{"filePath":"README.md"},"delay":150,"write":repo.join(".adlc/changes").join(run).join("stub-one.md")},
                {"args":{"action":"done"}}
            ]}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[0]["result"]["refusal"]["code"], "not-ready", "{r:?}");
    assert_eq!(r[1][1]["result"]["step"], "stub-two", "{r:?}");
}
#[test]
fn opencode_core_that_exits_blocks_writes() {
    let repo = scratch_repo("shim-exit");
    // `true serve` exits immediately after a successful spawn.
    let Some(r) = drive(
        "exited",
        Path::new("/usr/bin/true"),
        &repo,
        &[
            json!({"kind":"pause"}),
            json!({"tool":"read","args":{}}),
            json!({"tool":"write","args":{"filePath":"src/lib.rs"}}),
        ],
    ) else {
        return;
    };
    assert_eq!(r[1]["decision"], "allow");
    assert_eq!(r[2]["decision"], "deny");
    assert!(r[2]["message"].as_str().unwrap().contains("install"));
}
