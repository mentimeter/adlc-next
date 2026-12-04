use crate::{engine::Engine, steps, testutil};
use serde_json::{Value, json};
use std::path::Path;

const COMMAND: &str = "git add README.md && git commit -m \"Docs\"";
const REASON: &str = "The pre-commit hook formats the docs.";
const YES: &str = "Yes, run this commit with its hooks";

struct Fixture {
    _scratch: testutil::Scratch,
    _settings: crate::settings::TestSettingsGuard,
    top: std::path::PathBuf,
    run: String,
}

fn engine(top: &Path) -> Engine {
    let table = steps::StepTable::new(vec![steps::minimal_step()]).unwrap();
    Engine::new(top.to_path_buf(), table)
}

fn write_hook(top: &Path, body: &str) {
    std::fs::create_dir_all(top.join(".git/hooks")).unwrap();
    testutil::write_executable(&top.join(".git/hooks/pre-commit"), body, 0o755);
}

/// A run at `minimal` with a pre-commit hook and a changed README.md.
fn fixture(label: &str) -> Fixture {
    let scratch = testutil::temp_repo(label);
    let top = scratch.to_path_buf();
    let settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    std::fs::write(top.join("README.md"), "Docs\n").unwrap();
    testutil::git(&top, &["add", "README.md"]).unwrap();
    testutil::git(&top, &["commit", "-q", "-m", "Fixture"]).unwrap();
    write_hook(&top, "#!/bin/sh\ntouch hook-ran\n");
    let started =
        engine(&top).handle(&json!({"op":"start","session":"owner","request":"Edit README.md"}));
    assert_eq!(started["step"], "minimal", "{started}");
    let run = started["run"].as_str().unwrap().to_owned();
    // The adapter reports a root session on its first tool call.
    let root = engine(&top).handle(&json!({"op":"tool-before","session":"owner","tool":"read","args":{"filePath":"README.md"},"parentSession":null}));
    assert_eq!(root["ok"], true, "{root}");
    std::fs::write(top.join("README.md"), "Updated docs\n").unwrap();
    Fixture {
        _scratch: scratch,
        _settings: settings,
        top,
        run,
    }
}

impl Fixture {
    fn commit(&self, command: &str) -> Value {
        engine(&self.top).handle(&json!({"op":"tool-before","session":"owner","tool":"bash","args":{"command":command,"workdir":self.top}}))
    }

    fn confirm(&self, params: Value) -> Value {
        testutil::serve_once(
            &engine(&self.top),
            &json!({"op":"confirm","session":"owner","kind":super::KIND,"params":params,"reason":REASON}),
        )
    }

    fn ask(&self) -> Value {
        let prompt = self.confirm(json!({"command":COMMAND,"run":self.run}));
        assert_eq!(prompt["ok"], true, "{prompt}");
        prompt
    }

    fn click(&self, prompt: &Value, button: &str) -> Value {
        let repo = crate::git::discover(&self.top).unwrap();
        crate::confirm::chat(
            &repo,
            &json!({"session":"owner","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
        )
    }

    fn log(&self) -> String {
        let repo = crate::git::discover(&self.top).unwrap();
        std::fs::read_to_string(
            crate::state::run_dir(&repo.common_dir, &self.run).join("log.jsonl"),
        )
        .unwrap()
    }
}

#[test]
fn confirmed_commit_with_hooks_is_allowed_once() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let f = fixture("hooks-confirm-once");
    let denied = f.commit(COMMAND);
    assert_eq!(denied["decision"], "deny", "{denied}");
    let prompt = f.ask();
    let shown = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(
        shown.contains("Hooks that will run:\n- Hook file: .git/hooks/pre-commit\n"),
        "{shown}"
    );
    assert!(shown.contains(&format!("Command: {COMMAND}\n")), "{shown}");
    // The agent's reason comes last, after the checked facts.
    assert!(shown.ends_with(&format!("\nReason: {REASON}")), "{shown}");
    assert!(
        prompt["instruction"]
            .as_str()
            .unwrap()
            .contains("Show confirmPage unchanged"),
        "{prompt}"
    );
    // Asking alone allows nothing.
    assert_eq!(f.commit(COMMAND)["decision"], "deny");
    let confirmed = f.click(&prompt, YES);
    assert_eq!(confirmed["ok"], true, "{confirmed}");
    assert!(
        f.log().contains("\"kind\":\"commit-with-hooks\""),
        "{}",
        f.log()
    );
    let other = f.commit("git add README.md && git commit -m \"Other\"");
    assert_eq!(other["decision"], "deny", "only the exact command: {other}");
    let allowed = f.commit(COMMAND);
    assert_eq!(allowed["decision"], "allow", "{allowed}");
    assert!(f.log().contains("commit-with-hooks-used"), "{}", f.log());
    let again = f.commit(COMMAND);
    assert_eq!(again["decision"], "deny", "single use: {again}");
    // The same page cannot act twice.
    let replay = f.click(&prompt, YES);
    assert_ne!(replay["ok"], json!(true), "{replay}");
    assert_eq!(f.commit(COMMAND)["decision"], "deny");
}

#[test]
fn config_hooks_are_named_and_covered() {
    let f = fixture("hooks-confirm-config");
    std::fs::remove_file(f.top.join(".git/hooks/pre-commit")).unwrap();
    testutil::git(&f.top, &["config", "hook.fmt.command", "true"]).unwrap();
    testutil::git(&f.top, &["config", "hook.fmt.event", "pre-commit"]).unwrap();
    let prefixed = "git -c core.hooksPath=/dev/null add README.md && git -c core.hooksPath=/dev/null commit -m \"Docs\"";
    assert_eq!(f.commit(prefixed)["decision"], "deny");
    let prompt = f.confirm(json!({"command":prefixed,"run":f.run}));
    let shown = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap_or_else(|| panic!("{prompt}"));
    assert!(
        shown.contains("- Git config: hook.fmt.command true\n"),
        "{shown}"
    );
    assert_eq!(f.click(&prompt, YES)["ok"], true);
    assert_eq!(f.commit(prefixed)["decision"], "allow");
    assert_eq!(f.commit(prefixed)["decision"], "deny");
}

#[test]
fn changed_hooks_make_the_confirmation_stale() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let f = fixture("hooks-confirm-changed");
    let prompt = f.ask();
    write_hook(&f.top, "#!/bin/sh\ntouch other-hook-ran\n");
    let stale = f.click(&prompt, YES);
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
    assert_eq!(f.commit(COMMAND)["decision"], "deny");

