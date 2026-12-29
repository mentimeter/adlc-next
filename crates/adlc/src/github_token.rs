//! Find a GitHub credential without exposing it in diagnostics.
use adlc_evidence::Secret;
use std::{
    io::{self, Read},
    path::Path,
    process::Stdio,
    sync::mpsc,
    time::Duration,
};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(3);

/// The limit that a lookup waits. A test build can shorten it with `ADLC_NEXT_TEST_LIMITS`.
pub(crate) fn timeout() -> Duration {
    #[cfg(all(feature = "fixture-tables", debug_assertions))]
    {
        crate::test_limits::duration("github-token", TIMEOUT)
    }
    #[cfg(not(all(feature = "fixture-tables", debug_assertions)))]
    {
        TIMEOUT
    }
}
pub(crate) const NO_GH: &str = "gh is not installed; install gh or set a GitHub token";
pub(crate) const GH_TIMED_OUT: &str = "gh timed out; check gh authentication and retry";
const OUTPUT_LIMIT: usize = 8 * 1024;

/// The `gh` executable the owner selected with `ADLC_NEXT_GH`, if any.
pub(crate) fn explicit_gh() -> Result<Option<std::path::PathBuf>, &'static str> {
    match std::env::var_os("ADLC_NEXT_GH").filter(|value| !value.is_empty()) {
        Some(program) if Path::new(&program).is_absolute() => Ok(Some(program.into())),
        Some(_) => Err("ADLC_NEXT_GH must be an absolute path; set it and retry"),
        None => Ok(None),
    }
}

pub fn lookup(host: &str, repo: &Path) -> Result<Secret, &'static str> {
    lookup_with_timeout(host, repo, timeout())
}

fn lookup_with_timeout(host: &str, repo: &Path, timeout: Duration) -> Result<Secret, &'static str> {
    for name in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(value) = std::env::var(name)
            && !value.is_empty()
        {
            return Ok(Secret::new(value));
        }
    }

    let deadline = adlc_base::clock::now() + timeout;
    let explicit = explicit_gh()?;
    let mut command =
        adlc_evidence::gh_auth_command(repo, explicit.as_deref()).map_err(|_| NO_GH)?;
    let mut child = command
        .args(["auth", "token", "--hostname", host])
        // These gh variables are not scoped to a host. Only an authenticated
        // gh account for the selected authority may supply the fallback.
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                NO_GH
            } else {
                "gh could not start; check its executable and retry"
            }
        })?;

    let (send, receive) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::Builder::new().spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .take((OUTPUT_LIMIT + 1) as u64)
            .read_to_end(&mut bytes);
        let _ = send.send(result.map(|_| bytes));
    });
    let result = (|| {
        reader.map_err(|_| "gh output reader could not start; retry")?;
        let mut output = None;
        let mut exited = false;
        loop {
            if output.is_none() {
                match receive.try_recv() {
                    Ok(Ok(bytes)) if bytes.len() > OUTPUT_LIMIT => {
                        return Err("gh output exceeded the limit; check gh and retry");
                    }
                    Ok(Ok(bytes)) => output = Some(bytes),
                    Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                        return Err("gh output could not be read; retry");
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if !exited {
                match child.try_wait() {
                    Ok(Some(status)) if !status.success() => {
                        return Err("gh auth token failed; check gh authentication");
                    }
                    Ok(Some(_)) => exited = true,
                    Ok(None) => {}
                    Err(_) => return Err("gh could not be checked; retry"),
                }
            }
            if exited && let Some(bytes) = output.take() {
                let text = std::str::from_utf8(&bytes)
                    .map_err(|_| "gh returned invalid output; check gh and retry")?
                    .trim();
                if text.is_empty() {
                    return Err("gh returned an empty token; check gh authentication");
                }
                return Ok(Secret::new(text.to_owned()));
            }
            let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
            if remaining.is_zero() {
                return Err(GH_TIMED_OUT);
            }
            std::thread::sleep(adlc_base::clock::poll_slice(
                remaining.min(Duration::from_millis(10)),
            ));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::{OUTPUT_LIMIT, lookup, lookup_with_timeout};
    use crate::testutil::write_executable;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        process::Command,
        time::{Duration, Instant},
    };

    /// The limit of a short lookup.
    const SHORT: Duration = Duration::from_millis(150);

    struct Fixture(crate::testutil::Scratch);

    impl Fixture {
        fn new() -> Self {
            let path = crate::testutil::temp_dir("gh-lookup");
            fs::create_dir(path.join("repo")).unwrap();
            fs::create_dir(path.join("repo/.git")).unwrap();
            fs::create_dir(path.join("bin")).unwrap();
            let gh = path.join("bin/gh");
            write_executable(
                &gh,
                r##"#!/bin/sh
if [ "$1" != auth ] || [ "$2" != token ] || [ "$3" != --hostname ] || [ "$4" != example.test ] || [ "$#" != 4 ]; then
  exit 11
fi
if IFS= read -r ignored; then exit 12; fi
case "$FIXTURE_MODE" in
  success) printf ' \n%s\t\n' "$FIXTURE_VALUE" ;;
  scoped) if [ "${GH_ENTERPRISE_TOKEN+x}" = x ] || [ "${GITHUB_ENTERPRISE_TOKEN+x}" = x ]; then exit 15; fi; printf '%s\n' "$FIXTURE_VALUE" ;;
  helper) dbus-launch ;;
  empty) printf ' \n\t' ;;
  fail) printf '%s' "$FIXTURE_VALUE"; printf '%s' "$FIXTURE_VALUE" >&2; exit 13 ;;
  slow) : > "$FIXTURE_START"; while [ ! -e "$FIXTURE_RELEASE" ]; do /bin/sleep 0.02; done ;;
  descendant) (
      : > "$FIXTURE_START"
      i=0
      while [ ! -e "$FIXTURE_RELEASE" ] && [ "$i" -lt 1500 ]; do /bin/sleep 0.02; i=$((i + 1)); done
      : > "$FIXTURE_DONE"
    ) & exit 0 ;;
  large) printf '%s' "$FIXTURE_VALUE" ;;
  invalid) printf '\377' ;;
  *) exit 14 ;;
