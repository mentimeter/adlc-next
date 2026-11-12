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
    task.join().unwrap();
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
