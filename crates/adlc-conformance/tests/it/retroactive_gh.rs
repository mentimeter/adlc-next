//! Contract 7.2: retroactive planning reads credentials without exposing them.
#![cfg(unix)]

use adlc_conformance::core;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::fixture;

struct Host {
    url: String,
    requests: Arc<Mutex<Vec<(String, String)>>>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    fn new(head: &str, status: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let head = head.to_owned();
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();
                if first.is_empty() {
                    break;
                }
                let mut auth = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("authorization")
                    {
                        auth = value.trim().to_owned();
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap().to_owned();
                let body = if path.contains("/reviews?") {
                    json!([{"id":101,"user":{"login":"reader","type":"User"},"state":"APPROVED","commit_id":head,"submitted_at":"2026-01-01T10:00:00Z"}])
                } else {
                    json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":"Provide synthetic invoice exports for users.","title":"Export invoices","draft":false,"user":{"login":"writer"}}])
                };
                recorded.lock().unwrap().push((path, auth));
                let body = body.to_string();
                write!(stream, "HTTP/1.1 {status} Response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Self {
            url: format!("http://{address}"),
            requests,
            thread: Some(thread),
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
        let result = self.thread.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

struct FakeGh(PathBuf);
impl FakeGh {
    fn new(repo: &Path) -> Self {
        // Outside the checkout, so trusted executable lookup can accept it.
        let path = repo.with_extension("fake-gh");
        fixture::write_executable(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$FAKE_GH_LOG\"\nif [ \"${GH_ENTERPRISE_TOKEN+x}\" = x ] || [ \"${GITHUB_ENTERPRISE_TOKEN+x}\" = x ]; then exit 16; fi\nif IFS= read -r unexpected; then printf 'unexpected-stdin\\n' >> \"$FAKE_GH_LOG\"; exit 2; fi\nif [ \"$FAKE_GH_MODE\" = slow ]; then exec /bin/sleep 60; fi\nif [ \"$FAKE_GH_MODE\" = fail ]; then\n  printf '%s\\n' \"$FAKE_GH_VALUE\"\n  printf '%s\\n' \"$FAKE_GH_ERROR\" >&2\n  exit 1\nfi\nprintf '  %s \\n' \"$FAKE_GH_VALUE\"\nprintf '%s\\n' \"$FAKE_GH_ERROR\" >&2\n",
            0o700,
        );
        Self(path)
    }
}
impl Drop for FakeGh {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn assert_not_in_files(dir: &Path, secrets: &[&str]) {
    if !dir.exists() {
        return;
    }
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_not_in_files(&path, secrets);
        } else if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            for secret in secrets.iter().filter(|s| !s.is_empty()) {
                assert!(
                    !bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes()),
                    "credential or gh output found in {}",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn retroactive_planning_uses_gh_only_when_environment_tokens_are_empty() {
    let Some(bin) =
        core::bin_or_skip("retroactive_planning_uses_gh_only_when_environment_tokens_are_empty")
    else {
        return;
    };
    const GH: &str = "https://github.com/example/project.git";
    // (origin, GH_TOKEN, GITHUB_TOKEN, gh mode, API status, expected, gh called)
    let cases = [
        (
            "git@github.com:example/project.git",
            None,
            None,
            "ok",
            200,
            "fallback",
            true,
        ),
        (
            "enterprise.example:example/project.git",
            None,
            None,
            "ok",
            200,
            "fallback",
            true,
        ),
        (GH, None, None, "ok", 200, "fallback", true),
        (GH, Some(""), Some(""), "ok", 200, "fallback", true),
        (GH, Some("first"), Some("second"), "ok", 200, "first", false),
        (GH, Some(""), Some("second"), "ok", 200, "second", false),
        (GH, None, None, "fail", 200, "no-token", true),
        (GH, None, None, "empty", 200, "no-token", true),
        (GH, None, None, "slow", 200, "no-token", true),
        (GH, Some("first"), None, "ok", 401, "host-error", false),
    ];
    // Assemble synthetic values at runtime; none are real credentials.
    let first = ["synthetic", "first", "credential"].join("-");
    let second = ["synthetic", "second", "credential"].join("-");
    let fallback = ["synthetic", "fallback", "credential"].join("-");
    let enterprise = ["synthetic", "enterprise", "value"].join("-");
    let enterprise_alias = ["synthetic", "enterprise", "alias"].join("-");
    let gh_error = ["synthetic", "gh", "diagnostic"].join("-");
    for (origin, gh_token, github_token, gh_mode, api_status, expected, gh_called) in cases {
        let repo = fixture::Repo::new();
        fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        let base = repo.commit(
            ".adlc/config.json",
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        );
        fixture::git(&repo.0, &["remote", "add", "origin", origin]);
        fixture::git(&repo.0, &["update-ref", "refs/remotes/origin/main", &base]);
        fixture::git(
            &repo.0,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        fixture::git(&repo.0, &["checkout", "-q", "-b", "topic"]);
        let head = repo.commit("change.txt", "Synthetic existing change\n");
        let gh = FakeGh::new(&repo.0);
        let log = repo.0.join(".git/fake-gh-log");
        let ssh = repo.0.join(".git/fake-ssh");
        let ssh_marker = repo.0.join(".git/fake-ssh-called");
        fixture::write_executable(
            &ssh,
            "#!/bin/sh\nprintf called > \"$FAKE_SSH_MARKER\"\nexit 1\n",
            0o700,
        );
        let host = Host::new(&head, api_status);
        let home = repo.0.join(".git/home");
        fs::create_dir(&home).unwrap();
        let mut command = core::isolated_command(&bin);
        command
            .env_clear()
            .arg("serve")
            .current_dir(&repo.0)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", home.join("no-global"))
            .env("ADLC_NEXT_SETTINGS", "")
            .env("ADLC_NEXT_REPOS", "")
            .env("ADLC_NEXT_STEP_TABLE", "builtin")
            .env("ADLC_NEXT_GH", &gh.0)
            .env("GITHUB_API_URL", &host.url)
            .env("GH_ENTERPRISE_TOKEN", &enterprise)
            .env("GITHUB_ENTERPRISE_TOKEN", &enterprise_alias)
            .env("GIT_SSH_COMMAND", &ssh)
            .env("FAKE_SSH_MARKER", &ssh_marker)
            .env("FAKE_GH_LOG", &log)
            .env("FAKE_GH_MODE", gh_mode)
            .env(
                "FAKE_GH_VALUE",
                if gh_mode == "empty" { "" } else { &fallback },
            )
            .env("FAKE_GH_ERROR", &gh_error);
        for (name, value) in [("GH_TOKEN", gh_token), ("GITHUB_TOKEN", github_token)] {
            if let Some(value) = value {
                command.env(
                    name,
                    match value {
                        "first" => &first,
                        "second" => &second,
                        _ => value,
                    },
                );
            }
        }
        let input = format!(
            "{}\n{}\n",
            json!({"op":"start","session":"synthetic","id":"1"}),
            json!({"op":"done","session":"synthetic","id":"2"})
        );
        let started = Instant::now();
        let output =
            fixture::run_command(&mut command, input.as_bytes(), Duration::from_secs(45)).unwrap();
        if gh_mode == "slow" {
            assert!(
                started.elapsed() < Duration::from_secs(40),
                "gh lookup did not time out"
            );
        }
        assert!(output.status.success(), "serve failed: {}", output.status);
        assert!(
            !ssh_marker.exists(),
            "host selection must not execute the SSH command"
        );
        for bytes in [&output.stdout, &output.stderr] {
            for secret in [
                &first,
                &second,
                &fallback,
                &enterprise,
                &enterprise_alias,
                &gh_error,
            ] {
                assert!(
                    !bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes()),
                    "credential or gh output in serve output"
                );
            }
        }
        let replies: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(replies[0]["step"], "plan", "{}", replies[0]);
        let run = replies[0]["run"].as_str().unwrap();
        assert_eq!(replies[1]["ok"], true, "{}", replies[1]);
        let dir = repo.0.join(".git/adlc-next/runs").join(run);
        let state: Value =
            serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
        let owner = &state["retroactive"]["owner"];
        let requests = host.requests.lock().unwrap();
        let start_read = origin != "enterprise.example:example/project.git";
        match expected {
            "no-token" => {
                assert_eq!(owner["kind"], "runner");
                assert_eq!(owner["reason"], "no-token");
                assert!(requests.is_empty());
            }
            "host-error" => {
                assert_eq!(owner["kind"], "runner");
                assert_eq!(owner["reason"], "host-error");
                assert_eq!(requests.len(), 1 + usize::from(start_read));
                assert!(
                    requests
                        .iter()
                        .all(|(_, auth)| auth == &format!("Bearer {first}"))
                );
                if start_read {
                    assert!(
                        requests[0]
                            .0
                            .contains("/pulls?state=open&head=example%3Atopic&per_page=100")
                    );
                }
                assert!(
                    requests
                        .last()
                        .unwrap()
                        .0
                        .contains(&format!("/commits/{head}/pulls?"))
                );
            }
            selected => {
                assert_eq!(owner["kind"], "pr-approvers", "{owner}");
                assert_eq!(state["retroactive"]["intent"]["source"], "pull-request");
                assert_eq!(replies[1]["dispatch"]["role"], "planner");
                assert_eq!(requests.len(), 3 + usize::from(start_read));
                if start_read {
                    assert!(
                        requests[0]
                            .0
                            .contains("/pulls?state=open&head=example%3Atopic&per_page=100")
                    );
                }
                let owner_read = usize::from(start_read);
                assert!(
                    requests[owner_read]
                        .0
                        .contains(&format!("/commits/{head}/pulls?"))
                );
                assert!(requests[owner_read + 1].0.contains("/pulls/12/reviews?"));
                assert!(requests[owner_read + 2].0.contains("/user"));
                let selected = match selected {
                    "first" => &first,
                    "second" => &second,
                    _ => &fallback,
                };
                assert!(
                    requests
                        .iter()
                        .all(|(_, auth)| auth == &format!("Bearer {selected}"))
                );
            }
        }
        if gh_called {
            let args = fs::read_to_string(&log).unwrap();
            let args: Vec<_> = args.lines().collect();
            let lookup = [
                "auth",
                "token",
                "--hostname",
                host.url.trim_start_matches("http://"),
            ];
            let expected_calls = if start_read { 2 } else { 1 };
            assert_eq!(args, lookup.repeat(expected_calls));
        } else {
            assert!(
                !log.exists(),
                "gh must not run when an environment token is present"
            );
        }
        assert_not_in_files(
            &dir,
            &[
                &first,
                &second,
                &fallback,
                &enterprise,
                &enterprise_alias,
                &gh_error,
            ],
        );
        assert_not_in_files(
            &repo.0.join(".adlc/changes").join(run),
            &[
                &first,
                &second,
                &fallback,
                &enterprise,
                &enterprise_alias,
                &gh_error,
            ],
        );
    }
}

#[test]
fn retroactive_refuses_userless_enterprise_origin_without_api_url() {
    let Some(bin) =
        core::bin_or_skip("retroactive_refuses_userless_enterprise_origin_without_api_url")
    else {
        return;
    };
    let repo = fixture::Repo::new();
    fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    let base = repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
    );
    fixture::git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            "enterprise.example:example/project.git",
        ],
    );
    fixture::git(&repo.0, &["update-ref", "refs/remotes/origin/main", &base]);
    fixture::git(
        &repo.0,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    fixture::git(&repo.0, &["checkout", "-q", "-b", "topic"]);
    repo.commit("change.txt", "Synthetic existing change\n");
    let transport = fixture::Repo::empty();
    let curl = transport.0.join("curl");
    let marker = transport.0.join("called");
    fixture::write_executable(
        &curl,
        "#!/bin/sh\nprintf called > \"$CURL_MARKER\"\nexit 1\n",
        0o700,
    );
    let path = std::env::join_paths([
        transport.0.as_path(),
        Path::new("/usr/bin"),
        Path::new("/bin"),
    ])
    .unwrap();
    let token = ["synthetic", "credential"].join("-");
    let home = repo.0.join(".git/home");
    fs::create_dir(&home).unwrap();
    let mut command = core::isolated_command(&bin);
    command
        .env_clear()
        .arg("serve")
        .current_dir(&repo.0)
        .env("PATH", path)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("no-global"))
        .env("ADLC_NEXT_SETTINGS", "")
        .env("ADLC_NEXT_REPOS", "")
        .env("ADLC_NEXT_STEP_TABLE", "builtin")
        .env("GITHUB_REPOSITORY", "example/project")
        .env("GH_TOKEN", &token)
        .env("CURL_MARKER", &marker);
    let input = format!(
        "{}\n{}\n",
        json!({"op":"start","session":"synthetic","id":"1"}),
        json!({"op":"done","session":"synthetic","id":"2"})
    );
    let output =
        fixture::run_command(&mut command, input.as_bytes(), Duration::from_secs(45)).unwrap();
    assert!(output.status.success());
    assert!(!marker.exists(), "no request may go to the default API");
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains(&token));
    }
    let replies: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["step"], "plan", "{}", replies[0]);
    assert_eq!(replies[1]["ok"], true, "{}", replies[1]);
    let run = replies[0]["run"].as_str().unwrap();
    let state: Value = serde_json::from_slice(
        &fs::read(
            repo.0
                .join(".git/adlc-next/runs")
                .join(run)
                .join("state.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(state["retroactive"]["owner"]["kind"], "runner");
    assert_eq!(state["retroactive"]["owner"]["reason"], "no-github-origin");
}

#[test]
fn retroactive_binds_rewrites_and_local_origins_before_credential_lookup() {
    let Some(bin) =
        core::bin_or_skip("retroactive_binds_rewrites_and_local_origins_before_credential_lookup")
    else {
        return;
    };
    for (origin, push, global, explicit_api, repository, allowed) in [
        (
            "github.com:example/project.git",
            None,
            "[url \"https://enterprise.example/\"]\n    insteadOf = github.com:\n",
            false,
            false,
            false,
        ),
        (
            "github.com:example/project.git",
            None,
            "[url \"https://enterprise.example/\"]\n    insteadOf = github.com:\n",
            true,
            false,
            true,
        ),
        (
            "https://github.com/example/project.git",
            Some("https://enterprise.example/example/project.git"),
            "",
            true,
            false,
            false,
        ),
        (
            "file:///local/name@example/project.git",
            None,
            "",
            true,
            true,
            true,
        ),
    ] {
        let repo = fixture::Repo::new();
        fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        let base = repo.commit(
            ".adlc/config.json",
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        );
        fixture::git(&repo.0, &["remote", "add", "origin", origin]);
        if let Some(push) = push {
            fixture::git(&repo.0, &["config", "remote.origin.pushurl", push]);
        }
        fixture::git(&repo.0, &["update-ref", "refs/remotes/origin/main", &base]);
        fixture::git(
            &repo.0,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        fixture::git(&repo.0, &["checkout", "-q", "-b", "topic"]);
        let head = repo.commit("change.txt", "Synthetic existing change\n");
        let host = Host::new(&head, 200);
        let gh = FakeGh::new(&repo.0);
        let log = repo.0.join(".git/fake-gh-log");
        let token = ["synthetic", "fallback", "credential"].join("-");
        let home = repo.0.join(".git/home");
        fs::create_dir(&home).unwrap();
        let config = home.join("config");
        fs::write(&config, global).unwrap();
        let mut command = core::isolated_command(&bin);
        command
            .env_clear()
            .arg("serve")
            .current_dir(&repo.0)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("ADLC_NEXT_SETTINGS", "")
            .env("ADLC_NEXT_REPOS", "")
            .env("ADLC_NEXT_STEP_TABLE", "builtin")
            .env("ADLC_NEXT_GH", &gh.0)
            .env("FAKE_GH_LOG", &log)
            .env("FAKE_GH_MODE", "ok")
            .env("FAKE_GH_VALUE", &token);
        if explicit_api {
            command.env("GITHUB_API_URL", &host.url);
        }
        if repository {
            command.env("GITHUB_REPOSITORY", "example/project");
        }
        let input = format!(
            "{}\n{}\n",
            json!({"op":"start","session":"synthetic","id":"1"}),
            json!({"op":"done","session":"synthetic","id":"2"})
        );
        let output =
            fixture::run_command(&mut command, input.as_bytes(), Duration::from_secs(45)).unwrap();
        assert!(output.status.success());
        for bytes in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains(&token));
        }
        let replies: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[1]["ok"], true, "{}", replies[1]);
        let run = replies[0]["run"].as_str().unwrap();
        let state: Value = serde_json::from_slice(
            &fs::read(
                repo.0
                    .join(".git/adlc-next/runs")
                    .join(run)
                    .join("state.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let requests = host.requests.lock().unwrap();
        if allowed {
            assert_eq!(state["retroactive"]["owner"]["kind"], "pr-approvers");
            let start_read = origin == "github.com:example/project.git";
            assert_eq!(
                requests.len(),
                3 + usize::from(start_read),
                "{origin}: {requests:?}"
            );
            if start_read {
                assert!(
                    requests[0]
                        .0
                        .contains("/pulls?state=open&head=example%3Atopic&per_page=100")
                );
            }
            let owner_read = usize::from(start_read);
            assert!(
                requests[owner_read]
                    .0
                    .contains(&format!("/commits/{head}/pulls?"))
            );
            assert!(requests[owner_read + 1].0.contains("/pulls/12/reviews?"));
            assert!(requests[owner_read + 2].0.contains("/user"));
            assert!(
                requests
                    .iter()
                    .all(|(_, auth)| auth == &format!("Bearer {token}"))
            );
            let lookup = [
                "auth",
                "token",
                "--hostname",
                host.url.trim_start_matches("http://"),
            ];
            assert_eq!(
                fs::read_to_string(&log)
                    .unwrap()
                    .lines()
                    .collect::<Vec<_>>(),
                lookup.repeat(1 + usize::from(start_read)),
                "{origin}"
            );
        } else {
            assert_eq!(state["retroactive"]["owner"]["kind"], "runner");
            assert_eq!(state["retroactive"]["owner"]["reason"], "no-github-origin");
            assert!(requests.is_empty());
            assert!(
                !log.exists(),
                "credential lookup must not run without a bound API and repository"
            );
        }
    }
}
