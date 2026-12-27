#![allow(dead_code)]
mod advance;
use adlc_conformance::fixture::Scratch;
pub use advance::{AdvanceAfter, AdvanceEach};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A new Git repository in a scratch folder that is removed when it drops.
///
/// The repository starts no automatic maintenance. Without this, each `git commit` starts
/// `git maintenance run --auto --detach`, which holds `.git/objects/maintenance.lock` after
/// the commit ends. A template build that copies the repository can then list the lock file
/// and fail to copy it once the background process removes it.
pub fn scratch(label: &str) -> Scratch {
    let path = adlc_conformance::target_scratch!(&format!("pack-{label}"));
    git(&path, &["init", "--quiet", "--initial-branch=master"]);
    // The same settings as `git config` for each key, written in one step: each git start
    // costs a lot on Windows.
    let config = path.join(".git/config");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n");
    std::fs::write(&config, text).unwrap();
    path
}

pub fn git(top: &Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(top)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

pub fn commit(top: &Path) {
    git(top, &["add", "."]);
    git(
        top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "fixture",
        ],
    );
}

/// Commits `.adlc/config.json`, also its removal. The run's checks read the config from
/// commits, never from the working tree (contract §6, "The run's config").
pub fn commit_config(top: &Path) {
    git(top, &["add", "-A", "--", ".adlc/config.json"]);
    let staged = adlc_conformance::test_env::git()
        .args(["diff", "--cached", "--quiet"])
        .current_dir(top)
        .status()
        .unwrap();
    if staged.success() {
        return;
    }
    git(
        top,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "Config",
        ],
    );
}

/// The Rust pack's test repository, which [`fixture`] copies from.
pub fn rust_repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/rust/test-repo")
}

pub fn fixture(top: &Path) {
    let source = rust_repo();
    for path in [
        "Cargo.toml",
        "Cargo.lock",
        "src/lib.rs",
        "examples/unviable.rs",
        "tests/passing.rs",
    ] {
        let target = top.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        copy_fixture_text(&source.join(path), &target);
    }
    std::fs::write(top.join(".gitignore"), "/target\n").unwrap();
    commit(top);
}

/// Scratch Rust edits and rustfmt checks use LF, regardless of checkout autocrlf.
pub fn copy_fixture_text(source: &Path, target: &Path) {
    let text = std::fs::read_to_string(source)
        .unwrap()
        .replace("\r\n", "\n");
    std::fs::write(target, text).unwrap();
}

/// Git is required on every host. Comparing a file with itself checks its
/// existence without needing a POSIX `test` executable on Windows (exit 1 if absent).
pub fn file_check(path: &str) -> String {
    if cfg!(windows) {
        format!("git diff --no-index --quiet -- {path} {path}")
    } else {
        format!("test -f {path}")
    }
}

/// Re-run one scenario with a child-only environment. Every command it starts,
/// including built-in static checks, inherits its private Cargo target folder.
pub fn isolate_cargo(name: &str) -> bool {
    if std::env::var("ADLC_PACK_SCENARIO").as_deref() == Ok(name) {
        return true;
    }
    let scratch = adlc_conformance::target_scratch!("pack-isolated-cargo");
    git(
        &scratch.path,
        &["init", "--quiet", "--initial-branch=master"],
    );
    let target = scratch.path.join("isolated-cargo-target");
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ADLC_PACK_SCENARIO", name)
        .env("CARGO_TARGET_DIR", target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated scenario {name} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "isolated scenario {name} ran no test; pass the full name `<module>::<test>`"
    );
    false
}

pub fn typescript_repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/typescript/test-repo")
}

pub fn needs_node(name: &str, tools: bool) -> bool {
    let reason = if adlc_ticket::program::Lookup::from_env(&typescript_repo())
        .find("node")
        .is_err()
    {
        Some(("the program `node`", "Install Node 24."))
    } else if tools
        && !typescript_repo()
            .join("node_modules/typescript/bin/tsc")
            .is_file()
    {
        Some((
            "the TypeScript fixture dependencies",
            "Run npm ci --ignore-scripts --no-audit --no-fund in conformance/packs/typescript/test-repo.",
        ))
    } else {
        None
    };
    if let Some((need, fix)) = reason {
        adlc_conformance::test_env::skip(name, need, fix);
        return false;
    }
    true
}

