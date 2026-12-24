#[path = "../support/builder_session.rs"]
mod builder_session;
use crate::fixture;
use crate::pull_server;
use crate::support;
use adlc_conformance::core::{HarnessJudge, Serve};
use adlc_conformance::model_stub::{Response, Stub};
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
/// One call. The harness judge answers the dispatches of `start` and `done`.
fn ask(serve: &mut Serve, judge: &mut HarnessJudge, op: &str) -> Value {
    let request =
        json!({"id":op,"session":"lifecycle","op":op,"request":"Charge freight at weight 30"});
    if matches!(op, "start" | "done") {
        return judge.ask(serve, request, Duration::from_secs(180));
    }
    serve
        .ask(&request.to_string(), Duration::from_secs(180))
        .unwrap()
}
fn ask_with(serve: &mut Serve, op: &str, extra: Value) -> Value {
    let mut request =
        json!({"id":op,"session":"lifecycle","op":op,"request":"Charge freight at weight 30"});
    for (key, value) in extra.as_object().unwrap() {
        request[key] = value.clone();
    }
    serve
        .ask(&request.to_string(), Duration::from_secs(180))
        .unwrap()
}
/// `done`, with the review subagents answering each review dispatch from the gateway stub.
fn done_reviewed(serve: &mut Serve, judge: &mut HarnessJudge, top: &Path, gateway: &str) -> Value {
    loop {
        let reply = ask(serve, judge, "done");
        if !support::review_harness::answer(top, &reply, gateway) {
            return reply;
        }
    }
}
fn scenario(pack: &str, held: bool) {
    scenario_with_eval(pack, held, false);
}
fn scenario_with_eval(pack: &str, held: bool, eval: bool) {
    scenario_with_owner_model(pack, held, eval, false);
}
fn scenario_with_owner_model(pack: &str, held: bool, eval: bool, owner_model: bool) {
    scenario_with_signals(pack, held, eval, owner_model, eval);
}
fn scenario_with_signals(pack: &str, held: bool, eval: bool, owner_model: bool, unclear: bool) {
    scenario_with_usage(pack, held, eval, owner_model, unclear, None);
}

