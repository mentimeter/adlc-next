//! `setup`, `disable` and `uninstall` install and remove the Claude Code hooks. They run
//! against a scratch home with the user's own settings, and a scratch repository.
use crate::support;

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const ADAPTER: &str = include_str!("../../../../adapters/claude-code/settings.json");
const HOOK: &str = include_str!("../../../../adapters/claude-code/hook.mjs");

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
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::create_dir_all(repo.join("tmp")).unwrap();
        Self {
            repo,
            home,
            _scratch: scratch,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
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
            .current_dir(&self.repo)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn user_settings(&self) -> PathBuf {
        self.home.join(".claude/settings.json")
    }

    fn read(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }
}

fn users_settings() -> Value {
    json!({
        "model": "some-model",
        "env": {"EXAMPLE": "1"},
        "hooks": {
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [{"type": "command", "command": "~/bin/my-guard"}]}
            ],
            "Stop": [
                {"hooks": [{"type": "command", "command": "~/bin/notify done"}]}
            ],
        },
    })
}

fn adapter_entries(settings: &Value) -> usize {
    let commands: Vec<String> = serde_json::from_str::<Value>(ADAPTER).unwrap()["hooks"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|list| list.as_array().unwrap().clone())
        .flat_map(|group| group["hooks"].as_array().unwrap().clone())
        .map(|hook| hook["command"].as_str().unwrap().to_string())
        .collect();
    settings["hooks"]
        .as_object()
        .into_iter()
        .flat_map(|hooks| hooks.values())
        .flat_map(|list| list.as_array().into_iter().flatten())
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| commands.iter().any(|c| hook["command"] == c.as_str()))
        .count()
}

#[test]
fn setup_merges_with_the_users_hooks_and_disable_restores_them() {
    let bed = Bed::new("claude-code-merge");
    let mine = serde_json::to_string_pretty(&users_settings()).unwrap();
    fs::write(bed.user_settings(), &mine).unwrap();
    // An older core installed `/adlc-next` as a command and a settings skill. Setup replaces
    // the command with the skill, removes the old command and settings skill, and keeps the
    // user's own commands.
    let old_command = bed.home.join(".claude/commands/adlc-next.md");
    fs::create_dir_all(old_command.parent().unwrap()).unwrap();
    fs::write(&old_command, "old slash command").unwrap();
    let old_skill = bed
        .home
        .join(".claude/skills/adlc-next-user-config/SKILL.md");
    fs::create_dir_all(old_skill.parent().unwrap()).unwrap();
    fs::write(&old_skill, "old settings skill").unwrap();
    let own_command = bed.home.join(".claude/commands/mine.md");
    fs::write(&own_command, "my command").unwrap();

    let output = bed.ok(&["setup", "claude-code"]);
    assert!(output.contains("Restart Claude Code"), "{output}");
    let settings = Bed::read(&bed.user_settings());
    assert_eq!(adapter_entries(&settings), 4, "{settings:#}");
    assert_eq!(settings["model"], "some-model");
    assert_eq!(settings["env"]["EXAMPLE"], "1");
    for (event, group) in [("PreToolUse", 0), ("Stop", 0)] {
        assert_eq!(
            settings["hooks"][event][group],
            users_settings()["hooks"][event][group]
        );
    }
    assert_eq!(
        fs::read_to_string(bed.home.join(".claude/adlc-next/hook.mjs")).unwrap(),
        HOOK
    );
    assert!(
        bed.home
            .join(".claude/commands/adlc-next-update.md")
            .is_file()
    );
    assert!(!old_command.exists());
    assert!(!old_skill.exists());
    assert!(!old_skill.parent().unwrap().exists());
    assert!(own_command.is_file());
    for name in [
        "adlc-next/SKILL.md",
        "adlc-pr-artifact/SKILL.md",
        "adlc-pr-artifact/assets/starter.html",
    ] {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../adapters/opencode/skills")
            .join(name);
        assert_eq!(
            fs::read(bed.home.join(".claude/skills").join(name)).unwrap(),
            fs::read(source).unwrap(),
            "{name}"
        );
    }
    // The report skill reaches the pinned core, and the old settings skill stays away.
    let skills = bed.home.join(".claude/skills");
    let report = fs::read_to_string(skills.join("adlc-next-report-issue/SKILL.md")).unwrap();
    let relative = report
        .split('`')
        .find(|part| part.ends_with("binary.json"))
        .expect("the report skill names the pin");
    let pin = skills.join("adlc-next-report-issue").join(relative);
    assert!(pin.is_file(), "{}", pin.display());
    assert!(!skills.join("adlc-next-user-config").exists());
    let backup = bed.home.join(".claude/settings.json.adlc-next.bak");
    assert_eq!(fs::read_to_string(&backup).unwrap(), mine);

    // A second setup changes nothing.
    let once = fs::read(bed.user_settings()).unwrap();
    let output = bed.ok(&["setup", "claude-code"]);
    assert!(!output.contains("Restart Claude Code"), "{output}");
    assert_eq!(fs::read(bed.user_settings()).unwrap(), once);

    bed.ok(&["disable"]);
    assert_eq!(Bed::read(&bed.user_settings()), users_settings());
    assert!(!bed.home.join(".claude/adlc-next/hook.mjs").exists());
    for command in ["adlc-next.md", "adlc-next-update.md"] {
        assert!(!bed.home.join(".claude/commands").join(command).exists());
    }
    assert!(own_command.is_file());
    assert!(!skills.join("adlc-next").exists());
    assert!(!skills.join("adlc-next-report-issue").exists());
    assert!(!skills.join("adlc-next-user-config").exists());
    assert!(!skills.join("adlc-pr-artifact").exists());
    let output = bed.ok(&["disable"]);
    assert!(!output.contains("Restart Claude Code"), "{output}");

    bed.ok(&["setup", "claude-code"]);
    assert_eq!(adapter_entries(&Bed::read(&bed.user_settings())), 4);
}

