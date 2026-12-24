//! Contract §8, "Route variables": a run refuses route variables that changed after start.

use crate::support;

use serde_json::Value;
use std::path::Path;
use support::scratch_repo;

/// Runs `adlc-next args` in `repo` with `env`; returns the exit code and the parsed reply.
fn run(repo: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, Value) {
    let mut command = support::command();
    command
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env(adlc_core::routes::TEST_PIN_ENV, "1")
        .args(args)
        .current_dir(repo);
    for (name, value) in env {
        command.env(name, value);
    }
    let out = command.output().expect("cannot run adlc-next");
    let code = out.status.code().expect("exit code");
    let reply = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (code, reply)
}

#[test]
fn a_run_refuses_route_variables_that_changed_after_start() {
    let repo = scratch_repo("route-pin");
    let key = ["synthetic", "gateway", "key"].join("-");
    let started_with = [("AI_GATEWAY_API_KEY", key.as_str())];
    let (code, started) = run(&repo, &["start", "Export rows"], &started_with);
    assert_eq!(code, 0, "{started}");
    let state = std::fs::read_to_string(
        repo.join(".git/adlc-next/runs")
            .join(started["run"].as_str().unwrap())
            .join("state.json"),
    )
    .unwrap();
    assert!(!state.contains(&key), "the run state must not hold the key");
    let held: Value = serde_json::from_str(&state).unwrap();
    assert!(
        held["routes"].get("AI_GATEWAY_API_KEY").is_none(),
        "the run pin leaves out secrets: {held}"
    );

    let own_curl = repo.join("own-curl");
    let own_curl = own_curl.to_str().unwrap();
    for (env, name) in [
        // The agent's own curl program.
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("ADLC_CURL", own_curl),
            ],
            "ADLC_CURL",
        ),
        // A local stand-in for the GitHub API.
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("GITHUB_API_URL", "https://127.0.0.1:9/api/v3"),
            ],
            "GITHUB_API_URL",
        ),
        // Programs that were unset at start stay unset.
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("ADLC_NEXT_CARGO_TEST_WRAPPER", own_curl),
            ],
            "ADLC_NEXT_CARGO_TEST_WRAPPER",
        ),
        (
            vec![
                ("AI_GATEWAY_API_KEY", key.as_str()),
                ("ADLC_NEXT_NOTIFIER", own_curl),
            ],
            "ADLC_NEXT_NOTIFIER",
        ),
    ] {
        for op in ["next", "done"] {
            let (code, reply) = run(&repo, &[op], &env);
            assert_ne!(code, 0, "{op}: {reply}");
            assert_eq!(reply["refusal"]["code"], "route-changed", "{op}: {reply}");
            assert!(
                reply["refusal"]["message"].as_str().unwrap().contains(name),
                "{op}: {reply}"
            );
        }
        // Status stays open, so the person can see and stop the run.
        let (code, reply) = run(&repo, &["status"], &env);
        assert_eq!(code, 0, "{reply}");
    }
    // The start values pass the pin.
    let (_, reply) = run(&repo, &["next"], &started_with);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
}

#[test]
fn a_test_build_pins_only_when_the_test_asks() {
    let repo = scratch_repo("route-pin-off");
    let out = support::command()
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .args(["start", "Export rows"])
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let (_, reply) = run(&repo, &["next"], &[("ADLC_CURL", "/tmp/own-curl")]);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
}

