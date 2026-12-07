//! Setting up Claude Code: `enable --only`, doctor's `harness` and `claude-code-session`
//! lines, and the reason that `start` gives when the session-start hook did not run.
use crate::support;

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

/// What the session-start hook leaves for the shell of a Claude Code session in `project`.
fn claude_env(project: &Path) -> Vec<(&'static str, String)> {
    vec![
        ("CLAUDECODE", "1".to_string()),
        ("ADLC_NEXT_HARNESS", "claude-code".to_string()),
        ("ADLC_NEXT_SESSION", "s-project".to_string()),
        (
            "ADLC_NEXT_PROJECT",
            project.canonicalize().unwrap().display().to_string(),
        ),
    ]
}

impl Bed {
    /// Runs the binary in `dir` with `env`, as [`Bed::run`] does in the repository.
    fn run_in(&self, dir: &Path, args: &[&str], env: &[(&str, String)]) -> Output {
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
            .envs(env.iter().map(|(name, value)| (*name, value.as_str())))
            .current_dir(dir)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

fn reply(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("the reply is not JSON ({e}): {output:?}"))
}

/// Asserts the `project-repository` refusal, which names both repositories.
fn assert_project_refusal(output: &Output, names: &[&Path]) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let reply = reply(output);
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["refusal"]["code"], "project-repository", "{reply}");
    let message = reply["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("runs only in the Git repository that the session was started for"),
        "{reply}"
    );
    for name in names {
        let name = adlc_conformance::test_paths::plain_canonical(name)
            .display()
            .to_string();
        assert!(message.contains(&name), "{name} is not in {reply}");
    }
}

#[test]
fn under_claude_code_a_project_verb_runs_only_in_the_project_repository() {
    let bed = Bed::new("setup-project-repository");
    let env = claude_env(&bed.repo);
    // The verb passes in a subfolder of the project repository, and at its root.
    let sub = bed.repo.join("tmp");
    let output = bed.run_in(&sub, &["start", "Export rows"], &env);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(reply(&output)["ok"], true, "{output:?}");
    let output = bed.run_in(&bed.repo, &["next"], &env);
    assert_ne!(
        reply(&output)["refusal"]["code"],
        "project-repository",
        "{output:?}"
    );
    // A nested repository inside the project folder is another repository.
    let nested = bed.repo.join("nested");
    fs::create_dir_all(&nested).unwrap();
    support::init_repo(&nested);
    for verb in [
        &["start", "Export rows"][..],
        &["next"],
        &["done"],
        &["answer"],
        &["rebase"],
    ] {
        let output = bed.run_in(&nested, verb, &env);
        assert_project_refusal(&output, &[&nested, &bed.repo]);
    }
    // A sibling repository: the session's project is one repository, the shell is in another.
    let sibling = support::scratch_repo("setup-project-repository-sibling");
    let output = bed.run_in(&sibling.path, &["start", "Export rows"], &env);
    assert_project_refusal(&output, &[&sibling.path, &bed.repo]);
    // A plain folder outside the project repository.
    let plain = adlc_conformance::target_scratch!("setup-project-repository-plain");
    let output = bed.run_in(&plain.path, &["start", "Export rows"], &env);
    assert_project_refusal(&output, &[&bed.repo]);
    // A read-only verb stays allowed in the nested repository.
    for verb in ["status", "why"] {
        let output = bed.run_in(&nested, &[verb], &env);
        assert_ne!(
            reply(&output)["refusal"]["code"],
            "project-repository",
            "{verb}: {output:?}"
        );
    }
}

