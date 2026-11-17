#[path = "support/builder_session.rs"]
mod builder_session;
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;
#[path = "support/pull_server.rs"]
mod pull_server;
mod support;
use adlc_conformance::core::Serve;
use adlc_models::stub::{Response, Stub};
use fixture::{Repo, git};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

fn reply(content: Value) -> Response {
    Response::json(
        200,
        json!({"model":"synthetic/reviewer","choices":[{"message":{"content":content.to_string()}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}),
    )
}
fn commit(repo: &Path) {
    git(repo, &["add", "."]);
    git(
        repo,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Synthetic lifecycle change",
        ],
    );
}
fn ask(serve: &mut Serve, op: &str) -> Value {
    serve
        .ask(
            &json!({"id":op,"session":"lifecycle","op":op,"request":"Charge freight at weight 30"})
                .to_string(),
            Duration::from_secs(180),
        )
        .unwrap()
}
fn scenario(pack: &str, held: bool) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../conformance/packs/{pack}/test-repo"));
    if pack == "typescript" {
        if !adlc_conformance::mutator::needs_node("full TypeScript lifecycle") {
            return;
        }
        if !fixture.join("node_modules/typescript/bin/tsc").is_file() {
            assert!(
                std::env::var_os("CI").is_none(),
                "Install TypeScript fixture dependencies"
            );
            eprintln!(
                "skipped: run npm ci in conformance/packs/typescript/test-repo (full lifecycle)"
            );
            return;
        }
    }
    let repo = Repo::new();
    let (source, test, command, check, files) = if pack == "rust" {
        (
            "src/lib.rs",
            "tests/new.rs",
            "cargo test --offline --test new",
            "cargo test --offline --test new fees_at_every_boundary",
            vec!["Cargo.toml", "Cargo.lock", "src/lib.rs"],
        )
    } else {
        (
            "src/shipping.ts",
            "test/new.test.ts",
            "node --test test/new.test.ts",
            "node --test --test-name-pattern=boundaries test/new.test.ts",
            vec![
                "package.json",
                "package-lock.json",
                "tsconfig.json",
                "src/shipping.ts",
            ],
        )
    };
    for file in files {
        let target = repo.0.join(file);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(fixture.join(file), target).unwrap();
    }
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(repo.0.join(".gitignore"), "/target/\n/node_modules\n").unwrap();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        json!({"signing":{"mode":"unsigned"},"test":{"command":command}}).to_string(),
    )
    .unwrap();
    commit(&repo.0);
    let remote = repo.bare();
    git(&repo.0, &["push", "origin", "main"]);
    git(
        &repo.0,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    git(&repo.0, &["checkout", "-q", "-b", "change"]);
    if pack == "typescript" {
        let tools = fixture.join("node_modules").canonicalize().unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(tools, repo.0.join("node_modules")).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(repo.0.join("node_modules"))
                .arg(tools)
                .status()
                .unwrap()
                .success()
        );
    }
    let server = pull_server::Server::new();
    let models = Stub::start(vec![
        reply(
            json!({"verdicts":[{"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},{"signal":"unclear-request","verdict":"none","reason":"Clear boundary"}]}),
        ),
        reply(
            json!({"findings":if pack == "rust" { json!([{"severity":"medium","path":source,"line":13,"text":"Check synthetic boundary"}]) } else { json!([]) }}),
        ),
        reply(json!({"findings":[]})),
    ]);
    let settings = repo.0.join(".git/settings.json");
    std::fs::write(&settings, json!({"pullRequest":{"hold":held}}).to_string()).unwrap();
    let token = ["synthetic", "read", "token"].join("-");
    // Keep artifacts private to this fixture copy, including when nextest runs
    // the Rust scenarios in separate parallel processes with the same package name.
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("fixture-lifecycle")
        .join(repo.0.file_name().unwrap());
    let mut serve = Serve::start_with_env(
        Path::new(support::BIN),
        &repo.0,
        &[
            ("ADLC_NEXT_STEP_TABLE", "builtin"),
            (adlc_models::GatewayProvider::BASE_ENV, &models.url()),
            (adlc_models::ApiKey::ENV, &token),
            ("GITHUB_API_URL", &server.url),
            ("GITHUB_REPOSITORY", "example/project"),
            ("GH_TOKEN", &token),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
            ("CARGO_TARGET_DIR", target.to_str().unwrap()),
        ],
    )
    .unwrap();
    let started = ask(&mut serve, "start");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    support::planning::write_plan(&repo.0, run);
    let changes = repo.0.join(format!(".adlc/changes/{run}"));
    std::fs::write(
        changes.join("spec.md"),
        support::planning::SPEC.replace("cargo test", check),
    )
    .unwrap();
    let first = ask(&mut serve, "done");
    assert!(
        support::planning::commit_after_refusal(&repo.0, &first),
        "{first}"
    );
    let planned = ask(&mut serve, "done");
    assert_eq!(planned["step"], "test-first", "{planned}");
    let ticket: Value =
        serde_json::from_slice(&std::fs::read(changes.join("ticket.json")).unwrap()).unwrap();
    assert!(
        !ticket["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("pull-request"))
    );
    assert_eq!(ask(&mut serve, "done")["refusal"]["code"], "not-ready");
    let strong = if pack == "rust" {
        "tests/strong.rs"
    } else {
        "test/strong.test.ts"
    };
    let test_text = std::fs::read_to_string(fixture.join(strong))
        .unwrap()
        .replace(
            "shipping_fee(30, false), 800",
            "shipping_fee(30, false), 9900",
        )
        .replace(
            "shipping_fee(3, false), 800);",
            "shipping_fee(3, false), 800);\n    assert_eq!(shipping_fee(29, false), 800);",
        )
        .replace("[30, 800, 1600]", "[29, 800, 1600], [30, 9900, 9900]");
    std::fs::create_dir_all(repo.0.join(test).parent().unwrap()).unwrap();
    std::fs::write(repo.0.join(test), test_text).unwrap();
    commit(&repo.0);
    let red = ask(&mut serve, "done");
    assert_eq!(red["step"], "build", "{red}");
    let original = std::fs::read_to_string(repo.0.join(source)).unwrap();
    std::fs::write(
        repo.0.join(source),
        original
            .replace("weight_kg > 30", "weight_kg >= 30")
            .replace("weightKg > 30", "weightKg >= 30"),
    )
    .unwrap();
    commit(&repo.0);
    for step in ["static-checks", "mutation", "review"] {
        let packet = ask(&mut serve, "done");
        assert_eq!(packet["step"], step, "{packet}");
    }
    let mut reviewed = ask(&mut serve, "done");
    let dir = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    if pack == "rust" {
        assert_eq!(reviewed["dispatch"]["role"], "verifier", "{reviewed}");
        let state: Value =
            serde_json::from_slice(&std::fs::read(dir.join("review.json")).unwrap()).unwrap();
        let verdicts: Vec<_> = state["results"].as_array().unwrap().iter().flat_map(|r| r["findings"].as_array().unwrap()).map(|f| json!({"id":f["id"],"verdict":"dismissed","reason":"Checked synthetic boundary with strong tests"})).collect();
        std::fs::write(
            changes.join("review-verdicts.json"),
            json!({"verdicts":verdicts}).to_string(),
        )
        .unwrap();
        commit(&repo.0);
        reviewed = ask(&mut serve, "done");
    }
    if held {
        assert!(reviewed["step"].is_null(), "{reviewed}");
    } else {
        assert_eq!(reviewed["step"], "pull-request", "{reviewed}");
        let certified: Value = serde_json::from_str(&git(
            &remote,
            &["show", &format!("refs/adlc/cert/{run}:statement.json")],
        ))
        .unwrap();
        assert_eq!(
            git(&remote, &["rev-parse", "refs/heads/change"]),
            certified["subject"][0]["digest"]["gitCommit"]
                .as_str()
                .unwrap()
        );
        let allowed = serve.ask(&json!({"id":"pr-create-hook","session":"lifecycle","op":"tool-before","tool":"bash","args":{"command":"gh pr create --head change --title \"Synthetic change\" --body \"Description\""}}).to_string(), Duration::from_secs(30)).unwrap();
        assert_eq!(allowed["decision"], "allow", "{allowed}");
        assert_eq!(ask(&mut serve, "done")["refusal"]["code"], "not-ready");
        server.open(&git(&repo.0, &["rev-parse", "HEAD"]));
        let passed = ask(&mut serve, "done");
        assert_eq!(passed["ok"], true, "{passed}");
        assert!(passed["step"].is_null(), "{passed}");
        let record: Value =
            serde_json::from_slice(&std::fs::read(dir.join("pull-request.json")).unwrap()).unwrap();
        assert_eq!(record["schema"], "adlc.pull-request/1");
        assert_eq!(record["number"], 7);
        assert_eq!(record["headRef"], "change");
        assert_eq!(record["headSha"], git(&repo.0, &["rev-parse", "HEAD"]));
    }
    assert_eq!(ask(&mut serve, "status")["finished"], true);
    let chain: Vec<adlc_evidence::Statement> = adlc_evidence::read_chain(&repo.0, run)
        .unwrap()
        .into_iter()
        .map(|(_, b)| serde_json::from_slice(&b).unwrap())
        .collect();
    assert_eq!(
        chain
            .iter()
            .map(|s| s.predicate.step.as_str())
            .collect::<Vec<_>>(),
        [
            "test-first",
            "build",
            "static-checks",
            "mutation",
            "review",
            "certificate"
        ]
    );
    assert!(!git(&remote, &["rev-parse", &format!("refs/adlc/cert/{run}")]).is_empty());
    let log: Vec<Value> = std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let certificates: Vec<_> = log.iter().filter(|e| e["event"] == "certificate").collect();
    assert_eq!(certificates.len(), 1);
    assert_eq!(certificates[0]["pushed"], true);
    assert_eq!(
        log.iter()
            .filter(|e| e["event"] == "pull-request" && e["number"] == 7)
            .count(),
        usize::from(!held)
    );
    let mut order: Vec<&str> = log
        .iter()
        .filter_map(|e| e["reply"]["step"].as_str())
        .collect();
    order.dedup();
    let mut expected = vec![
        "plan",
        "test-first",
        "build",
        "static-checks",
        "mutation",
        "review",
    ];
    if !held {
        expected.push("pull-request");
    }
    assert_eq!(order, expected);
    let cert_index = log
        .iter()
        .position(|e| e["event"] == "certificate")
        .unwrap();
    let review_index = log
        .iter()
        .rposition(|e| e["reply"]["step"] == "review")
        .unwrap();
    assert!(review_index < cert_index);
    if !held {
        let tail_index = log
            .iter()
            .position(|e| e["reply"]["step"] == "pull-request")
            .unwrap();
        assert!(cert_index < tail_index);
    }
    if pack == "rust" {
        let review = chain.iter().find(|s| s.predicate.step == "review").unwrap();
        assert_eq!(
            review
                .predicate
                .reviewers
                .iter()
                .map(|r| r.dismissed)
                .sum::<u32>(),
            1
        );
    }
    let requests = server.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .all(|r| r.starts_with("GET ") && r.contains("/pulls") && !r.contains("merge")),
        "{requests:?}"
    );
    assert_eq!(requests.len(), if held { 0 } else { 2 });
}
#[test]
fn rust_fixture_runs_every_step_to_a_pull_request() {
    scenario("rust", false);
}
#[test]
fn typescript_fixture_runs_every_step_to_a_pull_request() {
    scenario("typescript", false);
}
#[test]
fn held_pull_request_finishes_after_certificate() {
    scenario("rust", true);
}