#[test]
fn a_run_refuses_a_curl_proxy_ca_or_gh_login_that_changed_after_start() {
    let repo = scratch_repo("route-pin-transport");
    let key = ["synthetic", "gateway", "key"].join("-");
    let started_with = [("AI_GATEWAY_API_KEY", key.as_str())];
    let (code, started) = run(&repo, &["start", "Export rows"], &started_with);
    assert_eq!(code, 0, "{started}");

    // An own curl placed before every folder of the search path.
    let own = repo.join(".git").join("own-bin");
    std::fs::create_dir_all(&own).unwrap();
    let curl = own.join(if cfg!(windows) { "curl.exe" } else { "curl" });
    std::fs::write(&curl, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let earlier =
        std::env::join_paths(std::iter::once(own.clone()).chain(std::env::split_paths(&path)))
            .unwrap()
            .into_string()
            .unwrap();
    let own_dir = own.to_str().unwrap();
    for (extra, name) in [
        (("PATH", earlier.as_str()), "curl-program"),
        (("HTTPS_PROXY", "http://127.0.0.1:9"), "HTTPS_PROXY"),
        (("CURL_CA_BUNDLE", own_dir), "CURL_CA_BUNDLE"),
        (("SSL_CERT_DIR", own_dir), "SSL_CERT_DIR"),
        (("XDG_CONFIG_HOME", own_dir), "XDG_CONFIG_HOME"),
    ] {
        let env = [started_with[0], extra];
        for op in ["next", "done"] {
            let (code, reply) = run(&repo, &[op], &env);
            assert_ne!(code, 0, "{op}: {reply}");
            assert_eq!(reply["refusal"]["code"], "route-changed", "{op}: {reply}");
            assert!(
                reply["refusal"]["message"].as_str().unwrap().contains(name),
                "{op}: {reply}"
            );
        }
    }
    // The start values pass the pin.
    let (_, reply) = run(&repo, &["next"], &started_with);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
}

#[test]
fn a_run_survives_new_credentials_and_refuses_a_new_proxy_address() {
    let repo = scratch_repo("route-pin-proxy");
    // Keys, tokens and proxy credentials are built at run time, so no file holds a
    // credential-shaped string.
    let key = ["synthetic", "gateway", "key"].join("-");
    let token = ["synthetic", "github", "token"].join("-");
    let proxy = |token: &str, address: &str| {
        format!(
            "http://agent:{}@{address}",
            ["synthetic", "proxy", token].join("-")
        )
    };
    let started = proxy("one", "127.0.0.1:9");
    let (code, reply) = run(
        &repo,
        &["start", "Export rows"],
        &[("HTTPS_PROXY", &started)],
    );
    assert_eq!(code, 0, "{reply}");
    let state_path = repo
        .join(".git/adlc-next/runs")
        .join(reply["run"].as_str().unwrap())
        .join("state.json");
    let state = std::fs::read_to_string(&state_path).unwrap();
    assert!(
        !state.contains("synthetic-proxy"),
        "the run state must not hold the proxy token"
    );

    // The owner or the platform changes credentials during a wait. A credential proves who
    // calls; it does not choose where the call goes.
    let rotated = proxy("two", "127.0.0.1:9");
    for env in [
        vec![("HTTPS_PROXY", rotated.as_str())],
        vec![("HTTPS_PROXY", &started), ("AI_GATEWAY_API_KEY", &key)],
        vec![("HTTPS_PROXY", &started), ("ADLC_JUDGE_API_KEY", &key)],
        vec![("HTTPS_PROXY", &started), ("GH_TOKEN", &token)],
        vec![("HTTPS_PROXY", &started), ("GITHUB_TOKEN", &token)],
    ] {
        let (_, reply) = run(&repo, &["next"], &env);
        assert_ne!(
            reply["refusal"]["code"], "route-changed",
            "{env:?}: {reply}"
        );
    }

    // A pin from an older core holds the presence of secrets. Their removal does not refuse.
    let mut held: Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    held["routes"]["AI_GATEWAY_API_KEY"] = Value::Bool(true);
    held["routes"]["GH_TOKEN"] = Value::Bool(true);
    std::fs::write(&state_path, held.to_string()).unwrap();
    let (_, reply) = run(&repo, &["next"], &[("HTTPS_PROXY", &started)]);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");

    for (address, part) in [
        ("127.0.0.1:10", "HTTPS_PROXY (port)"),
        ("127.0.0.2:9", "HTTPS_PROXY (host)"),
    ] {
        let moved = proxy("one", address);
        for op in ["next", "done"] {
            let (code, reply) = run(
                &repo,
                &[op],
                &[("AI_GATEWAY_API_KEY", &key), ("HTTPS_PROXY", &moved)],
            );
            assert_ne!(code, 0, "{op}: {reply}");
            assert_eq!(reply["refusal"]["code"], "route-changed", "{op}: {reply}");
            let text = reply["refusal"].to_string();
            assert!(text.contains(part), "{op}: {reply}");
            assert!(!text.contains("synthetic"), "{op}: {reply}");
        }
    }
}

/// Sends one request to `adlc-next serve` in `repo` with `env`, as the harness plugin does;
/// returns the reply.
fn serve(repo: &Path, request: Value, env: &[(&str, &str)]) -> Value {
    use std::io::Write;
    let mut command = support::command();
    command
        .env("ADLC_NEXT_STEP_TABLE", "stubs")
        .env(adlc_core::routes::TEST_PIN_ENV, "1")
        .arg("serve")
        .current_dir(repo)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    for (name, value) in env {
        command.env(name, value);
    }
    let mut child = command.spawn().expect("cannot run adlc-next serve");
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{request}").unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .unwrap_or(Value::Null)
}

/// A scratch repository whose base config holds `gates` as its `humanGates` section.
fn repo_with_gates(label: &str, gates: Value) -> adlc_conformance::fixture::Scratch {
    let repo = scratch_repo(label);
    let git = |args: &[&str]| {
        let out = adlc_conformance::test_env::git()
            .current_dir(&repo.path)
            .env("HOME", &repo.path)
            .env("USERPROFILE", &repo.path)
            .env("GIT_CONFIG_GLOBAL", repo.join("no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["config", "user.name", "Synthetic"]);
    git(&["config", "user.email", "a@example.org"]);
    std::fs::create_dir_all(repo.join(".adlc")).unwrap();
    let config = serde_json::json!({
        "signing": {"mode": "unsigned", "emailDomain": "example.org"},
        "test": {"command": "npm test"},
        "humanGates": gates,
    });
    std::fs::write(repo.join(".adlc/config.json"), config.to_string()).unwrap();
    git(&["add", "--", ".adlc/config.json"]);
    git(&["commit", "--no-gpg-sign", "-m", "base"]);
    repo
}

/// The pairs of `owned` as borrowed names and values.
fn borrow<'a>(owned: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    owned
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect()
}

/// The re-pin question id that a `route-changed` refusal names, if any.
fn offered(reply: &Value) -> Option<String> {
    let next = reply["refusal"]["next"].as_str()?;
    let at = next.find(adlc_core::routes::REPIN_PREFIX)?;
    Some(next[at..at + 19].to_string())
}

/// The proxy addresses that a `route-changed` refusal offers for a new address.
fn expected_addresses(address: &str) -> Vec<String> {
    let mut found = vec![format!("HTTPS_PROXY={address}")];
    if cfg!(windows) {
        found.push(format!("https_proxy={address}"));
    }
    found
}

/// Every new proxy address that a `route-changed` refusal offers, as `NAME=address`.
fn addresses(reply: &Value) -> Vec<String> {
    let next = reply["refusal"]["next"].as_str().unwrap_or_default();
    let command = next
        .split("`adlc-next repin --run ")
        .nth(1)
        .and_then(|rest| rest.split('`').next())
        .unwrap_or_default();
    command
        .split(" --address ")
        .skip(1)
        .filter_map(|part| part.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

fn state(repo: &Path, run: &str) -> Value {
    let text = std::fs::read_to_string(
        repo.join(".git/adlc-next/runs")
            .join(run)
            .join("state.json"),
    )
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn relay(repo: &Path, session: &str, question: &str, env: &[(&str, &str)]) -> Value {
    serve(
        repo,
        serde_json::json!({"session": session, "op": "approve", "question": question,
            "reply": "Yes, the proxy port moved, re-pin the run"}),
        env,
    )
}

#[test]
fn the_owner_re_pins_a_new_proxy_port_and_a_later_change_refuses_again() {
    let repo = repo_with_gates(
        "route-repin",
        serde_json::json!({"chatApproval": "allowed"}),
    );
    let key = ["synthetic", "gateway", "key"].join("-");
    let at = |port: &str| format!("http://127.0.0.1:{port}");
    let (nine, ten, eleven) = (at("9"), at("10"), at("11"));
    let with = |proxy: &str| {
        vec![
            ("AI_GATEWAY_API_KEY", key.clone()),
            ("HTTPS_PROXY", proxy.to_string()),
        ]
    };
    let (start_env, moved_env, later_env) = (with(&nine), with(&ten), with(&eleven));
    let (code, started) = run(&repo, &["start", "Export rows"], &borrow(&start_env));
    assert_eq!(code, 0, "{started}");
    let run_id = started["run"].as_str().unwrap().to_string();

    // The platform moves the proxy port. Every call refuses and names the owner's re-pin.
    let (code, refused) = run(&repo, &["next"], &borrow(&moved_env));
    assert_ne!(code, 0, "{refused}");
    assert_eq!(refused["refusal"]["code"], "route-changed", "{refused}");
    let question = offered(&refused).expect("a re-pin offer");
    let next = refused["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("stops this run"), "{next}");
    assert!(next.contains("adlc-next repin"), "{next}");
    assert!(
        next.contains("--address HTTPS_PROXY=http://127.0.0.1:10"),
        "{next}"
    );
    let st = state(&repo, &run_id);
    assert_eq!(st["routesPending"]["question"], question.as_str(), "{st}");

    // The agent cannot re-pin: its shell has no terminal, an answer is refused before it is
    // read, a proxy cannot act for approve, and another session does not hold the run.
    let (code, reply) = run(
        &repo,
        &["repin", "--address", "HTTPS_PROXY=http://127.0.0.1:10"],
        &borrow(&moved_env),
    );
    assert_ne!(code, 0, "{reply}");
    assert_eq!(reply["refusal"]["code"], "person-repin-required", "{reply}");
    let reply = serve(
        &repo,
        serde_json::json!({"session": "cli", "op": "answer", "question": question, "text": "repin"}),
        &borrow(&moved_env),
    );
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");
    let reply = serve(
        &repo,
        serde_json::json!({"session": "cli", "op": "approve", "question": question,
            "source": "proxy", "proxy": "advisor session"}),
        &borrow(&moved_env),
    );
    assert_ne!(reply["ok"], true, "{reply}");
    let reply = relay(&repo, "another-session", &question, &borrow(&moved_env));
    assert_eq!(reply["refusal"]["code"], "repin-session", "{reply}");
    // A relaying call must carry the offered values.
    let reply = relay(&repo, "cli", &question, &borrow(&later_env));
    assert_eq!(reply["refusal"]["code"], "repin-stale", "{reply}");
    let (_, reply) = run(&repo, &["next"], &borrow(&moved_env));
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");
    assert!(state(&repo, &run_id).get("routeRepins").is_none());

    // The owner accepts in the chat, which the run base allows.
    let reply = relay(&repo, "cli", &question, &borrow(&moved_env));
    assert_eq!(reply["ok"], true, "{reply}");
    let (_, reply) = run(&repo, &["next"], &borrow(&moved_env));
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
    let st = state(&repo, &run_id);
    assert!(st.get("routesPending").is_none(), "{st}");
    let repins = st["routeRepins"].as_array().unwrap();
    assert_eq!(repins.len(), 1, "{st}");
    assert_eq!(repins[0]["question"], question.as_str());
    assert_eq!(repins[0]["route"], "chat");
    let expected_changed = if cfg!(windows) {
        serde_json::json!(["HTTPS_PROXY (port)", "https_proxy (port)"])
    } else {
        serde_json::json!(["HTTPS_PROXY (port)"])
    };
    assert_eq!(repins[0]["changed"], expected_changed);
    assert_ne!(repins[0]["from"], repins[0]["to"]);
    assert!(!st.to_string().contains("127.0.0.1"), "{st}");
    let log = std::fs::read_to_string(
        repo.join(".git/adlc-next/runs")
            .join(&run_id)
            .join("log.jsonl"),
    )
    .unwrap();
    assert!(log.contains("\"route-repin\""), "{log}");
    // A decision counts once.
    let reply = relay(&repo, "cli", &question, &borrow(&moved_env));
    assert_eq!(reply["refusal"]["code"], "no-repin", "{reply}");

    // A second change refuses again, with a new offer. The first decision does not cover it.
    let (_, refused) = run(&repo, &["next"], &borrow(&later_env));
    assert_eq!(refused["refusal"]["code"], "route-changed", "{refused}");
    let second = offered(&refused).expect("a second re-pin offer");
    assert_ne!(second, question);
    let reply = relay(&repo, "cli", &question, &borrow(&later_env));
    assert_eq!(reply["refusal"]["code"], "repin-stale", "{reply}");
    // The start values are no longer the pin.
    let (_, reply) = run(&repo, &["next"], &borrow(&start_env));
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");
    // Other changes keep today's refusal, with no offer.
    let mut ca = later_env.clone();
    ca.push((
        "CURL_CA_BUNDLE",
        repo.join("own-ca").to_str().unwrap().to_string(),
    ));
    let (_, refused) = run(&repo, &["next"], &borrow(&ca));
    assert_eq!(refused["refusal"]["code"], "route-changed", "{refused}");
    assert_eq!(offered(&refused), None, "{refused}");
    assert!(state(&repo, &run_id).get("routesPending").is_none());
}

/// A relayed re-pin needs a base that allows chat approval. An opted-in leader chat accepts
/// the offer in the owner's place where the base allows leader answers (contract §12, "Leader
/// answers"); the re-pin is then the leader's.
#[test]
fn a_relayed_re_pin_needs_a_base_that_allows_chat_approval() {
    // (label, humanGates, the leader answers in place of the relay)
    for (label, gates, leader) in [
        (
            "route-repin-off",
            serde_json::json!({"chatApproval": "off"}),
            false,
        ),
        (
            "route-repin-leader",
            serde_json::json!({"chatApproval": "off", "leaderAnswers": "allowed"}),
            true,
        ),
    ] {
        let repo = repo_with_gates(label, gates);
        let at = |port: &str| format!("http://127.0.0.1:{port}");
        let (nine, ten) = (at("9"), at("10"));
        let moved = [("HTTPS_PROXY", ten.as_str())];
        for request in [
            serde_json::json!({"op":"tool-before","session":"leader","parentSession":null,"tool":"read","args":{}}),
            serde_json::json!({"op":"tool-before","session":"cli","parentSession":null,"leaderSession":"leader","tool":"read","args":{}}),
        ] {
            let linked = serve(&repo, request, &[("HTTPS_PROXY", &nine)]);
            assert_eq!(linked["ok"], true, "{label}: {linked}");
        }
        let (code, started) = run(&repo, &["start", "Export rows"], &[("HTTPS_PROXY", &nine)]);
        assert_eq!(code, 0, "{label}: {started}");
        let run_id = started["run"].as_str().unwrap().to_string();
        let (_, refused) = run(&repo, &["next"], &moved);
        let question = offered(&refused).expect("a re-pin offer");
        let reply = relay(&repo, "cli", &question, &moved);
        assert_eq!(
            reply["refusal"]["code"], "chat-approval-off",
            "{label}: {reply}"
        );
        if leader {
            let page = serve(
                &repo,
                serde_json::json!({"op":"confirm","session":"leader","kind":"leader-answers","params":{"run":run_id,"value":"all"},"reason":"Let me answer the child run's waits"}),
                &moved,
            );
            assert_eq!(page["ok"], true, "{label}: {page}");
            let git = adlc_core::git::discover(&repo.path).unwrap();
            let on = adlc_core::approve::chat(
                &git,
                &serde_json::json!({"session":"leader","tool":"openchamber_render","input":page["confirmPage"],"data":{"button":"Yes, let the leader chat answer"},"nonces":[page["forward"]]}),
            );
            assert_eq!(on["ok"], true, "{label}: {on}");
            let offered = addresses(&refused);
            assert_eq!(offered, expected_addresses(&ten), "{label}: {refused}");
            let reply = serve(
                &repo,
                serde_json::json!({"op":"leader-answer","session":"leader","reason":"The platform moved the proxy port.","params":{"run":run_id,"action":"confirm","kind":"repin","params":{"run":run_id,"addresses":offered}}}),
                &moved,
            );
            assert_eq!(reply["ok"], true, "{label}: {reply}");
            let st = state(&repo, &run_id);
            assert_eq!(st["routeRepins"][0]["route"], "leader", "{label}: {st}");
            assert_eq!(st["routeRepins"][0]["session"], "leader", "{label}: {st}");
            assert_eq!(st["leaderDecisions"][0]["action"], "repin", "{label}: {st}");
            let (_, reply) = run(&repo, &["next"], &moved);
            assert_ne!(
                reply["refusal"]["code"], "route-changed",
                "{label}: {reply}"
            );
        } else {
            let (_, reply) = run(&repo, &["next"], &moved);
            assert_eq!(
                reply["refusal"]["code"], "route-changed",
                "{label}: {reply}"
            );
        }
    }
}

/// Runs `adlc-next args` in `repo` in a pseudo-terminal from `script`, as the owner does, and
/// types `word`. Returns the JSON reply, or `None` when `script` is not installed.
fn owner_terminal(repo: &Path, args: &[&str], word: &str) -> Option<Value> {
    use std::io::{BufRead, BufReader, Read, Write};
    if !cfg!(target_os = "macos")
        && adlc_conformance::test_env::skip_without_script("the terminal re-pin test")
    {
        return None;
    }
    let mut command = adlc_conformance::core::clean_command("script");
    if cfg!(target_os = "macos") {
        command.args(["-q", "/dev/null", support::BIN]).args(args);
    } else {
        let mut line = adlc_paths::quote::shell_quote(support::BIN);
        for arg in args {
            line.push(' ');
            line.push_str(&adlc_paths::quote::shell_quote(arg));
        }
        command.args(["-q", "-e", "-c", &line, "/dev/null"]);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_COUNT", "0")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = adlc_conformance::terminal::GroupDeadline::start(
        child.id(),
        adlc_conformance::terminal::TERMINAL_DEADLINE,
    );
    let mut stdin = child.stdin.take();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut output = String::new();
    loop {
        let mut line = String::new();
        if stdout.read_line(&mut line).unwrap() == 0 {
            break;
        }
        output.push_str(&line);
        if line.contains("Type repin to accept this re-pin:") {
            stdin
                .as_mut()
                .unwrap()
                .write_all(format!("{word}\n").as_bytes())
                .unwrap();
            break;
        }
        if serde_json::from_str::<Value>(line.trim()).is_ok() {
            drop(stdin.take());
            break;
        }
    }
    stdout.read_to_string(&mut output).unwrap();
    drop(stdin);
    child.wait().unwrap();
    let text = output.replace('\r', "");
    assert!(!deadline.passed(), "the core did not end in time: {text}");
    Some(
        text.lines()
            .rev()
            .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .unwrap_or_else(|| panic!("no JSON reply: {text}")),
    )
}

#[test]
fn the_owner_re_pins_in_their_terminal_only_for_the_offered_address() {
    let repo = scratch_repo("route-repin-terminal");
    let at = |port: &str| format!("http://127.0.0.1:{port}");
    let (nine, ten) = (at("9"), at("10"));
    let (code, started) = run(&repo, &["start", "Export rows"], &[("HTTPS_PROXY", &nine)]);
    assert_eq!(code, 0, "{started}");
    let run_id = started["run"].as_str().unwrap().to_string();
    let (_, refused) = run(&repo, &["next"], &[("HTTPS_PROXY", &ten)]);
    let question = offered(&refused).expect("a re-pin offer");
    let next = refused["refusal"]["next"].as_str().unwrap();
    let offered_address = format!("HTTPS_PROXY={ten}");
    assert!(
        next.contains(&format!("--address {offered_address}")),
        "{next}"
    );

    // An address that is not the offered one is refused before the owner is asked.
    let wrong = format!("HTTPS_PROXY={}", at("11"));
    let Some(reply) = owner_terminal(
        &repo,
        &["repin", "--run", &run_id, "--address", &wrong],
        "repin",
    ) else {
        return;
    };
    assert_eq!(reply["refusal"]["code"], "repin-address", "{reply}");
    // Another typed word accepts nothing.
    let reply = owner_terminal(
        &repo,
        &["repin", "--run", &run_id, "--address", &offered_address],
        "yes",
    )
    .unwrap();
    assert_eq!(reply["refusal"]["code"], "repin-declined", "{reply}");
    let (_, reply) = run(&repo, &["next"], &[("HTTPS_PROXY", &ten)]);
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");

    // The owner reads the offered address and types repin.
    let reply = owner_terminal(
        &repo,
        &["repin", "--run", &run_id, "--address", &offered_address],
        "repin",
    )
    .unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["repin"], question.as_str(), "{reply}");
    let (_, reply) = run(&repo, &["next"], &[("HTTPS_PROXY", &ten)]);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
    let st = state(&repo, &run_id);
    assert_eq!(st["routeRepins"][0]["route"], "terminal", "{st}");
    assert!(!st.to_string().contains("127.0.0.1"), "{st}");
}

/// Gives the answered core page to `adlc-next approve --chat` in `repo`, as the harness plugin
/// does. Returns the reply.
fn click(repo: &Path, session: &str, prompt: &Value, button: &str) -> Value {
    use std::io::Write;
    let mut child = support::command()
        .current_dir(repo)
        .args(["approve", "--chat"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let request = serde_json::json!({"session": session, "tool": "openchamber_render",
        "input": prompt["confirmPage"], "data": {"button": button}, "nonces": [prompt["forward"]]});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn the_owner_re_pins_on_the_core_page_in_a_top_level_chat() {
    // The page needs no chat approval opt-in: the click is the owner's.
    let repo = repo_with_gates(
        "route-repin-page",
        serde_json::json!({"chatApproval": "off"}),
    );
    let at = |port: &str| format!("http://127.0.0.1:{port}");
    let (nine, ten) = (at("9"), at("10"));
    let (code, started) = run(&repo, &["start", "Export rows"], &[("HTTPS_PROXY", &nine)]);
    assert_eq!(code, 0, "{started}");
    let run_id = started["run"].as_str().unwrap().to_string();
    let (_, refused) = run(&repo, &["next"], &[("HTTPS_PROXY", &ten)]);
    let question = offered(&refused).expect("a re-pin offer");
    let ten_addresses = addresses(&refused);
    assert_eq!(ten_addresses, expected_addresses(&ten), "{refused}");
    let moved = [("HTTPS_PROXY", ten.as_str())];
    for session in ["owner", "other"] {
        let root = serve(
            &repo,
            serde_json::json!({"session": session, "op": "tool-before", "parentSession": null,
                "tool": "read", "args": {"filePath": "README.md"}}),
            &moved,
        );
        assert_eq!(root["ok"], true, "{root}");
    }
    let ask = |addresses: Value| {
        serve(
            &repo,
            serde_json::json!({"session": "owner", "op": "confirm", "kind": "repin",
                "params": {"run": run_id, "addresses": addresses}, "reason": "The proxy port moved."}),
            &moved,
        )
    };
    // An address other than the offered one shows no page.
    let wrong = ask(serde_json::json!([format!("HTTPS_PROXY={}", at("11"))]));
    assert_eq!(wrong["refusal"]["code"], "repin-address", "{wrong}");
    let prompt = ask(serde_json::json!(&ten_addresses));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    assert!(
        html.contains("New proxy address: HTTPS_PROXY=http://127.0.0.1:10"),
        "{html}"
    );
    assert!(html.contains(&question), "{html}");
    // Another chat cannot click it, and a relayed go-ahead is not a click.
    let other = click(&repo, "other", &prompt, "Yes, re-pin the routes");
    assert_eq!(other["refusal"]["code"], "confirmation-session", "{other}");
    let relayed = serve(
        &repo,
        serde_json::json!({"session": "owner", "op": "confirm", "kind": "repin", "reply": "yes"}),
        &moved,
    );
    assert_eq!(relayed["refusal"]["code"], "confirmation-kind", "{relayed}");
    let (_, reply) = run(&repo, &["next"], &moved);
    assert_eq!(reply["refusal"]["code"], "route-changed", "{reply}");
    // A new offer after the page was shown makes the page stale.
    let later = at("11");
    let (_, refused) = run(&repo, &["next"], &[("HTTPS_PROXY", &later)]);
    assert_ne!(offered(&refused), Some(question.clone()), "{refused}");
    let stale = click(&repo, "owner", &prompt, "Yes, re-pin the routes");
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
    let (_, refused) = run(&repo, &["next"], &moved);
    assert_eq!(offered(&refused), Some(question.clone()), "{refused}");
    let prompt = ask(serde_json::json!(&ten_addresses));
    assert_eq!(prompt["ok"], true, "{prompt}");
    // The owner's click re-pins once.
    let done = click(&repo, "owner", &prompt, "Yes, re-pin the routes");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["repin"], question.as_str(), "{done}");
    let (_, reply) = run(&repo, &["next"], &moved);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
    let st = state(&repo, &run_id);
    assert_eq!(st["routeRepins"][0]["route"], "page", "{st}");
    assert_eq!(st["routeRepins"][0]["session"], "owner", "{st}");
    assert!(!st.to_string().contains("127.0.0.1"), "{st}");
    let replay = click(&repo, "owner", &prompt, "Yes, re-pin the routes");
    assert_ne!(replay["ok"], true, "{replay}");

    // A distinct leader follows the re-pin vector for a later offer from the holder.
    let root = serve(
        &repo,
        serde_json::json!({"session": "leader", "op": "tool-before", "parentSession": null,
            "tool": "read", "args": {"filePath": "README.md"}}),
        &moved,
    );
    assert_eq!(root["ok"], true, "{root}");
    let linked = serve(
        &repo,
        serde_json::json!({"session": "cli", "op": "tool-before", "parentSession": null,
            "leaderSession": "leader", "tool": "read", "args": {"filePath": "README.md"}}),
        &moved,
    );
    assert_eq!(linked["ok"], true, "{linked}");
    assert_eq!(state(&repo, &run_id)["session"], "cli");
    let later = at("11");
    let later_env = [("HTTPS_PROXY", later.as_str())];
    let (_, refused) = run(&repo, &["next"], &later_env);
    assert_eq!(refused["refusal"]["code"], "route-changed", "{refused}");
    let later_question = offered(&refused).expect("a later re-pin offer");
    assert_ne!(later_question, question);

    let file = "planning/owner-ask.jsonl";
    let mut matches = adlc_conformance::vectors::load(file)
        .unwrap()
        .into_iter()
        .filter(|case| case.id() == "owner-ask.confirm-repin");
    let vector = matches.next().expect("missing re-pin vector");
    assert!(matches.next().is_none(), "duplicate re-pin vector");
    adlc_conformance::schema::check_vector(file, &vector.value).unwrap();
    let confirmation = vector.get("confirmation");
    assert_eq!(confirmation["kind"], "repin");
    let mut params = confirmation["params"].clone();
    assert_eq!(params, serde_json::json!({}));
    let later_addresses = addresses(&refused);
    assert_eq!(later_addresses, expected_addresses(&later), "{refused}");
    params["addresses"] = serde_json::json!(later_addresses);
    let choice = &vector.get("expect")["options"][0];
    assert_eq!(choice["label"], "Yes");
    let mut request = choice["leaderCall"].clone();
    assert_eq!(request["action"], "confirm");
    assert_eq!(request["kind"], "remote-run");
    assert_eq!(request["params"]["action"], "confirm");
    assert_eq!(request["params"]["run"], "$run");
    assert_eq!(request["params"]["kind"], "$kind");
    assert_eq!(request["params"]["params"], "$params");
    request["params"]["run"] = serde_json::json!(run_id);
    request["params"]["kind"] = confirmation["kind"].clone();
    request["params"]["params"] = params;
    let action = request.as_object_mut().unwrap().remove("action").unwrap();
    request["op"] = action;
    request["session"] = serde_json::json!("leader");

    // An unrelated root cannot use the leader's route, and the holder cannot click its page.
    let mut unrelated = request.clone();
    unrelated["session"] = serde_json::json!("other");
    let refused = serve(&repo, unrelated, &later_env);
    assert_eq!(
        refused["refusal"]["code"], "confirmation-session",
        "{refused}"
    );
    let prompt = serve(&repo, request, &later_env);
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    assert!(html.contains(&later_question), "{html}");
    assert!(html.contains("Holder chat: cli"), "{html}");
    assert!(html.contains("HTTPS_PROXY=http://127.0.0.1:11"), "{html}");
    let refused = click(&repo, "cli", &prompt, "Yes, re-pin the routes");
    assert_eq!(
        refused["refusal"]["code"], "confirmation-session",
        "{refused}"
    );
    assert_eq!(
        state(&repo, &run_id)["routeRepins"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let done = click(&repo, "leader", &prompt, "Yes, re-pin the routes");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["repin"], later_question, "{done}");
    assert!(
        done["text"].as_str().unwrap().contains("holder chat cli"),
        "{done}"
    );
    let st = state(&repo, &run_id);
    assert_eq!(st["session"], "cli", "{st}");
    assert_eq!(st["routeRepins"].as_array().unwrap().len(), 2, "{st}");
    assert_eq!(st["routeRepins"][1]["question"], later_question, "{st}");
    assert_eq!(st["routeRepins"][1]["route"], "page", "{st}");
    assert_eq!(st["routeRepins"][1]["session"], "leader", "{st}");
    assert!(!st.to_string().contains("127.0.0.1"), "{st}");
    let (_, reply) = run(&repo, &["next"], &later_env);
    assert_ne!(reply["refusal"]["code"], "route-changed", "{reply}");
    let replay = click(&repo, "leader", &prompt, "Yes, re-pin the routes");
    assert_ne!(replay["ok"], true, "{replay}");
}
