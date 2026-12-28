//! Lifecycle commands run against a scratch home and a copy of the binary.
use crate::support;

use adlc_conformance::fixture::link_or_copy;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const MANAGED: &[&str] = &[
    "plugins/adlc-next/index.ts",
    "plugins/adlc-next/package.json",
    "plugins/adlc-next/binary.json",
    "skills/adlc-next-report-issue/SKILL.md",
    "plugins/adlc-next/undo.mjs",
    "plugins/adlc-next/lifecycle.mjs",
    "skills/adlc-pr-artifact/SKILL.md",
    "skills/adlc-pr-artifact/assets/starter.html",
];

struct Bed {
    root: PathBuf,
    binary: PathBuf,
    config: PathBuf,
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Bed {
    fn new(label: &str) -> Self {
        let root = support::scratch_repo(label);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("tmp")).unwrap();
        let binary = root
            .join("bin")
            .join(format!("adlc-next{}", std::env::consts::EXE_SUFFIX));
        // No test writes into a binary copy in place, so a hard link is enough.
        link_or_copy(Path::new(support::BIN), &binary).unwrap();
        // A stand-in `opencode` on the bed's PATH, so setup finds OpenCode.
        support::write_opencode_stand_in(&root.join("bin"), 0o700);
        Self {
            config: root.join("config/opencode"),
            root: root.path.clone(),
            binary,
            _scratch: root,
        }
    }