esac
"##,
                0o700,
            );
            Self(path)
        }

        fn run(&self, env: &[(&str, &str)]) {
            let start = self.0.join("gh-started");
            let release = self.0.join("gh-release");
            let done = self.0.join("gh-done");
            for file in [&start, &release, &done] {
                let _ = fs::remove_file(file);
            }
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "github_token::tests::lookup_child",
                    "--exact",
                    "--nocapture",
                ])
                .current_dir(self.0.join("repo"))
                .env_clear()
                .env("PATH", self.0.join("bin"))
                .env("TMPDIR", &self.0)
                .env("FIXTURE_START", &start)
                .env("FIXTURE_RELEASE", &release)
                .env("FIXTURE_DONE", &done)
                .env("LOOKUP_TEST_CHILD", "1")
                .envs(env.iter().copied())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "child test failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        }
    }

    // Run the real environment lookup in a child so tests never mutate process-wide environment.
    #[test]
    fn lookup_child() {
        if std::env::var_os("LOOKUP_TEST_CHILD").is_none() {
            return;
        }
        let started = Instant::now();
        let real_timeout = std::env::var_os("LOOKUP_TEST_REAL_TIMEOUT").is_some();
        let short = std::env::var_os("LOOKUP_TEST_SHORT").is_some();
        let base = PathBuf::from(std::env::var_os("TMPDIR").unwrap());
        let clock = (real_timeout || short).then(adlc_base::clock::Manual::new);
        let _guard = clock.as_ref().map(adlc_base::clock::Manual::install);
        // The short limit passes only after gh or its descendant writes its start marker. The
        // test writes the release file only after the lookup returns, so a descendant still
        // holds stdout when the limit passes.
        let _advance = clock.as_ref().map(|clock| {
            crate::test_advance::AdvanceAfter::new_with_release(
                clock,
                base.join("gh-started"),
                if short { SHORT } else { super::TIMEOUT },
                (!short).then(|| base.join("gh-release")),
            )
        });
        let logical_started = adlc_base::clock::now();
        let repo = std::env::current_dir().unwrap();
        let result = if short {
            lookup_with_timeout("example.test", &repo, SHORT)
        } else {
            lookup("example.test", &repo)
        };
        if let Ok(expected) = std::env::var("LOOKUP_TEST_EXPECT") {
            let secret = result.expect("expected a credential");
            assert_eq!(secret.scrub(&expected), "***");
            assert_eq!(format!("{secret:?}"), "***");
        } else {
            let error = result.expect_err("expected a fixed error");
            assert_eq!(error, std::env::var("LOOKUP_TEST_ERROR").unwrap());
            if let Ok(value) = std::env::var("FIXTURE_VALUE") {
                assert!(!error.contains(&value));
            }
        }
        if short {
            // The lookup returned while a descendant that holds stdout still ran.
            let done = PathBuf::from(std::env::var_os("FIXTURE_DONE").unwrap());
            assert!(!done.exists(), "the lookup waited for the descendant");
            fs::write(base.join("gh-release"), "go").unwrap();
            let moved = adlc_base::clock::since(logical_started);
            assert!(moved >= SHORT, "logical time moved by {moved:?}");
            assert!(started.elapsed() < Duration::from_secs(20));
        }
        if real_timeout {
            let moved = adlc_base::clock::since(logical_started);
            assert!(moved >= super::TIMEOUT, "logical time moved by {moved:?}");
        }
    }

    #[test]
    fn environment_precedence_and_empty_values() {
        let fixture = Fixture::new();
        let first = ["synthetic", "first"].join("-");
        let second = ["synthetic", "second"].join("-");
        fixture.run(&[
            ("GH_TOKEN", &first),
            ("GITHUB_TOKEN", &second),
            ("LOOKUP_TEST_EXPECT", &first),
        ]);
        fixture.run(&[
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", &second),
            ("LOOKUP_TEST_EXPECT", &second),
        ]);
        fixture.run(&[
            ("GH_TOKEN", " "),
            ("GITHUB_TOKEN", &second),
            ("LOOKUP_TEST_EXPECT", " "),
        ]);
        fixture.run(&[
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", ""),
            ("ADLC_NEXT_GH", ""),
            ("FIXTURE_MODE", "success"),
            ("FIXTURE_VALUE", &first),
            ("LOOKUP_TEST_EXPECT", &first),
        ]);
    }

    #[test]
    fn gh_fallback_removes_unscoped_enterprise_environment_tokens() {
        let fixture = Fixture::new();
        let fallback = ["synthetic", "host", "value"].join("-");
        let first = ["synthetic", "enterprise", "one"].join("-");
        let second = ["synthetic", "enterprise", "two"].join("-");
        for enterprise in [
            vec![("GH_ENTERPRISE_TOKEN", first.as_str())],
            vec![("GITHUB_ENTERPRISE_TOKEN", second.as_str())],
            vec![
                ("GH_ENTERPRISE_TOKEN", first.as_str()),
                ("GITHUB_ENTERPRISE_TOKEN", second.as_str()),
            ],
        ] {
            let mut env = enterprise;
            env.extend([
                ("FIXTURE_MODE", "scoped"),
                ("FIXTURE_VALUE", fallback.as_str()),
                ("LOOKUP_TEST_EXPECT", fallback.as_str()),
            ]);
            fixture.run(&env);
        }
        // Direct environment tokens retain their documented precedence even
        // when the two gh-only enterprise variables are also present.
        fixture.run(&[
            ("GH_TOKEN", &first),
            ("GITHUB_TOKEN", &second),
            ("GH_ENTERPRISE_TOKEN", &second),
            ("GITHUB_ENTERPRISE_TOKEN", &second),
            ("FIXTURE_MODE", "fail"),
            ("LOOKUP_TEST_EXPECT", &first),
        ]);
        fixture.run(&[
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", &second),
            ("GH_ENTERPRISE_TOKEN", &first),
            ("GITHUB_ENTERPRISE_TOKEN", &first),
            ("FIXTURE_MODE", "fail"),
            ("LOOKUP_TEST_EXPECT", &second),
        ]);
    }

    #[test]
    fn real_gh_fallback_uses_host_config_not_enterprise_environment() {
        let fixture = Fixture::new();
        let gh = if let Some(explicit) = std::env::var_os("ADLC_TEST_REAL_GH") {
            let gh = PathBuf::from(explicit);
            assert!(
                gh.is_absolute() && gh.is_file(),
                "ADLC_TEST_REAL_GH must name an absolute gh executable"
            );
            gh
        } else {
            let Ok(command) = adlc_evidence::gh_auth_command(&fixture.0.join("repo"), None) else {
                eprintln!("trusted real gh unavailable; the synthetic fallback test still runs");
                return;
            };
            PathBuf::from(command.get_program())
        };
        let config = fixture.0.join("gh-config");
        fs::create_dir(&config).unwrap();
        let host_value = ["synthetic", "host", "value"].join("-");
        let environment_value = ["synthetic", "environment", "value"].join("-");
        fs::write(
            config.join("hosts.yml"),
            format!("example.test:\n  user: synthetic\n  oauth_token: {host_value}\n"),
        )
        .unwrap();
        for name in ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"] {
            // Direct gh demonstrates the unscoped behavior with an isolated
            // config and synthetic values; it never contacts a host.
            let output = Command::new(&gh)
                .args(["auth", "token", "--hostname", "example.test"])
                .env_clear()
                .env("HOME", &fixture.0)
                .env("GH_CONFIG_DIR", &config)
                .env("GH_PROMPT_DISABLED", "1")
                .env(name, &environment_value)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "real gh did not resolve the synthetic environment value"
            );
            assert_eq!(
                String::from_utf8(output.stdout).unwrap().trim(),
                environment_value
            );
            fixture.run(&[
                ("ADLC_NEXT_GH", gh.to_str().unwrap()),
                ("HOME", fixture.0.to_str().unwrap()),
                ("GH_CONFIG_DIR", config.to_str().unwrap()),
                (name, &environment_value),
                ("LOOKUP_TEST_EXPECT", &host_value),
            ]);
        }
    }

    #[test]
    fn gh_override_and_path_use_the_host_and_trim_output() {
        let fixture = Fixture::new();
        let value = ["synthetic", "output"].join("-");
        let gh = fixture.0.join("bin/gh");
        fixture.run(&[
            ("ADLC_NEXT_GH", gh.to_str().unwrap()),
            ("PATH", ""),
            ("FIXTURE_MODE", "success"),
            ("FIXTURE_VALUE", &value),
            ("LOOKUP_TEST_EXPECT", &value),
        ]);
        fixture.run(&[
            ("FIXTURE_MODE", "success"),
            ("FIXTURE_VALUE", &value),
            ("LOOKUP_TEST_EXPECT", &value),
        ]);
    }

    #[test]
    fn default_path_skips_checkout_and_untrusted_executables() {
        let fixture = Fixture::new();
        let checkout = fixture.0.join("repo");
        let untrusted = fixture.0.join("untrusted");
        fs::create_dir(&untrusted).unwrap();
        fs::set_permissions(&untrusted, fs::Permissions::from_mode(0o777)).unwrap();
        for folder in [&checkout, &untrusted] {
            write_executable(&folder.join("gh"), "#!/bin/sh\nexit 37\n", 0o700);
        }
        let path = std::env::join_paths([&checkout, &untrusted, &fixture.0.join("bin")]).unwrap();
        let value = ["synthetic", "trusted"].join("-");
        fixture.run(&[
            ("PATH", path.to_str().unwrap()),
            ("FIXTURE_MODE", "success"),
            ("FIXTURE_VALUE", &value),
            ("LOOKUP_TEST_EXPECT", &value),
        ]);
        let path = std::env::join_paths([&checkout, &untrusted]).unwrap();
        fixture.run(&[
            ("PATH", path.to_str().unwrap()),
            (
                "LOOKUP_TEST_ERROR",
                "gh is not installed; install gh or set a GitHub token",
            ),
        ]);
    }

    #[test]
    fn gh_auth_uses_trusted_helper_directories_for_default_and_override() {
        let fixture = Fixture::new();
        let checkout = fixture.0.join("repo");
        let untrusted = fixture.0.join("untrusted");
        let helpers = fixture.0.join("helpers");
        fs::create_dir(&untrusted).unwrap();
        fs::set_permissions(&untrusted, fs::Permissions::from_mode(0o777)).unwrap();
        fs::create_dir(&helpers).unwrap();
        for folder in [&checkout, &untrusted] {
            write_executable(
                &folder.join("dbus-launch"),
                "#!/bin/sh\nprintf '%s' unsafe-helper\n",
                0o700,
            );
        }
        write_executable(
            &helpers.join("dbus-launch"),
            "#!/bin/sh\nprintf '%s' \"$FIXTURE_VALUE\"\n",
            0o700,
        );
        let gh = fixture.0.join("bin/gh");
        let value = ["synthetic", "helper"].join("-");
        let override_path = std::env::join_paths([&checkout, &untrusted, &helpers]).unwrap();
        fixture.run(&[
            ("ADLC_NEXT_GH", gh.to_str().unwrap()),
            ("PATH", override_path.to_str().unwrap()),
            ("FIXTURE_MODE", "helper"),
            ("FIXTURE_VALUE", &value),
            ("LOOKUP_TEST_EXPECT", &value),
        ]);
        let default_path =
            std::env::join_paths([&checkout, &untrusted, &fixture.0.join("bin"), &helpers])
                .unwrap();
        fixture.run(&[
            ("PATH", default_path.to_str().unwrap()),
            ("FIXTURE_MODE", "helper"),
            ("FIXTURE_VALUE", &value),
            ("LOOKUP_TEST_EXPECT", &value),
        ]);

        let excluded_path = std::env::join_paths([&checkout, &untrusted]).unwrap();
        fixture.run(&[
            ("ADLC_NEXT_GH", gh.to_str().unwrap()),
            ("PATH", excluded_path.to_str().unwrap()),
            ("FIXTURE_MODE", "helper"),
            (
                "LOOKUP_TEST_ERROR",
                "gh auth token failed; check gh authentication",
            ),
        ]);
        let default_path =
            std::env::join_paths([&checkout, &untrusted, &fixture.0.join("bin")]).unwrap();
        fixture.run(&[
            ("PATH", default_path.to_str().unwrap()),
            ("FIXTURE_MODE", "helper"),
            (
                "LOOKUP_TEST_ERROR",
                "gh auth token failed; check gh authentication",
            ),
        ]);
    }

    #[test]
    fn relative_override_is_rejected_without_echoing_it() {
        let fixture = Fixture::new();
        fixture.run(&[
            ("ADLC_NEXT_GH", "bin/gh"),
            ("FIXTURE_VALUE", "bin/gh"),
            (
                "LOOKUP_TEST_ERROR",
                "ADLC_NEXT_GH must be an absolute path; set it and retry",
            ),
        ]);
    }

    #[test]
    fn failures_are_static_and_do_not_expose_stderr() {
        let fixture = Fixture::new();
        let value = ["synthetic", "private"].join("-");
        let large = "x".repeat(OUTPUT_LIMIT + 1);
        for (mode, error) in [
            ("fail", "gh auth token failed; check gh authentication"),
            (
                "empty",
                "gh returned an empty token; check gh authentication",
            ),
            ("invalid", "gh returned invalid output; check gh and retry"),
            ("large", "gh output exceeded the limit; check gh and retry"),
        ] {
            fixture.run(&[
                ("FIXTURE_MODE", mode),
                (
                    "FIXTURE_VALUE",
                    if mode == "large" { &large } else { &value },
                ),
                ("LOOKUP_TEST_ERROR", error),
            ]);
        }
        fixture.run(&[
            ("ADLC_NEXT_GH", "/not-present/adlc-gh"),
            (
                "LOOKUP_TEST_ERROR",
                "gh is not installed; install gh or set a GitHub token",
            ),
        ]);
        let no_exec = fixture.0.join("not-executable");
        write_executable(&no_exec, "not an executable", 0o600);
        fixture.run(&[
            ("ADLC_NEXT_GH", no_exec.to_str().unwrap()),
            (
                "LOOKUP_TEST_ERROR",
                "gh could not start; check its executable and retry",
            ),
        ]);
    }

    #[test]
    fn public_lookup_uses_the_three_second_timeout() {
        let fixture = Fixture::new();
        fixture.run(&[
            ("FIXTURE_MODE", "slow"),
            ("LOOKUP_TEST_REAL_TIMEOUT", "1"),
            (
                "LOOKUP_TEST_ERROR",
                "gh timed out; check gh authentication and retry",
            ),
        ]);
    }

    #[test]
    fn timeout_also_covers_descendants_holding_stdout() {
        let fixture = Fixture::new();
        for mode in ["slow", "descendant"] {
            fixture.run(&[
                ("FIXTURE_MODE", mode),
                ("LOOKUP_TEST_SHORT", "1"),
                (
                    "LOOKUP_TEST_ERROR",
                    "gh timed out; check gh authentication and retry",
                ),
            ]);
        }
    }
}
