use crate::support::repo;
use adlc_evidence::{GitHub, HostVerifier, Secret};
use std::{
    io::{Read, Write},
    net::TcpListener,
};

fn fake(status: u16, body: String, echo: bool) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    let task = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut b = [0];
            socket.read_exact(&mut b).unwrap();
            request.push(b[0]);
        }
        let request = String::from_utf8(request).unwrap();
        assert!(request.starts_with(&format!(
            "GET /repos/example/project/commits/{} ",
            "a".repeat(40)
        )));
        let body = if echo { request } else { body };
        write!(
            socket,
            "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    (api, task)
}
fn payload() -> serde_json::Value {
    serde_json::json!({"sha":"a".repeat(40),"commit":{"committer":{"email":"a@example.org"},"verification":{"verified":true,"reason":"valid"}}})
}

#[test]
fn github_fails_closed_on_null_or_missing_fields() {
    for (parent, field) in [
        ("/commit/verification", "verified"),
        ("/commit/verification", "reason"),
        ("/commit/committer", "email"),
        ("/commit", "committer"),
    ] {
        for missing in [false, true] {
            let mut body = payload();
            let object = body.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            if missing {
                object.remove(field);
            } else {
                object.insert(field.into(), serde_json::Value::Null);
            }
            // The server accepts exactly one request; joining also proves it was used.
            let (api, task) = fake(200, body.to_string(), false);
            let host = GitHub::new(
                api,
                "example/project".into(),
                Secret::new("synthetic".into()),
            )
            .unwrap();
            let error = host.verify(&"a".repeat(40)).unwrap_err();
            assert_eq!(
                error.message,
                "GitHub returned missing or mistyped verification fields."
            );
            task.join().unwrap();
        }
    }
}
#[test]
fn github_parses_200_and_fails_closed() {
    let good = payload();
    let mut missing = good.clone();
    missing["commit"]
        .as_object_mut()
        .unwrap()
        .remove("verification");
    let mut mistyped = good.clone();
    mistyped["commit"]["verification"]["verified"] = serde_json::json!("true");
    let mut wrong = good.clone();
    wrong["sha"] = serde_json::json!("b".repeat(40));
    for (status, body, succeeds) in [
        (200, good.to_string(), true),
        (404, good.to_string(), false),
        (500, good.to_string(), false),
        (200, "<html>no</html>".into(), false),
        (200, "{".into(), false),
        (200, missing.to_string(), false),
        (200, mistyped.to_string(), false),
        (200, wrong.to_string(), false),
    ] {
        let (api, task) = fake(status, body, false);
        let host = GitHub::new(
            api,
            "example/project".into(),
            Secret::new("synthetic".into()),
        )
        .unwrap();
        let result = host.verify(&"a".repeat(40));
        assert_eq!(result.is_ok(), succeeds, "{result:?}");
        if let Ok(v) = result {
            assert_eq!(
                adlc_evidence::judge(
                    &v,
                    &adlc_evidence::Domain::parse("example.org").unwrap(),
                    "build",
                    "run"
                ),
                adlc_evidence::Outcome::Certified
            );
        }
        task.join().unwrap();
    }
}
#[test]
fn echoed_authorization_is_scrubbed_from_errors_and_debug() {
    let token = ["gh", "p_", &"x".repeat(36)].concat();
    let (api, task) = fake(500, String::new(), true);
    let host = GitHub::new(api, "example/project".into(), Secret::new(token.clone())).unwrap();
    assert!(!format!("{host:?}").contains(&token));
    let error = host.verify(&"a".repeat(40)).unwrap_err();
    assert!(!format!("{error} {error:?}").contains(&token));
    assert_eq!(
        Secret::new(token.clone()).scrub(&format!("before {token} after")),
        "before *** after"
    );
    task.join().unwrap();
}

#[test]
fn token_is_absent_from_stdout_stderr_and_log() {
    let token = ["gh", "p_", &"z".repeat(36)].concat();
    if let Some(dir) = std::env::var_os("ADLC_TOKEN_TEST_OUTPUT") {
        let (api, task) = fake(500, String::new(), true);
        let host = GitHub::new(api, "example/project".into(), Secret::new(token.clone())).unwrap();
        let error = host.verify(&"a".repeat(40)).unwrap_err();
        println!("{error}");
        eprintln!("{host:?} {error:?}");
        std::fs::write(
            std::path::PathBuf::from(dir).join("log.jsonl"),
            serde_json::json!({"error":error.to_string(),"debug":format!("{error:?}")}).to_string(),
        )
        .unwrap();
        task.join().unwrap();
        return;
    }
    let dir = repo::Repo::empty();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "github::token_is_absent_from_stdout_stderr_and_log",
            "--nocapture",
        ])
        .env("ADLC_TOKEN_TEST_OUTPUT", &dir.0)
        .output()
        .unwrap();
    assert!(output.status.success());
    adlc_conformance::test_env::assert_ran_one_test(&output);
    for bytes in [
        output.stdout,
        output.stderr,
        std::fs::read(dir.0.join("log.jsonl")).unwrap(),
    ] {
        assert!(!String::from_utf8_lossy(&bytes).contains(&token));
    }
}

#[cfg(unix)]
#[test]
fn token_is_not_in_curl_argv() {
    if let Some(dir) = std::env::var_os("ADLC_ARGV_TEST_OUTPUT") {
        let token = ["gh", "p_", &"y".repeat(36)].concat();
        let host = GitHub::new(
            "https://api.github.com".into(),
            "example/project".into(),
            Secret::new(token.clone()),
        )
        .unwrap();
        assert!(host.verify(&"a".repeat(40)).is_err());
        let args = std::fs::read_to_string(std::path::PathBuf::from(dir).join("argv")).unwrap();
        assert!(!args.contains(&token));
        assert!(args.contains("@-"));
        return;
    }
    let dir = repo::Repo::empty();
    let curl = dir.0.join("curl");
    repo::write_executable(
        &curl,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$ADLC_ARGV_TEST_OUTPUT/argv\"\ncat > /dev/null\nprintf '\\n500'\n",
        0o700,
    );
    let path = format!("{}:{}", dir.0.display(), std::env::var("PATH").unwrap());
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "github::token_is_not_in_curl_argv",
            "--nocapture",
        ])
        .env("ADLC_ARGV_TEST_OUTPUT", &dir.0)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
}
#[test]
fn github_rejects_unsafe_transport_and_repository() {
    for api in [
        "http://example.org",
        "http://127.0.0.1.attacker.example",
        "https://example.org/path?secret=x",
    ] {
        assert!(
            GitHub::new(
                api.into(),
                "example/project".into(),
                Secret::new("synthetic".into())
            )
            .is_err()
        );
    }
    assert!(
        GitHub::new(
            "https://api.github.com".into(),
            "../project".into(),
            Secret::new("synthetic".into())
        )
        .is_err()
    );
}