pub struct TypeScriptScenario {
    pub top: Scratch,
    pub state: PathBuf,
    required: bool,
}
impl TypeScriptScenario {
    pub fn new(label: &str, required: bool, command: &str, overrides: serde_json::Value) -> Self {
        Self::with_files(label, required, command, overrides, &[])
    }
    /// Like [`Self::new`], with `extra` files committed at the base.
    ///
    /// The test binary builds each distinct scenario once into a template, and each call
    /// copies it.
    pub fn with_files(
        _label: &str,
        required: bool,
        command: &str,
        overrides: serde_json::Value,
        extra: &[(&str, &str)],
    ) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        required.hash(&mut hasher);
        command.hash(&mut hasher);
        overrides.to_string().hash(&mut hasher);
        extra.hash(&mut hasher);
        let source = typescript_repo();
        let name = format!(
            "typescript-scenario-{:016x}-{:016x}",
            hasher.finish(),
            adlc_conformance::template::digest(&source)
        );
        let template = adlc_conformance::template::prepared(&name, move |tree| {
            let scenario =
                Self::build_files("typescript-scenario", required, command, overrides, extra);
            adlc_conformance::template::copy(&scenario.top.path, tree);
            scenario
                .top
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        });
        let scratch = adlc_conformance::target_scratch!("typescript-scenario");
        let top = &scratch.path;
        adlc_conformance::template::copy(&template.path, top);
        adlc_conformance::template::relocate(top, &template.note);
        let refresh = adlc_conformance::test_env::git()
            .args(["update-index", "-q", "--refresh"])
            .current_dir(top)
            .output()
            .unwrap();
        assert!(
            refresh.status.success(),
            "git update-index --refresh: {}",
            String::from_utf8_lossy(&refresh.stderr)
        );
        Self {
            state: top.join(".git/run"),
            top: scratch,
            required,
        }
    }

    fn build_files(
        label: &str,
        required: bool,
        command: &str,
        overrides: serde_json::Value,
        extra: &[(&str, &str)],
    ) -> Self {
        let top = scratch(label);
        for (file, text) in extra {
            let target = top.join(file);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, text).unwrap();
        }
        for file in [
            ".gitignore",
            "package.json",
            "package-lock.json",
            "tsconfig.json",
            "src/shipping.ts",
            "test/passing.test.ts",
            "test/failing.test.ts",
            "test/hollow.test.ts",
            "test/strong.test.ts",
        ] {
            let target = top.join(file);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            copy_fixture_text(&typescript_repo().join(file), &target);
        }
        commit(&top);
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        adlc_packs::changes::record_base(&top, &state).unwrap();
        let change = top.join(".adlc/changes/T-00000000000000000000000000");
        std::fs::create_dir_all(&change).unwrap();
        let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = serde_json::json!("T-00000000000000000000000000");
        ticket["tests"] =
            serde_json::json!({"required":required,"skipReason":"Synthetic scenario"});
        std::fs::write(change.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            serde_json::json!({
                "test":{"command":command,"selection":"configured"},
                "staticChecks":overrides
            })
            .to_string(),
        )
        .unwrap();
        commit_config(&top);
        let result = Self {
            top,
            state,
            required,
        };
        result.spec(
            "node --test test/passing.test.ts",
            "node --test test/strong.test.ts",
        );
        adlc_packs::test_record::accept_planner_ticket(
            &result.top,
            result.ctx().run,
            &result.state,
        )
        .unwrap();
        result
    }
    pub fn ctx(&self) -> adlc_packs::steps::Ctx<'_> {
        adlc_packs::steps::Ctx {
            top: &self.top,
            run: "T-00000000000000000000000000",
            folder: "T-00000000000000000000000000",
            run_dir: &self.state,
            deadline: adlc_base::clock::now() + adlc_packs::steps::STEP_BUDGET,
            tests_required: self.required,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        }
    }
    pub fn spec(&self, first: &str, second: &str) {
        std::fs::write(self.top.join(".adlc/changes").join(self.ctx().run).join("spec.md"),
            format!("# Checks\n\n## Intent\nCheck shipping.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `{first}`\nCheck 2: `{second}`\n")).unwrap();
    }
    pub fn tools(&self) {
        typescript_tools(&self.top);
    }
    pub fn change_source(&self, suffix: &str) {
        let source = std::fs::read_to_string(typescript_repo().join("src/shipping.ts")).unwrap();
        std::fs::write(self.top.join("src/shipping.ts"), source + suffix).unwrap();
    }
    pub fn built(&self) {
        assert_eq!(
            adlc_packs::steps::test_first(&self.ctx()),
            adlc_packs::steps::Verdict::Pass
        );
        assert_eq!(
            adlc_packs::steps::build(&self.ctx()),
            adlc_packs::steps::Verdict::Pass
        );
    }
}

pub fn typescript_tools(top: &Path) {
    let source = typescript_repo()
        .join("node_modules")
        .canonicalize()
        .unwrap();
    let target = top.join("node_modules");
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, target).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(target)
            .arg(source)
            .status()
            .unwrap()
            .success()
    );
}

pub fn refusal(verdict: adlc_packs::steps::Verdict, text: &str) -> String {
    let adlc_packs::steps::Verdict::NotReady { message, next } = verdict else {
        panic!("expected refusal naming {text}");
    };
    assert!(message.contains(text), "{message}");
    assert!(!next.trim().is_empty());
    next
}

pub fn setup_refusal(verdict: adlc_packs::steps::Verdict, text: &str) -> String {
    let adlc_packs::steps::Verdict::Setup { message, next } = verdict else {
        panic!("expected setup refusal naming {text}, got {verdict:?}");
    };
    assert!(message.contains(text), "{message}");
    assert!(!next.trim().is_empty());
    next
}

/// Runs the test `name` again in a child process with fake programs first on `PATH`.
///
/// The parent writes each `(program, script)` into a scratch folder and starts the same test
/// binary with `ADLC_TEST_FAKE_TOOLS` set. The child gets `Some(folder)` and runs the test.
/// The parent gets `None` after it checked that the child passed. A test that needs a real
/// toolchain for one row does not call this.
#[cfg(unix)]
pub fn with_fake_tools(name: &str, tools: &[(&str, &str)]) -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("ADLC_TEST_FAKE_TOOLS") {
        return Some(PathBuf::from(dir));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = Scratch::new(&root, "fake-tools").unwrap();
    let bin = scratch.path.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for (program, body) in tools {
        adlc_conformance::repo::write_executable(&bin.join(program), body, 0o755);
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&current))).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("PATH", &path)
        .env("ADLC_TEST_FAKE_TOOLS", &scratch.path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "fake-tool scenario {name} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "fake-tool scenario {name} ran no test; pass the full name `<module>::<test>`"
    );
    None
}
