//! Setting up Claude Code: `enable --only`, doctor's `harness` and `claude-code-session`
//! lines, and the reason that `start` gives when the session-start hook did not run.
mod support;

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Bed {
    repo: PathBuf,
    home: PathBuf,
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Bed {
    fn new(label: &str) -> Self {
        let scratch = support::scratch_repo(label);
        let repo = scratch.path.clone();
        let home = repo.join("home");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(repo.join("tmp")).unwrap();
        Self {
            repo,
            home,
            _scratch: scratch,
        }
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        // Git must be on PATH, so that the core finds the repository.
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(Path::new(support::BIN).parent().unwrap().to_path_buf())
                .chain(std::env::split_paths(&inherited)),
        )
        .unwrap();
        Command::new(support::BIN)
            .args(args)
            .env_clear()
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("TMPDIR", self.repo.join("tmp"))
            .env("PATH", path)
            .envs(env.iter().copied())
            .current_dir(&self.repo)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn text(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn opencode(&self) -> PathBuf {
        self.home.join(".config/opencode")
    }

    fn claude(&self) -> PathBuf {
        self.home.join(".claude")
    }
}

#[test]
fn enable_only_claude_code_writes_no_opencode_file_and_makes_the_claude_folder() {
    let bed = Bed::new("setup-only-claude");
    assert!(!bed.claude().exists());
    let output = bed.run(&["enable", "--only", "claude-code"], &[]);
    let text = Bed::text(&output);
    assert!(output.status.success(), "{output:?}");
    assert!(
        text.contains("opencode: skipped (--only claude-code)"),
        "{text}"
    );
    assert!(text.contains("Restart Claude Code"), "{text}");
    assert!(!text.contains("Restart OpenCode"), "{text}");
    assert!(!bed.opencode().exists(), "{text}");
    assert!(bed.claude().join("adlc-next/hook.mjs").is_file(), "{text}");
    let settings: Value =
        serde_json::from_slice(&fs::read(bed.claude().join("settings.json")).unwrap()).unwrap();
    assert!(settings["hooks"]["SessionStart"].is_array(), "{settings}");
    assert!(bed.home.join(".claude.json").is_file());

    // A second run changes nothing.
    let again = Bed::text(&bed.run(&["enable", "--only", "claude-code"], &[]));
    assert!(!again.contains("Restart Claude Code"), "{again}");
}

#[test]
fn enable_only_claude_code_with_project_adds_the_repository_hooks() {
    let bed = Bed::new("setup-only-claude-project");
    let output = bed.run(&["enable", "--only", "claude-code", "--project"], &[]);
    assert!(output.status.success(), "{output:?}");
    assert!(bed.repo.join(".claude/settings.json").is_file());
    assert!(!bed.opencode().exists());
}

#[test]
fn enable_only_opencode_leaves_claude_code_alone() {
    let bed = Bed::new("setup-only-opencode");
    fs::create_dir_all(bed.claude()).unwrap();
    let output = bed.run(&["enable", "--only", "opencode"], &[]);
    let text = Bed::text(&output);
    assert!(output.status.success(), "{output:?}");
    assert!(
        text.contains("claude-code: skipped (--only opencode)"),
        "{text}"
    );
    assert!(text.contains("Restart OpenCode"), "{text}");
    assert!(!text.contains("Restart Claude Code"), "{text}");
    assert!(bed.opencode().join("plugins/adlc-next").exists(), "{text}");
    assert!(!bed.claude().join("adlc-next").exists(), "{text}");
    assert!(!bed.claude().join("settings.json").exists(), "{text}");
}

#[test]
fn enable_refuses_a_bad_only_value() {
    let bed = Bed::new("setup-only-usage");
    for args in [
        &["enable", "--only"][..],
        &["enable", "--only", "cursor"],
        &["enable", "--only", "opencode", "--project"],
        &["enable", "--only", "claude-code", "--only", "opencode"],
        &["disable", "--only", "claude-code"],
    ] {
        let output = bed.run(args, &[]);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("--only claude-code|opencode"), "{error}");
    }
    assert!(!bed.opencode().exists());
    assert!(!bed.claude().exists());
}

fn doctor(bed: &Bed, env: &[(&str, &str)]) -> String {
    Bed::text(&bed.run(&["doctor"], env))
}

#[test]
fn doctor_names_the_harness_in_use() {
    let bed = Bed::new("setup-doctor-harness");
    for (env, line) in [
        (&[][..], "harness: none detected"),
        (&[("OPENCODE", "1")], "harness: opencode (OPENCODE is set)"),
        (
            &[("CLAUDECODE", "1")],
            "harness: claude-code (CLAUDECODE is set)",
        ),
    ] {
        let text = doctor(&bed, env);
        assert!(text.lines().any(|l| l.starts_with(line)), "{env:?}: {text}");
    }
    let claude = doctor(&bed, &[("CLAUDECODE", "1")]);
    assert!(
        claude.contains("gateway: missing: AI_GATEWAY_API_KEY is not set. Fix: set AI_GATEWAY_API_KEY in the shell or app that starts Claude Code"),
        "{claude}"
    );
    let plain = doctor(&bed, &[]);
    assert!(
        plain.contains("in the shell or app that starts OpenCode"),
        "{plain}"
    );
    assert!(!plain.contains("claude-code-session:"), "{plain}");
}

#[test]
fn doctor_reports_a_missing_session_record_for_the_current_session() {
    let bed = Bed::new("setup-doctor-session");
    let no_hook = doctor(&bed, &[("CLAUDECODE", "1")]);
    assert!(
        no_hook.contains("claude-code-session: missing: this shell has no ADLC_NEXT_SESSION"),
        "{no_hook}"
    );
    assert!(no_hook.contains("enable --only claude-code"), "{no_hook}");

    let unrecorded = doctor(
        &bed,
        &[
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_SESSION_ID", "s-unrecorded"),
        ],
    );
    assert!(
        unrecorded.contains(
            "claude-code-session: missing: the adlc-next session-start hook did not record session `s-unrecorded`"
        ),
        "{unrecorded}"
    );

    // The session-start hook writes the record from Claude Code's launch environment.
    let mut hook = Command::new(support::BIN)
        .args(["hook", "session-start"])
        .env_clear()
        .env("HOME", &bed.home)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(&bed.repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    hook.stdin
        .take()
        .unwrap()
        .write_all(
            br#"{"session_id":"s-recorded","hook_event_name":"SessionStart","source":"startup"}"#,
        )
        .unwrap();
    assert!(hook.wait_with_output().unwrap().status.success());
    let recorded = doctor(
        &bed,
        &[
            ("CLAUDECODE", "1"),
            ("ADLC_NEXT_HARNESS", "claude-code"),
            ("ADLC_NEXT_SESSION", "s-recorded"),
        ],
    );
    assert!(
        recorded.contains("claude-code-session: ok (session `s-recorded`)"),
        "{recorded}"
    );
}

fn start(bed: &Bed, env: &[(&str, &str)]) -> Value {
    let output = bed.run(&["start", "Export rows"], env);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn start_explains_why_the_harness_is_unknown_under_claude_code() {
    let bed = Bed::new("setup-start-unknown");
    let reply = start(&bed, &[("CLAUDECODE", "1")]);
    let reason = reply["harnessUnknown"]["reason"].as_str().unwrap();
    assert!(
        reason.contains("session-start hook did not run in this session"),
        "{reply}"
    );
    assert!(
        reply["harnessUnknown"]["next"]
            .as_str()
            .unwrap()
            .contains("adlc-next doctor"),
        "{reply}"
    );
    let agent = reply["dispatch"]["unmapped"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["field"] == "agent")
        .unwrap();
    assert_eq!(agent["reason"], reason, "{reply}");

    let other = Bed::new("setup-start-plain");
    let plain = start(&other, &[]);
    assert!(plain.get("harnessUnknown").is_none(), "{plain}");
}
