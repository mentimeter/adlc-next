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

/// Waits up to 5 s for the file lock at `path` to become free, and leaves it unlocked.
/// Panics when the lock stays held for the whole wait.
///
/// A child process that another test thread forks holds a copy of an open file until it runs
/// its program. On Unix that copy keeps a released `flock` lock for that moment, so a test
/// that drops a lock and checks it at once can see it still held under load.
pub fn wait_until_lock_free(path: &std::path::Path) {
    let deadline = adlc_base::clock::now() + std::time::Duration::from_secs(5);
    loop {
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return,
            Err(error) => panic!("cannot open {}: {error}", path.display()),
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                return;
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(error)) => {
                panic!("cannot lock {}: {error}", path.display())
            }
        }
        assert!(
            adlc_base::clock::now() < deadline,
            "the lock at {} must be free",
            path.display()
        );
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        let pause =
            adlc_base::clock::poll_slice(std::time::Duration::from_millis(10).min(remaining));
        std::thread::sleep(pause);
    }
}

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

/// Whether a child test process ran exactly one test and that test passed.
///
/// A child started with `--exact <name>` runs no test when no full test name matches, and still
/// exits with success. In a test binary with modules, the full name is `<module>::<test>`.
pub fn ran_one_test(output: &Output) -> bool {
    let stdout = String::from_utf8_lossy(&output.stdout);
    output.status.success() && stdout.contains("running 1 test") && stdout.contains(" 1 passed;")
}

