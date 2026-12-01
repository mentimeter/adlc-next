//! The advisory check against a local stand-in for the database. No test reaches
//! the real network.
use super::*;
use crate::testutil::temp_repo;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::TcpListener;
use std::process::Command;
use std::sync::{Arc, Mutex};

/// A loopback HTTP server that answers OSV requests from fixed advisories.
pub(crate) struct Stub {
    api: String,
    requests: Arc<Mutex<Vec<(String, String)>>>,
}

impl Stub {
    /// `vulns` maps `name@version` to advisory documents.
    pub(crate) fn start(vulns: Vec<(&str, Value)>) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let requests = Arc::new(Mutex::new(vec![]));
        let seen = Arc::clone(&requests);
        let vulns: Vec<(String, Value)> = vulns.into_iter().map(|(k, v)| (k.into(), v)).collect();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                seen.lock().unwrap().push((path.clone(), body.clone()));
                let reply = if path == "/v1/querybatch" {
                    let request: Value = serde_json::from_str(&body).unwrap();
                    let results: Vec<Value> = request["queries"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|q| {
                            let key = format!(
                                "{}@{}",
                                q["package"]["name"].as_str().unwrap(),
                                q["version"].as_str().unwrap()
                            );
                            let ids: Vec<Value> = vulns
                                .iter()
                                .filter(|(k, _)| *k == key)
                                .map(|(_, v)| json!({"id": v["id"], "modified": "2026-01-01T00:00:00Z"}))
                                .collect();
                            if ids.is_empty() { json!({}) } else { json!({"vulns": ids}) }
                        })
                        .collect();
                    json!({ "results": results })
                } else {
                    let id = path.trim_start_matches("/v1/vulns/");
                    vulns
                        .iter()
                        .map(|(_, v)| v)
                        .find(|v| v["id"] == id)
                        .cloned()
                        .unwrap_or(json!({}))
                };
                let reply = reply.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Stub { api, requests }
    }

    pub(crate) fn client(&self) -> Client {
        Client {
            api: self.api.clone(),
            curl: "curl".into(),
        }
    }

    fn requests(&self) -> Vec<(String, String)> {
        self.requests.lock().unwrap().clone()
    }
}

pub(crate) fn advisory(id: &str, severity: &str) -> Value {
    json!({"id": id, "aliases": [format!("CVE-0000-{}", id.len())], "summary": "Synthetic advisory", "database_specific": {"severity": severity}})
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}");
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn commit(dir: &Path, path: &str, text: &str) -> String {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
    git(dir, &["add", "--", path]);
    git(dir, &["commit", "--quiet", "-m", "Synthetic commit"]);
    git(dir, &["rev-parse", "HEAD"])
}

fn cargo_lock(pins: &[(&str, &str)]) -> String {
    let mut text = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n".to_string();
    for (name, version) in pins {
        text.push_str(&format!(
            "\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
        ));
    }
    text
}

fn enabled() -> Config {
    effective(&Config::default(), &Config::default())
}

#[test]
fn a_new_vulnerable_version_refuses_and_an_old_one_does_not() {
    let repo = temp_repo("advisories-refuse");
    let base = commit(
        &repo,
        "Cargo.lock",
        &cargo_lock(&[("old-bad", "1.0.0"), ("moved", "1.0.0")]),
    );
    let head = commit(
        &repo,
        "Cargo.lock",
        &cargo_lock(&[("old-bad", "1.0.0"), ("moved", "1.0.1")]),
    );
    let stub = Stub::start(vec![
        ("old-bad@1.0.0", advisory("SYNTH-OLD", "CRITICAL")),
        ("moved@1.0.1", advisory("SYNTH-NEW", "HIGH")),
    ]);
    let added = added_packages(&repo, &base, &head).unwrap();
    assert_eq!(added.len(), 1);
    let verdict = evaluate(added, &enabled(), &stub.client());
    let Verdict::Ran {
        blocking, advice, ..
    } = &verdict
    else {
        panic!("{verdict:?}");
    };
    assert_eq!(blocking.len(), 1);
    assert_eq!(blocking[0].id, "SYNTH-NEW");
    assert!(advice.is_empty());
    assert!(blocking_message(blocking).contains("moved@1.0.1 has high advisory SYNTH-NEW"));
    assert_eq!(verdict.record()["result"], "refused");
    // Only the added name and version left the machine; no file text, no repository name.
    let requests = stub.requests();
    let batch = &requests[0];
    assert_eq!(batch.0, "/v1/querybatch");
    assert_eq!(
        serde_json::from_str::<Value>(&batch.1).unwrap(),
        json!({"queries":[{"package":{"ecosystem":"crates.io","name":"moved"},"version":"1.0.1"}]})
    );
    assert!(requests.iter().all(|(_, body)| !body.contains("old-bad")
        && !body.contains("registry+")
        && !body.contains(&repo.display().to_string())));
}

