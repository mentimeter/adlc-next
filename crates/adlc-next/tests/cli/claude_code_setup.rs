//! Setting up harnesses: `setup` with names or detection, the install folder on `PATH`, the
//! harness record, doctor's refresh of the recorded harnesses, doctor's `harness` and `claude-code-session`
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
        // Git must be on PATH, so that ADLC finds the repository.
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
            .env("USERPROFILE", &self.home)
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

    fn iterm(&self) -> PathBuf {
        self.home.join("Library/Application Support/iTerm2")
    }
}

impl Bed {
    /// A `PATH` with only ADLC on it, so detection sees no harness program. The folder
    /// of the binary under test can hold a stand-in `opencode`.
    fn bare_path(&self) -> String {
        let bare = self.repo.join("bare-bin");
        if !bare.exists() {
            fs::create_dir_all(&bare).unwrap();
            adlc_conformance::fixture::link_or_copy(
                Path::new(support::BIN),
                &bare.join(Path::new(support::BIN).file_name().unwrap()),
            )
            .unwrap();
        }
        bare.display().to_string()
    }

    fn record(&self) -> Value {
        fs::read(self.home.join(".config/adlc/settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map_or(Value::Null, |settings| settings["harnesses"].clone())
    }
}

#[test]
fn setup_with_names_sets_up_only_those_harnesses_and_records_them() {
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let build = Path::new(support::BIN).parent().unwrap();
    let path = std::env::join_paths(std::env::split_paths(&inherited).filter(|dir| dir != build))
        .unwrap()
        .into_string()
        .unwrap();
    // (harnesses named, Claude Code set up, OpenCode set up)
    for (args, claude, opencode) in [
        (&["setup", "claude-code"][..], true, false),
        (&["setup", "opencode"], false, true),
        (&["setup", "opencode", "claude-code"], true, true),
    ] {
        let bed = Bed::new("setup-named");
        // The binary under test is a Cargo build, so setup changes no shell startup file, even
        // when PATH does not hold its folder.
        let output = bed.run(args, &[("PATH", &path), ("SHELL", "/bin/zsh")]);
        let text = Bed::text(&output);
        assert!(output.status.success(), "{args:?}: {output:?}");
        if cfg!(unix) {
            assert!(text.contains("Cargo build"), "{args:?}: {text}");
        }
        assert!(!bed.home.join(".zshenv").exists(), "{args:?}");
        assert_eq!(
            bed.claude().join("adlc-next/hook.mjs").is_file(),
            claude,
            "{args:?}: {text}"
        );
        assert_eq!(
            bed.opencode().join("plugins/adlc-next/index.ts").is_file(),
            opencode,
            "{args:?}: {text}"
        );
        assert_eq!(text.contains("Restart Claude Code"), claude, "{text}");
        assert_eq!(text.contains("Restart OpenCode"), opencode, "{text}");
        let mut expected = serde_json::Map::new();
        for (on, name) in [(claude, "claude-code"), (opencode, "opencode")] {
            if on {
                expected.insert(name.into(), Value::from("on"));
            }
        }
        assert_eq!(bed.record(), Value::Object(expected), "{args:?}");
        if claude {
            let settings: Value =
                serde_json::from_slice(&fs::read(bed.claude().join("settings.json")).unwrap())
                    .unwrap();
            assert!(settings["hooks"]["SessionStart"].is_array(), "{settings}");
            // A second run changes nothing.
            let again = Bed::text(&bed.run(&["setup", "claude-code"], &[]));
            assert!(!again.contains("Restart Claude Code"), "{again}");
        }
    }
}

#[test]
fn bare_setup_without_a_terminal_sets_up_the_harnesses_it_finds() {
    // (Claude Code folder exists, OpenCode folder exists, harnesses set up)
    for (claude, opencode) in [(true, false), (false, true), (true, true)] {
        let bed = Bed::new("setup-detect");
        if claude {
            fs::create_dir_all(bed.claude()).unwrap();
        }
        if opencode {
            fs::create_dir_all(bed.opencode()).unwrap();
        }
        let path = bed.bare_path();
        let detect = bed.run(&["setup", "--detect"], &[("PATH", path.as_str())]);
        assert!(detect.status.success(), "{detect:?}");
        // --detect does not reach the PATH step, so it touches no shell startup file.
        assert!(!Bed::text(&detect).contains("path:"), "{detect:?}");
        let found: Value = serde_json::from_slice(&detect.stdout).unwrap();
        let mut names = Vec::new();
        if claude {
            names.push("claude-code");
        }
        if opencode {
            names.push("opencode");
        }
        assert_eq!(found["found"], serde_json::json!(names), "{found}");
        assert!(!bed.claude().join("adlc-next").exists());

        let output = bed.run(&["setup"], &[("PATH", path.as_str())]);
        let text = Bed::text(&output);
        assert!(output.status.success(), "{output:?}");
        assert!(text.contains("no terminal to ask in"), "{text}");
        assert_eq!(
            bed.claude().join("adlc-next/hook.mjs").is_file(),
            claude,
            "{text}"
        );
        assert_eq!(
            bed.opencode().join("plugins/adlc-next/index.ts").is_file(),
            opencode,
            "{text}"
        );
    }
    // With nothing found, bare setup says how to name a harness, and writes nothing.
    let bed = Bed::new("setup-detect-none");
    let path = bed.bare_path();
    let output = bed.run(&["setup"], &[("PATH", path.as_str())]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(Bed::text(&output).contains("adlc-next setup claude-code|opencode"));
    assert!(!bed.claude().exists() && !bed.opencode().exists());
}

#[test]
fn doctor_refreshes_the_recorded_harnesses_and_disable_keeps_them_off() {
    let bed = Bed::new("setup-refresh");
    assert!(bed.run(&["setup", "claude-code"], &[]).status.success());
    // An older core left an older hook, the old `/adlc-next` command file and the old settings
    // skill. Doctor, which update runs, puts this core's files back and removes the old files.
    let hook = bed.claude().join("adlc-next/hook.mjs");
    let skill = bed.claude().join("skills/adlc-next-user-config/SKILL.md");
    let next_skill = bed.claude().join("skills/adlc-next/SKILL.md");
    let old_command = bed.claude().join("commands/adlc-next.md");
    let current = fs::read(&hook).unwrap();
    fs::write(&hook, "// an older hook").unwrap();
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(&skill, "old settings skill").unwrap();
    fs::remove_dir_all(next_skill.parent().unwrap()).unwrap();
    fs::write(&old_command, "old slash command").unwrap();
    let text = doctor(&bed, &[]);
    assert!(text.contains("claude-code-adapter: updated"), "{text}");
    assert_eq!(fs::read(&hook).unwrap(), current);
    assert!(!skill.exists());
    assert!(!skill.parent().unwrap().exists());
    assert_eq!(
        fs::read_to_string(&next_skill).unwrap(),
        adlc::doctor::NEXT_SKILL
    );
    assert!(!old_command.exists());
    assert!(doctor(&bed, &[]).contains("claude-code-adapter: up to date"));
    // Doctor does not set up a harness that the record does not name.
    assert!(!bed.opencode().join("plugins/adlc-next").exists());

    let output = bed.run(&["disable"], &[]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(bed.record(), serde_json::json!({"claude-code": "off"}));
    assert!(!hook.exists());
    let text = doctor(&bed, &[]);
    assert!(!text.contains("claude-code-adapter:"), "{text}");
    assert!(!hook.exists());

    // Bare setup offers the harness that is off, and turns it back on.
    let path = bed.bare_path();
    let output = bed.run(&["setup"], &[("PATH", path.as_str())]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(bed.record(), serde_json::json!({"claude-code": "on"}));
    assert!(hook.is_file());

    let output = bed.run(&["uninstall"], &[]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(bed.record(), Value::Null);
}

#[cfg(unix)]
#[test]
fn doctor_clears_symlinks_in_claude_code_paths() {
    use std::os::unix::fs::symlink;

    // (managed path, is a folder)
    for (path, is_dir) in [
        ("skills/adlc-next", true),
        ("skills/adlc-next/SKILL.md", false),
        ("adlc-next", true),
        ("commands/adlc-next-update.md", false),
    ] {
        let bed = Bed::new("doctor-clear-symlink");
        assert!(bed.run(&["setup", "claude-code"], &[]).status.success());
        let external = bed.repo.join("external").join(path);
        let link_target = if is_dir {
            fs::create_dir_all(&external).unwrap();
            fs::write(external.join("SKILL.md"), "external").unwrap();
            external.join("SKILL.md")
        } else {
            fs::create_dir_all(external.parent().unwrap()).unwrap();
            fs::write(&external, "external").unwrap();
            external.clone()
        };
        let managed = bed.claude().join(path);
        if is_dir {
            fs::remove_dir_all(&managed).unwrap();
        } else {
            fs::remove_file(&managed).unwrap();
        }
        symlink(&external, &managed).unwrap();
        let before = fs::read(&link_target).unwrap();

        let output = bed.run(&["doctor"], &[]);
        let text = Bed::text(&output);
        assert!(output.status.success(), "{path}: {output:?}");
        assert!(
            text.contains("claude-code-adapter: updated"),
            "{path}: {text}"
        );
        assert_eq!(fs::read(&link_target).unwrap(), before, "{path}");
        assert!(
            !fs::symlink_metadata(&managed)
                .unwrap()
                .file_type()
                .is_symlink(),
            "{path}"
        );
        assert!(managed.exists(), "{path}");
        let output = bed.run(&["doctor"], &[]);
        assert!(output.status.success(), "{path}: {output:?}");
        assert!(!Bed::text(&output).contains("claude-code-adapter: updated"));
    }
}

#[test]
fn setup_refuses_bad_arguments() {
    let bed = Bed::new("setup-usage");
    for args in [
        &["setup", "cursor"][..],
        &["setup", "opencode", "--project"],
        &["setup", "claude-code", "claude-code"],
        &["setup", "--detect", "claude-code"],
        &["setup", "--only", "claude-code"],
        &["enable"],
        &["disable", "cursor"],
        &["uninstall", "claude-code"],
    ] {
        let output = bed.run(args, &[]);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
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
        claude.contains("in the shell or app that starts Claude Code"),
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
    assert!(no_hook.contains("setup claude-code"), "{no_hook}");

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
        .env("USERPROFILE", &bed.home)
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
            .env("USERPROFILE", &self.home)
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
        .env("USERPROFILE", &bed.home)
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
    // The project that the hook named passes, and the run records its harness.
    let output = bed.run_in(&bed.repo, &["start", "Export rows"], &claude_env(&bed.repo));
    let started = reply(&output);
    assert_eq!(started["ok"], true, "{output:?}");
    let common = adlc::git::discover(&bed.repo).unwrap().common_dir;
    let run = adlc::state::run_dir(&common, started["run"].as_str().unwrap());
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(run.join("state.json")).unwrap()).unwrap();
    assert_eq!(saved["harness_name"], "claude-code", "{saved}");
    // The stop hook stamps the turn end that the dashboard reads.
    assert_eq!(
        adlc::claude_code::activity::busy(&common, "s-project", 0),
        None
    );
    let mut hook = Command::new(support::BIN)
        .args(["hook", "stop"])
        .env_clear()
        .env("HOME", &bed.home)
        .env("USERPROFILE", &bed.home)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("CLAUDE_PROJECT_DIR", &bed.repo)
        .current_dir(&bed.repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    hook.stdin
        .take()
        .unwrap()
        .write_all(br#"{"session_id":"s-project","hook_event_name":"Stop"}"#)
        .unwrap();
    hook.wait_with_output().unwrap();
    assert_eq!(
        adlc::claude_code::activity::busy(&common, "s-project", u64::MAX),
        Some(false)
    );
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

fn iterm_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn assert_icon_png(path: &Path) {
    let png = fs::read(path).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "not a PNG");
    assert!(png.len() >= 24, "short PNG header");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 64);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 64);
}

fn assert_no_icon_entries(folder: &Path) {
    assert!(!folder.join("graphic_mentimeter.png").exists());
    for name in ["graphic_icons.json", "graphic_colors.json"] {
        let path = folder.join(name);
        if path.exists() {
            assert_eq!(iterm_json(&path), serde_json::json!({}), "{name}");
        }
    }
}

#[test]
fn iterm_icon_install() {
    use adlc::iterm_icon::install;
    // No file: install the two entries and a 64x64 PNG. A second install changes nothing.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-empty");
        let folder = scratch.path.as_path();
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            iterm_json(&folder.join("graphic_icons.json")),
            serde_json::json!({"mentimeter": ["adlc-next", "adlc"]})
        );
        assert_eq!(
            iterm_json(&folder.join("graphic_colors.json")),
            serde_json::json!({"mentimeter": "#5769E7"})
        );
        assert_icon_png(&folder.join("graphic_mentimeter.png"));
        let icons = fs::read(folder.join("graphic_icons.json")).unwrap();
        let colors = fs::read(folder.join("graphic_colors.json")).unwrap();
        let png = fs::read(folder.join("graphic_mentimeter.png")).unwrap();
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(fs::read(folder.join("graphic_icons.json")).unwrap(), icons);
        assert_eq!(
            fs::read(folder.join("graphic_colors.json")).unwrap(),
            colors
        );
        assert_eq!(
            fs::read(folder.join("graphic_mentimeter.png")).unwrap(),
            png
        );
    }
    // Other entries stay, and the file keeps its key order.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-other");
        let folder = scratch.path.as_path();
        fs::write(
            folder.join("graphic_icons.json"),
            r#"{"other": ["claude"]}"#,
        )
        .unwrap();
        fs::write(
            folder.join("graphic_colors.json"),
            r##"{"other": "#ffffff"}"##,
        )
        .unwrap();
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let icons_path = folder.join("graphic_icons.json");
        let icons = fs::read_to_string(&icons_path).unwrap();
        assert!(
            icons.find("\"other\"").unwrap() < icons.find("\"mentimeter\"").unwrap(),
            "{icons}"
        );
        assert_eq!(
            iterm_json(&icons_path),
            serde_json::json!({
                "other": ["claude"],
                "mentimeter": ["adlc-next", "adlc"],
            })
        );
        let colors_path = folder.join("graphic_colors.json");
        let colors = fs::read_to_string(&colors_path).unwrap();
        assert!(
            colors.find("\"other\"").unwrap() < colors.find("\"mentimeter\"").unwrap(),
            "{colors}"
        );
        assert_eq!(
            iterm_json(&colors_path),
            serde_json::json!({
                "other": "#ffffff",
                "mentimeter": "#5769E7",
            })
        );
        assert_icon_png(&folder.join("graphic_mentimeter.png"));
    }
    // A file that already names mentimeter is left alone, and no entry is added to the other
    // file when either file names mentimeter.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-present-both");
        let folder = scratch.path.as_path();
        let icons = r#"{"mentimeter": ["custom"]}"#;
        let colors = r##"{"mentimeter": "#000000"}"##;
        fs::write(folder.join("graphic_icons.json"), icons).unwrap();
        fs::write(folder.join("graphic_colors.json"), colors).unwrap();
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            fs::read_to_string(folder.join("graphic_icons.json")).unwrap(),
            icons
        );
        assert_eq!(
            fs::read_to_string(folder.join("graphic_colors.json")).unwrap(),
            colors
        );
        assert_icon_png(&folder.join("graphic_mentimeter.png"));
    }
    for present in ["graphic_icons.json", "graphic_colors.json"] {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-present-one");
        let folder = scratch.path.as_path();
        let content = r##"{"mentimeter": "#123456"}"##;
        fs::write(folder.join(present), content).unwrap();
        let other = if present == "graphic_icons.json" {
            "graphic_colors.json"
        } else {
            "graphic_icons.json"
        };
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{present}: {notes:?}");
        assert_eq!(
            fs::read_to_string(folder.join(present)).unwrap(),
            content,
            "{present}"
        );
        assert!(!folder.join(other).exists(), "{present}: {other} was added");
        assert_icon_png(&folder.join("graphic_mentimeter.png"));
    }
    // A file that is not a JSON object is left alone and named.
    for bad in ["not json", "[\"not\", \"an\", \"object\"]"] {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-bad-json");
        let folder = scratch.path.as_path();
        fs::write(folder.join("graphic_icons.json"), bad).unwrap();
        let notes = install(folder).unwrap();
        let text = notes.join("\n");
        assert!(text.contains("graphic_icons.json"), "{bad}: {text}");
        assert!(text.contains("not a JSON object"), "{bad}: {text}");
        assert_eq!(
            fs::read_to_string(folder.join("graphic_icons.json")).unwrap(),
            bad
        );
        assert_eq!(
            iterm_json(&folder.join("graphic_colors.json")),
            serde_json::json!({"mentimeter": "#5769E7"})
        );
        assert_icon_png(&folder.join("graphic_mentimeter.png"));
    }
    // A later install adds a missing entry after a skipped file is fixed.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-repair");
        let folder = scratch.path.as_path();
        fs::write(folder.join("graphic_icons.json"), "not json").unwrap();
        let notes = install(folder).unwrap();
        assert!(notes.join("\n").contains("graphic_icons.json"), "{notes:?}");
        assert_eq!(
            iterm_json(&folder.join("graphic_colors.json")),
            serde_json::json!({"mentimeter": "#5769E7"})
        );
        fs::write(folder.join("graphic_icons.json"), "{}").unwrap();
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            iterm_json(&folder.join("graphic_icons.json")),
            serde_json::json!({"mentimeter": ["adlc-next", "adlc"]})
        );
        assert_eq!(
            iterm_json(&folder.join("graphic_colors.json")),
            serde_json::json!({"mentimeter": "#5769E7"})
        );
        assert_icon_png(&folder.join("graphic_mentimeter.png"));
    }
    // A file that holds the installed entry is joined by the other entry when it is missing.
    for (present, content, other, expected) in [
        (
            "graphic_icons.json",
            r#"{"mentimeter": ["adlc-next", "adlc"]}"#,
            "graphic_colors.json",
            serde_json::json!({"mentimeter": "#5769E7"}),
        ),
        (
            "graphic_colors.json",
            r##"{"mentimeter": "#5769E7"}"##,
            "graphic_icons.json",
            serde_json::json!({"mentimeter": ["adlc-next", "adlc"]}),
        ),
    ] {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-partial");
        let folder = scratch.path.as_path();
        fs::write(folder.join(present), content).unwrap();
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{present}: {notes:?}");
        assert_eq!(
            fs::read_to_string(folder.join(present)).unwrap(),
            content,
            "{present}"
        );
        assert_eq!(
            iterm_json(&folder.join(other)),
            expected,
            "{present}: {other}"
        );
    }
    // An image that is not the embedded PNG is left alone.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-install-image");
        let folder = scratch.path.as_path();
        fs::write(folder.join("graphic_mentimeter.png"), b"another image").unwrap();
        let notes = install(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            fs::read(folder.join("graphic_mentimeter.png")).unwrap(),
            b"another image"
        );
        assert_eq!(
            iterm_json(&folder.join("graphic_icons.json")),
            serde_json::json!({"mentimeter": ["adlc-next", "adlc"]})
        );
    }
    // A symbolic link is left alone and named, for a JSON file and for the image.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        for linked in ["graphic_icons.json", "graphic_mentimeter.png"] {
            let scratch = adlc_conformance::target_scratch!("iterm-icon-install-symlink");
            let folder = scratch.path.join("iTerm2");
            fs::create_dir_all(&folder).unwrap();
            let target = scratch.path.join("external");
            let before: &[u8] = if linked.ends_with(".json") {
                br#"{"mentimeter": ["custom"]}"#
            } else {
                b"another image"
            };
            fs::write(&target, before).unwrap();
            symlink(&target, folder.join(linked)).unwrap();
            let notes = install(&folder).unwrap();
            let text = notes.join("\n");
            assert!(text.contains(linked), "{linked}: {text}");
            assert!(text.contains("symbolic link"), "{linked}: {text}");
            assert!(
                fs::symlink_metadata(folder.join(linked))
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "{linked}"
            );
            assert_eq!(fs::read(&target).unwrap(), before, "{linked}");
            if linked.ends_with(".json") {
                assert_eq!(
                    iterm_json(&folder.join("graphic_colors.json")),
                    serde_json::json!({"mentimeter": "#5769E7"})
                );
                assert_icon_png(&folder.join("graphic_mentimeter.png"));
            } else {
                assert_eq!(
                    iterm_json(&folder.join("graphic_icons.json")),
                    serde_json::json!({"mentimeter": ["adlc-next", "adlc"]})
                );
                assert_eq!(
                    iterm_json(&folder.join("graphic_colors.json")),
                    serde_json::json!({"mentimeter": "#5769E7"})
                );
            }
        }
    }
    // Setup installs the icon on macOS when the iTerm2 folder exists, and says so. Without
    // the folder it creates nothing, and off macOS it leaves the folder alone.
    {
        let bed = Bed::new("iterm-icon-cli-install");
        let iterm = bed.iterm();
        fs::create_dir_all(&iterm).unwrap();
        let output = bed.run(&["setup", "claude-code"], &[]);
        let text = Bed::text(&output);
        assert!(output.status.success(), "{output:?}");
        if cfg!(target_os = "macos") {
            assert_eq!(
                iterm_json(&iterm.join("graphic_icons.json")),
                serde_json::json!({"mentimeter": ["adlc-next", "adlc"]}),
                "{text}"
            );
            assert_eq!(
                iterm_json(&iterm.join("graphic_colors.json")),
                serde_json::json!({"mentimeter": "#5769E7"}),
                "{text}"
            );
            assert_icon_png(&iterm.join("graphic_mentimeter.png"));
            let note = text
                .lines()
                .find(|line| line.contains("iTerm2") && line.contains("icon"))
                .unwrap_or_else(|| panic!("no iTerm2 icon line: {text}"));
            assert!(note.to_lowercase().contains("restart"), "{note}");
        } else {
            assert!(!iterm.join("graphic_icons.json").exists(), "{text}");
            assert!(iterm.read_dir().unwrap().next().is_none(), "{text}");
        }
    }
    {
        let bed = Bed::new("iterm-icon-cli-missing");
        let output = bed.run(&["setup", "claude-code"], &[]);
        assert!(output.status.success(), "{output:?}");
        assert!(!bed.iterm().exists());
    }
}