fn scenario_with_usage(
    pack: &str,
    held: bool,
    eval: bool,
    owner_model: bool,
    unclear: bool,
    usage_case: Option<&str>,
) {
    assert!(eval || !unclear, "the real scenario has no unclear request");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../conformance/packs/{pack}/test-repo"));
    if pack == "typescript" {
        if !adlc_conformance::mutator::needs_node("full TypeScript lifecycle") {
            return;
        }
        if !fixture.join("node_modules/typescript/bin/tsc").is_file() {
            adlc_conformance::test_env::skip(
                "full lifecycle",
                "the TypeScript fixture dependencies",
                "Run npm ci in conformance/packs/typescript/test-repo.",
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
    // These runs check every step, mutation included, so mutation is on. The mutation
    // assertions pin the configured test command, not a related selection.
    let mut config = json!({
        "signing":{"mode":"unsigned"},
        "test":{"command":command,"selection":"configured"},
        "mutation":{"mode":"on"}
    });
    if eval {
        // Pin the correctness reviewer to the builder's family. The review then records a
        // resolution notice, and the eval run must keep it in its own notice.
        let mut models: Value = serde_json::from_str(adlc_models::DEFAULT_MODELS).unwrap();
        models["roles"]["reviewer.correctness"] =
            json!({"model":"anthropic/claude-sonnet-5.5","fallback":"openai/gpt-6.2-sol"});
        config["models"] = models;
    }
    std::fs::write(repo.0.join(".adlc/config.json"), config.to_string()).unwrap();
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
    let mut judge = HarnessJudge::answering([
        json!({"verdicts":[{"signal":"behavior-change","verdict":"add","reason":"Synthetic behavior change"},{"signal":"unclear-request","verdict":if unclear { "add" } else { "none" },"reason":"Synthetic boundary choice"}]}),
    ]);
    let replies = vec![
        reply(
            json!({"findings":if pack == "rust" { json!([{"severity":"medium","path":source,"line":13,"text":"Check synthetic boundary"}]) } else { json!([]) }}),
        ),
        reply(json!({"findings":[]})),
        reply(json!({"findings":[]})),
    ];
    let models = Stub::start(replies);
    let settings = repo.0.join(".git/settings.json");
    std::fs::write(&settings, json!({"pullRequest":{"hold":held}}).to_string()).unwrap();
    let token = ["synthetic", "read", "token"].join("-");
    let secret = ["synthetic", "quoted\"value", "secret"].join("-");
    // Keep artifacts private to this fixture copy, including when nextest runs
    // the Rust scenarios in separate parallel processes with the same package name.
    let target_scratch = adlc_conformance::target_scratch!("fixture-lifecycle");
    let target = &target_scratch.path;
    // Outside the repository, like the repository itself.
    let eval_folder = adlc_conformance::fixture::Scratch::temp("fixture-lifecycle-eval");
    let eval_config = if eval {
        let path = eval_folder.canonicalize().unwrap().join("config.json");
        std::fs::write(
            &path,
            json!({
                "schema":"adlc.eval/1",
                "questions":if owner_model {
                    json!({"policy":"owner-model","model":"acme/medium","brief":"Preserve the requested freight boundary.","otherwise":"stop"})
                } else { json!({"policy":"recommended"}) },
                "planApproval":{"policy":"approve"},
                "handover":{"policy":"retry","retries":1},
                "pullRequest":{"policy":"hold"}
            })
            .to_string(),
        )
        .unwrap();
        path.to_str().unwrap().to_owned()
    } else {
        String::new()
    };
    let model_url = models.url();
    let mut env = vec![
        ("ADLC_NEXT_STEP_TABLE", "builtin"),
        ("ADLC_AI_GATEWAY_URL", model_url.as_str()),
        ("AI_GATEWAY_API_KEY", token.as_str()),
        ("GITHUB_API_URL", server.url.as_str()),
        ("GITHUB_REPOSITORY", "example/project"),
        (
            "GH_TOKEN",
            if usage_case == Some("secret") {
                secret.as_str()
            } else {
                token.as_str()
            },
        ),
        ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ("ADLC_NEXT_EVAL", eval_config.as_str()),
    ];
    if usage_case != Some("review-tree") {
        env.push(("CARGO_TARGET_DIR", target.to_str().unwrap()));
    }
    let mut serve = Serve::start_with_env(Path::new(support::BIN), &repo.0, &env).unwrap();
    let started = ask(&mut serve, &mut judge, "start");
    assert_eq!(started["step"], "plan", "{started}");
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    // The scenario's harness has subagents, as the shipped adapters report.
    support::review_harness::report_subagents(&repo.0.join(format!(".git/adlc-next/runs/{run}")));
    support::planning::write_plan(&repo.0, run);
    let changes = repo.0.join(format!(".adlc/changes/{run_folder}"));
    if unclear {
        std::fs::write(
            changes.join("questions.json"),
            json!([{
                "id":"D1","text":"Keep the freight boundary at weight 30?",
                "options":[{"label":"Yes","effect":"The run does it."},{"label":"No","effect":"The run leaves it out."}],"recommended":"Yes","reason":"Matches the request."
            }])
            .to_string(),
        )
        .unwrap();
    }
    std::fs::write(
        changes.join("spec.md"),
        support::planning::SPEC.replace("cargo test", check),
    )
    .unwrap();
    if unclear {
        let first = ask(&mut serve, &mut judge, "done");
        assert!(
            support::planning::commit_after_refusal(&repo.0, &first),
            "{first}"
        );
        let questioned = if owner_model {
            // Play the eval owner's subagent, then repeat done with its reply.
            let dispatched = ask_with(&mut serve, "done", json!({}));
            assert_eq!(
                dispatched["refusal"]["code"], "judge-dispatch",
                "{dispatched}"
            );
            let brief = dispatched["refusal"]["dispatch"]["brief"].as_str().unwrap();
            let file = brief
                .split_once("Read the file ")
                .and_then(|(_, rest)| rest.split_once(" and follow it."))
                .map(|(path, _)| std::path::PathBuf::from(path))
                .unwrap();
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(text.contains("Preserve the requested freight boundary."));
            let id = file.file_stem().unwrap().to_str().unwrap().to_owned();
            ask_with(
                &mut serve,
                "done",
                json!({"judgeReplies":{id: json!({"answer":"Yes"}).to_string()}}),
            )
        } else {
            ask(&mut serve, &mut judge, "done")
        };
        assert_eq!(questioned["step"], "questions", "{questioned}");
        assert_eq!(questioned["waitingFor"], "agent", "{questioned}");
        assert!(questioned["questions"].is_null(), "{questioned}");
        let ticket_path = changes.join("ticket.json");
        let mut ticket: Value =
            serde_json::from_slice(&std::fs::read(&ticket_path).unwrap()).unwrap();
        assert_eq!(ticket["decisions"][0]["by"], "eval");
        assert_eq!(ticket["decisions"][0]["answer"], "Yes");
        ticket["decisions"][0]["noChange"] = json!(true);
        std::fs::write(ticket_path, ticket.to_string()).unwrap();
        let first = ask(&mut serve, &mut judge, "done");
        assert!(
            support::planning::commit_after_refusal(&repo.0, &first),
            "{first}"
        );
        let approved = ask(&mut serve, &mut judge, "done");
        assert_eq!(approved["step"], "plan-approval", "{approved}");
        assert_eq!(approved["waitingFor"], "agent", "{approved}");
        assert!(approved["questions"].is_null(), "{approved}");
    }
    let first = ask(&mut serve, &mut judge, "done");
    let planned = if unclear {
        first
    } else if eval {
        // The eval policy settles plan approval even without an approval signal.
        assert!(
            support::planning::commit_after_refusal(&repo.0, &first),
            "{first}"
        );
        let approved = ask(&mut serve, &mut judge, "done");
        assert_eq!(approved["step"], "plan-approval", "{approved}");
        assert!(approved["questions"].is_null(), "{approved}");
        ask(&mut serve, &mut judge, "done")
    } else {
        assert!(
            support::planning::commit_after_refusal(&repo.0, &first),
            "{first}"
        );
        let approval = ask(&mut serve, &mut judge, "done");
        assert_eq!(approval["step"], "plan-approval", "{approval}");
        support::signing::approve_signal_plan(&repo.0, run);
        ask(&mut serve, &mut judge, "done")
    };
    // The harness has subagents, so premortem dispatches; the stand-in subagent raises no item.
    assert_eq!(planned["dispatch"]["role"], "premortem", "{planned}");
    assert!(
        support::review_harness::answer(&repo.0, &planned, &model_url),
        "{planned}"
    );
    let planned = ask(&mut serve, &mut judge, "done");
    assert_eq!(planned["step"], "test-first", "{planned}");
    let ticket: Value =
        serde_json::from_slice(&std::fs::read(changes.join("ticket.json")).unwrap()).unwrap();
    assert!(
        !ticket["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("pull-request"))
    );
    assert_eq!(
        ask(&mut serve, &mut judge, "done")["refusal"]["code"],
        "not-ready"
    );
    if eval {
        assert_eq!(
            ask(&mut serve, &mut judge, "done")["refusal"]["code"],
            "not-ready"
        );
        // After planning, the core gives the agent automatic rounds in place of the handover
        // (contract §7.2, "Rules for `done`: the automatic retry"). The eval policy answers the
        // handover after the rounds.
        let auto = ask(&mut serve, &mut judge, "done");
        assert_eq!(auto["refusal"]["code"], "not-ready", "{auto}");
        assert!(auto["questions"].is_null(), "{auto}");
        assert_eq!(support::auto_retries(&repo.0, run, "test-first"), 1);
        for _ in 0..adlc_core::engine::FLAIL_LIMIT {
            let round = ask(&mut serve, &mut judge, "done");
            assert_eq!(round["refusal"]["code"], "not-ready", "{round}");
            assert!(round["questions"].is_null(), "{round}");
        }
        assert_eq!(support::auto_retries(&repo.0, run, "test-first"), 2);
        for _ in 0..2 {
            assert_eq!(
                ask(&mut serve, &mut judge, "done")["refusal"]["code"],
                "not-ready"
            );
        }
        let retried = ask(&mut serve, &mut judge, "done");
        assert_eq!(retried["ok"], false, "{retried}");
        assert_eq!(retried["refusal"]["code"], "not-ready", "{retried}");
        assert_eq!(retried["waitingFor"], "agent", "{retried}");
        assert!(retried["questions"].is_null(), "{retried}");
        assert!(
            retried["notice"]
                .as_str()
                .unwrap()
                .contains("handover-test-first: retry")
        );
    }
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
    let red = ask(&mut serve, &mut judge, "done");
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
    for step in ["static-checks", "mutation"] {
        let packet = ask(&mut serve, &mut judge, "done");
        assert_eq!(packet["step"], step, "{packet}");
    }
    let dir = repo.0.join(format!(".git/adlc-next/runs/{run}"));
    if pack == "rust" && !eval && !held {
        let mutation = dir.join("mutation");
        std::fs::create_dir_all(&mutation).unwrap();
        let stale = json!({"selected":12345,"run":12345,"carriedOver":0,"skipped":{},"ms":12345});
        std::fs::write(mutation.join("totals.json"), stale.to_string()).unwrap();
        let broken = repo.0.join("tests/broken.rs");
        std::fs::write(&broken, "fn broken( {\n").unwrap();
        commit(&repo.0);
        let failed = ask(&mut serve, &mut judge, "done");
        assert_eq!(failed["refusal"]["code"], "not-ready", "{failed}");
        let message = failed["refusal"]["message"].as_str().unwrap();
        assert!(message.contains("Static check `rust/check`"), "{failed}");
        let broken_shown = Path::new("tests").join("broken.rs").display().to_string();
        assert!(message.contains(&broken_shown), "{failed}");
        assert!(
            adlc_evidence::read_chain(&repo.0, run)
                .unwrap()
                .into_iter()
                .all(|(_, bytes)| {
                    serde_json::from_slice::<adlc_evidence::Statement>(&bytes)
                        .unwrap()
                        .predicate
                        .step
                        != "mutation"
                })
        );
        let status = ask(&mut serve, &mut judge, "status");
        assert_ne!(
            status["mutation"], stale,
            "failed call exposed stale totals"
        );
        std::fs::remove_file(broken).unwrap();
        commit(&repo.0);
    }
    let packet = ask(&mut serve, &mut judge, "done");
    assert_eq!(packet["step"], "review", "{packet}");
    if pack == "rust" {
        let report: Value =
            serde_json::from_slice(&std::fs::read(dir.join("mutation/result.json")).unwrap())
                .unwrap();
        let mutants = report["mutants"].as_array().unwrap();
        assert!(!mutants.is_empty());
        // No related command: the selected command decides, or a check of the run's spec
        // kills first with the line of its failed test (contract, "Mutation: the run's checks
        // first").
        let checks = report["checksFirst"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            mutants.iter().all(|m| {
                (m["tests"] == "selected" && m["command"] == command)
                    || (m["tests"] == "checks"
                        && m["outcome"] == "killed"
                        && m["stoppedAt"].is_string()
                        && checks.contains(&m["command"]))
            }),
            "cargo test --test must fall back: {report}"
        );
    }
    if usage_case == Some("review-tree") {
        let source_path = repo.0.join(source);
        let text = std::fs::read_to_string(&source_path).unwrap();
        std::fs::write(
            source_path,
            format!("{text}\n// Changed after static checks.\n"),
        )
        .unwrap();
        commit(&repo.0);
    }
    let mut reviewed = done_reviewed(&mut serve, &mut judge, &repo.0, &model_url);
    if pack == "rust" {
        assert_eq!(reviewed["dispatch"]["role"], "verifier", "{reviewed}");
        let state: Value =
            serde_json::from_slice(&std::fs::read(dir.join("review.json")).unwrap()).unwrap();
        let verdicts: Vec<_> = state["results"].as_array().unwrap().iter().flat_map(|r| r["findings"].as_array().unwrap()).map(|f| json!({"id":f["id"],"verdict":"dismissed","reason":"Checked synthetic boundary with strong tests","checked":{"paths":[f["path"]],"commands":[{"command":"cargo test","exit":0}]}})).collect();
        // The dismissal check subagent checks each dismissal, and upholds it here.
        let checks: Vec<_> = verdicts
            .iter()
            .map(|v| json!({"id":v["id"],"upheld":true,"reason":"The diff keeps the boundary."}))
            .collect();
        models.push(reply(json!({"checks":checks})));
        std::fs::write(
            changes.join("review-verdicts.json"),
            json!({"verdicts":verdicts}).to_string(),
        )
        .unwrap();
        commit(&repo.0);
        if usage_case == Some("failure") {
            std::fs::write(dir.join("usage.jsonl"), "not json\n").unwrap();
        }
        if usage_case == Some("secret") {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            adlc_core::run_usage::record(&dir, &json!({
                "op":"usage", "session":"usage-child", "parentSession":"lifecycle",
                "source":"opencode", "semantics":"opencode-v2",
                "dispatch":{"call":"synthetic-call", "agent":secret, "model":"synthetic/model", "briefSha256":null, "startedAt":now},
                "messages":[]
            })).unwrap();
        }
        reviewed = done_reviewed(&mut serve, &mut judge, &repo.0, &model_url);
    }
    if usage_case == Some("review-tree") {
        assert!(eval);
        assert_eq!(reviewed["step"], "build", "{reviewed}");
        let chain = adlc_evidence::read_chain(&repo.0, run).unwrap();
        assert!(chain.iter().all(|(_, bytes)| {
            let statement: adlc_evidence::Statement = serde_json::from_slice(bytes).unwrap();
            statement.predicate.eval && statement.predicate.step != "certificate"
        }));
        return;
    }
    // The owner releases the hold of a finished real run; the run reopens at pull-request only.
    let released = held && !eval && usage_case.is_none();
    let release = json!({"overrides":[{"key":"pullRequest.hold","value":"false","quote":"open the pull request"}]});
    if held {
        assert!(reviewed["step"].is_null(), "{reviewed}");
        let instruction = reviewed["instruction"].as_str().unwrap();
        let expected = if eval {
            "Tell the owner the run is finished and not certified. Reason: it is an eval run, and eval runs are never certified. Its statements are also unsigned, because the eval config has no `signing.key`. The eval `pullRequest` policy is `hold`, so no pull request was opened. Next action: the owner opens a pull request from branch `change` by hand, or sets the policy to `open` and starts a new run."
        } else {
            "Tell the owner the run is finished. Personal `pullRequest.hold` is true, so no pull request was opened. Next action: tell the owner to say \"open the pull request\" to let adlc-next open it from branch `change`."
        };
        assert!(instruction.starts_with(expected), "{reviewed}");
        if eval {
            // An eval run keeps its policy: the release changes nothing.
            let kept = ask_with(&mut serve, "next", release.clone());
            assert!(kept["step"].is_null(), "{kept}");
            assert_eq!(ask(&mut serve, &mut judge, "status")["finished"], true);
        }
    }
    if released {
        // A commit after the certificate: the release refuses and names the way back.
        let certified = git(&repo.0, &["rev-parse", "HEAD"]);
        std::fs::write(repo.0.join("later.txt"), "later\n").unwrap();
        git(&repo.0, &["add", "later.txt"]);
        git(
            &repo.0,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "chore: later change",
            ],
        );
        let moved = ask_with(&mut serve, "next", release.clone());
        assert_eq!(moved["refusal"]["code"], "pull-request-moved", "{moved}");
        assert!(
            moved["refusal"]["next"]
                .as_str()
                .unwrap()
                .contains(&certified),
            "{moved}"
        );
        assert_eq!(ask(&mut serve, &mut judge, "status")["finished"], true);
        git(&repo.0, &["reset", "-q", "--hard", &certified]);
        let reopened = ask_with(&mut serve, "next", release.clone());
        assert_eq!(reopened["step"], "pull-request", "{reopened}");
        assert!(
            reopened["settingsChanged"][0]
                .as_str()
                .unwrap()
                .contains("pullRequest.hold"),
            "{reopened}"
        );
        // With no pull request for the branch, the step opens one.
        let create = ask(&mut serve, &mut judge, "done");
        assert!(
            create["refusal"]["next"]
                .as_str()
                .is_some_and(|next| next.contains("gh pr create --head change")),
            "{create}"
        );
        // A pull request for the branch exists, such as one the owner opened by hand: the step
        // edits it and opens no other.
        server.open_with(
            &certified,
            run,
            "\n## Disputed\n\n- R1 (medium): the verifier found the boundary covered.\n",
        );
        let footer = ask(&mut serve, &mut judge, "done");
        assert_eq!(footer["refusal"]["code"], "not-ready", "{footer}");
        let next = footer["refusal"]["next"].as_str().unwrap();
        assert!(next.contains("gh pr edit 7"), "{footer}");
        let body = std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap();
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":certified,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"title":"Synthetic change","body":body}]));
        let passed = ask(&mut serve, &mut judge, "done");
        assert_eq!(passed["ok"], true, "{passed}");
        assert!(passed["step"].is_null(), "{passed}");
        // The run report is the only write: an artifact, not a pull request.
        assert!(
            server
                .bodies
                .lock()
                .unwrap()
                .iter()
                .all(|body| body["type"] == "embedded_html"),
            "no pull request was created"
        );
    } else if !held {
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
        assert_eq!(
            ask(&mut serve, &mut judge, "done")["refusal"]["code"],
            "not-ready"
        );
        // The verifier dismissed the review finding, so the description lists it as disputed.
        server.open_with(
            &git(&repo.0, &["rev-parse", "HEAD"]),
            run,
            "\n## Disputed\n\n- R1 (medium): the verifier found the boundary covered.\n",
        );
        // The core owns the footer block at the end of the description. It writes the body with
        // its block to the body file, and the agent edits the pull request with that file.
        let footer = ask(&mut serve, &mut judge, "done");
        assert_eq!(footer["refusal"]["code"], "not-ready", "{footer}");
        let body = std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap();
        assert!(body.contains("<!-- adlc-next:footer -->"), "{body}");
        if pack == "rust" {
            assert!(body.contains("- **R1** ("), "{body}");
        }
        let head = git(&repo.0, &["rev-parse", "HEAD"]);
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"title":"Synthetic change","body":body}]));
        let passed = ask(&mut serve, &mut judge, "done");
        assert_eq!(passed["ok"], true, "{passed}");
        assert!(passed["step"].is_null(), "{passed}");
        let record: Value =
            serde_json::from_slice(&std::fs::read(dir.join("pull-request.json")).unwrap()).unwrap();
        assert_eq!(record["schema"], "adlc.pull-request/1");
        assert_eq!(record["number"], 7);
        assert_eq!(record["headRef"], "change");
        assert_eq!(record["headSha"], git(&repo.0, &["rev-parse", "HEAD"]));
        let instruction = passed["instruction"].as_str().unwrap();
        assert!(
            instruction.starts_with(&format!(
                "Tell the owner the run is finished with this exact message:\n\n🎉 The run is finished.\n\n🔗 Pull request: {}",
                record["url"].as_str().unwrap()
            )),
            "{passed}"
        );
        assert!(
            !instruction.contains("pull request artifacts") && !instruction.contains("Artifact `"),
            "{passed}"
        );
    }
    assert_eq!(ask(&mut serve, &mut judge, "status")["finished"], true);
    if eval {
        let review = adlc_review::state::load(&dir).unwrap().unwrap();
        let review_notice = review
            .notice()
            .expect("the review records its resolution notice");
        let notice = reviewed["notice"].as_str().unwrap();
        assert!(notice.contains(&review_notice), "{reviewed}");
        assert!(notice.contains("Eval policy answered:"), "{reviewed}");
    }
    let chain: Vec<adlc_evidence::Statement> = adlc_evidence::read_chain(&repo.0, run)
        .unwrap()
        .into_iter()
        .map(|(_, b)| serde_json::from_slice(&b).unwrap())
        .collect();
    if let Some(case) = usage_case {
        let closing = chain.last().unwrap();
        let entries: Vec<_> = closing
            .predicate
            .evidence
            .iter()
            .filter(|entry| entry.name == "usage")
            .collect();
        assert_eq!(
            entries.len(),
            1,
            "closing statement must contain one usage entry"
        );
        let entry = entries[0];
        let hex = entry.digest.strip_prefix("sha256:").unwrap();
        let bytes = git(
            &repo.0,
            &[
                "show",
                &format!(
                    "refs/adlc/evidence/{}/{run}:sha256/{hex}",
                    adlc_evidence::shard(run)
                ),
            ],
        );
        assert_eq!(adlc_evidence::sha256(bytes.as_bytes()), entry.digest);
        let value: Value = serde_json::from_str(&bytes).unwrap();
        assert_eq!(value["schema"], "adlc.usage/1");
        if case == "failure" {
            assert_eq!(value["usage"], "unknown");
            assert!(!value["reason"].as_str().unwrap().is_empty());
        } else {
            assert!(value["usage"].is_object(), "{value}");
        }
        if case == "secret" {
            assert!(!bytes.contains(&secret));
            let encoded = serde_json::to_string(&secret).unwrap();
            assert!(!bytes.contains(&encoded[1..encoded.len() - 1]));
            assert!(bytes.contains("[redacted]"), "{bytes}");
        }
        if eval {
            assert!(
                closing
                    .predicate
                    .evidence
                    .iter()
                    .any(|entry| entry.name == "eval-record")
            );
        }
        adlc_evidence::check_chain(&repo.0, run, &adlc_evidence::Verify::Unsigned).unwrap();
    }
    let mutation = chain
        .iter()
        .find(|s| s.predicate.step == "mutation")
        .unwrap();
    assert_eq!(mutation.predicate.result, adlc_evidence::StepResult::Pass);
    let entry = mutation
        .predicate
        .evidence
        .iter()
        .find(|e| e.name == "mutation")
        .expect("passing mutation records totals");
    let evidence: Value = serde_json::from_str(&git(
        &repo.0,
        &[
            "show",
            &format!(
                "refs/adlc/evidence/{}/{run}:sha256/{}",
                adlc_evidence::shard(run),
                entry.digest.strip_prefix("sha256:").unwrap(),
            ),
        ],
    ))
    .unwrap();
    let mut totals = evidence.clone();
    let static_base = totals
        .as_object_mut()
        .unwrap()
        .remove("staticCheckBase")
        .unwrap();
    let build = chain.iter().rfind(|s| s.predicate.step == "build").unwrap();
    assert_eq!(static_base, build.subject[0].digest.git_tree);
    assert_eq!(totals, ask(&mut serve, &mut judge, "status")["mutation"]);
    assert!(evidence["selected"].as_u64().unwrap() > 0);
    assert_eq!(evidence["run"], evidence["selected"]);
    assert_eq!(evidence["carriedOver"], 0);
    assert_eq!(evidence["skipped"]["test file"], 1);
    assert!(evidence["ms"].is_u64());
    let expected_chain = vec![
        "plan-approval",
        "test-first",
        "build",
        "static-checks",
        "mutation",
        "review",
        "certificate",
    ];
    assert_eq!(
        chain
            .iter()
            .map(|s| s.predicate.step.as_str())
            .collect::<Vec<_>>(),
        expected_chain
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
        certificates[0]["next"],
        if held {
            "The pull request is on hold, so the run finishes without one. Tell the owner the run is finished."
        } else {
            "Continue to the pull request."
        },
        "{}",
        certificates[0]
    );
    assert_eq!(
        log.iter()
            .filter(|e| e["event"] == "pull-request" && e["number"] == 7)
            .count(),
        usize::from(!held || released)
    );
    let mut order: Vec<&str> = log
        .iter()
        .filter_map(|e| e["reply"]["step"].as_str())
        .collect();
    order.dedup();
    // The premortem dispatches a harness subagent, so a reply shows it.
    let mut expected = vec![
        "plan",
        "plan-approval",
        "premortem",
        "test-first",
        "build",
        "static-checks",
        "mutation",
        "review",
    ];
    if unclear {
        expected.insert(1, "questions");
    }
    if !held || released {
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
    if !held || released {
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
    // Before review, the core looks for the branch's open pull request and opens a draft
    // (contract §6, "`pull-request`: the early draft"). The run report goes out on every run
    // (contract §6, "`pull-request`: artifacts"). Every other request reads.
    let (early, checks): (Vec<_>, Vec<_>) = requests
        .iter()
        .filter(|r| {
            !r.starts_with("PUT /repos/example/project/pulls/7/artifacts/ADLC%20run%20report ")
        })
        .partition(|r| r.contains("/pulls?state=open&head=") || r.starts_with("POST "));
    assert!(
        checks
            .iter()
            .all(|r| r.starts_with("GET ") && r.contains("/pulls") && !r.contains("merge")),
        "{requests:?}"
    );
    assert!(
        requests.iter().all(|r| !r.contains("merge")),
        "{requests:?}"
    );
    if held || eval {
        assert!(early.is_empty(), "{requests:?}");
    } else {
        assert_eq!(early.len(), 2, "{requests:?}");
        let bodies = server.bodies.lock().unwrap();
        let draft = bodies.iter().find(|b| b["head"].is_string()).unwrap();
        assert_eq!(draft["draft"], true, "{draft}");
    }
    // One lookup with no pull request, one that writes the footer block, one that passes.
    assert_eq!(checks.len(), if held && !released { 0 } else { 3 });
    if !eval {
        assert!(
            chain
                .last()
                .unwrap()
                .predicate
                .evidence
                .iter()
                .all(|e| e.name != "eval-record")
        );
    }
    if eval {
        assert!(chain.iter().all(|s| s.predicate.eval));
        let policy = if owner_model {
            "owner-model"
        } else {
            "recommended"
        };
        let mut counts = json!({"plan-approval":{"approve":1},"handover":{"retry":1}});
        if unclear {
            counts["questions"] = json!({policy:1});
        }
        let status = ask(&mut serve, &mut judge, "status");
        assert_eq!(status["interventions"], counts, "{status}");
        let state: Value =
            serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(state["interventions"], counts);
        let closing = chain.last().unwrap();
        let record = closing
            .predicate
            .evidence
            .iter()
            .find(|e| e.name == "eval-record")
            .unwrap();
        let digest = record.digest.strip_prefix("sha256:").unwrap();
        let reference = adlc_evidence::local_refs(&repo.0, run)
            .unwrap()
            .into_iter()
            .find(|(name, _)| name.starts_with("refs/adlc/evidence/"))
            .unwrap()
            .0;
        let bytes = git(&repo.0, &["show", &format!("{reference}:sha256/{digest}")]);
        assert!(!bytes.contains("Preserve the requested freight boundary."));
        let record: Value = serde_json::from_str(&bytes).unwrap();
        assert_eq!(record["schema"], "adlc.eval-record/1");
        assert_eq!(record["interventions"], counts);
        let config_bytes = std::fs::read(&eval_config).unwrap();
        let config: Value = serde_json::from_slice(&config_bytes).unwrap();
        if let Some(brief) = config["questions"]["brief"].as_str() {
            assert!(!bytes.contains(brief));
        }
        assert!(record.get("brief").is_none());
        assert_eq!(record["digest"], adlc_evidence::sha256(&config_bytes));
        assert_eq!(record["policies"]["questions"], policy);
        let answers: Vec<_> = log.iter().filter(|e| e["event"] == "eval-answer").collect();
        let moments: &[&str] = if unclear {
            &["questions", "plan-approval", "handover"]
        } else {
            &["plan-approval", "handover"]
        };
        assert_eq!(answers.len(), moments.len(), "{answers:?}");
        if unclear {
            assert_eq!(answers[0]["policy"], policy);
        }
        assert_eq!(answers.last().unwrap()["interventions"], counts);
        assert_eq!(
            answers
                .iter()
                .map(|e| e["moment"].as_str().unwrap())
                .collect::<Vec<_>>(),
            moments
        );
        assert!(
            log.iter().all(|e| e["reply"]["waitingFor"] != "owner"),
            "{log:?}"
        );
        for allow in [false, true] {
            let mut command = support::command();
            command
                .current_dir(&repo.0)
                .env("ADLC_NEXT_EVAL", &eval_config)
                .args(["verify", "--chain", run, "--mode", "enforce"]);
            if owner_model {
                command
                    .env("ADLC_AI_GATEWAY_URL", models.url())
                    .env("AI_GATEWAY_API_KEY", &token);
            }
            if allow {
                command.arg("--allow-eval");
            }
            let output = command.output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(if allow { 0 } else { 1 }),
                "stdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            if allow {
                let result: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(result["summary"], "eval", "{result}");
            } else {
                assert!(
                    String::from_utf8_lossy(&output.stderr)
                        .contains("Eval evidence is not a person's certificate"),
                    "{output:?}"
                );
            }
        }
        let output = support::command()
            .current_dir(&repo.0)
            .env_remove("ADLC_NEXT_EVAL")
            .args(["verify", "--chain", run, "--mode", "enforce"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("Eval evidence is not a person's certificate"),
            "{output:?}"
        );
    }
}
#[test]
fn usage_real_certificate() {
    scenario_with_usage("rust", true, false, false, false, Some("real"));
}

#[test]
fn usage_eval_certificate() {
    scenario_with_usage("rust", true, true, false, true, Some("eval"));
}

#[test]
fn usage_failure_still_closes() {
    scenario_with_usage("rust", true, false, false, false, Some("failure"));
}

#[test]
fn usage_secret_is_scrubbed() {
    scenario_with_usage("rust", true, false, false, false, Some("secret"));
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
#[test]
fn eval_run_reaches_the_certificate_with_no_person() {
    scenario_with_eval("rust", true, true);
}

#[test]
fn eval_review_reopens_build_when_the_checked_tree_changed() {
    scenario_with_usage("rust", true, true, false, true, Some("review-tree"));
}

#[test]
fn eval_run_without_an_approval_signal_verifies_with_allow_eval() {
    scenario_with_signals("rust", true, true, false, false);
}

#[test]
fn owner_model_certificate_references_the_eval_record() {
    scenario_with_owner_model("rust", true, true, true);
}
