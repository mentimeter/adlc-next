use crate::support;

use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_adlc-next");

struct Repo(adlc_conformance::fixture::Scratch);
impl Repo {
    fn new() -> Self {
        // Outside every checkout on Unix, as before.
        #[cfg(unix)]
        let dir = adlc_conformance::fixture::outside_git_scratch("init-test");
        #[cfg(not(unix))]
        let dir = adlc_conformance::target_scratch!("init");
        Self::at(dir)
    }
    /// A repository outside every enclosing checkout, for the outside-repository tests.
    fn outside() -> Self {
        Self::at(adlc_conformance::fixture::outside_git_scratch(
            "init-outside",
        ))
    }
    fn at(dir: adlc_conformance::fixture::Scratch) -> Self {
        let repo = Self(dir);
        repo.git(&["init", "--quiet", "--initial-branch=master"]);
        repo.git(&["config", "user.email", "fixture@example.test"]);
        repo
    }
    fn command(&self, program: &str) -> Command {
        let mut c = adlc_conformance::core::isolated_command(program);
        c.current_dir(&self.0)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("GIT_CONFIG_GLOBAL", self.0.join("absent-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", self.0.parent().unwrap())
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        c
    }
    fn git(&self, args: &[&str]) {
        let o = self.command("git").args(args).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    fn put(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn init(&self) -> (i32, String) {
        let o = self.command(BIN).arg("init").output().unwrap();
        (
            o.status.code().unwrap(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    }
    fn config(&self) -> String {
        fs::read_to_string(self.0.join(".adlc/config.json")).unwrap()
    }
    fn success(&self) -> String {
        let (code, text) = self.init();
        assert_eq!(code, 0, "{text}");
        let config = self.config();
        adlc_evidence::signing_settings(&config).unwrap();
        adlc_models::ModelsConfig::from_config_json(Some(&config)).unwrap();
        adlc_packs::config::check_test_settings(&config).unwrap();
        text
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn ignored_probe(r: &Repo, path: &str) -> bool {
    let output = r
        .command("git")
        .args([
            "-c",
            "core.fsmonitor=false",
            "check-ignore",
            "--no-index",
            path,
        ])
        .output()
        .unwrap();
    assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
    output.status.success()
}

#[test]
fn ignored_adlc_star_gets_unignore_and_keeps_config_unignored() {
    let r = Repo::new();
    let original = ".adlc/*\n!.adlc/config.json\n";
    r.put(".gitignore", original);
    let text = r.success();
    let expected = format!("{original}!/.adlc/changes/\n!/.adlc/changes/**\n");
    assert_eq!(
        fs::read_to_string(r.0.join(".gitignore")).unwrap(),
        expected
    );
    assert!(
        text.contains(".gitignore: added !/.adlc/changes/, !/.adlc/changes/** (run documents were ignored by .gitignore:1:.adlc/*)"),
        "{text}"
    );
    assert!(text.contains("review .adlc/config.json and .gitignore, commit them"));
    assert!(!ignored_probe(&r, ".adlc/changes/T-0/spec.md"));
    assert!(!ignored_probe(&r, ".adlc/changes/T-0/ticket.json"));
    assert!(!ignored_probe(&r, ".adlc/config.json"));
    assert!(r.success().contains(".gitignore: unchanged"));
    assert_eq!(
        fs::read_to_string(r.0.join(".gitignore")).unwrap(),
        expected
    );
    let staged = r
        .command("git")
        .args(["diff", "--cached", "--name-only"])
        .output()
        .unwrap();
    assert!(staged.status.success());
    assert!(staged.stdout.is_empty());
}

#[test]
fn unignored_repository_is_left_alone() {
    let r = Repo::new();
    assert!(
        r.success()
            .contains(".gitignore: unchanged (.adlc/changes/ is not ignored)")
    );
    assert!(!r.0.join(".gitignore").exists());
    let original = ".adlc/*\n!/.adlc/changes/\n!/.adlc/changes/**\n";
    r.put(".gitignore", original);
    assert!(r.success().contains(".gitignore: unchanged"));
    assert_eq!(
        fs::read_to_string(r.0.join(".gitignore")).unwrap(),
        original
    );
}

#[test]
fn info_exclude_rule_is_overridden_from_gitignore() {
    let r = Repo::new();
    r.put(".git/info/exclude", ".adlc/*\n");
    assert!(r.success().contains(".git/info/exclude:1:.adlc/*"));
    assert_eq!(
        fs::read_to_string(r.0.join(".gitignore")).unwrap(),
        "!/.adlc/changes/\n!/.adlc/changes/**\n"
    );
    assert!(!ignored_probe(&r, ".adlc/changes/T-0/spec.md"));
}

#[test]
fn nested_ignore_file_is_a_warning_without_a_write() {
    for name in [".adlc/.gitignore", ".adlc/changes/.gitignore"] {
        let r = Repo::new();
        r.put(".gitignore", "# keep this file\n");
        r.put(name, "*\n");
        let text = r.success();
        assert!(
            text.contains(&format!(".gitignore: warning: {name}:1:*")),
            "{text}"
        );
        assert!(
            text.contains(&format!("Remove line 1 (`*`) of {name}")),
            "{text}"
        );
        assert_eq!(
            fs::read_to_string(r.0.join(".gitignore")).unwrap(),
            "# keep this file\n"
        );
        assert_eq!(fs::read_to_string(r.0.join(name)).unwrap(), "*\n");
        assert!(ignored_probe(&r, ".adlc/changes/T-0/spec.md"));
    }
}

#[test]
fn crlf_gitignore_keeps_line_endings() {
    let r = Repo::new();
    r.put(".gitignore", "# keep\r\n.adlc/*\r\n");
    r.success();
    assert_eq!(
        fs::read(r.0.join(".gitignore")).unwrap(),
        b"# keep\r\n.adlc/*\r\n!/.adlc/changes/\r\n!/.adlc/changes/**\r\n"
    );
}

#[test]
fn global_excludes_rule_is_overridden_from_gitignore() {
    let r = Repo::new();
    r.put("global-ignore", ".adlc/*\n");
    r.git(&[
        "config",
        "core.excludesFile",
        r.0.join("global-ignore").to_str().unwrap(),
    ]);
    assert!(r.success().contains("global-ignore:1:.adlc/*"));
    assert!(!ignored_probe(&r, ".adlc/changes/T-0/spec.md"));
}

#[test]
fn gitignore_wrong_type_is_refused_before_config_is_written() {
    let r = Repo::new();
    r.put(".git/info/exclude", ".adlc/*\n");
    fs::create_dir(r.0.join(".gitignore")).unwrap();
    let (code, text) = r.init();
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains(".gitignore") && text.contains("wrong file type"),
        "{text}"
    );
    assert!(!r.0.join(".adlc").exists());
}

#[cfg(unix)]
#[test]
fn symlinked_gitignore_is_refused_before_config_is_written() {
    let r = Repo::new();
    r.put(".git/info/exclude", ".adlc/*\n");
    r.put("ignore-target", ".adlc/*\n");
    std::os::unix::fs::symlink("ignore-target", r.0.join(".gitignore")).unwrap();
    let (code, text) = r.init();
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains(".gitignore") && text.contains("symlink"),
        "{text}"
    );
    assert!(!r.0.join(".adlc").exists());
    assert_eq!(
        fs::read_to_string(r.0.join("ignore-target")).unwrap(),
        ".adlc/*\n"
    );
}

#[test]
fn linked_worktree_simulates_ignore_rules_without_changing_the_main_tree() {
    let r = Repo::new();
    r.git(&[
        "-c",
        "user.name=Fixture",
        "commit",
        "--allow-empty",
        "--no-gpg-sign",
        "-m",
        "base",
    ]);
    let linked = r.0.join("linked");
    r.git(&["worktree", "add", "-b", "linked", linked.to_str().unwrap()]);
    fs::write(linked.join(".gitignore"), ".adlc/\n").unwrap();
    let output = r
        .command(BIN)
        .current_dir(&linked)
        .arg("init")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        fs::read_to_string(linked.join(".gitignore")).unwrap(),
        ".adlc/\n!/.adlc/\n/.adlc/*\n!/.adlc/changes/\n!/.adlc/changes/**\n"
    );
    assert!(!r.0.join(".gitignore").exists());
    assert!(!r.0.join(".adlc").exists());
}

#[test]
fn nested_rule_hidden_by_an_ignored_parent_names_the_nested_file() {
    let r = Repo::new();
    r.put(".gitignore", ".adlc/\n");
    r.put(".adlc/.gitignore", "*\n");
    let text = r.success();
    assert!(
        text.contains(".gitignore: warning: .adlc/.gitignore:1:*"),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(r.0.join(".gitignore")).unwrap(),
        ".adlc/\n"
    );
}

#[test]
fn ignore_probe_reads_the_persons_global_git_configuration() {
    let r = Repo::new();
    r.put("person-ignore", ".adlc/*\n");
    let config = r.0.join("person-config");
    r.git(&[
        "config",
        "--file",
        config.to_str().unwrap(),
        "core.excludesFile",
        r.0.join("person-ignore").to_str().unwrap(),
    ]);
    let output = r
        .command(BIN)
        .env("GIT_CONFIG_GLOBAL", &config)
        .arg("init")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("person-ignore:1:.adlc/*"));
    let probe = r
        .command("git")
        .env("GIT_CONFIG_GLOBAL", &config)
        .args(["check-ignore", "--no-index", ".adlc/changes/T-0/spec.md"])
        .output()
        .unwrap();
    assert_eq!(probe.status.code(), Some(1), "{probe:?}");
}

#[cfg(unix)]
#[test]
fn simulation_does_not_follow_a_nested_ignore_symlink() {
    let r = Repo::new();
    r.put(".gitignore", ".adlc/*\n");
    r.put("nested-ignore-target", "*\n");
    fs::create_dir(r.0.join(".adlc")).unwrap();
    std::os::unix::fs::symlink("../nested-ignore-target", r.0.join(".adlc/.gitignore")).unwrap();
    let text = r.success();
    assert!(
        text.contains(".gitignore: added !/.adlc/changes/, !/.adlc/changes/**"),
        "{text}"
    );
    assert!(!ignored_probe(&r, ".adlc/changes/T-0/spec.md"));
    assert!(
        fs::symlink_metadata(r.0.join(".adlc/.gitignore"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[cfg(unix)]
#[test]
fn healthy_repo_with_symlinked_gitignore_still_inits() {
    let r = Repo::new();
    r.put("ignore-target", ".adlc/*\n");
    std::os::unix::fs::symlink("ignore-target", r.0.join(".gitignore")).unwrap();
    let text = r.success();
    assert!(text.contains(".gitignore: unchanged"), "{text}");
    assert!(
        fs::symlink_metadata(r.0.join(".gitignore"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(r.0.join("ignore-target")).unwrap(), b".adlc/*\n");
    assert!(!ignored_probe(&r, ".adlc/changes/T-0/spec.md"));
}

#[test]
fn extending_an_existing_short_block_does_not_duplicate_lines() {
    let r = Repo::new();
    r.put("relative-ignore", ".adlc/\n");
    r.git(&["config", "core.excludesFile", "relative-ignore"]);
    r.put(
        ".gitignore",
        "# keep\r\n!/.adlc/changes/\r\n!/.adlc/changes/**\r\n",
    );
    let text = r.success();
    let expected = "# keep\r\n!/.adlc/\r\n/.adlc/*\r\n!/.adlc/changes/\r\n!/.adlc/changes/**\r\n";
    assert_eq!(
        fs::read_to_string(r.0.join(".gitignore")).unwrap(),
        expected
    );
    assert!(
        text.contains(".gitignore: added !/.adlc/, /.adlc/* (run documents"),
        "{text}"
    );
    assert!(!ignored_probe(&r, ".adlc/changes/T-0/spec.md"));
    assert!(r.success().contains(".gitignore: unchanged"));
    assert_eq!(
        fs::read_to_string(r.0.join(".gitignore")).unwrap(),
        expected
    );
}

#[cfg(unix)]
#[test]
fn adding_sections_preserves_existing_config_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new();
    r.put(".adlc/config.json", "{\"custom\":true}\n");
    let path = r.0.join(".adlc/config.json");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    r.success();
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn invalid_owned_sections_have_only_the_init_next_step() {
    for original in [
        r#"{"test":{"command":42}}"#,
        r#"{"signing":false}"#,
        r#"{"models":false}"#,
        r#"{"models":{"strengths":{"mid":42}}}"#,
        r#"{"signals":{"sensitive-code":{"paths":["../outside"]}}}"#,
        r#"{"signals":{"behavior-change":{"judgePaths":false}}}"#,
    ] {
        let r = Repo::new();
        r.put(".adlc/config.json", original);
        let (code, text) = r.init();
        assert_eq!(code, 1, "{text}");
        assert_eq!(text.matches("then ").count(), 1, "{text}");
        assert_eq!(text.matches("Fix").count(), 1, "{text}");
        assert!(
            !text.contains("call done")
                && !text.contains("then retry")
                && !text.contains("Fix the file:"),
            "{text}"
        );
        assert!(
            text.contains("Fix .adlc/config.json or its folder, then run adlc-next init again."),
            "{text}"
        );
        assert_eq!(r.config(), original);
    }
}

#[test]
fn invalid_signing_names_the_file_and_expected_shape() {
    let r = Repo::new();
    let original = r#"{"signing":false}"#;
    r.put(".adlc/config.json", original);
    let (code, text) = r.init();
    assert_eq!(code, 1, "{text}");
    assert_eq!(
        text,
        "init-config: .adlc/config.json: Cannot read signing settings. Expected signing as {mode: git or unsigned, emailDomain: a lowercase domain}. Fix .adlc/config.json or its folder, then run adlc-next init again.\n"
    );
    assert_eq!(r.config(), original);
}

#[test]
fn invalid_manifests_name_the_manifest_to_fix() {
    for (name, bytes) in [
        ("package.json", &b"{"[..]),
        ("package.json", &b"\xff"[..]),
        ("Cargo.toml", &b"\xff"[..]),
    ] {
        let r = Repo::new();
        fs::write(r.0.join(name), bytes).unwrap();
        let (code, text) = r.init();
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains(&format!("Fix {name}, then run adlc-next init again.")),
            "{text}"
        );
        assert!(!text.contains(".adlc/config.json or its folder"), "{text}");
        assert_eq!(text.matches("then ").count(), 1, "{text}");
        assert!(!r.0.join(".adlc").exists());
        assert_eq!(fs::read(r.0.join(name)).unwrap(), bytes);
    }
}

#[cfg(unix)]
#[test]
fn a_failed_new_config_write_removes_the_created_file() {
    let r = Repo::new();
    let output = r
        .command("/bin/sh")
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 0 || exit; exec \"$1\" init",
            "init-write-failure",
            BIN,
        ])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("Cannot write .adlc/config.json"), "{text}");
    assert!(
        !r.0.join(".adlc/config.json").exists(),
        "a failed write left a partial config"
    );
}

#[test]
fn package_managers_and_missing_dependency() {
    for (lock, expected) in [
        ("", "npm test"),
        ("package-lock.json", "npm test"),
        ("pnpm-lock.yaml", "pnpm test"),
        ("yarn.lock", "yarn test"),
        ("bun.lock", "bun test"),
        ("bun.lockb", "bun test"),
    ] {
        let r = Repo::new();
        r.put("package.json", r#"{"scripts":{"test":"node test.js"}}"#);
        if !lock.is_empty() {
            r.put(lock, "");
        }
        let text = r.success();
        let config = r.config();
        let v: Value = serde_json::from_str(&config).unwrap();
        assert_eq!(v["test"]["command"], expected);
        assert!(config.ends_with('\n'));
        assert!(config.find("\"signing\"") < config.find("\"test\""));
        assert!(config.find("\"test\"") < config.find("\"packs\""));
        assert!(!config.contains("\"models\""), "{config}");
        assert!(text.contains("packs: typescript (package.json)"), "{text}");
        assert!(
            text.contains("warning") && text.contains("typescript"),
            "{text}"
        );
        assert!(
            text.contains("signing: added (emailDomain example.test)"),
            "{text}"
        );
    }
}

#[test]
fn stub_tsconfig_and_no_pack_have_no_test() {
    for (name, contents, pack) in [
        (
            "package.json",
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"},"devDependencies":{"typescript":"*"}}"#,
            "typescript",
        ),
        ("tsconfig.json", "{}", "typescript"),
        (
            "unrelated",
            "",
            "none found (built in: rust, typescript, ruby, python, go)",
        ),
        ("Gemfile", "source \"https://rubygems.org\"\n", "ruby"),
        ("pyproject.toml", "[project]\nname = \"demo\"\n", "python"),
    ] {
        let r = Repo::new();
        r.put(name, contents);
        let text = r.success();
        assert!(text.contains(&format!("packs: {pack}")), "{text}");
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        assert!(v.get("test").is_none());
        assert!(v.get("signing").is_some() && v.get("models").is_none());
    }
}

#[test]
fn a_ruby_or_python_manifest_names_a_test_command_only_when_it_shows_the_runner() {
    const PYPROJECT: &str = "[project]\nname = \"demo\"\n";
    for (files, pack, expected, effect) in [
        (
            vec![(
                "Gemfile",
                "source \"https://rubygems.org\"\ngem \"rails\"\n",
            )],
            "ruby (Gemfile)",
            None,
            None,
        ),
        (
            vec![("Gemfile", "group :test do\n  gem \"minitest\"\nend\n")],
            "ruby (Gemfile)",
            None,
            None,
        ),
        (
            vec![("Gemfile", "gem \"rspec\"\n")],
            "ruby (Gemfile)",
            Some("bundle exec rspec"),
            None,
        ),
        (
            vec![("Gemfile", "  gem 'rspec-rails', require: false\n")],
            "ruby (Gemfile)",
            Some("bundle exec rspec"),
            None,
        ),
        (
            vec![("Gemfile", "# gem \"rspec\"\n")],
            "ruby (Gemfile)",
            None,
            None,
        ),
        (
            vec![("Gemfile", ""), (".rspec", "--color\n")],
            "ruby (Gemfile)",
            Some("bundle exec rspec"),
            None,
        ),
        // A pyproject.toml alone names no test runner and no environment manager.
        (
            vec![("pyproject.toml", PYPROJECT)],
            "python (pyproject.toml)",
            None,
            None,
        ),
        (
            vec![("pyproject.toml", PYPROJECT), ("uv.lock", "version = 1\n")],
            "python (pyproject.toml)",
            None,
            None,
        ),
        (
            vec![(
                "pyproject.toml",
                "[project]\nname = \"demo\"\ndependencies = [\"pytester-lib\", \"pytest_tools\"]\n",
            )],
            "python (pyproject.toml)",
            None,
            None,
        ),
        (
            vec![(
                "pyproject.toml",
                "[project]\nname = \"demo\"\n\n[tool.pytest.ini_options]\ntestpaths = [\"tests\"]\n",
            )],
            "python (pyproject.toml)",
            Some("python3 -m pytest"),
            Some("python3 that is first on PATH"),
        ),
        (
            vec![
                (
                    "pyproject.toml",
                    "[project]\nname = \"demo\"\n\n[dependency-groups]\ndev = [\"pytest>=8\"]\n",
                ),
                ("uv.lock", "version = 1\n"),
            ],
            "python (pyproject.toml)",
            Some("uv run --locked pytest"),
            Some("can download and install packages"),
        ),
        (
            vec![
                ("pyproject.toml", PYPROJECT),
                ("pytest.ini", "[pytest]\n"),
                ("poetry.lock", ""),
            ],
            "python (pyproject.toml)",
            Some("poetry run pytest"),
            Some("installs nothing"),
        ),
        (
            vec![
                ("setup.py", "from setuptools import setup\nsetup()\n"),
                ("tox.ini", "[pytest]\naddopts = -q\n"),
            ],
            "python (setup.py)",
            Some("python3 -m pytest"),
            Some("starts no service"),
        ),
        (
            vec![
                ("setup.py", "from setuptools import setup\nsetup()\n"),
                ("setup.cfg", "[tool:pytest]\n"),
                ("pdm.lock", ""),
            ],
            "python (setup.py)",
            Some("pdm run pytest"),
            None,
        ),
        (
            vec![("pyproject.toml", PYPROJECT), ("conftest.py", "")],
            "python (pyproject.toml)",
            Some("python3 -m pytest"),
            None,
        ),
    ] {
        let r = Repo::new();
        for (name, contents) in &files {
            r.put(name, contents);
        }
        let text = r.success();
        assert!(
            text.contains(&format!("packs: {pack}")),
            "{files:?}: {text}"
        );
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        match expected {
            Some(command) => assert_eq!(v["test"]["command"], command, "{files:?}"),
            None => assert!(v.get("test").is_none(), "{files:?}: {v}"),
        }
        let notes: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("test: note: "))
            .collect();
        match effect {
            Some(effect) => assert!(
                notes.len() == 1 && notes[0].contains(effect),
                "{files:?}: {text}"
            ),
            None if pack.starts_with("ruby") || expected.is_none() => {
                assert!(notes.is_empty(), "{files:?}: {text}");
            }
            None => assert_eq!(notes.len(), 1, "{files:?}: {text}"),
        }
    }
}

#[test]
fn a_go_module_names_go_test_as_the_test_command() {
    for (files, pack) in [
        (
            vec![("go.mod", "module example.test/demo\n\ngo 1.22\n")],
            "go (go.mod)",
        ),
        (
            vec![("go.mod", "module example.test/demo\n"), ("go.sum", "")],
            "go (go.mod)",
        ),
    ] {
        let r = Repo::new();
        for (name, contents) in &files {
            r.put(name, contents);
        }
        let text = r.success();
        assert!(
            text.contains(&format!("packs: {pack}")),
            "{files:?}: {text}"
        );
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        assert_eq!(v["test"]["command"], "go test ./...", "{files:?}");
    }
}

#[test]
fn a_python_project_gets_the_static_checks_that_its_files_configure() {
    const MYPY: &str = "[tool.mypy]\nfiles = [\"src\"]\n";
    const ALL: &str = "[tool.ruff]\n[tool.ruff.format]\n[tool.mypy]\nfiles = [\"src\"]\n";
    // The files, the `staticChecks` that init adds, and text that its lines hold.
    type Row = (
        Vec<(&'static str, &'static str)>,
        Value,
        &'static [&'static str],
    );
    let rows: [Row; 5] = [
        (
            vec![("pyproject.toml", "[project]\nname = \"demo\"\n")],
            Value::Null,
            &[
                "python/mypy does not run until the repository has `files` in the [mypy] table of mypy.ini",
            ],
        ),
        (
            vec![("pyproject.toml", MYPY)],
            Value::Null,
            &["static checks: note: the tools of python/mypy run from PATH"],
        ),
        (
            vec![("pyproject.toml", ALL), ("uv.lock", "version = 1\n")],
            serde_json::json!({
                "python/mypy": "uv run --locked mypy",
            }),
            &[
                "static checks: added (python/mypy, through `uv run --locked`)",
                "static checks: note: uv run first syncs",
            ],
        ),
        (
            vec![
                ("setup.py", "from setuptools import setup\nsetup()\n"),
                ("mypy.ini", "[mypy]\nfiles = src\n"),
                ("poetry.lock", ""),
            ],
            serde_json::json!({"python/mypy": "poetry run mypy"}),
            &["static checks: added (python/mypy, through `poetry run`)"],
        ),
        (
            vec![
                ("pyproject.toml", ALL),
                ("uv.lock", ""),
                (
                    ".adlc/config.json",
                    "{\"staticChecks\":{\"python/mypy\":\"mypy src\"}}\n",
                ),
            ],
            serde_json::json!({"python/mypy": "mypy src"}),
            &["static checks: kept"],
        ),
    ];
    for (files, expected, texts) in rows {
        let r = Repo::new();
        for (name, contents) in &files {
            r.put(name, contents);
        }
        let text = r.success();
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        assert_eq!(
            v.get("staticChecks").cloned().unwrap_or(Value::Null),
            expected,
            "{files:?}: {text}"
        );
        for want in texts {
            assert!(text.contains(want), "{files:?}: {want}\n{text}");
        }
    }
}

#[test]
fn rust_crate_workspace_and_ambiguous_commands() {
    for (cargo, expected) in [
        ("[package]\nname = \"fixture\"\n", "cargo test"),
        ("[workspace]\nmembers = []\n", "cargo test --workspace"),
        ("[ workspace ]\nmembers = []\n", "cargo test --workspace"),
        (
            "[package]\nname = \"fixture\"\n\n[workspace.package]\nversion = \"0.1.0\"\n",
            "cargo test --workspace",
        ),
        ("[workspace . package] # shared\n", "cargo test --workspace"),
        (
            "[package]\nname = \"fixture\"\n\n[workspaces]\n",
            "cargo test",
        ),
        ("[dependencies.workspace]\n", "cargo test"),
        ("[[workspace]]\n", "cargo test"),
    ] {
        let r = Repo::new();
        r.put("Cargo.toml", cargo);
        r.success();
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        assert_eq!(v["test"]["command"], expected);
    }
    let r = Repo::new();
    r.put("Cargo.toml", "[workspace]\n");
    r.put(
        "package.json",
        r#"{"scripts":{"test":"node test.js"},"dependencies":{"typescript":"*"}}"#,
    );
    let text = r.success();
    assert!(
        text.contains("cargo test --workspace") && text.contains("npm test"),
        "{text}"
    );
    let v: Value = serde_json::from_str(&r.config()).unwrap();
    assert!(v.get("test").is_none());
}

#[test]
fn init_turns_on_ci_broad_tests_only_for_a_pull_request_test_job() {
    const TESTS: &str = "on:\n  pull_request:\n  merge_group:\njobs:\n  tests:\n    strategy:\n      matrix:\n        os: [ubuntu-latest, macos-latest]\n    steps:\n      - run: cargo test\n";
    const PUSH_ONLY: &str = "on:\n  push:\njobs:\n  tests:\n    steps:\n      - run: cargo test\n";
    // Config before init, workflow, expected ciChecks (None: no broadTests key), output part.
    type Row<'a> = (
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a [&'a str]>,
        &'a str,
    );
    let rows: [Row; 5] = [
        (
            None,
            Some(TESTS),
            Some(&["tests (ubuntu-latest)", "tests (macos-latest)"]),
            "broad tests: ci (CI checks: tests (ubuntu-latest), tests (macos-latest)). build runs only the changed tests, and these checks must pass in CI. To turn it off, remove test.broadTests and test.ciChecks from .adlc/config.json",
        ),
        (
            None,
            None,
            None,
            "broad tests: local (no CI job surely runs the tests on each pull request)",
        ),
        (
            None,
            Some(PUSH_ONLY),
            None,
            "broad tests: not counted: .github/workflows/ci.yml job tests: the workflow runs on push only, not on pull_request or merge_group",
        ),
        (
            Some(r#"{"test":{"command":"cargo test"}}"#),
            Some(TESTS),
            None,
            "broad tests: local (test is kept). CI runs the tests in tests (ubuntu-latest), tests (macos-latest); adlc-next doctor shows the lines to add",
        ),
        (
            Some(r#"{"test":{"command":"cargo test","broadTests":"local"}}"#),
            Some(TESTS),
            None,
            "broad tests: kept",
        ),
    ];
    for (config, workflow, checks, line) in rows {
        let r = Repo::new();
        r.put("Cargo.toml", "[package]\nname = \"fixture\"\n");
        if let Some(config) = config {
            r.put(".adlc/config.json", config);
        }
        if let Some(workflow) = workflow {
            r.put(".github/workflows/ci.yml", workflow);
        }
        let text = r.success();
        assert!(text.lines().any(|l| l == line), "{line}\n{text}");
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        match checks {
            Some(checks) => {
                assert_eq!(v["test"]["broadTests"], "ci", "{text}");
                assert_eq!(v["test"]["ciChecks"], serde_json::json!(checks), "{text}");
            }
            None => assert_eq!(
                v["test"].get("broadTests").cloned(),
                config.and_then(|c| serde_json::from_str::<Value>(c).unwrap()["test"]
                    .get("broadTests")
                    .cloned()),
                "{text}"
            ),
        }
        assert_eq!(
            adlc_packs::config::ci_checks_from(&r.config()).unwrap(),
            checks.map(|checks| checks.iter().map(|c| c.to_string()).collect())
        );
    }
}

#[test]
fn init_from_a_subfolder_detects_the_repository_root() {
    let r = Repo::new();
    r.put(
        "package.json",
        r#"{"scripts":{"test":"node test.js"},"dependencies":{"typescript":"*"}}"#,
    );
    fs::create_dir(r.0.join("nested")).unwrap();
    let output = r
        .command(BIN)
        .arg("init")
        .current_dir(r.0.join("nested"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("warning"), "{text}");
    assert!(r.0.join(".adlc/config.json").is_file());
    assert!(!r.0.join("nested/.adlc").exists());
}

#[test]
fn signing_email_cases() {
    for (email, domain) in [
        (None, None),
        (Some("fixture@users.noreply.github.com"), None),
        (Some("fixture@EXAMPLE.TEST"), Some("example.test")),
    ] {
        let r = Repo::new();
        if let Some(email) = email {
            r.git(&["config", "user.email", email]);
        } else {
            r.git(&["config", "--unset", "user.email"]);
        }
        let text = r.success();
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        if let Some(domain) = domain {
            assert_eq!(v["signing"]["emailDomain"], domain);
        } else {
            assert!(v.get("signing").is_none());
            assert!(text.contains("skipped") && text.contains("Fix:"), "{text}");
        }
    }
}

#[test]
fn append_preserves_indent_line_endings_and_writes_canonical_key_order() {
    for (indent, newline) in [("  ", "\n"), ("\t", "\r\n")] {
        let r = Repo::new();
        let zeta = "\"zeta\": {\"nested\": \"}}\"}";
        let alpha = "\"alpha\": 7";
        let original =
            format!("{{{newline}{indent}{zeta},{newline}{indent}{alpha}{newline}}}{newline}");
        r.put(".adlc/config.json", &original);
        let text = r.success();
        let merged = r.config();
        assert!(merged.contains(&format!("{indent}{zeta}")), "{merged}");
        assert!(merged.contains(&format!("{indent}{alpha}")), "{merged}");
        let keys = ["signing", "packs", "zeta", "alpha"];
        let mut previous = 0;
        for key in keys {
            let at = merged
                .find(&format!("{newline}{indent}\"{key}\":"))
                .unwrap_or_else(|| panic!("{key} missing from {merged}"));
            assert!(at >= previous, "{key} is out of order in {merged}");
            previous = at;
        }
        if newline == "\r\n" {
            assert!(!merged.replace("\r\n", "").contains('\n'));
        }
        assert!(text.contains("kept 2 other keys"), "{text}");
        let path = r.0.join(".adlc/config.json");
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let text = r.success();
        assert_eq!(r.config(), merged);
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), before);
        assert!(
            text.contains("signing: kept") && text.contains("models: built-in defaults apply"),
            "{text}"
        );

        let full = format!(
            "{{{newline}{indent}\"repositoryChecks\": [],{newline}{indent}\"humanGates\": {{\"promptApproval\": \"allowed\"}},{newline}{indent}\"test\": {{\"command\": \"custom test\"}},{newline}{indent}\"signals\": {{}},{newline}{indent}\"models\": {{}},{newline}{indent}\"signing\": {{\"mode\": \"unsigned\"}},{newline}{indent}\"gate\": {{\"mode\": \"warn\"}},{newline}{indent}\"zeta\": 1,{newline}{indent}\"alpha\": 2{newline}}}{newline}"
        );
        let r = Repo::new();
        r.put(".adlc/config.json", &full);
        r.success();
        let merged = r.config();
        let keys = [
            "gate",
            "signing",
            "models",
            "test",
            "packs",
            "humanGates",
            "repositoryChecks",
            "signals",
            "zeta",
            "alpha",
        ];
        let mut previous = 0;
        for key in keys {
            let at = merged
                .find(&format!("{newline}{indent}\"{key}\":"))
                .unwrap_or_else(|| panic!("{key} missing from {merged}"));
            assert!(at >= previous, "{key} is out of order in {merged}");
            previous = at;
        }
        if newline == "\r\n" {
            assert!(!merged.replace("\r\n", "").contains('\n'));
        }
    }
}

#[test]
fn present_owned_values_and_this_repository_are_unchanged() {
    let own =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.adlc/config.json"))
            .unwrap();
    for original in [own, "{\"models\":{},\"test\":{\"command\":\"custom test\"},\"signing\":{\"mode\":\"unsigned\"},\"packs\":{\"use\":[\"typescript-lint\",\"accessibility\",\"rust-lint\"]}}".into(), "{\"models\":{\"families\":[\"anthropic\"]},\"test\":{\"command\":\"custom test\"},\"signing\":{\"mode\":\"unsigned\"},\"packs\":{\"use\":[\"typescript-lint\",\"accessibility\",\"rust-lint\"]}}".into()] {
        let r = Repo::new(); r.put(".adlc/config.json", &original);
        let path = r.0.join(".adlc/config.json"); let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let text = r.success();
        assert_eq!(r.config(), original);
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), modified);
        for key in ["test", "signing", "models", "rule packs"] { assert!(text.contains(&format!("{key}: kept")), "{text}"); }
    }
    let r = Repo::new();
    r.put(
        ".adlc/config.json",
        r#"{"test":{"command":"cargo test","scopes":[{"paths":["docs/**"],"command":"cargo test"}]}}"#,
    );
    let text = r.success();
    assert!(
        text.contains("non-code-scope: warning: test.scopes paths `docs/**` map to the broad command `cargo test`. A change to them runs whole packages or the whole suite. Fix: give those paths their own scope with a command that names the tests that read them."),
        "{text}"
    );
}

#[test]
fn init_writes_the_recommended_rule_packs_once() {
    let r = Repo::new();
    let text = r.success();
    let recommended = adlc_packs::rule_packs::recommended().unwrap();
    assert!(
        text.contains(&format!("rule packs: added ({})", recommended.join(", "))),
        "{text}"
    );
    let config = r.config();
    let v: Value = serde_json::from_str(&config).unwrap();
    assert_eq!(v["packs"], serde_json::json!({"use": recommended}));
    // The written set is the set a run without pack config gets, so the choice is the same.
    let written = adlc_packs::rule_packs::choice(Some(&config)).unwrap();
    let default = adlc_packs::rule_packs::choice(None).unwrap();
    assert_eq!(written.packs, default.packs);
    assert_eq!(written.source.as_str(), "config");
    let text = r.success();
    assert!(text.contains("rule packs: kept"), "{text}");
    assert_eq!(r.config(), config);

    // Proposals are read-only until the owner applies them. The union includes kept paths.
    let original = "{\r\n\t\"models\": {},\r\n\t\"test\": {\"command\": \"custom test\"},\r\n\t\"signing\": {\"mode\": \"unsigned\"},\r\n\t\"packs\": {\"use\": [\"accessibility\", \"rust-lint\", \"typescript-lint\"]},\r\n\t\"signals\": {\"sensitive-code\": {\"paths\": [\"keep/**\"]}, \"behavior-change\": {\"judgePaths\": [\"keep/flags.ts\"]}},\r\n\t\"custom\": {\"preserve\": true}\r\n}\r\n";
    let routes = r#"{"version":1,"critical":[{"id":"one","level":"always","globs":["keep/**","src/private/**","../bad","/bad","a//b"],"tokens":["word"],"why":"important"},{"id":"two","level":"content","globs":["src/conditional/**"],"tokens":["other"],"why":"conditional"}]}"#;
    let markdown = format!("# Routes\n<!-- adlc-or-bypass:routes -->\n```json\n{routes}\n```\n");
    let long_fence = format!("<!-- adlc-or-bypass:routes -->\n````json\n{routes}\n`````\n");
    let multiple = format!("{markdown}```json\n{routes}\n```\n");
    let malformed = "<!-- adlc-or-bypass:routes -->\n```json\n{\n```\n";
    let unclosed = format!("<!-- adlc-or-bypass:routes -->\n```json\n{routes}\n");
    let rows = [
        (
            vec![(".adlc/critical-routes.json", routes)],
            "critical routes: .adlc/critical-routes.json; skipped 1 content routes, 2 tokens and 3 invalid globs",
            true,
        ),
        (
            vec![(".adlc/critical-routes.md", markdown.as_str())],
            "critical routes: .adlc/critical-routes.md; skipped 1 content routes, 2 tokens and 3 invalid globs",
            true,
        ),
        (
            vec![(".adlc/critical-routes.md", long_fence.as_str())],
            "critical routes: .adlc/critical-routes.md; skipped 1 content routes, 2 tokens and 3 invalid globs",
            true,
        ),
        (
            vec![
                (".adlc/critical-routes.json", routes),
                (".adlc/critical-routes.md", multiple.as_str()),
            ],
            "critical routes: .adlc/critical-routes.json;",
            true,
        ),
        (
            vec![
                (".adlc/critical-routes.json", "{"),
                (".adlc/critical-routes.md", markdown.as_str()),
            ],
            "critical routes: warning: .adlc/critical-routes.json: invalid routes JSON",
            false,
        ),
        (
            vec![(".adlc/critical-routes.md", multiple.as_str())],
            "expected one closed json fence",
            false,
        ),
        (
            vec![(
                ".adlc/critical-routes.md",
                "<!-- adlc-or-bypass:routes -->\n<!-- adlc-or-bypass:routes -->\n```json\n{}\n```\n",
            )],
            "multiple routes markers",
            false,
        ),
        (
            vec![(".adlc/critical-routes.md", malformed)],
            "invalid routes JSON",
            false,
        ),
        (
            vec![(".adlc/critical-routes.md", unclosed.as_str())],
            "expected one closed json fence",
            false,
        ),
        (
            vec![(".adlc/critical-routes.md", "```json\n{}\n```\n")],
            "missing routes marker",
            false,
        ),
        (
            vec![(
                ".adlc/critical-routes.json",
                r#"{"version":2,"critical":[]}"#,
            )],
            "expected version 1",
            false,
        ),
    ];
    for (files, expected, has_proposal) in rows {
        let repo = Repo::new();
        repo.put(".adlc/config.json", original);
        for (name, content) in files {
            repo.put(name, content);
        }
        let text = repo.success();
        assert!(text.contains(expected), "{text}");
        let proposal = "proposal: signals.sensitive-code.paths = [\"keep/**\",\"src/private/**\"]";
        assert_eq!(text.contains(proposal), has_proposal, "{text}");
        assert!(!text.contains("src/conditional/**"), "{text}");
        assert_eq!(repo.config(), original);
        assert_eq!(repo.success().contains(proposal), has_proposal);
        assert_eq!(repo.config(), original);
    }

    for (script, expected) in [
        (
            None,
            "set build in .adlc-packs/storybook/settings.json to your story build command",
        ),
        (
            Some(r#"{"scripts":{"build-storybook":"storybook build"}}"#),
            "set build in .adlc-packs/storybook/settings.json to {\"argv\":[\"npm\",\"run\",\"build-storybook\"]}",
        ),
    ] {
        let repo = Repo::new();
        repo.put(".adlc/config.json", original);
        repo.put(".storybook/main.js", "");
        repo.put("src/feature-flags.ts", "");
        repo.put("src/analytics.ts", "");
        repo.put("src/analytics-helper.ts", ""); // Untracked files are not candidates.
        repo.git(&["add", "src/feature-flags.ts", "src/analytics.ts"]);
        if let Some(package) = script {
            repo.put("package.json", package);
        }
        let text = repo.success();
        assert!(text.contains(expected), "{text}");
        assert!(
            text.contains("write the `storybook` practice to the pack folder"),
            "{text}"
        );
        assert!(text.contains("proposal: signals.behavior-change.judgePaths = [\"keep/flags.ts\",\"src/analytics.ts\",\"src/feature-flags.ts\"]"), "{text}");
        assert!(!text.contains("src/analytics-helper.ts"), "{text}");
        assert_eq!(repo.config(), original);
    }
    let repo = Repo::new();
    let enabled = r#"{"models":{},"test":{"command":"custom test"},"signing":{"mode":"unsigned"},"packs":{"use":["storybook"],"storybook":{"build":"npm run build-storybook"}}}"#;
    repo.put(".adlc/config.json", enabled);
    repo.put(".storybook/main.js", "");
    let text = repo.success();
    assert!(!text.contains("proposal: Storybook found"), "{text}");
    assert!(text.contains("proposal: Storybook move"), "{text}");
    assert_eq!(repo.config(), enabled);

    for (apply, script, lock, manager) in [
        (false, true, "", "npm"),
        (true, false, "", "npm"),
        (true, true, "", "npm"),
        (true, true, "pnpm-lock.yaml", "pnpm"),
        (true, true, "yarn.lock", "yarn"),
        (true, true, "bun.lock", "bun"),
    ] {
        let repo = Repo::new();
        repo.put(".adlc/config.json", original);
        repo.put(".adlc/critical-routes.json", routes);
        repo.put(".storybook/main.js", "");
        if script {
            repo.put(
                "package.json",
                r#"{"scripts":{"build-storybook":"storybook build"}}"#,
            );
        }
        if !lock.is_empty() {
            repo.put(lock, "");
        }
        let tracked = [
            "src/product-flags.ts",
            "config/flags.json",
            "src/feature-flags/index.ts",
            "src/analytics-helper.ts",
            "src/feature-flags/api.ts",
            "src/flags.test.ts",
            "src/__tests__/flags.ts",
            "src/__mocks__/flags.ts",
            "src/node_modules/flags.ts",
            "src/fixture/flags.ts",
            "src/fixtures/flags.ts",
            "src/analytics-helper.md",
            "src/unrelated.ts",
        ];
        for path in tracked {
            repo.put(path, "");
        }
        repo.git(&["add", "src", "config"]);
        repo.put("src/untracked-flags.ts", "");
        let mut command = repo.command(BIN);
        command.arg("init");
        if apply {
            command.arg("--apply-proposals");
        }
        let output = command.output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{text}");
        let after = repo.config();
        if !apply {
            assert_eq!(after, original);
            assert!(text.contains("init --apply-proposals"), "{text}");
            continue;
        }
        assert!(text.contains("proposals: applied"), "{text}");
        assert!(
            after.contains("\"custom\": {\"preserve\": true}\r\n"),
            "{after}"
        );
        assert!(!after.replace("\r\n", "").contains('\n'), "{after}");
        let config: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(
            config["signals"]["sensitive-code"]["paths"],
            serde_json::json!(["keep/**", "src/private/**"])
        );
        let judge = config["signals"]["behavior-change"]["judgePaths"]
            .as_array()
            .unwrap();
        for path in [
            "keep/flags.ts",
            "src/product-flags.ts",
            "config/flags.json",
            "src/feature-flags/index.ts",
            "src/analytics-helper.ts",
        ] {
            assert!(
                judge.contains(&serde_json::json!(path)),
                "{path}: {judge:?}"
            );
        }
        for path in [
            "src/flags.test.ts",
            "src/__tests__/flags.ts",
            "src/__mocks__/flags.ts",
            "src/node_modules/flags.ts",
            "src/fixture/flags.ts",
            "src/fixtures/flags.ts",
            "src/analytics-helper.md",
            "src/feature-flags/api.ts",
            "src/unrelated.ts",
            "src/untracked-flags.ts",
        ] {
            assert!(
                !judge.contains(&serde_json::json!(path)),
                "{path}: {judge:?}"
            );
        }
        let choice = adlc_packs::rule_packs::choice(Some(&after)).unwrap();
        assert!(choice.packs.iter().any(|pack| pack.id == "accessibility"));
        assert_eq!(
            config["packs"]["external"],
            serde_json::json!([{"id": "storybook", "path": ".adlc-packs/storybook"}])
        );
        assert!(
            config["signals"]["trust-root-change"]["paths"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(".adlc-packs/**")),
            "{after}"
        );
        let settings: Value = serde_json::from_str(
            &fs::read_to_string(repo.0.join(".adlc-packs/storybook/settings.json")).unwrap(),
        )
        .unwrap();
        if script {
            assert_eq!(
                settings["build"],
                serde_json::json!({"argv": [manager, "run", "build-storybook"]})
            );
        } else {
            assert!(
                text.contains(
                    "set build in .adlc-packs/storybook/settings.json to your story build command"
                ),
                "{text}"
            );
        }
        let path = repo.0.join(".adlc/config.json");
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let output = repo
            .command(BIN)
            .args(["init", "--apply-proposals"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(repo.config(), after);
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), modified);
    }

    // When neither section exists, the approved pack keeps the recommended set.
    let repo = Repo::new();
    repo.put(".adlc/critical-routes.json", routes);
    repo.put(".storybook/main.js", "");
    repo.put(
        "package.json",
        r#"{"scripts":{"build-storybook":"storybook build"}}"#,
    );
    let output = repo
        .command(BIN)
        .args(["init", "--apply-proposals"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let config = repo.config();
    let value: Value = serde_json::from_str(&config).unwrap();
    assert_eq!(
        value["signals"]["sensitive-code"]["paths"],
        serde_json::json!(["keep/**", "src/private/**"])
    );
    let choice = adlc_packs::rule_packs::choice(Some(&config)).unwrap();
    for id in adlc_packs::rule_packs::recommended().unwrap() {
        assert!(
            choice.packs.iter().any(|pack| pack.id == id),
            "missing {id}"
        );
    }
    assert_eq!(choice.external.len(), 1);
    assert_eq!(choice.external[0].config.id, "storybook");
}

#[test]
fn init_moves_the_built_in_storybook_pack_to_the_practice() {
    let original = r#"{"models":{},"test":{"command":"custom test"},"signing":{"mode":"unsigned"},"signals":{"trust-root-change":{"paths":["policy/**"]}},"packs":{"use":["accessibility","rust-lint","storybook","typescript-lint","visual-check"],"storybook":{"build":"npm run sb:build","test":"npm run sb:test","components":["src/ui/**/*.tsx"],"exclude":["src/ui/index.tsx"],"stories":["src/ui/**/*.story.tsx"]},"visual-check":{"stories":"npm run capture"}}}"#;
    let repo = Repo::new();
    repo.put(".adlc/config.json", original);
    let text = repo.success();
    assert!(text.contains("proposal: Storybook move"), "{text}");
    assert!(text.contains("init --apply-proposals"), "{text}");
    assert_eq!(repo.config(), original);
    assert!(!repo.0.join(".adlc-packs").exists());

    let output = repo
        .command(BIN)
        .args(["init", "--apply-proposals"])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    assert!(text.contains("plain commit to the base branch"), "{text}");
    let after = repo.config();
    let config: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(
        config["packs"]["use"],
        serde_json::json!([
            "accessibility",
            "rust-lint",
            "typescript-lint",
            "visual-check"
        ])
    );
    assert!(config["packs"].get("storybook").is_none(), "{after}");
    assert_eq!(
        config["packs"]["external"],
        serde_json::json!([{"id": "storybook", "path": ".adlc-packs/storybook"}])
    );
    assert_eq!(
        config["signals"]["trust-root-change"]["paths"],
        serde_json::json!(["policy/**", ".adlc-packs/**"])
    );
    // The old globs reach `visual-check`, which has its own story globs.
    let visual = &config["packs"]["visual-check"];
    assert_eq!(visual["stories"], "npm run capture");
    assert_eq!(
        visual["storyGlobs"],
        serde_json::json!(["src/ui/**/*.story.tsx"])
    );
    assert_eq!(
        visual["componentGlobs"],
        serde_json::json!(["src/ui/**/*.tsx"])
    );
    assert_eq!(
        visual["componentExclude"],
        serde_json::json!(["src/ui/index.tsx"])
    );
    adlc_packs::rule_packs::choice(Some(&after)).unwrap();
    // The pack holds the old commands and globs, in agreement, and is a valid pack.
    let mut files = std::collections::BTreeMap::new();
    for name in ["pack.json", "settings.json", "stories.mjs", "builder.md"] {
        files.insert(
            name.to_owned(),
            fs::read(repo.0.join(".adlc-packs/storybook").join(name)).unwrap(),
        );
    }
    let settings: Value = serde_json::from_slice(&files["settings.json"]).unwrap();
    assert_eq!(
        settings["build"],
        serde_json::json!({"argv": ["npm", "run", "sb:build"]})
    );
    assert_eq!(
        settings["test"],
        serde_json::json!({"argv": ["npm", "run", "sb:test"]})
    );
    assert_eq!(
        settings["stories"],
        serde_json::json!(["src/ui/**/*.story.tsx"])
    );
    assert_eq!(settings["exclude"], serde_json::json!(["src/ui/index.tsx"]));
    let reference = adlc_packs::external::ExternalRef {
        id: "storybook".into(),
        path: ".adlc-packs/storybook".into(),
        paths: vec![],
        required: false,
    };
    let pack = adlc_packs::external::validate(&reference, &files).unwrap();
    let practice = &pack.practices[0];
    assert_eq!(
        practice.files.as_ref().unwrap().paths,
        ["src/ui/**/*.story.tsx"]
    );
    assert!(practice.when.paths.contains(&"src/ui/**/*.tsx".to_owned()));
    assert!(
        practice
            .when
            .paths
            .contains(&"src/ui/**/*.story.tsx".to_owned())
    );
    assert!(
        !practice
            .when
            .paths
            .iter()
            .any(|path| path.contains("components"))
    );
    // An excluded component still raises the practice, so that its story build runs: the
    // exclusions are in `settings.json` and act on the missing-story check only.
    assert!(practice.when.exclude.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&files["settings.json"]).unwrap()["exclude"],
        serde_json::json!(["src/ui/index.tsx"])
    );
    let measure = practice.measure.as_ref().unwrap();
    assert!(
        measure.targets[0]
            .paths
            .contains(&"src/ui/**/*.tsx".to_owned())
    );
    assert!(
        measure.targets[1]
            .paths
            .contains(&"src/ui/**/*.story.tsx".to_owned())
    );
    // A second run changes nothing.
    let modified = fs::metadata(repo.0.join(".adlc/config.json"))
        .unwrap()
        .modified()
        .unwrap();
    let output = repo
        .command(BIN)
        .args(["init", "--apply-proposals"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(repo.config(), after);
    assert_eq!(
        fs::metadata(repo.0.join(".adlc/config.json"))
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
}

#[test]
fn init_refuses_to_move_a_command_line_that_it_cannot_convert() {
    // (name, the old settings, a part of the refusal line, the old line before the leading assignments)
    let rows: &[(&str, &str, &str)] = &[
        ("a chain", r#"{"build":"npm run a && npm run b"}"#, "`&`"),
        (
            "a test pipe",
            r#"{"build":"npm run a","test":"npm test | tee log"}"#,
            "`|`",
        ),
        (
            "not a string",
            r#"{"build":["npm","run","a"]}"#,
            "not a command line string",
        ),
    ];
    for (name, storybook, part) in rows {
        let original = format!(
            r#"{{"models":{{}},"test":{{"command":"custom test"}},"signing":{{"mode":"unsigned"}},"packs":{{"use":["accessibility","storybook"],"storybook":{storybook}}}}}"#
        );
        let repo = Repo::new();
        repo.put(".adlc/config.json", &original);
        let output = repo
            .command(BIN)
            .args(["init", "--apply-proposals"])
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{name}: {text}");
        assert!(text.contains("refused: Storybook move"), "{name}: {text}");
        assert!(text.contains(part), "{name}: {text}");
        // Nothing moved: the config and the folder stay as they were.
        assert_eq!(repo.config(), original, "{name}");
        assert!(!repo.0.join(".adlc-packs").exists(), "{name}");
    }
}

#[test]
fn refused_config_is_untouched() {
    for original in [
        "{",
        "[]",
        r#"{"test":{"command":42}}"#,
        r#"{"signing":false}"#,
        r#"{"models":false}"#,
        r#"{"packs":["accessibility"]}"#,
        r#"{"packs":{"use":["accessibility","rust-lint","typescript-lint","visual-check"]}}"#,
        r#"{"packs":{"use":["rust-lint","typescript-lint"],"off":[{"rule":"rust-lint/lint-off-blanket","reason":"This repository wants fewer findings from this rule here"}]}}"#,
    ] {
        let r = Repo::new();
        r.put(".adlc/config.json", original);
        let (code, text) = r.init();
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains(".adlc/config.json")
                && (text.contains("Fix") || text.contains("Set") || text.contains("Restore")),
            "{text}"
        );
        assert_eq!(r.config(), original);
        assert_eq!(fs::read_dir(r.0.join(".adlc")).unwrap().count(), 1);
    }
}

#[cfg(unix)]
#[test]
fn symlinks_and_wrong_types_are_refused() {
    use std::os::unix::fs::symlink;
    for folder in [true, false] {
        let r = Repo::new();
        r.put("target/config.json", "{}");
        if folder {
            symlink("target", r.0.join(".adlc")).unwrap();
        } else {
            fs::create_dir(r.0.join(".adlc")).unwrap();
            symlink("../target/config.json", r.0.join(".adlc/config.json")).unwrap();
        }
        assert_eq!(r.init().0, 1);
        assert_eq!(
            fs::read_to_string(r.0.join("target/config.json")).unwrap(),
            "{}"
        );
    }
    for folder in [true, false] {
        let r = Repo::new();
        if folder {
            r.put(".adlc", "wrong type");
        } else {
            fs::create_dir_all(r.0.join(".adlc/config.json")).unwrap();
        }
        assert_eq!(r.init().0, 1);
    }
}

#[test]
fn outside_repo_and_extra_arguments() {
    let r = Repo::outside();
    let o: Output = r.command(BIN).args(["init", "extra"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(!r.0.join(".adlc").exists());
    fs::remove_dir_all(r.0.join(".git")).unwrap();
    let (code, text) = r.init();
    assert_eq!(code, 1);
    assert!(text.contains("no-repo"), "{text}");
    assert!(!r.0.join(".adlc").exists());
}

#[test]
fn repository_model_settings_keep_their_strengths() {
    let source =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.adlc/config.json"))
            .unwrap();
    let source: Value = serde_json::from_str(&source).unwrap();
    let config = adlc_models::ModelsConfig::from_config_json(Some(&source.to_string())).unwrap();
    let builder = adlc_models::resolve(&config, &adlc_models::Role::Builder);
    let mid = &source["models"]["strengths"]["mid"];
    let expected = mid
        .as_str()
        .or_else(|| {
            mid.as_array()
                .and_then(|list| list.first())
                .and_then(Value::as_str)
        })
        .expect("models.strengths.mid holds a model or a list of models");
    assert_eq!(builder.model.as_str(), expected);
    // An explicit role model has no strength; a role that names the strength keeps Mid.
    assert!(
        builder.strength.is_none() || builder.strength == Some(adlc_models::Strength::Mid),
        "{:?}",
        builder.strength
    );
}

#[test]
fn initialized_models_equal_builtin_role_choices() {
    let repo = Repo::new();
    let (code, text) = repo.init();
    assert_eq!(code, 0, "{text}");
    let written = fs::read_to_string(repo.0.join(".adlc/config.json")).unwrap();
    let root: Value = serde_json::from_str(&written).unwrap();
    assert!(root.get("models").is_none(), "{written}");
    assert!(!text.contains("models: added"), "{text}");
    let initialized = adlc_models::ModelsConfig::from_config_json(Some(&written)).unwrap();
    let builtin = adlc_models::ModelsConfig::builtin();
    use adlc_models::{Role, resolve, resolve_reviewer};
    for role in [
        Role::Planner,
        Role::Builder,
        Role::Verifier,
        Role::Fixer,
        Role::SecondOpinion,
        Role::Judge,
        Role::Premortem,
        Role::Approver,
        Role::Tour,
    ] {
        assert_eq!(
            resolve(&initialized, &role).model,
            resolve(&builtin, &role).model
        );
    }
    let role = Role::Reviewer("tests".into());
    assert_eq!(
        resolve_reviewer(&initialized, &role, &resolve(&initialized, &Role::Builder)).model,
        resolve_reviewer(&builtin, &role, &resolve(&builtin, &Role::Builder)).model
    );
}

const ANTHROPIC_MODELS: [&str; 2] = ["anthropic/claude-sonnet-5.5", "anthropic/claude-opus-5.5"];
const OPENAI_MODELS: [&str; 2] = ["openai/gpt-6-luna", "openai/gpt-6.2-sol"];

fn available(lists: &[&[&str]]) -> Vec<String> {
    lists
        .iter()
        .flat_map(|list| list.iter().map(|id| id.to_string()))
        .collect()
}

fn models_of(config: &str) -> Option<Value> {
    serde_json::from_str::<Value>(config)
        .unwrap()
        .get("models")
        .cloned()
}

fn put_models(r: &Repo, models: Option<&str>) {
    if let Some(models) = models {
        r.put(".adlc/config.json", &format!("{{\"models\":{models}}}"));
    }
}

fn original_models(models: Option<&str>) -> Option<Value> {
    models.map(|models| serde_json::from_str(models).unwrap())
}

/// Runs `init` with the agent's models file `agent-models.json` and the extra arguments.
fn init_agent_models(r: &Repo, extra: &[&str]) -> String {
    let o = r
        .command(BIN)
        .args(["init", "--agent-models", "agent-models.json"])
        .args(extra)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(o.status.code(), Some(0), "{text}");
    text
}

/// The first run proposes; the second applies. The config of the first run is not written.
fn proposed_then_applied(r: &Repo, file: &str) -> (String, String) {
    r.put("agent-models.json", file);
    let first = init_agent_models(r, &[]);
    let applied = init_agent_models(r, &["--apply-proposals"]);
    (first, applied)
}

fn model_proposals(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.starts_with("proposal: models.families = "))
        .collect()
}

#[test]
fn init_asks_the_agent_for_model_families() {
    for (existing, asks) in [
        (None, true),
        (Some(r#"{}"#), true),
        (Some(r#"{"strengths":{"mid":"acme/m"}}"#), true),
        (Some(r#"{"families":["anthropic"]}"#), false),
        (
            Some(
                r#"{"families":["anthropic","openai"],"roles":{"builder":"anthropic/claude-sonnet-5.5"}}"#,
            ),
            false,
        ),
    ] {
        let r = Repo::new();
        put_models(&r, existing);
        let text = r.success();
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("agent: models"))
            .collect();
        assert_eq!(lines.len(), usize::from(asks), "{existing:?}\n{text}");
        if asks {
            for word in ["--agent-models", "available", "families", "harness"] {
                assert!(lines[0].contains(word), "{word}: {}", lines[0]);
            }
        }
        let expected = original_models(existing);
        assert_eq!(models_of(&r.config()), expected, "{existing:?}");
        // Applying without an answer writes no model key.
        let applied = r
            .command(BIN)
            .args(["init", "--apply-proposals"])
            .output()
            .unwrap();
        assert!(applied.status.success(), "{applied:?}");
        assert_eq!(models_of(&r.config()), expected, "{existing:?}");
        let again = r.success();
        assert_eq!(
            again
                .lines()
                .filter(|line| line.starts_with("agent: models"))
                .count(),
            usize::from(asks),
            "{again}"
        );
    }
}

#[test]
fn agent_model_proposals_are_checked_and_applied() {
    let anthropic = available(&[&ANTHROPIC_MODELS]);
    let both = available(&[&ANTHROPIC_MODELS, &OPENAI_MODELS]);
    let pinned = r#"{"roles":{"builder":"anthropic/claude-sonnet-5.5"}}"#;
    for (existing, families, ids, one_family, written) in [
        (
            None,
            vec!["anthropic"],
            &anthropic,
            true,
            serde_json::json!({"families":["anthropic"]}),
        ),
        (
            None,
            vec!["anthropic", "openai"],
            &both,
            false,
            serde_json::json!({"families":["anthropic","openai"]}),
        ),
        (
            Some(pinned),
            vec!["anthropic"],
            &anthropic,
            true,
            serde_json::json!({"roles":{"builder":"anthropic/claude-sonnet-5.5"},"families":["anthropic"]}),
        ),
        (
            Some(r#"{"families":["openai"]}"#),
            vec!["anthropic"],
            &anthropic,
            true,
            serde_json::json!({"families":["anthropic"]}),
        ),
    ] {
        let r = Repo::new();
        put_models(&r, existing);
        let answer = serde_json::json!({"available": ids, "families": families});
        let context = format!("{existing:?} {answer}");
        r.put("agent-models.json", &answer.to_string());
        let first = init_agent_models(&r, &[]);
        let lines = model_proposals(&first);
        assert_eq!(lines.len(), 1, "{context}\n{first}");
        let proposed: Value = serde_json::from_str(
            lines[0]
                .strip_prefix("proposal: models.families = ")
                .unwrap()
                .split(" (from ")
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(proposed, serde_json::json!(families), "{context}");
        for phrase in ["reviewer-other-family", "a person decides"] {
            assert_eq!(
                lines[0].contains(phrase),
                one_family,
                "{phrase}: {}",
                lines[0]
            );
        }
        assert!(!first.contains("refused:"), "{first}");
        // The proposal alone writes nothing.
        assert_eq!(
            models_of(&r.config()),
            original_models(existing),
            "{context}"
        );
        let applied = init_agent_models(&r, &["--apply-proposals"]);
        assert_eq!(
            models_of(&r.config()),
            Some(written),
            "{context}\n{applied}"
        );
        assert!(
            applied
                .lines()
                .any(|line| line.starts_with("proposals: applied")
                    && line.contains("models.families")),
            "{applied}"
        );
        adlc_models::ModelsConfig::from_config_json(Some(&r.config())).unwrap();
        // A second run proposes nothing and changes nothing.
        let config = r.config();
        let again = init_agent_models(&r, &["--apply-proposals"]);
        assert_eq!(r.config(), config, "{context}");
        assert!(model_proposals(&again).is_empty(), "{again}");
        assert!(!again.contains("proposals: applied"), "{again}");
    }
}

#[cfg(unix)]
#[test]
fn an_agent_models_file_that_cannot_be_read_is_refused() {
    for kind in ["missing", "folder", "pipe", "too-large", "not-text"] {
        let r = Repo::new();
        let file = r.0.join("agent-models.json");
        match kind {
            "folder" => fs::create_dir(&file).unwrap(),
            "pipe" => {
                let made = Command::new("mkfifo").arg(&file).status().unwrap();
                assert!(made.success(), "mkfifo");
            }
            "too-large" => fs::write(&file, vec![b' '; 1024 * 1024 + 1]).unwrap(),
            "not-text" => fs::write(&file, [0xff, 0xfe]).unwrap(),
            _ => {}
        }
        let o = r
            .command(BIN)
            .args(["init", "--agent-models", "agent-models.json"])
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert_eq!(o.status.code(), Some(1), "{kind}: {text}");
        assert!(
            text.contains("init-config")
                && text.contains("Cannot read the --agent-models file agent-models.json")
                && text.contains("run adlc-next init --agent-models <file> again"),
            "{kind}: {text}"
        );
        assert!(!r.0.join(".adlc").exists(), "{kind}");
    }
}

#[test]
fn agent_model_proposals_refuse_a_conflict_and_a_bad_file() {
    let anthropic = available(&[&ANTHROPIC_MODELS]);
    let good = |families: Value| {
        serde_json::json!({"available": anthropic, "families": families}).to_string()
    };
    let conflict = r#"{"roles":{"builder":"openai/gpt-6.2-sol"}}"#;
    for (existing, file, whole_file) in [
        (Some(conflict), good(serde_json::json!(["anthropic"])), false),
        (None, "not json".to_string(), true),
        (None, "[]".to_string(), true),
        (None, String::new(), true),
        (None, r#"{"families":["anthropic"]}"#.to_string(), true),
        (
            None,
            serde_json::json!({"available": anthropic}).to_string(),
            true,
        ),
        (
            None,
            serde_json::json!({"available": anthropic, "families": ["anthropic"], "extra": 1})
                .to_string(),
            true,
        ),
        (
            None,
            serde_json::json!({"available": "anthropic/claude-opus-5.5", "families": ["anthropic"]})
                .to_string(),
            true,
        ),
        (
            None,
            serde_json::json!({"available": ["--"], "families": ["anthropic"]}).to_string(),
            true,
        ),
        (
            None,
            serde_json::json!({"available": ["claude-opus-5.5"], "families": ["anthropic"]})
                .to_string(),
            true,
        ),
        (None, good(serde_json::json!("anthropic")), true),
        (None, good(serde_json::json!([])), true),
    ] {
        let r = Repo::new();
        put_models(&r, existing);
        let context = format!("{existing:?} {file}");
        let (first, applied) = proposed_then_applied(&r, &file);
        for text in [&first, &applied] {
            assert!(model_proposals(text).is_empty(), "{context}\n{text}");
            assert!(!text.contains("proposals: applied"), "{context}\n{text}");
            let refusals: Vec<&str> = text
                .lines()
                .filter(|line| line.contains("refused:"))
                .collect();
            assert!(!refusals.is_empty(), "{context}\n{text}");
            assert!(
                refusals.iter().all(|line| line.contains("Fix:")),
                "{refusals:?}"
            );
            if existing == Some(conflict) {
                assert!(
                    refusals.len() == 1
                        && refusals[0]
                            .starts_with("agent proposals: refused: the families conflict")
                        && refusals[0].contains("models.roles.builder")
                        && refusals[0].contains("choose families that include the pinned models"),
                    "{refusals:?}"
                );
            }
            if whole_file {
                let count = refusals
                    .iter()
                    .filter(|line| line.starts_with("agent proposals: refused:"))
                    .count();
                assert_eq!(count, 1, "{context}\n{text}");
            }
        }
        assert_eq!(
            models_of(&r.config()),
            original_models(existing),
            "{context}"
        );
    }
}

#[test]
fn agent_model_proposals_refuse_unreachable_families() {
    let anthropic = available(&[&ANTHROPIC_MODELS]);
    let openai = available(&[&OPENAI_MODELS]);
    for (families, ids, refused_indexes, mentions, exact) in [
        // A family with no model in `available`: only that family is refused.
        (
            vec!["anthropic", "openai"],
            anthropic.clone(),
            vec![1],
            vec!["openai"],
            Some(1),
        ),
        (
            vec!["openai", "anthropic"],
            anthropic.clone(),
            vec![0],
            vec!["openai"],
            Some(1),
        ),
        // An empty list refuses each family.
        (
            vec!["anthropic", "openai"],
            vec![],
            vec![0, 1],
            vec!["anthropic", "openai"],
            None,
        ),
        (
            vec!["anthropic"],
            openai.clone(),
            vec![0],
            vec!["anthropic"],
            None,
        ),
        // The bare `--`, a model id and a repeated family are no families.
        (vec!["--"], anthropic.clone(), vec![0], vec!["--"], None),
        (
            vec!["anthropic/claude-opus-5.5"],
            anthropic.clone(),
            vec![0],
            vec![],
            None,
        ),
        (
            vec!["anthropic", "anthropic"],
            anthropic.clone(),
            vec![1],
            vec![],
            Some(1),
        ),
    ] {
        let r = Repo::new();
        let answer = serde_json::json!({"available": ids, "families": families});
        let context = answer.to_string();
        let (first, applied) = proposed_then_applied(&r, &context);
        for text in [&first, &applied] {
            assert!(model_proposals(text).is_empty(), "{context}\n{text}");
            for index in &refused_indexes {
                let line = text
                    .lines()
                    .find(|line| line.starts_with(&format!("agent proposal {index}: refused:")))
                    .unwrap_or_else(|| panic!("{context}: no refusal of {index}\n{text}"));
                assert!(line.contains("Fix:"), "{line}");
            }
            for family in &mentions {
                assert!(
                    text.lines()
                        .any(|line| line.contains("refused:") && line.contains(family)),
                    "{context}: {family}\n{text}"
                );
            }
            let count = text
                .lines()
                .filter(|line| line.contains("refused:"))
                .count();
            if let Some(exact) = exact {
                assert_eq!(count, exact, "{context}\n{text}");
            }
        }
        assert_eq!(models_of(&r.config()), None, "{context}");
    }
    // A strength with no model that is both allowed and available.
    let r = Repo::new();
    let answer =
        serde_json::json!({"available": ["anthropic/claude-opus-5.5"], "families": ["anthropic"]});
    let (first, applied) = proposed_then_applied(&r, &answer.to_string());
    for text in [&first, &applied] {
        assert!(model_proposals(text).is_empty(), "{text}");
        let refusals: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("refused:"))
            .collect();
        assert!(
            refusals.iter().all(|line| line.contains("Fix:")),
            "{refusals:?}"
        );
        for strength in ["cheap", "mid"] {
            assert!(
                refusals.iter().any(|line| line.contains(strength)),
                "{strength}: {text}"
            );
        }
        assert!(
            !refusals.iter().any(|line| line.contains("frontier")),
            "{text}"
        );
    }
    assert_eq!(models_of(&r.config()), None);
    // A reachable model that roles do not resolve to does not satisfy a strength.
    let r = Repo::new();
    let answer = serde_json::json!({
        "available": ["anthropic/claude-sonnet-5.5", "anthropic/claude-opus-5.5", "openai/gpt-6.1-terra"],
        "families": ["anthropic", "openai"],
    });
    let (first, applied) = proposed_then_applied(&r, &answer.to_string());
    for text in [&first, &applied] {
        assert!(model_proposals(text).is_empty(), "{text}");
        assert!(
            text.lines()
                .any(|line| line.contains("refused:") && line.contains("cheap")),
            "{text}"
        );
    }
    assert_eq!(models_of(&r.config()), None);
}

const GATEWAY_STRENGTHS: &str = r#""virtualFamilies":["gw"],"strengths":{"cheap":["gw/a","gw/b"],"mid":["gw/a","gw/b"],"frontier":["gw/a","gw/b"]}"#;
const GATEWAY_MODELS: &str = r#"{"families":["gw"],"virtualFamilies":["gw"],"strengths":{"cheap":["gw/a","gw/b"],"mid":["gw/a","gw/b"],"frontier":["gw/a","gw/b"]}}"#;

#[test]
fn one_family_effect_is_named_by_init_and_doctor() {
    support::opencode_beside_binary();
    // Doctor finds the repository through git, so git stays on the PATH.
    let mut paths = vec![Path::new(BIN).parent().unwrap().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(paths).unwrap();
    for (models, line, effect) in [
        (None, "models: families: any", false),
        (
            Some(r#"{"families":["anthropic"]}"#),
            "models: families: anthropic",
            true,
        ),
        (
            Some(r#"{"families":["anthropic","openai"]}"#),
            "models: families: anthropic, openai",
            false,
        ),
        // Aliases under one gateway prefix are separate families, so no note promises a person.
        (Some(GATEWAY_MODELS), "models: families: gw", false),
    ] {
        let r = Repo::new();
        put_models(&r, models);
        let settings = r.0.join("personal-settings.json");
        fs::write(&settings, r#"{"harnesses":{"opencode":"on"}}"#).unwrap();
        let output = r
            .command(BIN)
            .arg("doctor")
            .env("PATH", &path)
            .env("XDG_CONFIG_HOME", r.0.join("config"))
            .env("ADLC_NEXT_SETTINGS", &settings)
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.lines().any(|l| l.starts_with("model planner:")),
            "{text}"
        );
        let families: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("models: families:"))
            .collect();
        assert_eq!(families.len(), 1, "{models:?}\n{text}");
        assert!(families[0].starts_with(line), "{}", families[0]);
        let effects: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("models: note:") && l.contains("reviewer-other-family"))
            .collect();
        assert_eq!(effects.len(), usize::from(effect), "{models:?}\n{text}");
        if effect {
            assert!(effects[0].contains("a person decides"), "{}", effects[0]);
        }
    }
    // The proposal of init names the same effect for one family, and not for two.
    let gateway = format!("{{{GATEWAY_STRENGTHS}}}");
    for (existing, families, ids, effect) in [
        (
            None,
            vec!["anthropic"],
            available(&[&ANTHROPIC_MODELS]),
            true,
        ),
        (
            None,
            vec!["anthropic", "openai"],
            available(&[&ANTHROPIC_MODELS, &OPENAI_MODELS]),
            false,
        ),
        (
            Some(gateway.as_str()),
            vec!["gw"],
            available(&[&["gw/a", "gw/b"]]),
            false,
        ),
    ] {
        let r = Repo::new();
        put_models(&r, existing);
        let answer = serde_json::json!({"available": ids, "families": families});
        let (first, _) = proposed_then_applied(&r, &answer.to_string());
        let lines = model_proposals(&first);
        assert_eq!(lines.len(), 1, "{first}");
        for phrase in ["reviewer-other-family", "a person decides"] {
            assert_eq!(lines[0].contains(phrase), effect, "{phrase}: {}", lines[0]);
        }
    }
}

#[test]
fn doctor_names_missing_prerequisites_without_failing_and_ok_is_last() {
    // `OK` needs a harness that is set up and current: the record names OpenCode, and the
    // test puts its own stand-in `opencode` on this PATH.
    support::opencode_beside_binary();
    let r = Repo::new();
    let settings = r.0.join("personal-settings.json");
    std::fs::write(&settings, r#"{"harnesses":{"opencode":"on"}}"#).unwrap();
    for _ in 0..2 {
        let output = r
            .command(BIN)
            .arg("doctor")
            .env("PATH", Path::new(BIN).parent().unwrap())
            .env("XDG_CONFIG_HOME", r.0.join("config"))
            .env("ADLC_NEXT_SETTINGS", &settings)
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("AI_GATEWAY_API_KEY")
            // A token in the developer's environment would satisfy gh-auth.
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        for name in ["git-signing", "gh-auth"] {
            let line = text
                .lines()
                .find(|line| line.starts_with(&format!("{name}: missing:")))
                .unwrap();
            assert!(line.contains("Fix:"), "{line}");
            assert!(text.find(line).unwrap() < text.find("signing: note:").unwrap());
        }
    }
    let output = r
        .command(BIN)
        .arg("doctor")
        .env("PATH", Path::new(BIN).parent().unwrap())
        .env("XDG_CONFIG_HOME", r.0.join("config"))
        .env("ADLC_NEXT_SETTINGS", &settings)
        .env_remove("OPENCODE_CONFIG_DIR")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().lines().last(),
        Some("OK")
    );
}

#[test]
fn origin_that_refuses_refs_adlc_is_the_first_line_and_the_next_action() {
    let r = Repo::new();
    r.put("base.txt", "base\n");
    r.git(&["add", "base.txt"]);
    r.git(&[
        "-c",
        "user.name=Fixture",
        "commit",
        "--quiet",
        "--no-gpg-sign",
        "-m",
        "base",
    ]);
    let remote = r.0.join(".git/remote.git");
    let remote = remote.to_str().unwrap();
    r.git(&["init", "--quiet", "--bare", remote]);
    r.git(&["remote", "add", "origin", remote]);
    r.git(&["-C", remote, "config", "receive.hideRefs", "refs/adlc/"]);
    r.git(&[
        "-C",
        remote,
        "config",
        "--add",
        "receive.hideRefs",
        "refs/heads/adlc/",
    ]);

    let text = r.success();
    let first = text.lines().next().unwrap_or_default();
    assert!(
        first.starts_with(
            "remote: missing: this remote cannot hold a run. Origin refused a probe push to refs/adlc/probe/"
        ),
        "{text}"
    );
    assert!(
        first.contains("So adlc-next start refuses here with publication-refused. Fix: Make origin accept pushes to refs/adlc/* or to the branch mirror refs/heads/adlc/*"),
        "{first}"
    );
    assert!(
        text.lines().any(|line| line.starts_with(
            "next: make origin accept pushes to refs/adlc/* (see the remote line), then review .adlc/config.json"
        )),
        "{text}"
    );

    r.git(&["-C", remote, "config", "--unset-all", "receive.hideRefs"]);
    r.git(&["-C", remote, "config", "receive.hideRefs", "refs/adlc/"]);
    let text = r.success();
    assert!(!text.contains("remote:"), "{text}");
    assert!(
        text.lines().any(|line| line.starts_with(
            "publication: branch mirror. Origin refused refs/adlc/*, so this run publishes its evidence to the branch mirror refs/heads/adlc/* on origin."
        )),
        "{text}"
    );

    r.git(&["-C", remote, "config", "--unset-all", "receive.hideRefs"]);
    let text = r.success();
    assert!(!text.contains("remote:"), "{text}");
    assert!(!text.contains("branch mirror"), "{text}");
    assert!(
        text.lines()
            .any(|line| line.starts_with("next: review .adlc/config.json")),
        "{text}"
    );
    let left = r
        .command("git")
        .args([
            "-C",
            remote,
            "for-each-ref",
            "refs/adlc/",
            "refs/heads/adlc/",
        ])
        .output()
        .unwrap();
    assert!(left.stdout.is_empty(), "the probe leaves no ref on origin");
}

fn verify_workflow_path(r: &Repo) -> std::path::PathBuf {
    r.0.join(adlc::init::VERIFY_WORKFLOW_PATH)
}

const RELEASES_PATH: &str = "/repos/mentimeter/adlc-next/releases?per_page=100";

/// A release as the GitHub API lists it, with these asset names.
fn release(version: &str, draft: bool, assets: &[String]) -> Value {
    let assets: Vec<_> = assets
        .iter()
        .map(|name| serde_json::json!({"name": name}))
        .collect();
    serde_json::json!({"tag_name": format!("v{version}"), "draft": draft, "assets": assets})
}

/// A release with the Linux archive and `SHA256SUMS`.
fn installable_release(version: &str) -> Value {
    release(
        version,
        false,
        &[
            adlc::verify_release::archive_name(version),
            adlc::verify_release::SUMS.into(),
        ],
    )
}

/// `init` with the releases that the loopback host lists.
fn init_with_releases(r: &Repo, server: &crate::pull_server::Server, args: &[&str]) -> Output {
    r.command(BIN)
        .args(args)
        .env("GITHUB_API_URL", &server.url)
        .env("GH_TOKEN", ["synthetic", "read"].join("-"))
        .output()
        .unwrap()
}

#[test]
fn init_verify_ci_writes_the_workflow_once_and_never_overwrites_it() {
    let r = Repo::new();
    for args in [
        &["init", "--verify-ci", "--verify-ci"][..],
        &["init", "--apply-proposals", "--apply-proposals"],
        &["init", "--verify-ci", "--unsigned"],
        &["init", "--verify-ci", "extra"],
    ] {
        let o = r.command(BIN).args(args).output().unwrap();
        assert_eq!(o.status.code(), Some(2), "{args:?}");
    }
    assert!(!r.0.join(".github").exists());
    // Help and shell completion read the verb table.
    let o = r
        .command(BIN)
        .args(["__complete", "init", "--"])
        .output()
        .unwrap();
    let flags = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(flags.lines().any(|line| line == "--verify-ci"), "{flags}");
    assert!(
        flags.lines().any(|line| line == "--apply-proposals"),
        "{flags}"
    );
    let o = r.command(BIN).arg("--help").output().unwrap();
    let help = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        help.contains("init [--learn-ci [--unsigned]] [--verify-ci]"),
        "{help}"
    );
    // The newest release predates the archive, so init pins the one before it.
    let server = crate::pull_server::Server::new();
    server.respond(serde_json::json!([
        release("9.9.0", false, &["adlc-next.zip".into()]),
        installable_release("9.8.7"),
    ]));
    let o = init_with_releases(&r, &server, &["init", "--verify-ci"]);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(0), "{text}");
    assert!(
        text.contains("verify-ci: added (.github/workflows/adlc-verify.yml, adlc-next 9.8.7)"),
        "{text}"
    );
    assert!(text.contains("public release v9.8.7"), "{text}");
    assert_eq!(
        *server.requests.lock().unwrap(),
        [format!("GET {RELEASES_PATH} HTTP/1.1")]
    );
    assert!(text.contains("required status check"), "{text}");
    assert!(
        text.contains("adlc-verify.yml, commit them"),
        "the next line names the new file: {text}"
    );
    let path = verify_workflow_path(&r);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        adlc::init::verify_workflow("9.8.7")
    );
    // A present file is never changed, also with the learn job in the same call.
    // Init lists no release for it.
    fs::write(&path, "# owned by the repository\n").unwrap();
    let o = init_with_releases(&r, &server, &["init", "--verify-ci", "--learn-ci"]);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(0), "{text}");
    assert!(
        text.contains("verify-ci: kept (.github/workflows/adlc-verify.yml)"),
        "{text}"
    );
    assert!(text.contains("learn-ci: added"), "{text}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "# owned by the repository\n"
    );
    assert_eq!(server.requests.lock().unwrap().len(), 1);
}

#[test]
fn init_verify_ci_without_an_installable_release_writes_nothing() {
    let archive = adlc::verify_release::archive_name("2.0.0");
    let sums = adlc::verify_release::SUMS.to_owned();
    // (HTTP status, release list, text of the refusal)
    let rows = [
        (200, serde_json::json!([]), "Publish a public release"),
        (
            200,
            serde_json::json!([release("2.0.0", true, &[archive.clone(), sums.clone()])]),
            "Publish a public release",
        ),
        (
            200,
            serde_json::json!([release("2.0.0", false, std::slice::from_ref(&archive))]),
            "Publish a public release",
        ),
        (404, serde_json::json!({}), "Cannot list the releases"),
    ];
    for (status, releases, expected) in rows {
        let r = Repo::new();
        let server = crate::pull_server::Server::new();
        server.respond_path(RELEASES_PATH, status, releases.clone());
        let o = init_with_releases(&r, &server, &["init", "--verify-ci"]);
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(o.status.code(), Some(1), "{releases}: {text}");
        assert!(text.starts_with("init-verify-release: "), "{text}");
        assert!(text.contains(expected), "{text}");
        assert!(text.contains("init --verify-ci again"), "{text}");
        assert!(!r.0.join(".github").exists(), "{text}");
        assert!(!r.0.join(".adlc/config.json").exists(), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn init_verify_ci_refuses_a_symlinked_workflows_folder() {
    let r = Repo::new();
    let elsewhere = r.0.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(r.0.join(".github")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.0.join(".github/workflows")).unwrap();
    let o = r
        .command(BIN)
        .args(["init", "--verify-ci"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(1), "{text}");
    assert!(text.contains("init --verify-ci again"), "{text}");
    assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
}

/// The text of the YAML step whose `name:` or `uses:` line contains `marker`, up to the next step.
fn step<'a>(workflow: &'a str, marker: &str) -> &'a str {
    let start = workflow
        .match_indices("\n      - ")
        .map(|(at, _)| at + 1)
        .find(|at| workflow[*at..].lines().next().unwrap().contains(marker))
        .unwrap_or_else(|| panic!("no step with {marker}"));
    let rest = &workflow[start + 1..];
    let end = rest.find("\n      - ").map_or(rest.len(), |at| at + 1);
    &workflow[start..start + 1 + end]
}

#[test]
fn the_verify_workflow_is_pinned_and_trusts_only_the_base() {
    let text = adlc::init::verify_workflow("1.2.3");
    assert!(!text.contains("@VERSION@"));
    assert!(text.contains("ADLC_NEXT_VERSION: '1.2.3'"));

    // Empty default permissions; the one job asks only for what it needs.
    assert!(text.contains("\npermissions: {}\n"), "{text}");
    let (_, job) = text.split_once("\n    permissions:\n").unwrap();
    let (job_permissions, _) = job.split_once("\n    steps:\n").unwrap();
    let job_permissions: Vec<_> = job_permissions
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .collect();
    assert_eq!(text.matches("permissions:").count(), 2, "{text}");
    assert_eq!(
        job_permissions,
        [
            "contents: read",
            "pull-requests: write",
            "checks: read",
            "statuses: read"
        ]
    );
    assert!(!text.contains("secrets."));
    assert!(!text.contains("id-token"));

    // Every action is pinned to a full commit SHA.
    let uses: Vec<_> = text
        .lines()
        .filter_map(|line| {
            line.trim_start()
                .strip_prefix("- uses: ")
                .or_else(|| line.trim_start().strip_prefix("uses: "))
        })
        .collect();
    assert!(!uses.is_empty());
    for action in uses {
        let (_, reference) = action.split_once('@').unwrap();
        let sha = reference.split_whitespace().next().unwrap();
        assert!(
            sha.len() == 40
                && sha
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "{action}"
        );
    }

    // The base, never the head: the trigger runs this file from the repository's branch, the
    // checkout is the base commit, and nothing reads the head's files or runs its code.
    assert!(text.contains("\n  pull_request_target:\n"), "{text}");
    assert!(!text.contains("\n  pull_request:"), "{text}");
    let checkout = step(&text, "actions/checkout@");
    assert!(
        checkout.contains("ref: ${{ github.event.pull_request.base.sha }}"),
        "{checkout}"
    );
    assert!(
        checkout.contains("persist-credentials: false"),
        "{checkout}"
    );
    assert_eq!(text.matches("actions/checkout@").count(), 1);
    for head in [
        "head.ref",
        "head.repo",
        "github.head_ref",
        "merge_commit_sha",
        "git checkout",
        "git switch",
        "git worktree",
        "git show",
        "config.json",
    ] {
        let used = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .any(|line| line.contains(head));
        assert!(!used, "the workflow must not use {head}");
    }
    let fetch = step(&text, "Fetch the head commit");
    assert!(
        fetch.contains("git cat-file -e \"$HEAD_SHA^{commit}\""),
        "{fetch}"
    );
    // The base commit's config sets the mode; --mode warn is only the fallback.
    let verify = step(&text, "name: adlc-next verify");
    assert!(
        verify.contains("verify --base \"$BASE_SHA\" --head \"$HEAD_SHA\""),
        "{verify}"
    );
    assert!(verify.contains("--mode warn"), "{verify}");
    assert!(!verify.contains("--allow-eval"), "{verify}");
    assert!(
        verify.contains("BASE_SHA: ${{ github.event.pull_request.base.sha }}"),
        "{verify}"
    );

    // The archive is checked against the release's checksum file and its attestation before
    // anything unpacks or runs it.
    let install = step(&text, "Install adlc-next");
    let download = install.find("gh release download").unwrap();
    assert!(
        install[download..].contains("--pattern SHA256SUMS"),
        "{install}"
    );
    let check = install.find("sha256sum --check --strict").unwrap();
    let lookup = install
        .find("gh api")
        .unwrap_or_else(|| panic!("the install step must look up attestations: {install}"));
    assert!(install.contains("attestations"), "{install}");
    let attest = install
        .find("gh attestation verify")
        .unwrap_or_else(|| panic!("the install step must verify the attestation: {install}"));
    let unpack = install.find("tar -xzf").unwrap();
    let first_run = install.find("adlc-bin/adlc-next\" --version").unwrap();
    assert!(
        download < check
            && check < lookup
            && lookup < attest
            && attest < unpack
            && unpack < first_run,
        "{install}"
    );
    for flag in [
        "--repo mentimeter/adlc-next",
        "--signer-workflow mentimeter/adlc-next/.github/workflows/release.yml",
        "--source-ref \"refs/tags/v$ADLC_NEXT_VERSION\"",
        "--deny-self-hosted-runners",
    ] {
        assert!(
            install.contains(flag),
            "the install step must pass {flag}: {install}"
        );
    }
    assert!(install.contains("set -euo pipefail"), "{install}");
    assert!(text.find("Install adlc-next").unwrap() < text.find("verify --base").unwrap());
}

#[cfg(unix)]
#[test]
fn the_verify_install_step_refuses_a_changed_or_foreign_archive() {
    use std::os::unix::fs::PermissionsExt;

    struct Row {
        label: &'static str,
        changed_archive: bool,
        foreign_attestation: bool,
        has_attestation: bool,
        lookup_404: bool,
        ok: bool,
    }

    let text = adlc::init::verify_workflow("1.2.3");
    let install = step(&text, "Install adlc-next");
    let (_, run) = install
        .split_once("\n        run: |\n")
        .unwrap_or_else(|| panic!("the install step has a run script: {install}"));
    let script = run
        .lines()
        .take_while(|line| line.starts_with("          ") || line.is_empty())
        .map(|line| line.strip_prefix("          ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n");
    let archive_name = "adlc-next-1.2.3-x86_64-unknown-linux-musl.tar.gz";

    let rows = [
        Row {
            label: "attested archive",
            changed_archive: false,
            foreign_attestation: false,
            has_attestation: true,
            lookup_404: false,
            ok: true,
        },
        Row {
            label: "changed archive",
            changed_archive: true,
            foreign_attestation: false,
            has_attestation: true,
            lookup_404: false,
            ok: false,
        },
        Row {
            label: "archive attested by another workflow",
            changed_archive: false,
            foreign_attestation: true,
            has_attestation: true,
            lookup_404: false,
            ok: false,
        },
        Row {
            label: "release with no attestation",
            changed_archive: false,
            foreign_attestation: false,
            has_attestation: false,
            lookup_404: false,
            ok: true,
        },
        Row {
            label: "release with no attestation, lookup returns 404",
            changed_archive: false,
            foreign_attestation: false,
            has_attestation: false,
            lookup_404: true,
            ok: true,
        },
    ];

    for row in rows {
        let r = Repo::new();
        let bin = r.0.join("bin");
        let fixture = r.0.join("fixture");
        let runner = r.0.join("runner");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&fixture).unwrap();
        fs::create_dir_all(&runner).unwrap();
        let gh = bin.join("gh");
        fs::write(&gh, GH_STUB).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        let gnu_sha256sum = Command::new("sha256sum")
            .arg("--version")
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).contains("GNU coreutils"))
            .unwrap_or(false);
        if !gnu_sha256sum {
            let shim = bin.join("sha256sum");
            fs::write(&shim, SHASUM_SHIM).unwrap();
            fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let make_archive = |marker: &str| -> (String, String) {
            let source = r.0.join(format!("source-{marker}"));
            fs::create_dir_all(&source).unwrap();
            let binary = source.join("adlc-next");
            fs::write(
                &binary,
                format!("#!/bin/sh\necho 'adlc-next 1.2.3'\n# {marker}\n"),
            )
            .unwrap();
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
            let archive = fixture.join(archive_name);
            let output = Command::new("tar")
                .args([
                    "-czf",
                    archive.to_str().unwrap(),
                    "-C",
                    source.to_str().unwrap(),
                    "adlc-next",
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let digest = adlc_evidence::sha256(&fs::read(&archive).unwrap())
                .strip_prefix("sha256:")
                .unwrap()
                .to_owned();
            (archive.to_string_lossy().into_owned(), digest)
        };

        let (_, original_digest) = make_archive("original");
        let digest = if row.changed_archive {
            let (_, changed_digest) = make_archive("changed");
            changed_digest
        } else {
            original_digest.clone()
        };
        fs::write(
            fixture.join("SHA256SUMS"),
            format!("{digest}  {archive_name}\n"),
        )
        .unwrap();
        let attested_digest = if row.changed_archive {
            original_digest
        } else {
            digest
        };
        let attested_workflow = if row.foreign_attestation {
            "someone/else/.github/workflows/other.yml"
        } else {
            "mentimeter/adlc-next/.github/workflows/release.yml"
        };
        let log = r.0.join("gh.log");
        let script_path = r.0.join("install.sh");
        fs::write(&script_path, &script).unwrap();
        let output = Command::new("bash")
            .arg("-c")
            .arg("bash \"$1\"")
            .arg("bash")
            .arg(&script_path)
            .current_dir(&r.0)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("RUNNER_TEMP", &runner)
            .env("ADLC_NEXT_VERSION", "1.2.3")
            .env("ADLC_NEXT_SHA256", "")
            .env("GH_TOKEN", "test-token")
            .env("GH_LOG", &log)
            .env("GH_FIXTURE", &fixture)
            .env("ATTESTED_DIGEST", attested_digest)
            .env("ATTESTED_WORKFLOW", attested_workflow)
            .env("ATTESTED_SOURCE_REF", "refs/tags/v1.2.3")
            .env(
                "NO_ATTESTATION",
                if row.has_attestation { "false" } else { "true" },
            )
            .env(
                "ATTESTATION_LOOKUP_404",
                if row.lookup_404 { "true" } else { "false" },
            )
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let calls: Vec<Vec<String>> = fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .map(|line| {
                line.strip_prefix("CALL\t")
                    .unwrap_or(line)
                    .split('\t')
                    .map(str::to_owned)
                    .collect()
            })
            .collect();
        let verify = calls
            .iter()
            .find(|args| args.first().map(String::as_str) == Some("attestation"));

        assert_eq!(
            output.status.success(),
            row.ok,
            "{}: {stdout}{stderr}",
            row.label
        );
        let says_no_provenance: Vec<_> = stdout
            .lines()
            .filter(|line| line.to_lowercase().contains("provenance"))
            .collect();
        if row.has_attestation {
            let args =
                verify.unwrap_or_else(|| panic!("{}: verify was not called: {stdout}", row.label));
            assert_eq!(args.get(1).map(String::as_str), Some("verify"));
            let flag = |name: &str| {
                args.windows(2)
                    .find(|pair| pair[0] == name)
                    .map(|pair| pair[1].as_str())
            };
            assert_eq!(
                flag("--repo"),
                Some("mentimeter/adlc-next"),
                "{}",
                row.label
            );
            assert_eq!(
                flag("--signer-workflow"),
                Some("mentimeter/adlc-next/.github/workflows/release.yml"),
                "{}",
                row.label
            );
            assert_eq!(
                flag("--source-ref"),
                Some("refs/tags/v1.2.3"),
                "{}",
                row.label
            );
            assert!(
                args.iter().any(|arg| arg == "--deny-self-hosted-runners"),
                "{}: {args:?}",
                row.label
            );
            assert!(
                args.iter().any(|arg| arg.ends_with(archive_name)),
                "{}: {args:?}",
                row.label
            );
        } else {
            assert!(
                verify.is_none(),
                "{}: no attestation must skip verify: {verify:?}",
                row.label
            );
            assert!(
                calls
                    .iter()
                    .any(|args| args.first().map(String::as_str) == Some("api")),
                "{}: the step must look up attestations: {calls:?}",
                row.label
            );
            assert_eq!(
                says_no_provenance.len(),
                1,
                "{}: expected one line about missing provenance: {stdout}",
                row.label
            );
            let line = says_no_provenance[0].to_lowercase();
            assert!(
                line.contains("no ") || line.contains("without "),
                "{}: {stdout}",
                row.label
            );
        }
    }
}

/// A small GNU-compatible `sha256sum` for hosts whose own tool lacks `--check --strict`.
const SHASUM_SHIM: &str = r#"#!/bin/sh
if [ "$1" = "--check" ] || [ "$1" = "-c" ]; then
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    digest=${line%% *}
    file=${line#*  }
    [ "$file" != "$line" ] || file=${line#* }
    [ "$(shasum -a 256 "$file" | awk '{print $1}')" = "$digest" ] || exit 1
  done
  exit 0
fi
shasum -a 256 "$@"
"#;

const GH_STUB: &str = r#"#!/bin/sh
if [ -n "${GH_LOG:-}" ]; then
  printf 'CALL' >> "$GH_LOG"
  for arg in "$@"; do printf '\t%s' "$arg" >> "$GH_LOG"; done
  printf '\n' >> "$GH_LOG"
fi
case "$1" in
  api)
    shift
    jq=""
    path=""
    while [ $# -gt 0 ]; do
      case "$1" in
        --jq|-q) jq="$2"; shift 2 ;;
        --jq=*) jq="${1#--jq=}"; shift ;;
        repos/*) path="$1"; shift ;;
        *) shift ;;
      esac
    done
    case "$path" in
      repos/mentimeter/adlc-next/attestations/sha256:*)
        digest="${path##*/attestations/sha256:}"
        case "$digest" in
          *[!0-9a-f]*|"") exit 1 ;;
        esac
        [ "${#digest}" -eq 64 ] || exit 1
        ;;
      *) exit 1 ;;
    esac
    if [ "${NO_ATTESTATION:-false}" = "true" ]; then
      if [ "${ATTESTATION_LOOKUP_404:-false}" = "true" ]; then
        echo "gh: Not Found (HTTP 404)" >&2
        exit 1
      fi
      if [ -n "$jq" ]; then
        case "$jq" in
          *length*) echo 0 ;;
          *'.[]'*) : ;;
          *) echo '{"attestations":[]}' ;;
        esac
      else
        echo '{"attestations":[]}'
      fi
    else
      if [ -n "$jq" ]; then
        case "$jq" in
          *length*) echo 1 ;;
          *'.[]'*) echo '{"id":1}' ;;
          *) echo '{"attestations":[{"id":1}]}' ;;
        esac
      else
        echo '{"attestations":[{"id":1}]}'
      fi
    fi
    exit 0
    ;;
  release)
    if [ "$2" = "download" ]; then
      shift 2
      dir="."
      patterns=""
      while [ $# -gt 0 ]; do
        case "$1" in
          --dir|-D) dir="$2"; shift 2 ;;
          --dir=*) dir="${1#--dir=}"; shift ;;
          --pattern|-p) patterns="$patterns $2"; shift 2 ;;
          --pattern=*) patterns="$patterns ${1#--pattern=}"; shift ;;
          --repo|-R) shift 2 ;;
          *) shift ;;
        esac
      done
      if [ -n "$patterns" ]; then
        for file in "$GH_FIXTURE"/*; do
          base=${file##*/}
          for pattern in $patterns; do
            case "$base" in
              $pattern) cp "$file" "$dir/$base" ;;
            esac
          done
        done
      else
        cp "$GH_FIXTURE"/* "$dir"/
      fi
      exit 0
    fi
    exit 1
    ;;
  attestation)
    if [ "$2" = "verify" ]; then
      shift 2
      asset=""
      signer=""
      source_ref=""
      repo=""
      deny=false
      while [ $# -gt 0 ]; do
        case "$1" in
          --signer-workflow) signer="$2"; shift 2 ;;
          --signer-workflow=*) signer="${1#--signer-workflow=}"; shift ;;
          --source-ref) source_ref="$2"; shift 2 ;;
          --source-ref=*) source_ref="${1#--source-ref=}"; shift ;;
          --repo) repo="$2"; shift 2 ;;
          --repo=*) repo="${1#--repo=}"; shift ;;
          --deny-self-hosted-runners) deny=true; shift ;;
          --*) shift 2 ;;
          *) if [ -z "$asset" ]; then asset="$1"; fi; shift ;;
        esac
      done
      [ -n "$asset" ] || exit 2
      digest=$(sha256sum "$asset" | awk '{print $1}')
      [ "$digest" = "${ATTESTED_DIGEST:-}" ] || exit 1
      [ "$signer" = "${ATTESTED_WORKFLOW:-mentimeter/adlc-next/.github/workflows/release.yml}" ] || exit 1
      [ "$source_ref" = "${ATTESTED_SOURCE_REF:-refs/tags/v1.2.3}" ] || exit 1
      [ "$repo" = "mentimeter/adlc-next" ] || exit 1
      [ "$deny" = "true" ] || exit 1
      exit 0
    fi
    exit 1
    ;;
  *)
    exit 1
    ;;
esac
"#;

/// `doctor` and `init` name each repository format check whose output names a run document,
/// and leave no sample run document behind.
#[cfg(unix)]
#[test]
fn formatter_ignore_vectors_drive_doctor_and_init() {
    let file = "planning/formatter-ignore.jsonl";
    let mut failures = Vec::new();
    for case in adlc_conformance::vectors::load(file).unwrap() {
        adlc_conformance::schema::check_vector(file, &case.value).unwrap();
        let r = Repo::new();
        for (path, text) in case.get("files").as_object().unwrap() {
            r.put(path, text.as_str().unwrap());
        }
        let config = serde_json::json!({"repositoryChecks": case.get("checks")});
        r.put(".adlc/config.json", &config.to_string());
        let expected: Vec<&str> = case.get("expect")["report"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        let report: Vec<String> = adlc::formatter_ignore::unignored(&r.0)
            .into_iter()
            .map(|found| found.name)
            .collect();
        if report != expected {
            failures.push(format!("{}: doctor reports {report:?}", case.at()));
        }
        let text = r.success();
        let notes = text
            .lines()
            .filter(|line| line.starts_with("formatter: note: format check repository/"))
            .count();
        if notes != expected.len() {
            failures.push(format!("{}: init prints {notes} notes:\n{text}", case.at()));
        }
        if r.0.join(".adlc/changes").exists() {
            failures.push(format!("{}: a sample run document is left", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// `init` proposes the repository's own format and lint checks, tests each format check by
/// running it, asks the agent about CI steps that it cannot sort and checks the agent's
/// answer. `--apply-proposals` writes them, and a second `init` writes nothing.
#[cfg(unix)]
#[test]
fn repository_check_proposal_vectors_drive_init_and_doctor() {
    let file = "planning/repository-check-proposals.jsonl";
    let mut failures = Vec::new();
    for case in adlc_conformance::vectors::load(file).unwrap() {
        adlc_conformance::schema::check_vector(file, &case.value).unwrap();
        let r = Repo::new();
        for (path, text) in case.get("files").as_object().unwrap() {
            r.put(path, text.as_str().unwrap());
        }
        let existing = case.value.get("config").cloned();
        if let Some(config) = &existing {
            r.put(".adlc/config.json", &config.to_string());
        }
        r.git(&["add", "-A"]);
        let expect = case.get("expect");
        let doctor = adlc::repository_check_proposals::doctor_lines(&r.0).len();
        if Some(doctor as u64) != expect["doctor"].as_u64() {
            failures.push(format!("{}: doctor gives {doctor} notes", case.at()));
        }
        let mut args = vec!["init".to_string()];
        if let Some(answer) = case.value.get("agentChecks") {
            r.put("agent-checks.json", &answer.to_string());
            args.extend(["--agent-checks".into(), "agent-checks.json".into()]);
        }
        let run = |extra: &[&str]| {
            let o = r.command(BIN).args(&args).args(extra).output().unwrap();
            let text = String::from_utf8_lossy(&o.stdout).into_owned();
            assert!(o.status.success(), "{}: {text}", case.at());
            text
        };
        let text = run(&[]);
        let proposed: Vec<Value> = text
            .lines()
            .filter_map(|line| line.strip_prefix("proposal: repositoryChecks += "))
            .map(|rest| serde_json::from_str(&rest[..rest.find(" (from ").unwrap()]).unwrap())
            .collect();
        let expected = expect["proposals"].as_array().unwrap();
        if &proposed != expected {
            failures.push(format!("{}: init proposes {proposed:?}\n{text}", case.at()));
        }
        let count = |prefix: &str| {
            text.lines()
                .filter(|line| line.starts_with(prefix) && !line.starts_with("agent: models"))
                .count()
        };
        if Some(count("agent: ") as u64) != expect["agentLines"].as_u64() {
            failures.push(format!("{}: agent lines differ\n{text}", case.at()));
        }
        let refused = text
            .lines()
            .filter(|line| line.contains(": refused: "))
            .count();
        if Some(refused as u64) != expect["refused"].as_u64() {
            failures.push(format!("{}: refusals differ\n{text}", case.at()));
        }
        if fs::read_dir(&r.0).unwrap().flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("adlc-probe-")
        }) || fs::read_dir(r.0.join("docs"))
            .unwrap()
            .flatten()
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("adlc-probe-")
            })
        {
            failures.push(format!("{}: a probe file is left", case.at()));
        }
        run(&["--apply-proposals"]);
        let config: Value = serde_json::from_str(&r.config()).unwrap();
        let mut written: Vec<Value> = existing
            .as_ref()
            .and_then(|config| config["repositoryChecks"].as_array().cloned())
            .unwrap_or_default();
        written.extend(expected.iter().cloned());
        let checks = config["repositoryChecks"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if checks != written {
            failures.push(format!("{}: init wrote {checks:?}", case.at()));
        }
        adlc_packs::config::check_test_settings(&r.config()).unwrap();
        if adlc::repository_check_proposals::doctor_lines(&r.0)
            .iter()
            .any(|line| line.starts_with("repository-checks: note:"))
        {
            failures.push(format!("{}: doctor still reports a CI check", case.at()));
        }
        let before = r.config();
        let again = run(&["--apply-proposals"]);
        if r.config() != before || again.contains("proposal: repositoryChecks") {
            failures.push(format!(
                "{}: a second init proposes again\n{again}",
                case.at()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