    write_hook(&f.top, "#!/bin/sh\ntouch hook-ran\n");
    let prompt = f.ask();
    assert_eq!(f.click(&prompt, YES)["ok"], true);
    write_hook(&f.top, "#!/bin/sh\ntouch changed-after\n");
    let denied = f.commit(COMMAND);
    assert_eq!(denied["decision"], "deny", "{denied}");
}

#[test]
fn another_session_cannot_use_the_permission() {
    let f = fixture("hooks-confirm-session");
    let prompt = f.ask();
    assert_eq!(f.click(&prompt, YES)["ok"], true);
    let child = engine(&f.top).handle(&json!({"op":"tool-before","session":"child","tool":"bash","args":{"command":COMMAND,"workdir":f.top},"parentSession":"owner"}));
    assert_eq!(child["decision"], "deny", "{child}");
    assert_eq!(f.commit(COMMAND)["decision"], "allow");
}

#[test]
fn declined_or_relayed_confirmation_allows_nothing() {
    let f = fixture("hooks-confirm-declined");
    let prompt = f.ask();
    let declined = f.click(&prompt, "Do not run the hooks");
    assert_eq!(
        declined["refusal"]["code"], "confirmation-cancelled",
        "{declined}"
    );
    assert_eq!(f.commit(COMMAND)["decision"], "deny");
    f.ask();
    let relayed = testutil::serve_once(
        &engine(&f.top),
        &json!({"op":"confirm","session":"owner","kind":super::KIND,"reply":"Yes, go ahead","params":{"run":f.run}}),
    );
    assert_eq!(relayed["refusal"]["code"], "confirmation-kind", "{relayed}");
    assert_eq!(f.commit(COMMAND)["decision"], "deny");
}

#[test]
fn request_checks_the_command_and_the_hooks() {
    if adlc_conformance::test_env::in_git_isolated_child() {
        return;
    }
    let f = fixture("hooks-confirm-request");
    for params in [
        json!({"run":f.run}),
        json!({"run":f.run,"command":"npm test"}),
    ] {
        let reply = f.confirm(params);
        assert_eq!(reply["refusal"]["code"], "bad-request", "{reply}");
    }
    std::fs::remove_file(f.top.join(".git/hooks/pre-commit")).unwrap();
    let reply = f.confirm(json!({"command":COMMAND,"run":f.run}));
    assert_eq!(reply["refusal"]["code"], "confirmation-step", "{reply}");
}

#[test]
fn changed_config_hook_value_revokes_the_permission() {
    let f = fixture("hooks-confirm-config-value");
    testutil::git(&f.top, &["config", "hook.fmt.command", "true"]).unwrap();
    testutil::git(&f.top, &["config", "hook.fmt.event", "pre-commit"]).unwrap();
    let prompt = f.ask();
    assert_eq!(f.click(&prompt, YES)["ok"], true);
    // Same hook name, different command: the digest covers the value.
    testutil::git(&f.top, &["config", "hook.fmt.command", "false"]).unwrap();
    let denied = f.commit(COMMAND);
    assert_eq!(denied["decision"], "deny", "{denied}");
    testutil::git(&f.top, &["config", "hook.fmt.command", "true"]).unwrap();
    assert_eq!(f.commit(COMMAND)["decision"], "allow");
}

#[test]
fn changed_head_or_branch_revokes_the_permission() {
    let f = fixture("hooks-confirm-head");
    let prompt = f.ask();
    let shown = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap();
    assert!(shown.contains("HEAD: refs/heads/"), "{shown}");
    // HEAD moves between the page and the click.
    testutil::git(&f.top, &["commit", "-q", "--allow-empty", "-m", "Moved"]).unwrap();
    let stale = f.click(&prompt, YES);
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");

    // HEAD moves after the click.
    let prompt = f.ask();
    assert_eq!(f.click(&prompt, YES)["ok"], true);
    testutil::git(
        &f.top,
        &["commit", "-q", "--allow-empty", "-m", "Moved again"],
    )
    .unwrap();
    assert_eq!(f.commit(COMMAND)["decision"], "deny");

    // The branch changes after the click, at the same commit.
    let prompt = f.ask();
    assert_eq!(f.click(&prompt, YES)["ok"], true);
    let branch = String::from_utf8(
        adlc_conformance::test_env::git()
            .args(["symbolic-ref", "-q", "HEAD"])
            .current_dir(&f.top)
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    testutil::git(&f.top, &["update-ref", "refs/heads/other-branch", "HEAD"]).unwrap();
    testutil::git(&f.top, &["symbolic-ref", "HEAD", "refs/heads/other-branch"]).unwrap();
    assert_eq!(f.commit(COMMAND)["decision"], "deny");
    testutil::git(&f.top, &["symbolic-ref", "HEAD", branch.trim()]).unwrap();
    assert_eq!(f.commit(COMMAND)["decision"], "allow");
}