#[test]
fn moderate_and_low_advisories_are_advice() {
    let repo = temp_repo("advisories-advice");
    let lock = |version: &str| {
        format!(
            r#"{{"lockfileVersion":3,"packages":{{"":{{"name":"web"}},"node_modules/left":{{"version":"{version}"}}}}}}"#
        )
    };
    let base = commit(&repo, "web/package-lock.json", &lock("1.0.0"));
    let head = commit(&repo, "web/package-lock.json", &lock("2.0.0"));
    let stub = Stub::start(vec![
        ("left@2.0.0", advisory("SYNTH-MOD", "MODERATE")),
        ("left@2.0.0", advisory("SYNTH-LOW", "LOW")),
    ]);
    let verdict = evaluate(
        added_packages(&repo, &base, &head).unwrap(),
        &enabled(),
        &stub.client(),
    );
    let Verdict::Ran {
        blocking, advice, ..
    } = &verdict
    else {
        panic!("{verdict:?}");
    };
    assert!(blocking.is_empty());
    assert_eq!(advice.len(), 2);
    assert_eq!(verdict.record()["result"], "pass");
}

#[test]
fn an_accepted_advisory_passes_and_is_listed_with_its_reason() {
    let repo = temp_repo("advisories-accept");
    let base = commit(&repo, "yarn.lock", "a@^1:\n  version \"1.0.0\"\n");
    let head = commit(&repo, "yarn.lock", "a@^1:\n  version \"1.0.1\"\n");
    let stub = Stub::start(vec![("a@1.0.1", advisory("SYNTH-ACC", "CRITICAL"))]);
    let working = parse_config(Some(
        br#"{"advisories":{"accept":[{"id":"CVE-0000-9","reason":"Synthetic: the code never calls the affected function."}]}}"#,
    ))
    .unwrap();
    let config = effective(&Config::default(), &working);
    let verdict = evaluate(
        added_packages(&repo, &base, &head).unwrap(),
        &config,
        &stub.client(),
    );
    let Verdict::Ran {
        blocking, accepted, ..
    } = &verdict
    else {
        panic!("{verdict:?}");
    };
    assert!(blocking.is_empty());
    assert_eq!(accepted[0].0.id, "SYNTH-ACC");
    let record = verdict.record();
    assert_eq!(
        record["accepted"][0]["reason"],
        "Synthetic: the code never calls the affected function."
    );
}

#[test]
fn offline_gives_not_run_with_a_reason() {
    let repo = temp_repo("advisories-offline");
    let base = commit(
        &repo,
        "pnpm-lock.yaml",
        "packages:\n  /a@1.0.0:\n    resolution: {}\n",
    );
    let head = commit(
        &repo,
        "pnpm-lock.yaml",
        "packages:\n  /a@1.0.1:\n    resolution: {}\n",
    );
    // Bind and drop a port, so nothing listens there.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let client = Client {
        api: format!("http://127.0.0.1:{port}"),
        curl: "curl".into(),
    };
    let verdict = evaluate(
        added_packages(&repo, &base, &head).unwrap(),
        &enabled(),
        &client,
    );
    let Verdict::NotRun { reason } = &verdict else {
        panic!("{verdict:?}");
    };
    assert!(reason.contains("could not be reached"), "{reason}");
    assert_eq!(verdict.record()["result"], "not-run");
}

#[test]
fn only_the_run_base_can_turn_the_check_off() {
    let off = parse_config(Some(br#"{"advisories":{"enabled":false}}"#)).unwrap();
    assert_eq!(effective(&Config::default(), &off).enabled, Some(true));
    let config = effective(&off, &Config::default());
    // The client is never called: an unusable curl would fail if it were.
    let client = Client {
        api: "https://127.0.0.1".into(),
        curl: "/nonexistent/curl".into(),
    };
    let package = Package {
        ecosystem: lockfiles::Ecosystem::Npm,
        name: "a".into(),
        version: "1.0.0".into(),
    };
    let Verdict::NotRun { reason } = evaluate(vec![package], &config, &client) else {
        panic!("a disabled check must not run");
    };
    assert!(reason.contains("advisories.enabled"), "{reason}");
}

#[test]
fn no_added_versions_makes_no_request() {
    let client = Client {
        api: "https://127.0.0.1".into(),
        curl: "/nonexistent/curl".into(),
    };
    let verdict = evaluate(vec![], &enabled(), &client);
    assert!(matches!(verdict, Verdict::Ran { ref blocking, .. } if blocking.is_empty()));
}

#[test]
fn config_refuses_bad_entries() {
    for bad in [
        r#"{"advisories":[]}"#,
        r#"{"advisories":{"enabled":"no"}}"#,
        r#"{"advisories":{"accept":[{"id":"X"}]}}"#,
        r#"{"advisories":{"accept":[{"id":"X","reason":"  "}]}}"#,
        r#"{"advisories":{"accept":[{"id":"X","reason":"r","by":"me"}]}}"#,
        r#"{"advisories":{"mode":"strict"}}"#,
    ] {
        let error = parse_config(Some(bad.as_bytes())).unwrap_err();
        assert_eq!(error.code, "config", "{bad}");
    }
    assert_eq!(parse_config(None).unwrap(), Config::default());
    assert_eq!(parse_config(Some(b"{}")).unwrap(), Config::default());
}