#[test]
fn setup_adds_the_mcp_server_and_disable_removes_only_it() {
    let bed = Bed::new("claude-code-mcp");
    let config = bed.home.join(".claude.json");
    let mine = json!({"numStartups": 4, "mcpServers": {"mine": {"command": "my-server"}}});
    fs::write(&config, serde_json::to_string_pretty(&mine).unwrap()).unwrap();

    let output = bed.ok(&["setup", "claude-code"]);
    assert!(output.contains("claude-code-mcp: changed"), "{output}");
    let merged = Bed::read(&config);
    assert_eq!(merged["numStartups"], 4);
    assert_eq!(merged["mcpServers"]["mine"], mine["mcpServers"]["mine"]);
    assert_eq!(
        merged["mcpServers"]["adlc-next"],
        json!({"type": "stdio", "command": "adlc-next", "args": ["mcp"], "env": {"ADLC_NEXT_HARNESS": "claude-code"}})
    );
    let backup = bed.home.join(".claude.json.adlc-next.bak");
    assert_eq!(Bed::read(&backup), mine);

    let output = bed.ok(&["setup", "claude-code"]);
    assert!(output.contains("claude-code-mcp: up to date"), "{output}");
    bed.ok(&["disable"]);
    assert_eq!(Bed::read(&config), mine);

    // A server named adlc-next that the user changed is theirs: setup and disable keep it.
    let own = json!({"mcpServers": {"adlc-next": {"command": "/opt/adlc-next", "args": ["mcp"]}}});
    fs::write(&config, own.to_string()).unwrap();
    bed.ok(&["setup", "claude-code"]);
    assert_eq!(Bed::read(&config), own);
    bed.ok(&["disable"]);
    assert_eq!(Bed::read(&config), own);
}

