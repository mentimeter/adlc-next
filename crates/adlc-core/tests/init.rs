use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_adlc-next");

struct Repo(PathBuf);
impl Repo {
    fn new() -> Self {
        #[cfg(unix)]
        let dir = {
            let output = Command::new("mktemp")
                .arg("-d")
                .arg(std::env::temp_dir().join("init-test.XXXXXXXX"))
                .output()
                .unwrap();
            assert!(output.status.success());
            PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
        };
        #[cfg(not(unix))]
        let dir = {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("init-{}-{nonce}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            dir
        };
        let repo = Self(dir);
        repo.git(&["init", "--quiet"]);
        repo.git(&["config", "user.email", "fixture@example.test"]);
        repo
    }
    fn command(&self, program: &str) -> Command {
        let mut c = adlc_conformance::core::isolated_command(program);
        c.current_dir(&self.0)
            .env("HOME", &self.0)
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
fn doctor_help_names_the_plugin_and_prerequisite_checks() {
    let output = adlc_conformance::core::isolated_command(BIN)
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with("doctor "))
        .unwrap();
    for word in ["OpenCode plugin", "signing", "gateway key", "gh"] {
        assert!(line.contains(word), "{line}");
    }
}

#[test]
fn doctor_contract_records_the_commit_signing_note() {
    let contract =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/contract.md"))
            .unwrap();
    let paragraph = contract
        .split("### 7.1 For people")
        .nth(1)
        .unwrap()
        .split("One command,")
        .next()
        .unwrap();
    assert!(
        paragraph.contains("`git-signing: note:`") && paragraph.contains("`commit.gpgsign`"),
        "{paragraph}"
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
        assert!(config.find("\"test\"") < config.find("\"signing\""));
        assert!(config.find("\"signing\"") < config.find("\"models\""));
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
        ("unrelated", "", "none found (built in: rust, typescript)"),
    ] {
        let r = Repo::new();
        r.put(name, contents);
        let text = r.success();
        assert!(text.contains(&format!("packs: {pack}")), "{text}");
        let v: Value = serde_json::from_str(&r.config()).unwrap();
        assert!(v.get("test").is_none());
        assert!(v.get("signing").is_some() && v.get("models").is_some());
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
fn append_preserves_prefix_order_indent_and_line_endings() {
    for (indent, newline) in [("  ", "\n"), ("\t", "\r\n")] {
        let r = Repo::new();
        let prefix = format!(
            "{{{newline}{indent}\"zeta\": {{\"nested\": \"}}\"}},{newline}{indent}\"alpha\": 7"
        );
        let original = format!("{prefix}{newline}}}{newline}");
        r.put(".adlc/config.json", &original);
        let text = r.success();
        let merged = r.config();
        assert!(merged.starts_with(&prefix), "{merged}");
        assert!(
            merged.contains(&format!(",{newline}{indent}\"signing\":")),
            "{merged}"
        );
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
            text.contains("signing: kept") && text.contains("models: kept"),
            "{text}"
        );
    }
}

#[test]
fn present_owned_values_and_this_repository_are_unchanged() {
    let own =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.adlc/config.json"))
            .unwrap();
    for original in [own, "{\"models\":{},\"test\":{\"command\":\"custom test\"},\"signing\":{\"mode\":\"unsigned\"}}".into()] {
        let r = Repo::new(); r.put(".adlc/config.json", &original);
        let path = r.0.join(".adlc/config.json"); let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let text = r.success();
        assert_eq!(r.config(), original);
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), modified);
        for key in ["test", "signing", "models"] { assert!(text.contains(&format!("{key}: kept")), "{text}"); }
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
    let r = Repo::new();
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
fn defaults_equal_repository_models_and_parse() {
    let source =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.adlc/config.json"))
            .unwrap();
    let source: Value = serde_json::from_str(&source).unwrap();
    let defaults: Value = serde_json::from_str(adlc_core::init::DEFAULT_MODELS).unwrap();
    assert_eq!(defaults, source["models"]);
    adlc_models::ModelsConfig::from_config_json(Some(
        &serde_json::json!({"models": defaults}).to_string(),
    ))
    .unwrap();
}

#[test]
fn initialized_models_equal_builtin_role_choices() {
    let repo = Repo::new();
    let (code, text) = repo.init();
    assert_eq!(code, 0, "{text}");
    let written = fs::read_to_string(repo.0.join(".adlc/config.json")).unwrap();
    let root: Value = serde_json::from_str(&written).unwrap();
    let defaults: Value = serde_json::from_str(adlc_models::DEFAULT_MODELS).unwrap();
    assert_eq!(root["models"], defaults);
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

#[test]
fn doctor_names_missing_prerequisites_without_failing_and_ok_is_last() {
    let r = Repo::new();
    for _ in 0..2 {
        let output = r
            .command(BIN)
            .arg("doctor")
            .env("PATH", Path::new(BIN).parent().unwrap())
            .env("XDG_CONFIG_HOME", r.0.join("config"))
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("AI_GATEWAY_API_KEY")
            .output()
            .unwrap();
        assert!(output.status.success());
        let text = String::from_utf8(output.stdout).unwrap();
        for name in ["git-signing", "gateway", "gh-auth"] {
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
        .env_remove("OPENCODE_CONFIG_DIR")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().lines().last(),
        Some("OK")
    );
}

#[test]
fn guide_verbs_and_flags_are_in_help() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/getting-started.md");
    let guide = fs::read_to_string(path).expect("the getting-started guide must exist");
    let help = adlc_conformance::core::isolated_command(BIN)
        .arg("--help")
        .output()
        .unwrap();
    let help = String::from_utf8(help.stdout).unwrap();
    let mismatches = guide_mismatches(&guide, &help);
    assert!(mismatches.is_empty(), "{mismatches:?}");
    assert!(!guide_mismatches("`adlc-next approve --chain`", &help).is_empty());
    assert!(guide_mismatches("`adlc-next verify --chain T`", &help).is_empty());
    assert!(guide_mismatches("`adlc-next verify --remote origin`", &help).is_empty());
    assert!(guide_mismatches("`adlc-next approve --chat`", &help).is_empty());
}

fn guide_mismatches(guide: &str, help: &str) -> Vec<String> {
    let mut entries = std::collections::BTreeMap::<&str, String>::new();
    let mut verb = None;
    for line in help.lines().skip_while(|line| *line != "Verbs:").skip(1) {
        if line.is_empty() {
            break;
        }
        let Some(indented) = line.strip_prefix("  ") else {
            break;
        };
        if !indented.starts_with(char::is_whitespace) {
            verb = indented.split_whitespace().next();
        }
        if let Some(verb) = verb {
            let entry = entries.entry(verb).or_default();
            entry.push(' ');
            entry.push_str(indented);
        }
    }
    let mut mismatches = Vec::new();
    for (offset, _) in guide.match_indices("adlc-next ") {
        // Executable paths and the slash command are not binary invocations.
        if offset > 0 && !guide[..offset].ends_with(|c: char| c.is_whitespace() || c == '`') {
            continue;
        }
        let fragment = &guide[offset + "adlc-next ".len()..];
        let words: Vec<_> = fragment
            .split(['`', '\n'])
            .next()
            .unwrap()
            .split_whitespace()
            .collect();
        let Some(verb) = words.first() else {
            continue;
        };
        if verb.starts_with('<') {
            continue;
        }
        let Some(entry) = entries.get(*verb) else {
            mismatches.push(format!("missing verb {verb}"));
            continue;
        };
        for flag in words.iter().filter(|word| word.starts_with("--")) {
            if !entry
                .split(|c: char| c.is_whitespace() || c == '[' || c == ']')
                .any(|word| word == *flag)
            {
                mismatches.push(format!("missing flag {flag} for {verb}"));
            }
        }
    }
    mismatches
}