    fn command(&self, binary: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(binary);
        command
            .args(args)
            .env_clear()
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("TMPDIR", self.root.join("tmp"))
            .env("PATH", self.binary.parent().unwrap())
            .current_dir(&self.root)
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(&self.binary, args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> Output {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        output
    }

    /// OpenCode's entry in the harness record of the personal settings file.
    fn record(&self) -> Option<String> {
        let bytes = fs::read(self.root.join(".config/adlc/settings.json")).ok()?;
        let settings: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        settings["harnesses"]["opencode"]
            .as_str()
            .map(str::to_string)
    }

    fn assert_managed(&self, installed: bool) {
        for name in MANAGED {
            let path = self.config.join(name);
            assert_eq!(path.is_file(), installed, "{}", path.display());
        }
        let path = self.root.join(".agents/skills/adlc-next/SKILL.md");
        assert_eq!(path.is_file(), installed, "{}", path.display());
    }

    fn put(&self, path: &str, content: &str) -> PathBuf {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for Bed {
    fn drop(&mut self) {
        // scratch_repo creates this unique directory; remove only our test copies.
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn disable_is_idempotent_doctor_respects_it_and_setup_restores_integration() {
    let bed = Bed::new("opencode-disable-setup");
    let old_skill = bed.put(
        "config/opencode/skills/adlc-next-user-config/SKILL.md",
        "old settings skill",
    );
    bed.ok(&["setup"]);
    assert_eq!(bed.record().as_deref(), Some("on"));
    bed.assert_managed(true);
    assert!(!old_skill.exists());
    assert!(!old_skill.parent().unwrap().exists());
    let extra = bed.put(
        "config/opencode/plugins/adlc-next/user.txt",
        "user plugin file",
    );

    bed.ok(&["disable"]);
    assert_eq!(bed.record().as_deref(), Some("off"));
    bed.assert_managed(false);
    assert_eq!(fs::read_to_string(&extra).unwrap(), "user plugin file");
    bed.ok(&["disable", "opencode"]);
    assert_eq!(bed.record().as_deref(), Some("off"));
    bed.assert_managed(false);

    let output = bed.ok(&["doctor"]);
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .to_lowercase()
            .contains("disabled"),
        "{output:?}"
    );
    assert_eq!(bed.record().as_deref(), Some("off"));
    bed.assert_managed(false);

    bed.ok(&["setup"]);
    assert_eq!(bed.record().as_deref(), Some("on"));
    bed.assert_managed(true);
    assert_eq!(
        fs::read_to_string(bed.config.join(MANAGED[0])).unwrap(),
        adlc::doctor::OPENCODE_PLUGIN
    );
    assert_eq!(
        fs::read_to_string(bed.config.join(MANAGED[3])).unwrap(),
        adlc::doctor::REPORT_SKILL
    );
    assert_eq!(
        fs::read_to_string(bed.config.join(MANAGED[4])).unwrap(),
        adlc::doctor::OPENCODE_UNDO
    );
    assert_eq!(
        fs::read_to_string(bed.config.join(MANAGED[5])).unwrap(),
        adlc::doctor::OPENCODE_LIFECYCLE
    );
    assert_eq!(
        fs::read_to_string(bed.root.join(".agents/skills/adlc-next/SKILL.md")).unwrap(),
        adlc::doctor::NEXT_SKILL
    );
    let package: serde_json::Value =
        serde_json::from_slice(&fs::read(bed.config.join(MANAGED[1])).unwrap()).unwrap();
    assert_eq!(package["exports"]["."], "./index.ts");
    let pin: String =
        serde_json::from_slice(&fs::read(bed.config.join(MANAGED[2])).unwrap()).unwrap();
    assert_eq!(
        Path::new(&pin).canonicalize().unwrap(),
        bed.binary.canonicalize().unwrap()
    );
    assert_eq!(fs::read_to_string(&extra).unwrap(), "user plugin file");
}

#[test]
fn nonterminal_uninstall_removes_only_integration_and_keeps_binary() {
    let bed = Bed::new("opencode-uninstall");
    bed.ok(&["setup", "opencode"]);
    bed.assert_managed(true);
    let old_skill = bed.put(
        "config/opencode/skills/adlc-next-user-config/SKILL.md",
        "old settings skill",
    );
    let kept = [
        bed.put(
            "config/opencode/plugins/adlc-next/user.txt",
            "plugin user data",
        ),
        bed.put(
            "config/opencode/skills/adlc-next-report-issue/notes.txt",
            "skill user data",
        ),
        bed.put(
            ".agents/skills/adlc-next/notes.txt",
            "agents skill user data",
        ),
        bed.put("config/opencode/plugins/adlc/index.ts", "old plugin"),
        bed.put("config/opencode/opencode.json", "user config"),
        bed.put(".config/adlc/settings.json", "personal settings"),
        bed.put(".adlc/runs/example/state.json", "run data"),
    ];
    let before: Vec<_> = kept.iter().map(|path| fs::read(path).unwrap()).collect();
    let binary_before = fs::read(&bed.binary).unwrap();
    let output = bed.ok(&["uninstall"]);
    bed.assert_managed(false);
    assert!(!old_skill.exists());
    assert!(!old_skill.parent().unwrap().exists());
    for (path, expected) in kept.iter().zip(before) {
        assert_eq!(fs::read(path).unwrap(), expected, "{}", path.display());
    }
    assert_eq!(fs::read(&bed.binary).unwrap(), binary_before);
    let text = format!(
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
    .to_lowercase();
    assert!(
        text.contains("binary") && (text.contains("remove") || text.contains("delete")),
        "{text}"
    );
    assert!(
        text.contains(&bed.binary.to_string_lossy().to_lowercase()),
        "{text}"
    );
}

#[test]
fn lifecycle_commands_reject_extra_arguments_and_run_selectors_without_changes() {
    let bed = Bed::new("opencode-lifecycle-arguments");
    bed.ok(&["setup", "opencode"]);
    let before: Vec<_> = MANAGED
        .iter()
        .map(|name| fs::read(bed.config.join(name)).unwrap())
        .collect();
    for verb in ["disable", "setup", "uninstall"] {
        for args in [
            vec![verb, "unexpected"],
            vec![verb, "--session", "example"],
            vec![verb, "--run", "example"],
            vec!["--session", "example", verb],
            vec!["--run", "example", verb],
        ] {
            let output = bed.run(&args);
            assert!(!output.status.success(), "{args:?}: {output:?}");
            assert_eq!(bed.record().as_deref(), Some("on"), "{args:?}");
            for (name, expected) in MANAGED.iter().zip(&before) {
                assert_eq!(
                    &fs::read(bed.config.join(name)).unwrap(),
                    expected,
                    "{args:?}: {name}"
                );
            }
            assert!(bed.binary.is_file(), "{args:?}");
        }
    }
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    fn visit(root: &Path, dir: &Path, entries: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                entries.push((relative, None));
                visit(root, &path, entries);
            } else {
                entries.push((relative, Some(fs::read(&path).unwrap())));
            }
        }
    }
    let mut entries = Vec::new();
    visit(dir, dir, &mut entries);
    entries.sort();
    entries
}

#[test]
fn lifecycle_refuses_a_different_opencode_config_before_changing_either() {
    for verb in ["disable", "setup", "uninstall"] {
        let bed = Bed::new("opencode-lifecycle-override");
        bed.ok(&["setup", "opencode"]);
        if verb == "setup" {
            bed.ok(&["disable"]);
        }
        bed.put(
            "override/plugins/adlc-next/index.ts",
            "active override plugin",
        );
        bed.put(
            "override/plugins/adlc-next/package.json",
            "override package",
        );
        bed.put("override/user.json", "override user data");
        let reads = bed.root.join("override");
        let before_config = snapshot(&bed.config);
        let before_reads = snapshot(&reads);
        let before_binary = fs::read(&bed.binary).unwrap();
        let output = bed
            .command(&bed.binary, &[verb])
            .env("OPENCODE_CONFIG_DIR", &reads)
            .output()
            .unwrap();
        let text = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.status.success(), "{verb}: {text}");
        assert!(text.contains("OPENCODE_CONFIG_DIR"), "{verb}: {text}");
        assert_eq!(
            snapshot(&bed.config),
            before_config,
            "{verb}: installed config changed"
        );
        assert_eq!(
            snapshot(&reads),
            before_reads,
            "{verb}: override config changed"
        );
        assert_eq!(
            fs::read(&bed.binary).unwrap(),
            before_binary,
            "{verb}: binary changed"
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn uninstall_with_a_different_opencode_config_does_not_prompt_on_a_terminal() {
    use std::io::Write;

    if !Path::new("/usr/bin/script").exists() {
        adlc_conformance::test_env::skip(
            "uninstall_with_a_different_opencode_config_does_not_prompt_on_a_terminal",
            "the program `/usr/bin/script`",
            "Install script (util-linux).",
        );
        return;
    }
    let bed = Bed::new("opencode-uninstall-override-terminal");
    bed.ok(&["setup", "opencode"]);
    bed.put(
        "override/plugins/adlc-next/index.ts",
        "active override plugin",
    );
    let reads = bed.root.join("override");
    let before_config = snapshot(&bed.config);
    let before_reads = snapshot(&reads);
    let before_binary = fs::read(&bed.binary).unwrap();
    let mut command = Command::new("/usr/bin/script");
    if cfg!(target_os = "macos") {
        command
            .args(["-q", "/dev/null"])
            .arg(&bed.binary)
            .arg("uninstall");
    } else {
        let quoted = format!(
            "'{}' uninstall",
            bed.binary.to_string_lossy().replace('\'', "'\\''")
        );
        command.args(["-q", "-e", "-c", &quoted, "/dev/null"]);
    }
    let mut child = command
        .env_clear()
        .env("HOME", &bed.root)
        .env("USERPROFILE", &bed.root)
        .env("XDG_CONFIG_HOME", bed.root.join("config"))
        .env("OPENCODE_CONFIG_DIR", &reads)
        .env("PATH", bed.binary.parent().unwrap())
        .current_dir(&bed.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"y\n").unwrap();
    let output = child.wait_with_output().unwrap();
    let text = format!(
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("OPENCODE_CONFIG_DIR"), "{text}");
    assert!(!text.contains("[y/N]"), "{text}");
    assert_eq!(snapshot(&bed.config), before_config);
    assert_eq!(snapshot(&reads), before_reads);
    assert_eq!(fs::read(&bed.binary).unwrap(), before_binary);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn interactive_npm_uninstall_only_removes_a_matching_nested_package() {
    use std::os::unix::fs::symlink;

    let node = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("node"))
        .find(|path| {
            Command::new(path)
                .arg("--version")
                .output()
                .is_ok_and(|out| out.status.success())
        });
    let script = Path::new("/usr/bin/script");
    if node.is_none() || !script.is_file() {
        adlc_conformance::test_env::skip(
            "interactive npm uninstall",
            "the programs `node` and `/usr/bin/script`",
            "Install Node 24 and script (util-linux).",
        );
        return;
    }
    let node = node.unwrap().canonicalize().unwrap();
    let platform = format!(
        "@mentimeter/adlc-next-{}-{}",
        std::env::consts::OS.replace("macos", "darwin"),
        match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            other => other,
        }
    );

    for case in ["matching", "mismatched", "independent"] {
        let bed = Bed::new("opencode-npm-uninstall");
        let global = bed.root.join("global/node_modules");
        let main = global.join("@mentimeter/adlc-next");
        let nested = main
            .join("node_modules")
            .join(&platform)
            .join("bin/adlc-next");
        let independent = global.join(&platform).join("bin/adlc-next");
        fs::create_dir_all(independent.parent().unwrap()).unwrap();
        link_or_copy(&bed.binary, &independent).unwrap();
        let binary = if case == "independent" {
            &independent
        } else {
            fs::create_dir_all(nested.parent().unwrap()).unwrap();
            link_or_copy(&bed.binary, &nested).unwrap();
            &nested
        };
        fs::create_dir_all(&main).unwrap();
        let dependency = if case == "mismatched" {
            "@mentimeter/adlc-next-other"
        } else {
            &platform
        };
        fs::write(
            main.join("package.json"),
            serde_json::json!({
                "name": "@mentimeter/adlc-next",
                "optionalDependencies": { dependency: "1.0.0" }
            })
            .to_string(),
        )
        .unwrap();
        // For the independent case Node really resolves the global platform binary;
        // that alone must not authorize uninstalling the main package.
        let resolved = Command::new(&node)
            .args(["-e", "process.stdout.write(require.resolve(process.argv[2] + '/bin/adlc-next', { paths: [process.argv[1]] }))"])
            .arg(&main).arg(&platform).output().unwrap();
        assert!(resolved.status.success(), "{case}: {resolved:?}");
        let resolved = PathBuf::from(String::from_utf8(resolved.stdout).unwrap())
            .canonicalize()
            .unwrap();
        assert_eq!(resolved, binary.canonicalize().unwrap(), "{case}");
        symlink(&node, bed.root.join("bin/node")).unwrap();
        support::write_executable(
            &bed.root.join("bin/npm"),
            r#"#!/bin/sh
printf '%s\n' "$*" >> "$NPM_LOG"
case "$*" in
  'root -g') printf '%s\n' "$NPM_ROOT" ;;
  'uninstall -g @mentimeter/adlc-next') exit 0 ;;
  *) exit 1 ;;
esac
"#,
            0o755,
        );
        let log = bed.root.join("npm.log");
        fs::write(&log, "").unwrap();
        let mut command = Command::new(script);
        if cfg!(target_os = "macos") {
            command
                .args(["-q", "/dev/null"])
                .arg(binary)
                .arg("uninstall");
        } else {
            let quoted = format!(
                "'{}' uninstall",
                binary.to_string_lossy().replace('\'', "'\\''")
            );
            command.args(["-q", "-e", "-c", &quoted, "/dev/null"]);
        }
        command
            .env_clear()
            .env("HOME", &bed.root)
            .env("USERPROFILE", &bed.root)
            .env("XDG_CONFIG_HOME", bed.root.join("config"))
            .env("PATH", bed.root.join("bin"))
            .env("NPM_LOG", &log)
            .env("NPM_ROOT", &global)
            .current_dir(&bed.root);
        let output = adlc_conformance::terminal::output_with_open_stdin(
            &mut command,
            b"y\n",
            adlc_conformance::terminal::TERMINAL_DEADLINE,
        );
        let text = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(text.contains("[y/N]"), "{case}: {text}");
        let calls = fs::read_to_string(&log).unwrap();
        if case == "matching" {
            assert_eq!(
                calls.lines().collect::<Vec<_>>(),
                ["root -g", "uninstall -g @mentimeter/adlc-next"],
                "{case}: {text}"
            );
        } else {
            assert!(
                !calls.lines().any(|line| line.starts_with("uninstall")),
                "{case}: {calls}\n{text}"
            );
            assert!(
                text.contains("binary was kept") || text.contains("binary. It was kept"),
                "{case}: {text}"
            );
        }
        // The fake npm records calls but never removes even the scratch binaries.
        assert_eq!(
            fs::read(binary).unwrap(),
            fs::read(&bed.binary).unwrap(),
            "{case}"
        );
        assert_eq!(
            fs::read(&independent).unwrap(),
            fs::read(&bed.binary).unwrap(),
            "{case}"
        );
    }
}

#[cfg(unix)]
#[test]
fn failed_setup_keeps_opencode_off_without_activating_plugin() {
    use std::os::unix::fs::PermissionsExt;

    let bed = Bed::new("opencode-failed-setup");
    bed.ok(&["setup", "opencode"]);
    bed.ok(&["disable"]);
    let skill_dir = bed.config.join("skills/adlc-next-report-issue");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::set_permissions(&skill_dir, fs::Permissions::from_mode(0o555)).unwrap();
    // Privileged users can bypass mode bits; skip instead of claiming failure injection worked.
    let probe = skill_dir.join("write-probe");
    if fs::write(&probe, "probe").is_ok() {
        fs::remove_file(probe).unwrap();
        fs::set_permissions(&skill_dir, fs::Permissions::from_mode(0o755)).unwrap();
        adlc_conformance::test_env::skip(
            "failed setup",
            "a user that file permissions bind; this user can write to a folder with mode 555",
            "Run the tests as a user that is not root.",
        );
        return;
    }
    let output = bed.run(&["setup", "opencode"]);
    if skill_dir.exists() {
        fs::set_permissions(&skill_dir, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(!output.status.success(), "{output:?}");
    let message = format!(
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        message.to_lowercase().contains("permission denied"),
        "{message}"
    );
    assert_eq!(bed.record().as_deref(), Some("off"));
    assert!(
        !bed.config.join("plugins/adlc-next/index.ts").exists(),
        "failed setup activated the plugin: {output:?}"
    );
}

#[cfg(unix)]
#[test]
fn lifecycle_commands_refuse_symlinked_integration_directories() {
    use std::os::unix::fs::symlink;

    // Doctor touches only a harness that is set up, so it needs to refuse only then.
    for verb in [
        &["disable", "opencode"][..],
        &["setup", "opencode"],
        &["uninstall"],
        &["doctor"],
    ] {
        for link in [
            "plugins",
            "plugins/adlc-next",
            "skills",
            "skills/adlc-next-report-issue",
            "skills/adlc-next-user-config",
            "skills/adlc-pr-artifact",
            "skills/adlc-pr-artifact/assets",
        ] {
            let bed = Bed::new("opencode-lifecycle-symlink");
            let external = bed.root.join("outside");
            fs::create_dir_all(&external).unwrap();
            // Populate every possible linked destination so removals and writes are visible.
            for name in [
                "index.ts",
                "undo.mjs",
                "lifecycle.mjs",
                "package.json",
                "binary.json",
                "SKILL.md",
                "adlc-next/index.ts",
                "adlc-next/undo.mjs",
                "adlc-next/lifecycle.mjs",
                "adlc-next/package.json",
                "adlc-next/binary.json",
                "adlc-next-report-issue/SKILL.md",
                "adlc-next-user-config/SKILL.md",
                "starter.html",
                "assets/starter.html",
                "adlc-pr-artifact/SKILL.md",
                "adlc-pr-artifact/assets/starter.html",
            ] {
                let path = external.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, format!("external {name}")).unwrap();
            }
            let destination = bed.config.join(link);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            symlink(&external, &destination).unwrap();
            let before = snapshot(&external);
            let output = bed.run(verb);
            if verb == ["doctor"] && link.starts_with("plugins") {
                assert!(output.status.success(), "{verb:?} {link}: {output:?}");
                assert!(
                    !fs::symlink_metadata(&destination)
                        .unwrap()
                        .file_type()
                        .is_symlink(),
                    "{verb:?} {link}"
                );
            } else if verb != ["doctor"] || link.starts_with("plugins") {
                assert!(!output.status.success(), "{verb:?} {link}: {output:?}");
            }
            assert_eq!(snapshot(&external), before, "{verb:?} {link}");
        }
    }
}

#[cfg(unix)]
#[test]
fn lifecycle_commands_refuse_a_symlinked_agents_skill() {
    use std::os::unix::fs::symlink;

    for verb in [
        &["disable", "opencode"][..],
        &["setup", "opencode"],
        &["uninstall"],
        &["doctor"],
    ] {
        for link_file in [false, true] {
            let bed = Bed::new("opencode-agents-symlink");
            bed.ok(&["setup", "opencode"]);
            let skill_dir = bed.root.join(".agents/skills/adlc-next");
            let skill_file = skill_dir.join("SKILL.md");
            let external = bed.root.join("outside");
            fs::create_dir_all(&external).unwrap();
            if link_file {
                fs::remove_file(&skill_file).unwrap();
                fs::write(external.join("SKILL.md"), "external").unwrap();
                symlink(external.join("SKILL.md"), &skill_file).unwrap();
            } else {
                fs::remove_dir_all(&skill_dir).unwrap();
                fs::write(external.join("SKILL.md"), "external").unwrap();
                symlink(&external, &skill_dir).unwrap();
            }
            let before = snapshot(&external);
            let output = bed.run(verb);
            if verb == ["doctor"] {
                assert!(
                    output.status.success(),
                    "{verb:?} file={link_file}: {output:?}"
                );
                assert_eq!(
                    fs::read_to_string(&skill_file).unwrap(),
                    adlc::doctor::NEXT_SKILL,
                    "{verb:?} file={link_file}"
                );
                assert!(
                    !fs::symlink_metadata(&skill_dir)
                        .unwrap()
                        .file_type()
                        .is_symlink(),
                    "{verb:?} file={link_file}"
                );
                assert!(
                    !fs::symlink_metadata(&skill_file)
                        .unwrap()
                        .file_type()
                        .is_symlink(),
                    "{verb:?} file={link_file}"
                );
            } else {
                assert!(
                    !output.status.success(),
                    "{verb:?} file={link_file}: {output:?}"
                );
            }
            assert_eq!(snapshot(&external), before, "{verb:?}");
        }
    }
}

#[cfg(all(
    unix,
    any(target_os = "macos", target_os = "linux"),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn update_runs_real_doctor_without_reinstalling_disabled_integration() {
    use sha2::{Digest, Sha256};

    let bed = Bed::new("opencode-update-disabled");
    bed.ok(&["setup", "opencode"]);
    bed.ok(&["disable"]);
    bed.assert_managed(false);

    // Update replaces this second scratch copy. Its downloaded shim runs the real
    // scratch binary's doctor, so this exercises update's actual finish path.
    let installed_dir = bed.root.join("installed");
    fs::create_dir_all(&installed_dir).unwrap();
    let installed = installed_dir.join("adlc-next");
    // Update renames a new file over this path and never writes it in place.
    link_or_copy(&bed.binary, &installed).unwrap();
    let platform = match (std::env::consts::ARCH, std::env::consts::OS) {
        ("aarch64", "macos") => "aarch64-apple-darwin",
        ("x86_64", "macos") => "x86_64-apple-darwin",
        ("aarch64", "linux") => "aarch64-unknown-linux-musl",
        ("x86_64", "linux") => "x86_64-unknown-linux-musl",
        _ => unreachable!(),
    };
    let asset = format!("adlc-next-999.0.0-{platform}");
    let assets = bed.root.join("assets");
    fs::create_dir_all(&assets).unwrap();
    let shim = "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'adlc-next 999.0.0'; else exec \"$REAL_BINARY\" \"$@\"; fi\n";
    fs::write(assets.join(&asset), shim).unwrap();
    let sum: String = Sha256::digest(shim.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    fs::write(assets.join("SHA256SUMS"), format!("{sum}  {asset}\n")).unwrap();
    let gh = bed.root.join("bin/gh");
    // Update runs gh from plain PATH, so a gh inside the checkout still runs.
    support::write_executable_in_checkout(
        &gh,
        r##"#!/bin/sh
case "$1" in
  api) printf '{"tag_name":"v999.0.0","assets":[{"name":"%s"},{"name":"SHA256SUMS"}]}' "$ASSET" ;;
  release)
    prev=""
    for arg in "$@"; do
      [ "$prev" = --dir ] && dir="$arg"
      [ "$prev" = --pattern ] && /bin/cp "$ASSETS/$arg" "$dir/$arg"
      prev="$arg"
    done ;;
  *) exit 1 ;;
esac
"##,
        0o755,
    );
    // Update needs a person at a terminal, so run it through `script` and answer the prompt.
    let Some(script) = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("script"))
        .find(|path| path.is_file())
    else {
        adlc_conformance::test_env::skip(
            "update on a terminal",
            "the program `script`",
            "Install script (util-linux).",
        );
        return;
    };
    let template = bed.command(&installed, &[]);
    let mut command = Command::new(script);
    if cfg!(target_os = "macos") {
        command
            .args(["-q", "/dev/null"])
            .arg(&installed)
            .args(["update", "v999.0.0"]);
    } else {
        let quoted = format!("'{}' update v999.0.0", installed.display());
        command.args(["-q", "-e", "-c", &quoted, "/dev/null"]);
    }
    command.env_clear().current_dir(&bed.root);
    for (key, value) in template.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    command
        .env("TERM", "dumb")
        .env("SHELL", "/bin/sh")
        .env("ASSET", &asset)
        .env("ASSETS", &assets)
        .env("REAL_BINARY", &bed.binary);
    // Keep stdin open until the child ends, so script does not see EOF early.
    let output = adlc_conformance::terminal::output_with_open_stdin(
        &mut command,
        b"y\n",
        adlc_conformance::terminal::TERMINAL_DEADLINE,
    );
    check_disabled_update(&bed, &installed, shim, output);
}

#[cfg(unix)]
fn check_disabled_update(bed: &Bed, installed: &Path, shim: &str, output: std::process::Output) {
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout).to_lowercase();
    assert!(
        text.contains("running adlc-next doctor") && text.contains("disabled"),
        "{text}"
    );
    assert_eq!(bed.record().as_deref(), Some("off"));
    bed.assert_managed(false);
    assert_eq!(fs::read_to_string(installed).unwrap(), shim);
    assert!(bed.binary.is_file());
}