#[test]
fn setup_creates_the_settings_file_and_uninstall_removes_only_the_adapter() {
    let bed = Bed::new("claude-code-uninstall");
    let other = bed.home.join(".claude/commands/mine.md");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "my command").unwrap();

    bed.ok(&["setup", "claude-code"]);
    let settings = Bed::read(&bed.user_settings());
    assert_eq!(settings, serde_json::from_str::<Value>(ADAPTER).unwrap());
    // The hook runs ADLC from an absolute pin, never from a bare program name.
    let pin = Bed::read(&bed.home.join(".claude/adlc-next/binary.json"));
    let pin = Path::new(pin.as_str().unwrap());
    assert!(pin.is_absolute() && pin.is_file(), "{}", pin.display());
    assert_eq!(
        pin.canonicalize().unwrap(),
        Path::new(support::BIN).canonicalize().unwrap()
    );

    // The user adds a hook after setup. Uninstall keeps it.
    let mut changed = settings.clone();
    changed["hooks"]["Stop"][0]["hooks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type": "command", "command": "~/bin/notify done"}));
    fs::write(bed.user_settings(), changed.to_string()).unwrap();

    bed.ok(&["uninstall"]);
    assert_eq!(
        Bed::read(&bed.user_settings()),
        json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "~/bin/notify done"}]}]}})
    );
    assert!(!bed.home.join(".claude/adlc-next").exists());
    assert_eq!(fs::read_to_string(&other).unwrap(), "my command");
}

