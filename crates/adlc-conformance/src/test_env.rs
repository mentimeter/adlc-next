//! What a test needs from the computer it runs on, and how it skips when that is missing.
//!
//! Some tests need `ssh-keygen`, some need file permissions that hold for the test process, and some
//! need a feature of a newer git. A cloud container can lack `ssh-keygen`, can run as root (uid 0),
//! which reads a file with mode 000, and can have an older git.
//!
//! - On a developer computer or in a container, such a test skips and prints why on stderr.
//! - In CI, a skip would hide a regression, so the test fails instead. CI sets
//!   [`REQUIRE_SSH_KEYGEN`], [`REQUIRE_PERMISSIONS`] and [`REQUIRE_GIT_FEATURES`] to `1`. The `CI` variable that hosted CI
//!   services set has the same effect.
//! - A test that needs another program, or a user that file permissions bind, skips with [`skip`] or
//!   [`skip_without_program`], never with its own `return`. [`skip`] fails when `CI` is set.

use std::io::ErrorKind;
use std::process::{Command, Output};

/// Set to `1` to make a missing `ssh-keygen` a test failure, not a skip.
pub const REQUIRE_SSH_KEYGEN: &str = "ADLC_TEST_REQUIRE_SSH_KEYGEN";

/// Set to `1` to make a test process that ignores file permissions (root) a test failure, not a skip.
pub const REQUIRE_PERMISSIONS: &str = "ADLC_TEST_REQUIRE_PERMISSIONS";

/// Set to `1` to make a git without a feature that a test needs a test failure, not a skip.
pub const REQUIRE_GIT_FEATURES: &str = "ADLC_TEST_REQUIRE_GIT_FEATURES";

/// The words that every skip for a missing `ssh-keygen` prints, so a parent test can find them in a
/// child's stderr.
pub const SSH_KEYGEN_SKIPPED: &str = "ssh-keygen is not installed";

/// The exit code of a child test process that skipped. A test that runs one test in a child process
/// reads it with [`child_skipped`].
pub const SKIPPED_EXIT_CODE: i32 = 77;

/// End this child test process as skipped, after a skip function printed why.
///
/// Call it only in a child process that runs exactly one test, such as an isolated signing test. A
/// fixture deep in the setup cannot return from the test, so it ends the process instead.
pub fn end_skipped_child() -> ! {
    std::process::exit(SKIPPED_EXIT_CODE)
}

/// Whether a child test process ended with [`end_skipped_child`] after it printed why it skipped.
pub fn child_skipped(output: &Output) -> bool {
    output.status.code() == Some(SKIPPED_EXIT_CODE)
        && String::from_utf8_lossy(&output.stderr).contains("Skipping ")
}

/// Keeps the global and system git config of the computer out of `command` and the git processes it
/// starts. A test repository then reads only its own config, so a global signing setup cannot sign
/// a test commit with another key.
///
/// A `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM` or `GIT_CONFIG_NOSYSTEM` that the test process already
/// has stays: a parent test sets it on purpose for its child. A test that needs another config sets
/// the variable on `command` after this call.
pub fn isolate_git_config(command: &mut Command) -> &mut Command {
    if std::env::var_os("GIT_CONFIG_GLOBAL").is_none() {
        let name = format!("adlc-absent-git-config-{}", std::process::id());
        // scratch: allow: this file is never created, so git reads no global config.
        command.env("GIT_CONFIG_GLOBAL", std::env::temp_dir().join(name));
    }
    if std::env::var_os("GIT_CONFIG_SYSTEM").is_none()
        && std::env::var_os("GIT_CONFIG_NOSYSTEM").is_none()
    {
        command.env("GIT_CONFIG_NOSYSTEM", "1");
    }
    command
}

/// A `git` command for a test fixture, with [`isolate_git_config`] applied.
pub fn git() -> Command {
    let mut command = Command::new("git");
    isolate_git_config(&mut command);
    command
}

/// Whether `variable` is `1`, or the `CI` variable is set.
fn required(variable: &str) -> bool {
    std::env::var_os(variable).is_some_and(|value| value == "1") || std::env::var_os("CI").is_some()
}

/// Set to `1` to make every [`skip`] a test failure, not a skip. The `CI` variable has the same effect.
pub const REQUIRE_ALL: &str = "ADLC_TEST_REQUIRE_ALL";

/// Skips `test`, or a check in it, because this computer lacks `need`, such as a program or a user
/// that file permissions bind. `fix` tells the reader how to get it.
///
/// Prints why on stderr, so the caller then returns. Panics instead when `CI` or [`REQUIRE_ALL`] is
/// set: in CI, a skip would lose the test's coverage without notice.
pub fn skip(test: &str, need: &str, fix: &str) {
    assert!(
        !required(REQUIRE_ALL),
        "{test} needs {need}, and this CI run requires it ({REQUIRE_ALL}=1 or CI is set). {fix}"
    );
    eprintln!(
        "Skipping {test}: it needs {need}. {fix} Set {REQUIRE_ALL}=1 to make this a failure."
    );
}

