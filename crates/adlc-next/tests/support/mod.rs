//! Shared helpers for the integration tests.
//! The test binary loads this module once, in `tests/it/main.rs`. See [disk measurements](README.md).
#![allow(dead_code)]

pub mod fake_cargo;
pub mod model;
pub mod notifier;
pub mod planning;
pub mod session_discovery;
pub mod signing;

pub const BUILDER_RUNNING: &str = "A builder was already dispatched for this step. If it is still running, wait for it to return, then call next. Dispatch again only if it ended without finishing.";

use std::path::PathBuf;
use std::process::Command;

/// The text that agent text shows for `file` in the run folder of `run`, when the Git common
/// folder is `<repo>/.git` (contract section 2, paths in text): `repo` in platform form, then
/// `/.git/adlc-next/runs/<run>/<file>`. On platforms whose separator is `/`, this is the path.
pub fn run_file_text(repo: &std::path::Path, run: &str, file: &str) -> String {
    format!("{}/.git/adlc-next/runs/{run}/{file}", repo.display())
}

/// The number of automatic retries that the core recorded at `step` of `run` in `repo`
/// (contract §7.2, "Rules for `done`: the automatic retry"). It counts the `auto-retry` events
/// of the core in the run log. The run state must name the step when the count is not zero.
pub fn auto_retries(repo: &std::path::Path, run: &str, step: &str) -> usize {
    let discovered = adlc_core::git::discover(repo).unwrap();
    let dir = adlc_core::state::run_dir(&discovered.common_dir, run);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap_or_default();
    let count = log
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| {
            event["event"] == "auto-retry" && event["by"] == "core" && event["step"] == step
        })
        .count();
    let st = adlc_core::state::load(&discovered.common_dir, run).unwrap();
    let rounds: u32 = st
        .rounds
        .iter()
        .filter(|(key, _)| key.starts_with(&format!("{step}:")))
        .map(|(_, n)| *n)
        .sum();
    assert_eq!(rounds as usize, count, "{log}");
    count
}

/// Runs out of tries once at `step` of `run` in `repo`, with `done` calls from `session`. The
/// core retries the step itself and asks no one (contract §7.2, "Rules for `done`: the
/// automatic retry"). Returns the status after the retry.
pub fn spend_the_automatic_retry(
    engine: &adlc_core::engine::Engine,
    session: &str,
    repo: &std::path::Path,
    run: &str,
    step: &str,
) -> serde_json::Value {
    let rounds = adlc_paths::config::ROUNDS_PER_CAUSE_DEFAULT;
    for _ in 0..rounds * adlc_core::engine::FLAIL_LIMIT {
        handle(engine, &serde_json::json!({"op":"done","session":session}));
    }
    assert_eq!(auto_retries(repo, run, step), rounds as usize);
    let status = handle(
        engine,
        &serde_json::json!({"op":"status","session":session}),
    );
    assert_eq!(status["status"], "open", "{status}");
    assert_eq!(status["waitingFor"], "agent", "{status}");
    status
}

/// Tools the core finds through its trusted lookup. That lookup skips every PATH folder
/// inside a checkout, including Cargo's target folder, so a fake one there never runs.
pub const TRUSTED_TOOLS: [&str; 4] = ["git", "gh", "curl", "ssh-keygen"];

/// The enclosing checkout of `path`, if any: a folder above it holds a `.git` entry.
pub fn enclosing_checkout(path: &std::path::Path) -> Option<PathBuf> {
    adlc_conformance::fixture::enclosing_checkout(path)
}

/// A folder for fake tools, outside every checkout, so the core's trusted lookup keeps them.
/// The folder is removed when the returned guard drops.
pub fn tool_dir(label: &str) -> adlc_conformance::fixture::Scratch {
    let scratch = adlc_conformance::fixture::Scratch::temp(label);
    if let Some(checkout) = enclosing_checkout(&scratch.path) {
        panic!(
            "{} the tool folder {} is inside the checkout at {}. Set TMPDIR to a folder outside every checkout.",
            adlc_packs::FIXTURE_NOT_RUN,
            scratch.path.display(),
            checkout.display()
        );
    }
    scratch
}