#[test]
fn setup_project_adds_the_hooks_to_the_repository_and_disable_removes_them() {
    let bed = Bed::new("claude-code-project");
    let project = bed.repo.join(".claude/settings.json");
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(&project, r#"{"permissions": {"allow": ["Bash(ls)"]}}"#).unwrap();

    bed.ok(&["setup", "claude-code", "--project"]);
    let settings = Bed::read(&project);
    assert_eq!(adapter_entries(&settings), 4);
    assert_eq!(settings["permissions"]["allow"][0], "Bash(ls)");
    assert_eq!(adapter_entries(&Bed::read(&bed.user_settings())), 4);

    bed.ok(&["disable"]);
    assert_eq!(
        Bed::read(&project),
        json!({"permissions": {"allow": ["Bash(ls)"]}})
    );
    assert!(!bed.run(&["disable", "--project"]).status.success());
}

#[test]
fn setup_refuses_a_settings_file_that_is_not_json_and_leaves_it_alone() {
    let bed = Bed::new("claude-code-broken");
    fs::write(bed.user_settings(), "{ not json").unwrap();
    let output = bed.run(&["setup", "claude-code"]);
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("not valid JSON"), "{text}");
    assert_eq!(
        fs::read_to_string(bed.user_settings()).unwrap(),
        "{ not json"
    );
    assert!(
        !bed.home
            .join(".claude/settings.json.adlc-next.bak")
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn a_change_keeps_the_settings_permissions_and_a_symlinked_file() {
    use std::os::unix::fs::PermissionsExt;
    let bed = Bed::new("claude-code-link");
    let real = bed.repo.join("dotfiles/claude-settings.json");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    fs::write(&real, "{}").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&real, bed.user_settings()).unwrap();

    bed.ok(&["setup", "claude-code"]);
    assert!(
        fs::symlink_metadata(bed.user_settings())
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(adapter_entries(&Bed::read(&real)), 4);
    assert_eq!(
        fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let backup = bed.repo.join("dotfiles/claude-settings.json.adlc-next.bak");
    assert_eq!(
        fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[cfg(unix)]
#[test]
fn setup_project_refuses_a_symlinked_repository_settings_file() {
    let bed = Bed::new("claude-code-project-link");
    let outside = bed.home.join("outside.json");
    fs::write(&outside, "{}").unwrap();
    fs::create_dir_all(bed.repo.join(".claude")).unwrap();
    std::os::unix::fs::symlink(&outside, bed.repo.join(".claude/settings.json")).unwrap();
    let output = bed.run(&["setup", "claude-code", "--project"]);
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "{}");
}

#[cfg(unix)]
#[test]
fn setup_project_refuses_a_symlinked_repository_claude_folder() {
    let bed = Bed::new("claude-code-project-folder-link");
    let outside = bed.home.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, bed.repo.join(".claude")).unwrap();
    let output = bed.run(&["setup", "claude-code", "--project"]);
    assert!(!output.status.success(), "{output:?}");
    assert!(!outside.join("settings.json").exists());
}

#[test]
fn setup_project_adds_the_mcp_server_to_the_repository_and_disable_removes_only_it() {
    let bed = Bed::new("claude-code-project-mcp");
    let file = bed.repo.join(".mcp.json");
    let mine = json!({"mcpServers": {"mine": {"command": "my-server"}}, "other": 1});
    fs::write(&file, mine.to_string()).unwrap();
    let (name, server) = adapter_mcp_server();

    let text = bed.ok(&["setup", "claude-code", "--project"]);
    assert!(text.contains("claude-code-mcp: changed ("), "{text}");
    let config = Bed::read(&file);
    assert_eq!(config["mcpServers"][&name], server);
    assert_eq!(config["mcpServers"]["mine"], mine["mcpServers"]["mine"]);
    assert_eq!(config["other"], 1);
    assert!(bed.repo.join(".mcp.json.adlc-next.bak").is_file());
    // A second setup changes nothing.
    bed.ok(&["setup", "claude-code", "--project"]);
    assert_eq!(Bed::read(&file), config);

    bed.ok(&["disable"]);
    assert_eq!(Bed::read(&file), mine);
}

#[test]
fn setup_project_creates_the_mcp_file_and_keeps_a_changed_entry() {
    let bed = Bed::new("claude-code-project-mcp-new");
    let file = bed.repo.join(".mcp.json");
    bed.ok(&["setup", "claude-code", "--project"]);
    let (name, server) = adapter_mcp_server();
    assert_eq!(
        Bed::read(&file),
        json!({"mcpServers": {name.clone(): server}})
    );
    // Without --project, setup does not touch the repository's file.
    let other = Bed::new("claude-code-project-mcp-none");
    other.ok(&["setup", "claude-code"]);
    assert!(!other.repo.join(".mcp.json").exists());

    // A server of the same name that differs is the person's, and stays.
    let changed = json!({"mcpServers": {name: {"command": "/opt/adlc-next", "args": ["mcp"]}}});
    fs::write(&file, changed.to_string()).unwrap();
    bed.ok(&["setup", "claude-code", "--project"]);
    assert_eq!(Bed::read(&file), changed);
    bed.ok(&["disable"]);
    assert_eq!(Bed::read(&file), changed);
}

#[test]
fn setup_project_refuses_an_mcp_file_that_is_not_json_and_leaves_it_alone() {
    let bed = Bed::new("claude-code-project-mcp-broken");
    let file = bed.repo.join(".mcp.json");
    for broken in ["{ not json", r#"{"mcpServers": []}"#] {
        fs::write(&file, broken).unwrap();
        let output = bed.run(&["setup", "claude-code", "--project"]);
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&file).unwrap(), broken);
        assert!(!bed.repo.join(".mcp.json.adlc-next.bak").exists());
    }
}

#[cfg(unix)]
#[test]
fn setup_project_refuses_a_symlinked_mcp_file() {
    let bed = Bed::new("claude-code-project-mcp-link");
    let outside = bed.home.join("outside.json");
    fs::write(&outside, "{}").unwrap();
    std::os::unix::fs::symlink(&outside, bed.repo.join(".mcp.json")).unwrap();
    let output = bed.run(&["setup", "claude-code", "--project"]);
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&outside).unwrap(), "{}");
}

/// The adapter's MCP server entry, and its name.
fn adapter_mcp_server() -> (String, Value) {
    let config: Value =
        serde_json::from_str(include_str!("../../../../adapters/claude-code/mcp.json")).unwrap();
    let (name, server) = config["mcpServers"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    (name.clone(), server.clone())
}