/// Fails unless a child test process ran exactly one test and that test passed. See [`ran_one_test`].
pub fn assert_ran_one_test(output: &Output) {
    assert!(
        ran_one_test(output),
        "the child test process failed or ran no test. Check that its `--exact` name is the full \
         `<module>::<test>` name.\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Set to `1` on a child test process, together with its `GIT_CONFIG_GLOBAL`, by a parent test that
/// hands the child a chosen git config. The child then keeps the `GIT_CONFIG_GLOBAL`,
/// `GIT_CONFIG_SYSTEM` and `GIT_CONFIG_NOSYSTEM` it was started with. Without it,
/// [`isolate_git_config`] replaces them, so a global config of the computer, also one named by
/// `GIT_CONFIG_GLOBAL`, never reaches a test.
pub const GIT_CONFIG_FROM_PARENT: &str = "ADLC_TEST_GIT_CONFIG_FROM_PARENT";

/// The author and committer name that [`git`] gives a fixture commit when the repository names none.
pub const FIXTURE_GIT_NAME: &str = "adlc fixture";

/// The author and committer email that [`git`] gives a fixture commit when the repository names none.
pub const FIXTURE_GIT_EMAIL: &str = "fixture@example.invalid";

/// The git config variables that a parent test can hand its child with [`GIT_CONFIG_FROM_PARENT`].
const CONFIG_LOCATIONS: [&str; 3] = [
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
];

/// Whether a parent test chose the git config of this test process.
fn config_from_parent() -> bool {
    std::env::var_os(GIT_CONFIG_FROM_PARENT).is_some_and(|value| value == "1")
}

/// Keeps the git setup of the computer and of the parent process out of `command` and the git
/// processes it starts. A test repository then reads only its own config, so a global hooks path,
/// signing setup or identity rule cannot change a test.
///
/// - Every inherited `GIT_*` variable is dropped, such as a `GIT_DIR` from a git hook that runs the
///   tests, or a `GIT_CONFIG_COUNT` that adds config. A `GIT_TRACE*` variable stays: it only records
///   what git does, and a parent test sets it to count the git commands of its child.
/// - `GIT_CONFIG_GLOBAL` names a file in a folder that does not exist, and `GIT_CONFIG_NOSYSTEM` is `1`.
/// - `XDG_CONFIG_HOME` names that same folder. Git reads its default global ignore and attributes files,
///   `git/ignore` and `git/attributes`, from there (or from `~/.config` without it), also when it reads
///   no global config. So a global ignore of the computer cannot hide a fixture file, and a global `eol`
///   attribute cannot change its line endings.
/// - A parent test that sets [`GIT_CONFIG_FROM_PARENT`] keeps its chosen config locations, and its
///   `XDG_CONFIG_HOME` when it sets one.
///
/// A test that needs another config or another `GIT_*` variable sets it on `command` after this call.
pub fn isolate_git_config(command: &mut Command) -> &mut Command {
    let from_parent = config_from_parent();
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        let kept = name.starts_with("GIT_TRACE")
            || (from_parent && CONFIG_LOCATIONS.contains(&name.as_ref()));
        if name.starts_with("GIT_") && !kept {
            command.env_remove(&key);
        }
    }
    let folder = format!("adlc-absent-git-config-{}", std::process::id());
    // A folder that is never created: git reads no global config, ignore or attributes file from it,
    // and a `git config --global` write fails instead of leaving a file for a later process.
    // scratch: allow: this folder is never created.
    let absent = std::env::temp_dir().join(folder);
    if !from_parent || std::env::var_os("GIT_CONFIG_GLOBAL").is_none() {
        command.env("GIT_CONFIG_GLOBAL", absent.join("gitconfig"));
    }
    if !from_parent || std::env::var_os("XDG_CONFIG_HOME").is_none() {
        command.env("XDG_CONFIG_HOME", &absent);
    }
    if !from_parent
        || (std::env::var_os("GIT_CONFIG_SYSTEM").is_none()
            && std::env::var_os("GIT_CONFIG_NOSYSTEM").is_none())
    {
        command.env("GIT_CONFIG_NOSYSTEM", "1");
    }
    command
}

/// A `git` command for a test fixture, with [`isolate_git_config`] applied.
///
/// It also gives git a fallback identity, [`FIXTURE_GIT_NAME`] and [`FIXTURE_GIT_EMAIL`], so a fixture
/// commit works on a computer that has none. The identity is the system config, the lowest level, so a
/// `user.name` or `user.email` in the global or repository config still wins. A parent test that hands
/// its child a chosen config with [`GIT_CONFIG_FROM_PARENT`] keeps that config, without the fallback
/// identity.
pub fn git() -> Command {
    let mut command = Command::new("git");
    isolate_git_config(&mut command);
    if !config_from_parent() {
        command
            .env_remove("GIT_CONFIG_NOSYSTEM")
            .env("GIT_CONFIG_SYSTEM", fixture_identity_config());
    }
    command
}

/// Runs a fixture git command in `dir` through [`git`] and returns its standard output.
///
/// A test builds its fixture repository with this function, or with [`git_in_with_input`] when git
/// reads standard input. The error names the command, the folder and the error output of git.
pub fn git_in(dir: &std::path::Path, args: &[&str]) -> Result<String, String> {
    run_git(dir, args, None)
}

/// Runs a fixture git command in `dir` through [`git`] with `input` on its standard input, and
/// returns its standard output. Use it for a command such as `hash-object --stdin` or `mktree`.
pub fn git_in_with_input(
    dir: &std::path::Path,
    args: &[&str],
    input: &str,
) -> Result<String, String> {
    run_git(dir, args, Some(input))
}

fn run_git(dir: &std::path::Path, args: &[&str], input: Option<&str>) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;

    let cannot_run = |error: std::io::Error| {
        format!("cannot run git {args:?}: {error}. Install git and put it on PATH.")
    };
    let mut child = git()
        .args(args)
        .current_dir(dir)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(cannot_run)?;
    // Write the input on another thread, so a large input cannot fill both pipes and stall git.
    let writer = input.map(|input| {
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let input = input.to_owned();
        std::thread::spawn(move || stdin.write_all(input.as_bytes()))
    });
    let output = child.wait_with_output().map_err(cannot_run)?;
    if let Some(writer) = writer {
        writer
            .join()
            .expect("the stdin writer does not panic")
            .map_err(cannot_run)?;
    }
    if !output.status.success() {
        return Err(format!(
            "git {args:?} failed in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The settings that [`init_repo`] writes into the repository config, as `(section, key, value)`.
const REPO_SETTINGS: [(&str, &str, &str); 4] = [
    ("user", "name", "Fixture"),
    ("user", "email", "fixture@example.test"),
    ("commit", "gpgsign", "false"),
    ("core", "autocrlf", "false"),
];

/// Makes `dir`, an existing folder, a git repository with no commit in it.
///
/// The branch is `master`. The repository config holds a fixture identity, and turns commit signing
/// and line-ending conversion off, so a commit in it does not depend on the computer.
///
/// For a folder with no `.git` entry, it starts one git process. For a folder that already holds a
/// repository, such as a clone, it also runs one `git config` for each setting, which replaces a
/// value that is already there.
pub fn init_repo(dir: &std::path::Path) {
    let git_dir = dir.join(".git");
    let new = git_dir
        .symlink_metadata()
        .is_err_and(|error| error.kind() == ErrorKind::NotFound);
    let status = git()
        .args(["init", "--quiet", "--initial-branch=master"])
        .current_dir(dir)
        .status()
        .expect("git is needed for these tests");
    assert!(status.success(), "git init failed in {}", dir.display());
    if new {
        // Git wrote this config just now and it holds none of the settings, so adding them gives
        // the same file as one `git config` for each. Each process start is slow on Windows and
        // on a computer whose security agent inspects every new process.
        let config = git_dir.join("config");
        let mut text = std::fs::read_to_string(&config).unwrap_or_else(|error| {
            panic!(
                "Cannot read {} after git init: {error}. Check that the folder is readable.",
                config.display()
            )
        });
        for (section, key, value) in REPO_SETTINGS {
            text.push_str(&format!("[{section}]\n\t{key} = {value}\n"));
        }
        std::fs::write(&config, text).unwrap_or_else(|error| {
            panic!(
                "Cannot write {}: {error}. Check that the folder is writable.",
                config.display()
            )
        });
        return;
    }
    for (section, key, value) in REPO_SETTINGS {
        let key = format!("{section}.{key}");
        let status = git()
            .args(["config", "--local", &key, value])
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "cannot set {key} in {}", dir.display());
    }
}

/// The path of a system git config that holds only the fixture identity.
///
/// All test processes share one file in the temporary folder, so the suite leaves no file per process.
/// A process writes it through a temporary file and a rename, so another process never reads half of it.
fn fixture_identity_config() -> &'static std::path::Path {
    static CONFIG: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    CONFIG.get_or_init(|| {
        let content =
            format!("[user]\n\tname = {FIXTURE_GIT_NAME}\n\temail = {FIXTURE_GIT_EMAIL}\n");
        // scratch: allow: one shared file that every test process reuses and rewrites when it differs.
        let path = std::env::temp_dir().join("adlc-fixture-git-identity.gitconfig");
        if std::fs::read_to_string(&path).is_ok_and(|found| found == content) {
            return path;
        }
        let partial = path.with_extension(format!("gitconfig.{}", std::process::id()));
        std::fs::write(&partial, &content)
            .and_then(|()| std::fs::rename(&partial, &path))
            .unwrap_or_else(|error| {
                let _ = std::fs::remove_file(&partial);
                panic!(
                    "Cannot write the fixture git identity to {}: {error}. Make the temporary folder writable.",
                    path.display()
                )
            });
        path
    })
}

/// Set in a child test process that [`in_git_isolated_child`] started, to the name of its test.
const GIT_ISOLATED_CHILD: &str = "ADLC_TEST_GIT_ISOLATED_CHILD";

/// Runs the calling test again in a child test process with [`isolate_git_config`] applied, and
/// returns `true` in the parent once the child passed or skipped. Returns `false` in the child, which
/// runs the test body. Start the test with `if in_git_isolated_child() { return; }`.
///
/// Use it for a test whose code under test runs git in the test process, such as a library call that
/// makes a worktree or reads the hooks. That git reads the environment of the test process, so [`git`]
/// cannot keep the global git config of the computer out of it.
pub fn in_git_isolated_child() -> bool {
    let thread = std::thread::current();
    let name = thread
        .name()
        .filter(|name| *name != "main")
        .expect("in_git_isolated_child reads the test name from the test thread. Call it from the test function itself.");
    if std::env::var_os(GIT_ISOLATED_CHILD).is_some_and(|value| value == name) {
        return false;
    }
    let exe = std::env::current_exe()
        .unwrap_or_else(|error| panic!("Cannot find the test binary to rerun {name}: {error}."));
    let mut command = Command::new(exe);
    command
        .args(["--exact", name, "--nocapture", "--include-ignored"])
        .env(GIT_ISOLATED_CHILD, name);
    isolate_git_config(&mut command);
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("Cannot rerun {name} in a child test process: {error}."));
    relay_skips(&output.stderr);
    if child_skipped(&output) {
        return true;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{name} failed in its git-isolated child test process.\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

/// Global attributes files that a person can have, by name. Each one changes how git writes and reads
/// working files. `none` names no attributes file.
pub const GLOBAL_ATTRIBUTES: [(&str, &str); 3] = [
    ("none", ""),
    ("crlf", "* text eol=crlf\n"),
    ("binary", "* binary\n"),
];

/// Set in a child test process that [`in_global_attributes_children`] started, to `<test>=<name>`.
const GLOBAL_ATTRIBUTES_CHILD: &str = "ADLC_TEST_GLOBAL_ATTRIBUTES_CHILD";

/// Runs the calling test again in one child test process for each of [`GLOBAL_ATTRIBUTES`], and
/// returns `true` in the parent once every child passed. Returns `false` in a child, which runs the
/// test body. Start the test with `if in_global_attributes_children(&folder) { return; }`.
///
/// Each child gets a global git config in `folder` that names its attributes file in
/// `core.attributesFile`, with the fixture identity. [`git`] in the child keeps that config, so the
/// fixture and the code under test both read the attributes, as on the computer of such a person.
/// The test body asserts one result, so every attributes file must give the same result.
pub fn in_global_attributes_children(folder: &std::path::Path) -> bool {
    let thread = std::thread::current();
    let name = thread
        .name()
        .filter(|name| *name != "main")
        .expect("in_global_attributes_children reads the test name from the test thread. Call it from the test function itself.");
    if std::env::var(GLOBAL_ATTRIBUTES_CHILD)
        .is_ok_and(|value| value.split_once('=').is_some_and(|(test, _)| test == name))
    {
        return false;
    }
    let exe = std::env::current_exe()
        .unwrap_or_else(|error| panic!("Cannot find the test binary to rerun {name}: {error}."));
    for (label, attributes) in GLOBAL_ATTRIBUTES {
        let home = folder.join(format!("global-attributes-{label}"));
        std::fs::create_dir_all(home.join("xdg")).unwrap();
        let mut config = format!(
            "[user]\n\tname = {FIXTURE_GIT_NAME}\n\temail = {FIXTURE_GIT_EMAIL}\n[commit]\n\tgpgSign = false\n"
        );
        if !attributes.is_empty() {
            let file = home.join("attributes");
            std::fs::write(&file, attributes).unwrap();
            let file = file.to_string_lossy().replace('\\', "/");
            config.push_str(&format!("[core]\n\tattributesFile = {file}\n"));
        }
        let global = home.join("gitconfig");
        std::fs::write(&global, config).unwrap();
        let mut command = Command::new(&exe);
        command.args(["--exact", name, "--nocapture", "--include-ignored"]);
        isolate_git_config(&mut command);
        command
            .env(GLOBAL_ATTRIBUTES_CHILD, format!("{name}={label}"))
            .env(GIT_CONFIG_FROM_PARENT, "1")
            .env("GIT_CONFIG_GLOBAL", &global)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("XDG_CONFIG_HOME", home.join("xdg"));
        let output = command.output().unwrap_or_else(|error| {
            panic!("Cannot rerun {name} in a child test process: {error}.")
        });
        relay_skips(&output.stderr);
        if child_skipped(&output) {
            continue;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{name} failed with the global attributes file `{label}` ({attributes:?}).\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    true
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

/// The words that a skip prints on Windows, where the program `script` does not exist.
pub const NO_SCRIPT_ON_WINDOWS: &str = "Windows has no `script` program";

/// Whether `test`, which types into a pseudo-terminal from the program `script` (util-linux), must
/// skip. Returns `true` after it printed why.
///
/// - On Windows, `script` does not exist, so the test always skips, also in CI. It runs on Linux and
///   macOS.
/// - Elsewhere, a `script` that cannot run `script --version` is a [`skip`], which fails in CI.
pub fn skip_without_script(test: &str) -> bool {
    if cfg!(windows) {
        eprintln!(
            "Skipping {test}: {NO_SCRIPT_ON_WINDOWS}, so this test runs only on Linux and macOS."
        );
        return true;
    }
    let runs = Command::new("script")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if runs {
        return false;
    }
    skip(test, "the program `script`", "Install script (util-linux).");
    true
}

/// Whether a test that needs `program` must skip. Returns `true` after [`skip`] printed why.
pub fn skip_without_program(test: &str, program: &str, probe: &[&str], fix: &str) -> bool {
    if has_program(program, probe) {
        return false;
    }
    skip(test, &format!("the program `{program}`"), fix);
    true
}

/// The oldest Node major version that the tests which run `node` accept, as `engines` in
/// `package.json` sets it.
pub const NODE_MINIMUM_MAJOR: u64 = 24;

/// Why the Node that printed `version` (the output of `node --version`) is too old for `test`, or
/// `None` when it is new enough. A version that the check cannot read is too old, so the reason
/// names it.
pub fn node_version_problem(test: &str, version: &str) -> Option<String> {
    let version = version.trim();
    let major = version
        .strip_prefix('v')
        .unwrap_or(version)
        .split('.')
        .next()
        .and_then(|major| major.parse::<u64>().ok());
    match major {
        Some(major) if major >= NODE_MINIMUM_MAJOR => None,
        Some(_) => Some(format!(
            "{test} needs Node {NODE_MINIMUM_MAJOR} or newer, and `node` on PATH is {version}. Install Node {NODE_MINIMUM_MAJOR} or newer and put it first on PATH, then run the test again."
        )),
        None => Some(format!(
            "{test} needs Node {NODE_MINIMUM_MAJOR} or newer, and `node --version` printed {version:?}, which is not a Node version. Install Node {NODE_MINIMUM_MAJOR} or newer and put it first on PATH, then run the test again."
        )),
    }
}

/// Whether `test`, which runs `node`, must skip. Returns `true` after [`skip`] printed why when
/// `node` is not on PATH.
///
/// Panics when `node` is older than [`NODE_MINIMUM_MAJOR`], with a message that names the version
/// it needs and the version it found. An older Node fails such a test in ways that do not name the
/// version, such as a reply that is not JSON.
pub fn skip_without_node(test: &str) -> bool {
    let output = match Command::new("node").arg("--version").output() {
        Ok(output) => output,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            skip(
                test,
                "the program `node`",
                &format!("Install Node {NODE_MINIMUM_MAJOR} or newer."),
            );
            return true;
        }
        Err(error) => panic!(
            "{test} cannot run `node --version`: {error}. Install Node {NODE_MINIMUM_MAJOR} or newer and put it first on PATH."
        ),
    };
    let version = String::from_utf8_lossy(&output.stdout);
    if let Some(problem) = node_version_problem(test, &version) {
        panic!("{problem}");
    }
    false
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