/// Write an executable script. A trusted tool name inside a checkout refuses, because
/// the core would skip it: use [`tool_dir`], or [`write_executable_in_checkout`] when
/// the test means to plant it there or the code under test reads plain PATH.
pub fn write_executable(path: &std::path::Path, contents: &str, mode: u32) {
    let name = path.file_stem().and_then(|name| name.to_str());
    if let Some(name) = name.filter(|name| TRUSTED_TOOLS.contains(name))
        && let Some(checkout) = enclosing_checkout(path)
    {
        panic!(
            "{} the fake {name} at {} is inside the checkout at {}, so the core's trusted lookup skips it. Write it in support::tool_dir() instead.",
            adlc_packs::FIXTURE_NOT_RUN,
            path.display(),
            checkout.display()
        );
    }
    write_executable_in_checkout(path, contents, mode);
}

/// The file name and contents of a stand-in OpenCode that exits 0. Doctor looks for
/// `opencode.cmd` on Windows, and for `opencode` elsewhere.
pub fn opencode_stand_in() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("opencode.cmd", "@exit /b 0\r\n")
    } else {
        ("opencode", "#!/bin/sh\nexit 0\n")
    }
}

/// Puts a stand-in OpenCode in `dir`, so a PATH that holds `dir` finds OpenCode.
pub fn write_opencode_stand_in(dir: &std::path::Path, mode: u32) -> PathBuf {
    let (name, contents) = opencode_stand_in();
    let path = dir.join(name);
    write_executable(&path, contents, mode);
    path
}

/// Puts a stand-in OpenCode beside the binary under test, once per test process, and returns
/// that folder. A PATH that holds only this folder then finds OpenCode.
pub fn opencode_beside_binary() -> &'static std::path::Path {
    static STAND_IN: std::sync::Once = std::sync::Once::new();
    let folder = std::path::Path::new(BIN).parent().unwrap();
    STAND_IN.call_once(|| {
        let (name, contents) = opencode_stand_in();
        let stand_in = folder.join(name);
        if !stand_in.is_file() {
            // Write beside the binary, then rename, so a parallel test never sees a partial file.
            let tmp = folder.join(format!("{name}.tmp{}", std::process::id()));
            write_executable_in_checkout(&tmp, contents, 0o755);
            std::fs::rename(&tmp, &stand_in).unwrap();
        }
    });
    folder
}

/// Write an executable script anywhere, including a trusted tool name inside a checkout.
pub fn write_executable_in_checkout(path: &std::path::Path, contents: &str, mode: u32) {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::process::Stdio;

        // A concurrent spawn can inherit a writer until exec and cause ETXTBSY on Linux.
        // Keep the executable's write fd in a child and wait for it to close before use.
        let mut child = Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod \"$2\" \"$1\"", "sh"])
            .arg(path)
            .arg(format!("{mode:o}"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(contents.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        std::fs::write(path, contents).unwrap();
    }
}

/// The binary under test.
pub const BIN: &str = env!("CARGO_BIN_EXE_adlc-next");

/// A settings file that holds pull requests, shared by all test processes. Existing
/// scenarios stop at certification. Full lifecycle tests opt in to their own settings and
/// switchable pull-request host through Serve.
pub fn held_settings() -> &'static std::path::Path {
    static SETTINGS: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    SETTINGS.get_or_init(|| {
        // scratch: allow; a static never drops, so all test processes share one small folder.
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("held-settings");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        // Notifications are on by default; in-process engines read this file, so it turns them off.
        let text = r#"{"pullRequest":{"hold":true},"notify":{"waiting":false}}"#;
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
            // Write a private file, then rename it, so a reader never sees a partial file.
            let staged = dir.join(format!("settings-{}.json", std::process::id()));
            std::fs::write(&staged, text).unwrap();
            if std::fs::rename(&staged, &path).is_err() {
                // Another process may hold the file open; it wrote the same text.
                let _ = std::fs::remove_file(&staged);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            }
        }
        path
    })
}

/// A binary call with provider settings removed and repository registration
/// disabled before explicit test overrides. It reads [`held_settings`].
pub fn command() -> Command {
    let mut command = adlc_conformance::core::isolated_command(BIN);
    command.env("ADLC_NEXT_SETTINGS", held_settings());
    command
}

/// An in-process engine that reads [`held_settings`], as a binary from [`command`] does.
pub fn held_engine(cwd: PathBuf, table: adlc_core::steps::StepTable) -> adlc_core::engine::Engine {
    adlc_core::engine::Engine::new(cwd, table).with_settings(Some(held_settings().to_path_buf()))
}