#[test]
fn iterm_icon_uninstall() {
    use adlc::iterm_icon::{install, remove};
    // Remove what install added.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-uninstall-only");
        let folder = scratch.path.as_path();
        install(folder).unwrap();
        let notes = remove(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_no_icon_entries(folder);
    }
    // Other entries stay, and the file keeps its key order.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-uninstall-other");
        let folder = scratch.path.as_path();
        fs::write(
            folder.join("graphic_icons.json"),
            r#"{"other": ["claude"]}"#,
        )
        .unwrap();
        fs::write(
            folder.join("graphic_colors.json"),
            r##"{"other": "#ffffff"}"##,
        )
        .unwrap();
        install(folder).unwrap();
        let notes = remove(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let icons_path = folder.join("graphic_icons.json");
        let icons = fs::read_to_string(&icons_path).unwrap();
        assert!(icons.contains("\"other\""), "{icons}");
        assert!(!icons.contains("mentimeter"), "{icons}");
        assert_eq!(
            iterm_json(&icons_path),
            serde_json::json!({"other": ["claude"]})
        );
        let colors_path = folder.join("graphic_colors.json");
        let colors = fs::read_to_string(&colors_path).unwrap();
        assert!(colors.contains("\"other\""), "{colors}");
        assert!(!colors.contains("mentimeter"), "{colors}");
        assert_eq!(
            iterm_json(&colors_path),
            serde_json::json!({"other": "#ffffff"})
        );
        assert!(!folder.join("graphic_mentimeter.png").exists());
    }
    // An entry with another value is not removed.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-uninstall-custom");
        let folder = scratch.path.as_path();
        let icons = r#"{"mentimeter": ["custom"]}"#;
        let colors = r##"{"mentimeter": "#000000"}"##;
        fs::write(folder.join("graphic_icons.json"), icons).unwrap();
        fs::write(folder.join("graphic_colors.json"), colors).unwrap();
        let notes = remove(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            fs::read_to_string(folder.join("graphic_icons.json")).unwrap(),
            icons
        );
        assert_eq!(
            fs::read_to_string(folder.join("graphic_colors.json")).unwrap(),
            colors
        );
        assert!(!folder.join("graphic_mentimeter.png").exists());
    }
    // An image with other bytes is not removed.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-uninstall-image");
        let folder = scratch.path.as_path();
        fs::write(folder.join("graphic_mentimeter.png"), b"another image").unwrap();
        let notes = remove(folder).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(
            fs::read(folder.join("graphic_mentimeter.png")).unwrap(),
            b"another image"
        );
    }
    // A file that is not a JSON object is left alone.
    {
        let scratch = adlc_conformance::target_scratch!("iterm-icon-uninstall-bad-json");
        let folder = scratch.path.as_path();
        fs::write(folder.join("graphic_icons.json"), "not json").unwrap();
        remove(folder).unwrap();
        assert_eq!(
            fs::read_to_string(folder.join("graphic_icons.json")).unwrap(),
            "not json"
        );
    }
    // A symbolic link is left alone, for a JSON file and for the image.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        for linked in ["graphic_icons.json", "graphic_mentimeter.png"] {
            let scratch = adlc_conformance::target_scratch!("iterm-icon-uninstall-symlink");
            let folder = scratch.path.join("iTerm2");
            fs::create_dir_all(&folder).unwrap();
            let target = scratch.path.join("external");
            let before: &[u8] = if linked.ends_with(".json") {
                br#"{"mentimeter": ["adlc-next", "adlc"]}"#
            } else {
                b"another image"
            };
            fs::write(&target, before).unwrap();
            symlink(&target, folder.join(linked)).unwrap();
            remove(&folder).unwrap();
            assert!(
                fs::symlink_metadata(folder.join(linked))
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "{linked}"
            );
            assert_eq!(fs::read(&target).unwrap(), before, "{linked}");
        }
    }
    // On macOS uninstall removes the icon that setup added, while disable keeps it. Off
    // macOS uninstall leaves the iTerm2 folder alone.
    {
        let bed = Bed::new("iterm-icon-cli-uninstall");
        let iterm = bed.iterm();
        fs::create_dir_all(&iterm).unwrap();
        assert!(bed.run(&["setup", "claude-code"], &[]).status.success());
        if cfg!(target_os = "macos") {
            assert!(iterm.join("graphic_mentimeter.png").is_file());
            let output = bed.run(&["disable"], &[]);
            assert!(output.status.success(), "{output:?}");
            assert!(iterm.join("graphic_mentimeter.png").is_file());
            assert_eq!(
                iterm_json(&iterm.join("graphic_icons.json")),
                serde_json::json!({"mentimeter": ["adlc-next", "adlc"]})
            );
            let output = bed.run(&["uninstall"], &[]);
            assert!(output.status.success(), "{output:?}");
            assert_no_icon_entries(&iterm);
        } else {
            assert!(!iterm.join("graphic_icons.json").exists());
            let output = bed.run(&["uninstall"], &[]);
            assert!(output.status.success(), "{output:?}");
            assert!(iterm.read_dir().unwrap().next().is_none());
        }
    }
}
