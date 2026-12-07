use crate::support;
use adlc_models::*;
use serde_json::{Value, json};
use std::sync::{Arc, Barrier};

#[test]
fn provider_types_are_send_and_sync() {
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn Provider>();
    assert_send_sync::<GatewayProvider>();
    assert_send_sync::<ScriptedProvider>();
}

#[test]
fn gateway_calls_run_from_several_threads() {
    if std::process::Command::new("curl")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let stub = stub::Stub::start(
        (0..4)
            .map(|_| stub::Response::json(200, support::completion()))
            .collect(),
    );
    let provider = Arc::new(
        GatewayProvider::new(ApiKey::new(support::secret()).unwrap(), &stub.url()).unwrap(),
    );
    let barrier = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let provider = provider.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                provider.send(&support::request()).unwrap()
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap().answer, json!({"answer":"pong"}));
    }
    assert_eq!(stub.requests().len(), 4);
}

#[test]
fn parallel_role_calls_append_whole_spend_lines() {
    let provider = Arc::new(ScriptedProvider::new(
        (0..4).map(|_| Ok(support::reply(Some(0.1)))).collect(),
    ));
    let (_dir, path) = support::spend_path();
    let barrier = Arc::new(Barrier::new(4));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let provider = provider.clone();
            let path = path.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                call_role(
                    provider.as_ref(),
                    &resolve(&support::config(), &Role::Judge),
                    "parallel",
                    "packet",
                    json!({}),
                    Some(&path),
                )
                .unwrap();
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let lines = std::fs::read_to_string(&path).unwrap();
    assert_eq!(lines.lines().count(), 4);
    for line in lines.lines() {
        let value: Value = serde_json::from_str(line).unwrap();
        assert_eq!(value["role"], "judge");
    }
    assert_eq!(summary(&path).unwrap().run.calls, 4);
    assert_eq!(provider.requests().len(), 4);
}