pub fn handle(
    engine: &adlc_core::engine::Engine,
    request: &serde_json::Value,
) -> serde_json::Value {
    engine.handle(request)
}

pub fn serve(engine: &adlc_core::engine::Engine, request: &serde_json::Value) -> serde_json::Value {
    let mut output = Vec::new();
    {
        adlc_core::serve::serve(
            engine,
            std::io::Cursor::new(format!("{request}\n")),
            &mut output,
        )
    }
    .unwrap();
    serde_json::from_slice(&output).unwrap()
}

/// Runs a fixture git command in `dir` through [`adlc_conformance::test_env::git`] and returns its
/// output without the white space at its ends. Panics with the error output of git when git fails.
pub fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = adlc_conformance::test_env::git()
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A new git repository with no commit, in a folder unique to this call.
/// The folder is removed when the returned guard drops.
pub fn scratch_repo(label: &str) -> adlc_conformance::fixture::Scratch {
    let dir = adlc_conformance::target_scratch!(label);
    init_repo(&dir);
    dir
}

pub use adlc_conformance::test_env::init_repo;

/// The same file-existence check without requiring POSIX tools on Windows.
pub fn file_check(path: &str) -> String {
    if cfg!(windows) {
        format!("git diff --no-index --quiet -- {path} {path}")
    } else {
        format!("test -f {path}")
    }
}
pub mod review_harness;
pub mod scenario;

/// A tool folder for `PATH` with `git`, `curl` and a fake `gh` that returns one synthetic issue,
/// `example/project#123`. Only these tools are on that `PATH`, so a failed lookup cannot run a
/// real `gh`.
#[cfg(unix)]
pub struct IssueTools {
    pub dir: adlc_conformance::fixture::Scratch,
    hold: Option<std::path::PathBuf>,
}

#[cfg(unix)]
impl IssueTools {
    pub fn new() -> Self {
        Self::build(false)
    }

    /// The fake `gh` waits until [`IssueTools::release`], for at most 30 s. It first writes
    /// the file that [`IssueTools::wait_until_held`] waits for. A test uses it to hold a `start`
    /// while it holds the branch start lock.
    pub fn holding() -> Self {
        Self::build(true)
    }

    fn build(hold: bool) -> Self {
        use std::os::unix::fs::{PermissionsExt, symlink};
        use std::path::PathBuf;

        let dir = tool_dir("issue-tools");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A holding `gh` also needs `sleep`, because `PATH` holds only these tools.
        let names: &[&str] = if hold {
            &["git", "curl", "sleep"]
        } else {
            &["git", "curl"]
        };
        for name in names {
            let path = std::iter::once(PathBuf::from("/usr/bin").join(name))
                .chain(
                    std::env::split_paths(&std::env::var_os("PATH").unwrap())
                        .map(|dir| dir.join(name)),
                )
                .find(|path| path.is_file())
                .unwrap();
            symlink(path.canonicalize().unwrap(), dir.join(name)).unwrap();
        }
        let hold = hold.then(|| dir.join("hold"));
        let wait = hold.as_ref().map_or_else(String::new, |hold| {
            let hold = hold.display();
            format!(
                ": > '{hold}.reached'\ni=0\nwhile [ ! -f '{hold}.released' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done\n"
            )
        });
        write_executable(
            &dir.join("gh"),
            &format!(
                "#!/bin/sh\nif [ \"$1\" != api ]; then exit 1; fi\n{wait}case \"$2\" in\n*/comments*) printf '%s\\n' '[]' ;;\n*) printf '%s\\n' '{{\"number\":123,\"title\":\"Synthetic issue\",\"html_url\":\"https://github.com/example/project/issues/123\",\"body\":\"A note\"}}' ;;\nesac\n"
            ),
            0o755,
        );
        Self { dir, hold }
    }

    /// The `PATH` value that holds only these tools.
    pub fn path(&self) -> &std::path::Path {
        &self.dir
    }

    /// Wait until the fake `gh` holds, for at most 60 s.
    pub fn wait_until_held(&self) {
        let reached = self.hold.as_ref().unwrap().with_extension("reached");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !reached.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "the fake gh was not called"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Let the fake `gh` answer.
    pub fn release(&self) {
        std::fs::write(self.hold.as_ref().unwrap().with_extension("released"), "").unwrap();
    }
}
