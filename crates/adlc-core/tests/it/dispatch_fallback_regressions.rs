use crate::support;

use adlc_core::{
    engine::Engine,
    steps::{CheckCtx, Dispatch, Outcome, Step, StepTable},
};
use adlc_models::stub::{Response, Stub};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

fn planner(_: &CheckCtx) -> Option<Dispatch> {
    Some(Dispatch {
        role: "planner".into(),
        model: None,
        effort: None,
        brief: "Plan the change.",
        input: None,
    })
}

fn engine(repo: &Path) -> Engine {
    Engine::new(
        repo.to_path_buf(),
        StepTable::new(vec![Step {
            id: "plan",
            instruction: "Plan.",
            may_write: &[],
            why: "Test dispatch.",
            check: |_| Outcome::Continue,
            dispatch: Some(planner),
        }])
        .unwrap(),
    )
}

fn repo(first: &str) -> adlc_conformance::fixture::Scratch {
    let repo = support::scratch_repo("fallback-regression");
    let output = adlc_conformance::test_env::git()
        .current_dir(&repo)
        .args([
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-qm",
            "Fixture base",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    std::fs::write(
        repo.join(".adlc/config.json"),
        json!({"signing":{"mode":"unsigned"},"models":{
            "strengths":{"mid":[first,"other/second"]},"roles":{"planner":"mid"}
        }})
        .to_string(),
    )
    .unwrap();
    repo
}

fn start(engine: &Engine, harness: Value) -> Value {
    engine.handle(
        &json!({"session":"fixture", "op":"start", "request":"Synthetic change",
        "capabilities":{"modelPerDispatch":true}, "harness":harness}),
    )
}

fn gateway() -> Value {
    json!({"modelNaming":"gateway", "agents":["general"], "defaultAgent":"general"})
}

// Like the reviewer test in dispatch_fallback.rs, these use a child to isolate
// process-wide provider settings from parallel tests while exercising the engine in-process.
fn child(name: &str, url: &str, key: &str) {
    let result = adlc_conformance::core::isolated_command(std::env::current_exe().unwrap())
        .args([
            "--exact",
            format!("dispatch_fallback_regressions::{name}").as_str(),
            "--nocapture",
        ])
        .env("ADLC_FALLBACK_REGRESSION_CHILD", "1")
        .env("ADLC_AI_GATEWAY_URL", url)
        .env("AI_GATEWAY_API_KEY", key)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&result);
}

fn in_child() -> bool {
    std::env::var_os("ADLC_FALLBACK_REGRESSION_CHILD").is_some()
}
fn key() -> String {
    ["fixture", "key"].join("-")
}
fn catalogue() -> Response {
    Response::json(200, json!({"data":[{"id":"other/second"}]}))
}

#[test]
fn dispatch_leaves_the_catalogue_to_longer_discovery() {
    if in_child() {
        let repo = repo("acme/first");
        let engine = engine(&repo);
        let reply = start(&engine, gateway());
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["dispatch"]["model"], "acme/first");
        let started = Instant::now();
        let repeat = engine.handle(&json!({"session":"fixture", "op":"next"}));
        assert_eq!(repeat["dispatch"]["model"], "acme/first");
        // The parent counts the catalogue requests: dispatch asks none. This bound only catches
        // a dispatch that waits on discovery.
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        let provider = adlc_models::GatewayProvider::from_env().unwrap();
        let models = provider
            .catalogue()
            .expect("longer discovery must retry the catalogue");
        assert!(models.contains(adlc_models::JEV));
        return;
    }
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let requests = Arc::new(AtomicUsize::new(0));
    let thread = {
        let stop = stop.clone();
        let requests = requests.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // On Windows an accepted socket inherits the listener's non-blocking
                        // mode. A read before the request arrives then ends at once, and the
                        // close with the request unread aborts the client's connection.
                        stream.set_nonblocking(false).unwrap();
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                                break;
                            }
                        }
                        let n = requests.fetch_add(1, Ordering::Relaxed);
                        if n == 0 {
                            std::thread::sleep(Duration::from_millis(2300));
                        }
                        let body = json!({"data":[{"id":adlc_models::JEV}]}).to_string();
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        })
    };
    let result = std::panic::catch_unwind(|| {
        child(
            "dispatch_leaves_the_catalogue_to_longer_discovery",
            &url,
            &key(),
        )
    });
    stop.store(true, Ordering::Relaxed);
    thread.join().unwrap();
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
    // Only the explicit catalogue call asks: step dispatch makes no catalogue lookup.
    assert_eq!(requests.load(Ordering::Relaxed), 1);
}

#[test]
fn fallback_log_failure_keeps_original_dispatch() {
    if in_child() {
        let repo = repo("acme/first");
        let engine = engine(&repo);
        // Start without naming, then build the packet with a log that cannot be written.
        let reply = engine.handle(&json!({"session":"fixture", "op":"start", "request":"Synthetic change", "capabilities":{"modelPerDispatch":true}}));
        assert_eq!(reply["ok"], true, "{reply}");
        let git = adlc_core::git::discover(&repo).unwrap();
        let run = reply["run"].as_str().unwrap();
        let mut state = adlc_core::state::load(&git.common_dir, run).unwrap();
        state.harness = Some(gateway());
        let log = adlc_core::state::run_dir(&git.common_dir, run).join("log.jsonl");
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        let packet = engine
            .packet(&state, &git)
            .expect("an unwritable log must not refuse the packet");
        assert_eq!(packet["dispatch"]["model"], "acme/first");
        assert!(packet["dispatch"]["note"].is_null());
        return;
    }
    let stub = Stub::with_catalogue(vec![], catalogue());
    child(
        "fallback_log_failure_keeps_original_dispatch",
        &stub.url(),
        &key(),
    );
    assert_eq!(stub.catalogue_requests().len(), 0);
}

#[test]
fn an_unlisted_model_keeps_its_dispatch_without_a_catalogue_note() {
    if in_child() {
        let repo = repo("acme/first");
        let reply = start(&engine(&repo), gateway());
        assert_eq!(reply["dispatch"]["model"], "acme/first", "{reply}");
        assert!(reply["dispatch"]["note"].is_null(), "{reply}");
        return;
    }
    let stub = Stub::with_catalogue(vec![], catalogue());
    child(
        "an_unlisted_model_keeps_its_dispatch_without_a_catalogue_note",
        &stub.url(),
        &key(),
    );
    assert_eq!(stub.catalogue_requests().len(), 0);
}

#[test]
fn gateway_without_model_per_dispatch_is_unmapped_and_makes_no_get() {
    if in_child() {
        let repo = repo("acme/first");
        let reply = engine(&repo).handle(
            &json!({"session":"fixture", "op":"start", "request":"Synthetic change",
            "capabilities":{"modelPerDispatch":false}, "harness":gateway()}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["dispatch"]["model"].is_null(), "{reply}");
        assert!(
            reply["dispatch"]["unmapped"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["field"] == "model")
        );
        return;
    }
    let stub = Stub::with_catalogue(vec![], catalogue());
    child(
        "gateway_without_model_per_dispatch_is_unmapped_and_makes_no_get",
        &stub.url(),
        &key(),
    );
    assert_eq!(stub.catalogue_requests().len(), 0);
}