#[test]
fn under_claude_code_a_project_verb_without_a_known_project_fails_closed() {
    let bed = Bed::new("setup-project-unknown");
    let base: Vec<_> = claude_env(&bed.repo)
        .into_iter()
        .filter(|(name, _)| *name != "ADLC_NEXT_PROJECT")
        .collect();
    let missing = bed.run_in(&bed.repo, &["start", "Export rows"], &base);
    assert_project_refusal(&missing, &[]);
    let message = reply(&missing)["refusal"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(message.contains("ADLC_NEXT_PROJECT"), "{message}");
    for value in ["", "relative/folder"] {
        let mut env = base.clone();
        env.push(("ADLC_NEXT_PROJECT", value.to_string()));
        let output = bed.run_in(&bed.repo, &["start", "Export rows"], &env);
        assert_project_refusal(&output, &[]);
    }
    // A project folder that does not exist.
    let mut env = base.clone();
    let gone = bed.repo.join("no-such-folder");
    env.push(("ADLC_NEXT_PROJECT", gone.display().to_string()));
    let output = bed.run_in(&bed.repo, &["start", "Export rows"], &env);
    assert_project_refusal(&output, &[]);
    let message = reply(&output)["refusal"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(message.contains("no-such-folder"), "{message}");
}

#[test]
fn outside_claude_code_a_verb_in_another_repository_is_unchanged() {
    // A person at a terminal, and an OpenCode shell, which names no Claude Code harness. A
    // stray project variable without the harness changes nothing either.
    let other = support::scratch_repo("setup-project-outside-claude-other");
    let stray = other.path.display().to_string();
    for (label, env) in [
        ("setup-project-terminal", vec![]),
        (
            "setup-project-opencode",
            vec![("OPENCODE", "1".to_string())],
        ),
        ("setup-project-stray", vec![("ADLC_NEXT_PROJECT", stray)]),
    ] {
        let bed = Bed::new(label);
        let nested = bed.repo.join("nested");
        fs::create_dir_all(&nested).unwrap();
        support::init_repo(&nested);
        let output = bed.run_in(
            &nested,
            &["--session", "s-plain", "start", "Export rows"],
            &env,
        );
        assert!(output.status.success(), "{env:?}: {output:?}");
        let started = reply(&output);
        assert_eq!(started["ok"], true, "{env:?}: {started}");
        let output = bed.run_in(&nested, &["--session", "s-plain", "next"], &env);
        assert_ne!(
            reply(&output)["refusal"]["code"],
            "project-repository",
            "{env:?}: {output:?}"
        );
    }
}

/// Runs the session-start hook for `session` in the repository, as Claude Code does, and
/// returns the lines that it wrote for later shell commands.
fn session_start(bed: &Bed, session: &str) -> String {
    // Outside the work tree, so a later start finds a clean tree.
    let env_file = bed.repo.join(".git/claude-env.sh");
    let mut hook = Command::new(support::BIN)
        .args(["hook", "session-start"])
        .env_clear()
        .env("HOME", &bed.home)
        // The calls below run with this folder, and it selects the gh login, so the launch
        // environment that the hook records holds it too (contract §8, "Route variables").
        .env("XDG_CONFIG_HOME", bed.home.join(".config"))
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("CLAUDE_PROJECT_DIR", &bed.repo)
        .env("CLAUDE_ENV_FILE", &env_file)
        .current_dir(&bed.repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    let input = serde_json::json!({"session_id": session, "hook_event_name": "SessionStart", "source": "startup"});
    hook.stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    assert!(hook.wait_with_output().unwrap().status.success());
    fs::read_to_string(env_file).unwrap()
}

#[test]
fn under_claude_code_the_project_must_be_the_one_the_hook_recorded() {
    let bed = Bed::new("setup-project-marker");
    support::git(&bed.repo, &["commit", "--allow-empty", "-q", "-m", "base"]);
    let lines = session_start(&bed, "s-project");
    assert!(lines.contains("export ADLC_NEXT_PROJECT="), "{lines}");
    // Another worktree of the project is the same repository, so the project check passes.
    // But the hook named the main folder, so naming the worktree as the project is refused.
    let worktree = adlc_conformance::target_scratch!("setup-project-marker-worktree");
    let tree = worktree.path.join("tree");
    support::git(
        &bed.repo,
        &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()],
    );
    let mut env = claude_env(&bed.repo);
    env.retain(|(name, _)| *name != "ADLC_NEXT_PROJECT");
    env.push((
        "ADLC_NEXT_PROJECT",
        tree.canonicalize().unwrap().display().to_string(),
    ));
    for verb in [&["start", "Export rows"][..], &["status"]] {
        let output = bed.run_in(&bed.repo, verb, &env);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let refusal = &reply(&output)["refusal"];
        assert_eq!(refusal["code"], "launch-environment", "{output:?}");
        assert!(
            refusal["message"]
                .as_str()
                .unwrap()
                .contains("The hook named the project"),
            "{output:?}"
        );
    }
    // The project that the hook named passes.
    let output = bed.run_in(&bed.repo, &["start", "Export rows"], &claude_env(&bed.repo));
    assert_eq!(reply(&output)["ok"], true, "{output:?}");
}

#[test]
fn a_recorded_claude_code_session_without_the_harness_marker_is_refused() {
    let bed = Bed::new("setup-unmarked-session");
    session_start(&bed, "s-project");
    let refused = |output: &Output| {
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let refusal = &reply(output)["refusal"];
        assert_eq!(refusal["code"], "launch-environment", "{output:?}");
        assert!(
            refusal["message"]
                .as_str()
                .unwrap()
                .contains("ADLC_NEXT_HARNESS is not `claude-code`"),
            "{output:?}"
        );
    };
    // The shell still names the session, but the marker is gone or empty.
    let session = |name: &'static str| vec![(name, "s-project".to_string())];
    for env in [
        session("ADLC_NEXT_SESSION"),
        session("CLAUDE_CODE_SESSION_ID"),
        vec![
            ("ADLC_NEXT_SESSION", "s-project".to_string()),
            ("ADLC_NEXT_HARNESS", String::new()),
        ],
    ] {
        for verb in [&["start", "Export rows"][..], &["status"]] {
            refused(&bed.run_in(&bed.repo, verb, &env));
        }
    }
    // The session named on the command line, and a subagent's child session.
    for named in ["s-project", "s-project:a-1"] {
        refused(&bed.run_in(&bed.repo, &["--session", named, "next"], &[]));
    }
    // A `.git` entry in a subfolder that is not a valid repository does not hide the
    // repository with the record: an empty `.git` folder, a `.git` folder with only an empty
    // HEAD, and, on Unix, a `.git` link to an empty folder or a dangling `.git` link.
    let planted = |name: &str| {
        let dir = bed.repo.join("tmp").join(name);
        fs::create_dir_all(&dir).unwrap();
        dir
    };
    let empty = planted("empty");
    fs::create_dir(empty.join(".git")).unwrap();
    let head = planted("head");
    fs::create_dir(head.join(".git")).unwrap();
    fs::write(head.join(".git/HEAD"), "").unwrap();
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut forms = vec![empty, head];
    #[cfg(unix)]
    {
        let linked = planted("linked");
        std::os::unix::fs::symlink(planted("empty-target"), linked.join(".git")).unwrap();
        let dangling = planted("dangling");
        std::os::unix::fs::symlink(bed.repo.join("tmp/no-such-target"), dangling.join(".git"))
            .unwrap();
        forms.push(linked);
        forms.push(dangling);
    }
    for dir in &forms {
        refused(&bed.run_in(dir, &["--session", "s-project", "next"], &[]));
        refused(&bed.run_in(
            dir,
            &["status"],
            &[("ADLC_NEXT_SESSION", "s-project".to_string())],
        ));
    }
    // A `.git` entry that cannot be read fails closed for a named session.
    let broken = bed.repo.join("tmp/broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join(".git"), "not a gitdir line\n").unwrap();
    let output = bed.run_in(&broken, &["--session", "s-other", "status"], &[]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(
        reply(&output)["refusal"]["code"],
        "launch-environment",
        "{output:?}"
    );
    // A plain terminal and OpenCode name no recorded session, so they are unchanged.
    for env in [vec![], vec![("OPENCODE", "1".to_string())]] {
        let output = bed.run_in(&bed.repo, &["--session", "ses_other", "status"], &env);
        assert_ne!(
            reply(&output)["refusal"]["code"],
            "launch-environment",
            "{output:?}"
        );
    }
    let output = bed.run_in(&bed.repo, &["start", "Export rows"], &[]);
    assert_eq!(reply(&output)["ok"], true, "{output:?}");
}
