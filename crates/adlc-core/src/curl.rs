//! The curl program that the core runs for HTTPS. System curl owns TLS, so static musl builds
//! need no C crypto toolchain.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The variable that names the curl program.
pub const CURL_ENV: &str = "ADLC_CURL";

/// The most bytes of `curl --version` output that the check reads.
const VERSION_LIMIT: usize = 64 * 1024;

/// The oldest curl that the core accepts.
pub const MIN_CURL_VERSION: (u32, u32, u32) = (7, 54, 0);

/// The curl program that the core runs: [`resolve_curl`] of this process's environment.
/// When nothing resolves, the bare name, which then fails to start.
pub fn curl_program() -> std::ffi::OsString {
    let get = |name: &str| std::env::var_os(name);
    resolve_curl(get).map_or_else(
        || {
            std::env::var_os(CURL_ENV)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "curl".into())
        },
        PathBuf::into_os_string,
    )
}

/// The absolute path of the curl program that the environment `get` selects:
/// - `ADLC_CURL` when it is set. A value with a folder part is made absolute; a bare name is
///   searched on the program search path;
/// - else `curl` on the program search path.
///
/// The search reads only absolute folders of `PATH`. A relative folder would search the
/// current folder, which the agent can write. `None` when no file is found.
pub fn resolve_curl(get: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let selected = get(CURL_ENV).filter(|value| !value.is_empty());
    let name = match selected {
        Some(value)
            if Path::new(&value).components().count() > 1 || Path::new(&value).is_absolute() =>
        {
            return std::path::absolute(Path::new(&value)).ok();
        }
        Some(value) => value,
        None => OsString::from("curl"),
    };
    let path = get("PATH").unwrap_or_default();
    let names: Vec<OsString> = if cfg!(windows) && Path::new(&name).extension().is_none() {
        let mut with_exe = name.clone();
        with_exe.push(".exe");
        vec![with_exe, name]
    } else {
        vec![name]
    };
    std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| executable(candidate))
}

/// Whether `path` is a file that the program search would start.
fn executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

pub fn parse_curl_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut fields = text.lines().next()?.split_whitespace();
    if fields.next()? != "curl" {
        return None;
    }
    let mut parts = fields.next()?.split('.');
    let leading_number = |part: &str| {
        part.split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()
    };
    let version = (
        leading_number(parts.next()?)?,
        leading_number(parts.next()?)?,
        leading_number(parts.next()?)?,
    );
    parts.next().is_none().then_some(version)
}

pub fn check_curl(program: impl AsRef<OsStr>) -> Result<(u32, u32, u32), String> {
    const FIX: &str = "Install curl 7.54.0 or newer, or set ADLC_CURL to its path. The core needs curl for HTTPS calls, such as the advisory check.";
    let failure = |message: &str| format!("{message} {FIX}");
    let mut child = Command::new(program)
        .arg("--version")
        .env_remove("SSLKEYLOGFILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failure("Cannot start curl --version."))?;
    let stdout = child.stdout.take().expect("piped version stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.take(VERSION_LIMIT as u64).read_to_end(&mut bytes);
        let _ = tx.send(result.map(|_| bytes));
    });
    let started = adlc_base::clock::now();
    let deadline = started + Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if adlc_base::clock::since(started) < Duration::from_secs(5) => {
                let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
                std::thread::sleep(adlc_base::clock::poll_slice(
                    Duration::from_millis(10).min(remaining),
                ));
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failure(if result.is_err() {
                    "Cannot wait for curl --version."
                } else {
                    "curl --version exceeded the 5 s limit."
                }));
            }
        }
    };
    if !status.success() {
        return Err(failure("curl --version failed."));
    }
    let bytes = loop {
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            return Err(failure("Cannot read curl --version within the 5 s limit."));
        }
        match rx.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
            Ok(result) => {
                break result.map_err(|_| failure("Cannot read curl --version."))?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(failure("Cannot read curl --version."));
            }
        }
    };
    let version = parse_curl_version(&String::from_utf8_lossy(&bytes))
        .ok_or_else(|| failure("Cannot parse curl --version."))?;
    if version < MIN_CURL_VERSION {
        return Err(failure(&format!(
            "curl {}.{}.{} is too old.",
            version.0, version.1, version.2
        )));
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn curl_version_line_parses() {
        assert_eq!(
            parse_curl_version("curl 8.7.1 (test) libcurl/8.7.1\nFeatures: test"),
            Some((8, 7, 1))
        );
        assert_eq!(parse_curl_version("curl 7.54.0 test"), Some((7, 54, 0)));
        for (text, patch) in [
            ("curl 8.12.0-DEV (x86_64) libcurl/8.12.0-DEV", 0),
            ("curl 8.12.1-rc1 (test)", 1),
            ("curl 8.12.2+vendor (test)", 2),
            ("curl 8-dev.12-dev.3-dev (test)", 3),
        ] {
            assert_eq!(parse_curl_version(text), Some((8, 12, patch)), "{text}");
        }
        for text in [
            "",
            "not curl 8.7.1",
            "curl 8.7",
            "curl x.7.1",
            "curl 8..1",
            "curl 8.12.-DEV",
            "curl 8.12.0.1",
            "\ncurl 8.7.1",
        ] {
            assert_eq!(parse_curl_version(text), None, "{text}");
        }
    }

    /// A fake `curl` that runs `script`, in a new folder. Keep the folder alive until the test
    /// ends.
    #[cfg(unix)]
    fn fake_curl(script: &str) -> (crate::testutil::Scratch, PathBuf) {
        let dir = crate::testutil::temp_dir("curl-check");
        let path = dir.join("curl");
        crate::testutil::write_executable(&path, &format!("#!/bin/sh\n{script}\n"), 0o700);
        (dir, path)
    }

    #[cfg(unix)]
    #[test]
    fn a_curl_that_fails_the_version_check_names_the_install_fix() {
        let dir = crate::testutil::temp_dir("curl-missing");
        let (_old, old) = fake_curl("echo 'curl 7.53.1 test'");
        let (_silent, silent) = fake_curl("exit 0");
        let cases = [
            (dir.join("missing-curl"), "Cannot start curl --version."),
            (old, "curl 7.53.1 is too old."),
            (silent, "Cannot parse curl --version."),
        ];
        for (program, message) in cases {
            let error = check_curl(program).unwrap_err();
            assert!(
                error.contains(message) && error.contains("7.54.0") && error.contains(CURL_ENV),
                "{error}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_minimum_curl_is_accepted() {
        let (_dir, program) = fake_curl("echo 'curl 7.54.0 test'");
        assert_eq!(check_curl(program).unwrap(), (7, 54, 0));
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_curl_version_check_is_bounded() {
        let started = Instant::now();
        let (_dir, program) = fake_curl("exec /bin/sleep 20");
        let error = check_curl(program).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(12));
        assert!(
            error.contains("curl --version exceeded the 5 s limit.") && error.contains(CURL_ENV),
            "{error}"
        );
    }
}
