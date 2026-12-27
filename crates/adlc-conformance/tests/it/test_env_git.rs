//! `test_env::git` keeps the computer's git setup out of test fixtures.
//!
//! Each test runs its body in a child test process with a hostile git environment, because a test
//! cannot change the environment of its own process safely.

use adlc_conformance::target_scratch;
use adlc_conformance::test_env::{
    FIXTURE_GIT_EMAIL, FIXTURE_GIT_NAME, GIT_CONFIG_FROM_PARENT, git, git_in, git_in_with_input,
    init_repo,
};
use std::path::Path;
use std::process::{Command, Output};

const CHILD: &str = "ADLC_TEST_ENV_GIT_CHILD";

/// Writes a global git config that breaks fixture commits: a hooks path with a failing hook,
/// signing on, and an identity only from config.
fn hostile_config(dir: &Path) -> std::path::PathBuf {
    let hooks = dir.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for hook in ["pre-commit", "commit-msg", "post-checkout"] {
        let path = hooks.join(hook);
        std::fs::write(&path, "#!/bin/sh\necho hostile hook ran >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let config = dir.join("hostile.gitconfig");
    std::fs::write(
        &config,
        format!(
            "[core]\n\thooksPath = {}\n[commit]\n\tgpgsign = true\n[user]\n\tuseConfigOnly = true\n\tname = Hostile\n\temail = hostile@example.invalid\n",
            hooks.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();
    config
}

/// Runs the test `name` again in a child process with `env` set. Returns `false` in the child.
fn in_child(name: &str, env: &[(&str, &std::ffi::OsStr)]) -> bool {
    if std::env::var_os(CHILD).is_some_and(|value| value == name) {
        return false;
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .env_remove(GIT_CONFIG_FROM_PARENT);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    true
}

fn run(dir: &Path, args: &[&str]) -> Output {
    let output = git().current_dir(dir).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn text(output: Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn a_fixture_commit_ignores_a_hostile_global_config_and_git_variables() {
    let scratch = target_scratch!("test-env-hostile");
    let config = hostile_config(&scratch.path);
    let bogus = scratch.path.join("not-a-repository");
    let trace = scratch.path.join("trace.jsonl");
    if in_child(
        "test_env_git::a_fixture_commit_ignores_a_hostile_global_config_and_git_variables",
        &[
            ("GIT_CONFIG_GLOBAL", config.as_os_str()),
            ("GIT_DIR", bogus.as_os_str()),
            ("GIT_WORK_TREE", bogus.as_os_str()),
            ("GIT_AUTHOR_NAME", "Inherited".as_ref()),
            ("GIT_CONFIG_COUNT", "1".as_ref()),
            ("GIT_CONFIG_KEY_0", "commit.gpgsign".as_ref()),
            ("GIT_CONFIG_VALUE_0", "true".as_ref()),
            ("GIT_TRACE2_EVENT", trace.as_os_str()),
        ],
    ) {
        return;
    }
    let repo = target_scratch!("test-env-hostile-repo");
    run(&repo.path, &["init", "-q"]);
    std::fs::write(repo.path.join("file"), "content\n").unwrap();
    run(&repo.path, &["add", "file"]);
    run(&repo.path, &["commit", "-q", "-m", "fixture"]);
    let author = text(run(
        &repo.path,
        &["log", "-1", "--format=%an <%ae>|%cn <%ce>"],
    ));
    let fixture = format!("{FIXTURE_GIT_NAME} <{FIXTURE_GIT_EMAIL}>");
    assert_eq!(author, format!("{fixture}|{fixture}"));
    let hooks = git()
        .current_dir(&repo.path)
        .args(["config", "core.hooksPath"])
        .output()
        .unwrap();
    assert!(!hooks.status.success(), "the hostile hooks path leaked");
    // A trace variable only records what git does, so a parent can count its child's git commands.
    let trace = std::env::var_os("GIT_TRACE2_EVENT").expect("the parent sets a trace file");
    let traced = std::fs::read_to_string(trace).unwrap_or_default();
    assert!(
        traced.contains("\"commit\""),
        "the fixture commit was not traced"
    );
}

#[test]
fn a_fixture_ignores_the_global_ignore_and_attributes_of_the_computer() {
    let scratch = target_scratch!("test-env-hostile-xdg");
    let xdg = scratch.path.join("xdg");
    std::fs::create_dir_all(xdg.join("git")).unwrap();
    std::fs::write(xdg.join("git/ignore"), "*\n").unwrap();
    std::fs::write(xdg.join("git/attributes"), "* text eol=crlf\n").unwrap();
    if in_child(
        "test_env_git::a_fixture_ignores_the_global_ignore_and_attributes_of_the_computer",
        &[("XDG_CONFIG_HOME", xdg.as_os_str())],
    ) {
        return;
    }
    let repo = target_scratch!("test-env-hostile-xdg-repo");
    init_repo(&repo.path);
    std::fs::write(repo.path.join("file"), "content\n").unwrap();
    run(&repo.path, &["add", "file"]);
    run(&repo.path, &["commit", "-q", "-m", "fixture"]);
    assert_eq!(
        text(run(&repo.path, &["ls-files"])),
        "file",
        "the global ignore hid the file"
    );
    std::fs::remove_file(repo.path.join("file")).unwrap();
    run(&repo.path, &["checkout", "--", "file"]);
    assert_eq!(
        std::fs::read(repo.path.join("file")).unwrap(),
        b"content\n",
        "the global attributes changed the line endings"
    );
}

#[test]
fn a_repository_identity_wins_over_the_fixture_identity() {
    let repo = target_scratch!("test-env-local-identity");
    run(&repo.path, &["init", "-q"]);
    run(&repo.path, &["config", "user.name", "Local"]);
    run(
        &repo.path,
        &["config", "user.email", "local@example.invalid"],
    );
    run(
        &repo.path,
        &["commit", "-q", "--allow-empty", "-m", "fixture"],
    );
    let author = text(run(&repo.path, &["log", "-1", "--format=%an <%ae>"]));
    assert_eq!(author, "Local <local@example.invalid>");
}

/// The git processes that started, as the `GIT_TRACE2_EVENT` file at `trace` shows.
fn git_starts(trace: &Path) -> usize {
    std::fs::read_to_string(trace)
        .unwrap_or_default()
        .lines()
        .filter(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["event"] == "start")
        .count()
}

#[test]
fn init_repo_makes_a_repository_that_commits_with_its_own_settings() {
    let scratch = target_scratch!("test-env-init-repo");
    let trace = scratch.path.join("trace.jsonl");
    if in_child(
        "test_env_git::init_repo_makes_a_repository_that_commits_with_its_own_settings",
        &[("GIT_TRACE2_EVENT", trace.as_os_str())],
    ) {
        return;
    }
    let trace = std::path::PathBuf::from(
        std::env::var_os("GIT_TRACE2_EVENT").expect("the parent sets a trace file"),
    );
    // (row, a repository is already there, the git starts of init_repo when it is known)
    for (row, existing, starts) in [
        ("a new folder", false, Some(1)),
        ("an existing repository", true, None),
    ] {
        let repo = target_scratch!("test-env-init-repo-row");
        if existing {
            // A clone or an earlier init_repo: init_repo replaces a value that is already there.
            run(&repo, &["init", "--quiet", "--initial-branch=master"]);
            run(&repo, &["config", "user.name", "Earlier"]);
        }
        std::fs::write(&trace, "").unwrap();
        init_repo(&repo);
        if let Some(starts) = starts {
            assert_eq!(git_starts(&trace), starts, "{row}: git starts of init_repo");
        }
        assert_eq!(
            text(run(&repo, &["symbolic-ref", "--short", "HEAD"])),
            "master",
            "{row}"
        );
        for (key, value) in [
            ("user.name", "Fixture"),
            ("user.email", "fixture@example.test"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
        ] {
            assert_eq!(
                text(run(&repo, &["config", "--local", "--get-all", key])),
                value,
                "{row}: {key} has exactly this one value"
            );
        }
        let head = git()
            .current_dir(&repo)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .output()
            .unwrap();
        assert!(!head.status.success(), "{row}: the repository has a commit");
        run(&repo, &["commit", "--quiet", "--allow-empty", "-m", "Base"]);
        assert_eq!(
            text(run(&repo, &["log", "-1", "--format=%an <%ae>"])),
            "Fixture <fixture@example.test>",
            "{row}"
        );
    }
}

#[test]
fn git_in_returns_the_output_and_names_a_failed_command_and_its_folder() {
    let repo = target_scratch!("test-env-git-in");
    init_repo(&repo);
    assert_eq!(
        git_in(&repo, &["symbolic-ref", "--short", "HEAD"]).unwrap(),
        "master\n"
    );
    let error = git_in(&repo, &["rev-parse", "--verify", "no-such-ref"]).unwrap_err();
    assert!(error.contains("rev-parse"), "{error}");
    assert!(error.contains(&repo.display().to_string()), "{error}");
    assert!(error.contains("no-such-ref"), "{error}");
}

#[test]
fn git_in_with_input_hands_git_its_standard_input() {
    let repo = target_scratch!("test-env-git-in-input");
    init_repo(&repo);
    let blob = git_in_with_input(&repo, &["hash-object", "-w", "--stdin"], "fixture\n").unwrap();
    assert_eq!(
        git_in(&repo, &["cat-file", "blob", blob.trim()]).unwrap(),
        "fixture\n"
    );
    // An input larger than a pipe buffer does not stall git.
    let large = "x".repeat(1 << 20);
    let blob = git_in_with_input(&repo, &["hash-object", "--stdin"], &large).unwrap();
    assert_eq!(blob.trim().len(), 40);
}

#[test]
fn a_child_keeps_the_git_config_that_its_parent_hands_it() {
    let scratch = target_scratch!("test-env-handed");
    let config = scratch.path.join("handed.gitconfig");
    std::fs::write(&config, "[adlc]\n\thanded = yes\n").unwrap();
    let name = "test_env_git::a_child_keeps_the_git_config_that_its_parent_hands_it";
    if std::env::var_os(CHILD).is_none_or(|value| value != name) {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, name)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env(GIT_CONFIG_FROM_PARENT, "1");
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let handed = git()
        .args(["config", "--global", "adlc.handed"])
        .output()
        .unwrap();
    assert_eq!(text(handed), "yes");
}

#[test]
fn a_global_config_write_fails_and_leaves_the_fixture_identity_as_it_is() {
    let repo = target_scratch!("test-env-global-write");
    run(&repo.path, &["init", "-q"]);
    let write = git()
        .current_dir(&repo.path)
        .args(["config", "--global", "user.name", "Written"])
        .output()
        .unwrap();
    assert!(!write.status.success(), "a global config write must fail");
    run(
        &repo.path,
        &["commit", "-q", "--allow-empty", "-m", "fixture"],
    );
    let author = text(run(&repo.path, &["log", "-1", "--format=%an"]));
    assert_eq!(author, FIXTURE_GIT_NAME);
}

/// Fixture origins name synthetic repositories on github.com. Git in a test child sends such a
/// call to a loopback proxy that refuses it at once, so a slow network cannot stall a core reply.
#[test]
fn git_in_a_test_child_never_reaches_github() {
    let scratch = target_scratch!("test-env-offline-github");
    for (label, mut command) in [
        ("isolated", adlc_conformance::core::isolated_command("git")),
        ("clean", adlc_conformance::core::clean_command("git")),
    ] {
        let output = command
            .current_dir(&scratch.path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["ls-remote", "https://github.com/example/project.git"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{label}: {stderr}");
        assert!(
            stderr.contains("127.0.0.1"),
            "{label}: git did not go through the loopback proxy: {stderr}"
        );
    }
}

/// The nextest setup script `scripts/test-git-env.sh` gives every test process a git environment that
/// reads no global or system config, ignore or attributes file. Product code that a test calls in its
/// own process runs git with that environment, so the test helpers cannot isolate it.
#[test]
fn the_test_process_reads_no_global_git_config_ignore_or_attributes() {
    // Plain `cargo test` runs no setup script, so there is nothing to check. This skip does not fail
    // when CI is set, as `test_env::skip` does: the test commands in .adlc/config.json run plain
    // `cargo test`, also in a CI environment. Every nextest run checks. The CI test shards also set
    // ADLC_TEST_REQUIRE_GIT_ISOLATION=1, so the check runs there even if nextest stops setting NEXTEST.
    let required =
        std::env::var_os("ADLC_TEST_REQUIRE_GIT_ISOLATION").is_some_and(|value| value == "1");
    if std::env::var_os("NEXTEST").is_none() && !required {
        eprintln!(
            "Skipping the_test_process_reads_no_global_git_config_ignore_or_attributes: plain cargo test runs no nextest setup script. Run the tests with cargo nextest run to check it."
        );
        return;
    }
    let variable = |name: &str| {
        std::env::var_os(name).unwrap_or_else(|| {
            panic!("{name} is not set in the test process. Check the git-isolation setup script in .config/nextest.toml.")
        })
    };
    assert_eq!(
        variable("GIT_CONFIG_NOSYSTEM"),
        "1",
        "the test process reads the system git config"
    );
    let global = std::path::PathBuf::from(variable("GIT_CONFIG_GLOBAL"));
    let config_home = std::path::PathBuf::from(variable("XDG_CONFIG_HOME"));
    for path in [
        global.clone(),
        config_home.join("git/ignore"),
        config_home.join("git/attributes"),
    ] {
        assert!(
            !path.exists(),
            "{} exists, so git in the test process reads it. Check scripts/test-git-env.sh.",
            path.display()
        );
    }
    assert!(
        global.parent().is_some_and(|folder| !folder.exists()),
        "the folder of GIT_CONFIG_GLOBAL ({}) exists, so a `git config --global` write leaves a file for a later test",
        global.display()
    );
}

/// The nextest setup script gives every test process a program that replaces the desktop notification.
/// A child under either helper must see it: a core that the child starts has no other notifier, and on
/// macOS it would show a real notification.
#[test]
fn a_test_child_gets_the_notifier_program_of_the_test_process() {
    // Plain `cargo test` runs no setup script, so the test process has no notifier to hand on.
    // Every nextest run checks, as in the git isolation check above. The Windows setup script sets no
    // notifier, because ADLC has no desktop notification fallback there.
    let required = cfg!(unix)
        && (std::env::var_os("NEXTEST").is_some()
            || std::env::var_os("ADLC_TEST_REQUIRE_GIT_ISOLATION")
                .is_some_and(|value| value == "1"));
    let Some(notifier) = std::env::var_os("ADLC_NEXT_NOTIFIER") else {
        assert!(
            !required,
            "ADLC_NEXT_NOTIFIER is not set in the test process. Check scripts/test-git-env.sh."
        );
        eprintln!(
            "Skipping a_test_child_gets_the_notifier_program_of_the_test_process: this test process has no notifier."
        );
        return;
    };
    let notifier = notifier.to_string_lossy().into_owned();
    #[cfg(unix)]
    let (program, args) = ("sh", ["-c", "printf %s \"$ADLC_NEXT_NOTIFIER\""]);
    #[cfg(windows)]
    let (program, args) = ("cmd", ["/C", "<nul set /p =%ADLC_NEXT_NOTIFIER%"]);
    for (label, clean) in [("isolated", false), ("clean", true)] {
        let mut command = if clean {
            adlc_conformance::core::clean_command(program)
        } else {
            adlc_conformance::core::isolated_command(program)
        };
        command.args(args);
        let output = command.output().unwrap();
        assert_eq!(
            text(output),
            notifier,
            "{label}: the child does not see the notifier of the test process"
        );
    }
}