/// Whether `program` starts on this computer. A program that starts and then fails counts.
pub fn has_program(program: impl AsRef<std::ffi::OsStr>, probe: &[&str]) -> bool {
    match Command::new(program).args(probe).output() {
        Ok(_) => true,
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// Whether a test that needs `program` must skip. Returns `true` after [`skip`] printed why.
pub fn skip_without_program(test: &str, program: &str, probe: &[&str], fix: &str) -> bool {
    if has_program(program, probe) {
        return false;
    }
    skip(test, &format!("the program `{program}`"), fix);
    true
}

/// Whether `ssh-keygen` can run on this computer.
pub fn has_ssh_keygen() -> bool {
    match Command::new("ssh-keygen").arg("-?").output() {
        Ok(_) => true,
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// Whether a test that needs `ssh-keygen` must skip. `test` names the test or the group of tests.
///
/// Returns `true` and prints why when `ssh-keygen` is missing. Panics instead when CI requires it.
pub fn skip_without_ssh_keygen(test: &str) -> bool {
    if has_ssh_keygen() {
        return false;
    }
    assert!(
        !required(REQUIRE_SSH_KEYGEN),
        "{test} needs ssh-keygen, and this CI run requires it ({REQUIRE_SSH_KEYGEN}=1 or CI is set). Install OpenSSH's ssh-keygen on the runner."
    );
    eprintln!(
        "Skipping {test}: {SSH_KEYGEN_SKIPPED}. Install OpenSSH's ssh-keygen to run it; set {REQUIRE_SSH_KEYGEN}=1 to make this a failure."
    );
    true
}

/// Run `command`, an `ssh-keygen` command. `None` means that `ssh-keygen` is missing and the test
/// must skip; [`skip_without_ssh_keygen`] has printed why. Any other start error panics.
pub fn ssh_keygen(test: &str, command: &mut Command) -> Option<Output> {
    match command.output() {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            assert!(
                skip_without_ssh_keygen(test),
                "ssh-keygen was not found: {error}"
            );
            None
        }
        result => Some(result.unwrap_or_else(|error| panic!("Cannot run ssh-keygen: {error}"))),
    }
}

/// Whether this process can read a file that has mode 000. True for root (uid 0) on Unix.
#[cfg(unix)]
pub fn ignores_file_permissions() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::fixture::Scratch::temp("permission-probe");
    let file = dir.join("probe");
    std::fs::write(&file, "probe")
        .expect("Cannot write the permission probe in the temporary folder.");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000))
        .expect("Cannot change the mode of the permission probe.");
    let readable = std::fs::read(&file).is_ok();
    // Give the owner access again, so the scratch folder can be removed.
    let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
    readable
}

/// Whether this process can read a file that has mode 000. Windows has no mode bits.
#[cfg(not(unix))]
pub fn ignores_file_permissions() -> bool {
    false
}

/// Whether a test that removes file permissions must skip. `test` names the test.
///
/// Returns `true` and prints why when the process ignores file permissions, as root (uid 0) does.
/// Panics instead when CI requires the permission tests to run.
pub fn skip_when_permissions_are_ignored(test: &str) -> bool {
    if !ignores_file_permissions() {
        return false;
    }
    assert!(
        !required(REQUIRE_PERMISSIONS),
        "{test} needs file permissions that hold, and this CI run requires them ({REQUIRE_PERMISSIONS}=1 or CI is set). Run the tests as a user that is not root."
    );
    eprintln!(
        "Skipping {test}: this process runs as root (uid 0) or otherwise ignores file permissions, so a file with mode 000 stays readable. Run the tests as a user that is not root."
    );
    true
}

/// Skips a check in `test` because the installed git cannot `feature`. The caller found that out
/// with a probe. Prints why, with the git version. Panics instead when CI requires git features.
pub fn skip_for_missing_git_feature(test: &str, feature: &str) {
    let version = Command::new("git")
        .arg("--version")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_else(|error| format!("git (--version failed: {error})"));
    assert!(
        !required(REQUIRE_GIT_FEATURES),
        "{test} needs a git that can {feature}, and this CI run requires it ({REQUIRE_GIT_FEATURES}=1 or CI is set). {version} cannot. Install a newer git on the runner."
    );
    eprintln!(
        "Skipping a check in {test}: {version} cannot {feature}. Install a newer git to run it; set {REQUIRE_GIT_FEATURES}=1 to make this a failure."
    );
}

/// Prints the skip lines in a child test process's stderr, so a parent test that runs one test in a
/// child shows why the child skipped a check.
pub fn relay_skips(child_stderr: &[u8]) {
    for line in String::from_utf8_lossy(child_stderr).lines() {
        if line.starts_with("Skipping ") {
            eprintln!("{line}");
        }
    }
}
