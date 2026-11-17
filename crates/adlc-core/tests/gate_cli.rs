#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod repo;
use repo::{Repo, git};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    process::Output,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

struct Server {
    url: String,
    calls: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(vec![]));
        let logged = calls.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let handle = thread::spawn(move || {
            let mut comment: Option<String> = None;
            while !stopped.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(s) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = vec![];
                let mut buffer = [0; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap();
                    if n == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let length = headers
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if bytes.len() >= end + 4 + length {
                            break;
                        }
                    }
                }
                let text = String::from_utf8(bytes).unwrap();
                let request = text.lines().next().unwrap();
                let fields: Vec<_> = request.split_whitespace().collect();
                let method = fields[0];
                let path = fields[1];
                logged.lock().unwrap().push(format!("{method} {path}"));
                let (status, body) = if let Some((_, sha)) = path.split_once("/commits/") {
                    (
                        200,
                        json!({"sha":sha,"commit":{"verification":{"verified":true,"reason":"valid"},"committer":{"email":"author@example.org"}}}),
                    )
                } else if path == "/user" {
                    (200, json!({"login":"gate-bot"}))
                } else if method == "GET" && path.contains("/comments?") {
                    (
                        200,
                        comment
                            .as_ref()
                            .map(|body| json!([{"id":42,"user":{"login":"gate-bot"},"body":body}]))
                            .unwrap_or(json!([])),
                    )
                } else if method == "POST" || method == "PATCH" {
                    let payload: Value =
                        serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap();
                    comment = Some(payload["body"].as_str().unwrap().into());
                    (if method == "POST" { 201 } else { 200 }, json!({"id":42}))
                } else {
                    (404, json!({"message":"Synthetic missing resource"}))
                };
                let body = body.to_string();
                write!(stream,"HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        Self {
            url,
            calls,
            stop,
            thread: Some(handle),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let result = self.thread.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}
fn verify(repo: &Repo, server: &Server, base: &str, mode: &str) -> Output {
    let token = ["gh", "p_", &"z".repeat(36)].concat();
    let models = adlc_models::stub::Stub::start(vec![]);
    let start = Instant::now();
    let out =
        adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
            .current_dir(&repo.0)
            .env("GITHUB_API_URL", &server.url)
            .env("GITHUB_TOKEN", &token)
            .env(
                "PATH",
                std::env::join_paths(std::iter::once(repo.0.join("bin")).chain(
                    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
                ))
                .unwrap(),
            )
            .env(adlc_models::ApiKey::ENV, "synthetic-key")
            .env(adlc_models::GatewayProvider::BASE_ENV, models.url())
            .env("GIT_TRACE2_EVENT", repo.0.join("trace.jsonl"))
            .env_remove("ADLC_NEXT_BIN")
            .env_remove("GH_TOKEN")
            .args([
                "verify",
                "--base",
                base,
                "--head",
                "HEAD",
                "--pr",
                "7",
                "--repo",
                "example/project",
                "--mode",
                mode,
            ])
            .output()
            .unwrap();
    assert!(start.elapsed() < Duration::from_secs(30));
    assert!(!String::from_utf8_lossy(&out.stdout).contains(&token));
    assert!(!String::from_utf8_lossy(&out.stderr).contains(&token));
    assert!(
        models.requests().is_empty(),
        "verify must never call a model"
    );
    out
}

#[test]
fn cli_complete_chain_checks_every_commit_with_host() {
    use adlc_evidence::*;
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc/changes/T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH")).unwrap();
    let base = repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    );
    let id = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
    let ticket = json!({"schema":"adlc.ticket/1","id":id,"title":"Synthetic docs","request":{"text":"Document behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[],"steps":["minimal","static-checks"],"size":"small","decisions":[],"tests":{"required":false,"skipReason":"Docs only"},"links":{"issue":null,"stack":{"parent":null}}});
    repo.commit(
        &format!(".adlc/changes/{id}/ticket.json"),
        &ticket.to_string(),
    );
    let head = repo.commit("guide.md", "# Synthetic guide\n");
    for step in ["static-checks", "minimal"] {
        let st = Statement {
            _type: STATEMENT_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: subject(
                    &repo.0,
                    &head,
                    Some(Change {
                        base: &base,
                        run: id,
                    }),
                )
                .unwrap(),
            }],
            predicate_type: PREDICATE_TYPE.into(),
            predicate: Predicate {
                eval: false,
                ticket: id.into(),
                step: step.into(),
                result: StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: Tool {
                    version: "0.0.0".into(),
                    policy: None,
                },
                previous: None,
                time: "2026-11-12T00:00:00Z".into(),
            },
        };
        let sha = append(&repo.0, id, st, &Signer::Unsigned).unwrap();
        let raw = String::from_utf8(repo::git_bytes(&repo.0, &["cat-file", "commit", &sha], &[]))
            .unwrap()
            .replacen("\n\n", "\ngpgsig synthetic-signature\n\n", 1);
        let signed = String::from_utf8(repo::git_bytes(
            &repo.0,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            raw.as_bytes(),
        ))
        .unwrap();
        git(
            &repo.0,
            &["update-ref", &format!("refs/adlc/cert/{id}"), signed.trim()],
        );
    }
    let server = Server::new();
    let out = verify(&repo, &server, &base, "enforce");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Pass"));
    assert_eq!(
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.contains("/commits/"))
            .count(),
        2
    );
}
#[test]
fn cli_warn_posts_then_patches_and_never_executes_pr_files() {
    let repo = Repo::new();
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    repo.commit("source.rs", "fn changed() {}\n");
    let marker = repo.0.join("executed");
    let shim = repo.0.join("shim");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    repo::write_executable(&shim, &script, 0o755);
    std::fs::write(
        repo.0.join(".gitattributes"),
        "* diff=hostile filter=hostile\n",
    )
    .unwrap();
    // These are committed PR files, not only a hostile working tree.
    repo.commit(".gitattributes", "* diff=hostile filter=hostile\n");
    git(&repo.0, &["add", "--", "shim"]);
    git(
        &repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "test change"],
    );
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"gate":{"mode":"off"},"signing":{"mode":"unsigned"},"test":{"command":"./shim"}}"#,
    );
    std::fs::create_dir_all(repo.0.join("bin")).unwrap();
    for name in ["git", "curl"] {
        let path = repo.0.join("bin").join(name);
        repo::write_executable(&path, &script, 0o755);
    }
    for key in [
        "diff.external",
        "diff.hostile.textconv",
        "filter.hostile.clean",
        "filter.hostile.smudge",
        "core.fsmonitor",
    ] {
        git(&repo.0, &["config", key, shim.to_str().unwrap()]);
    }
    let server = Server::new();
    for _ in 0..2 {
        let out = verify(&repo, &server, &base, "warn");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("Warn"));
    }
    let calls = server.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|c| c.starts_with("POST ")).count(), 1);
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.as_str() == "PATCH /repos/example/project/issues/comments/42")
            .count(),
        1
    );
    assert!(!marker.exists());
    let trace = std::fs::read_to_string(repo.0.join("trace.jsonl")).unwrap();
    assert!(!trace.contains("shim"));
    assert!(!trace.contains("textconv"));
}
#[test]
fn cli_off_needs_no_token_and_enforce_fails_missing_ticket() {
    let repo = Repo::new();
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    repo.commit("source.rs", "fn changed() {}\n");
    let server = Server::new();
    let off = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .current_dir(&repo.0)
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_TOKEN")
        .args([
            "verify", "--base", &base, "--head", "HEAD", "--pr", "7", "--mode", "off",
        ])
        .output()
        .unwrap();
    assert_eq!(
        off.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    assert!(String::from_utf8_lossy(&off.stdout).contains("off"));
    let out = verify(&repo, &server, &base, "enforce");
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("ticket"));
}
#[test]
fn cli_gate_usage_exits_two() {
    for args in [
        vec!["verify", "--base", "HEAD"],
        vec!["verify", "--base", "HEAD", "--head", "HEAD", "--pr", "zero"],
        vec![
            "verify", "--base", "HEAD", "--head", "HEAD", "--pr", "1", "--mode", "unknown",
        ],
    ] {
        let out = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
}

#[test]
fn unknown_verify_option_names_next_action() {
    let out = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
        .args(["verify", "--unknown", "value"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Unknown verify option. Run")
            || stderr.contains("Unknown verify option. Use"),
        "{stderr}"
    );
}
