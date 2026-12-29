//! Runs `conformance/vectors/planning/owner-wait.jsonl`: a packet that waits
//! for the owner has no planner dispatch and ends with ADLC's one-line next
//! step, an eval answer names the policy, and a wake while the planner runs
//! gets a quiet packet. Following the packet's text records every answer of one reply. A question
//! that the agent asked names the route that confirms it.
use crate::planning_hygiene_vectors;
use crate::support;

use adlc::{engine::Engine, eval::EvalMode};
use adlc_conformance::{fixture::Scratch, schema, vectors, vectors::Case};
use serde_json::{Value, json};

const FILE: &str = "planning/owner-wait.jsonl";

fn ask(engine: &Engine, op: &str) -> Value {
    support::handle(engine, &json!({"op":op,"session":"owner-wait"}))
}

/// Plans with one planner question and returns the reply to the second
/// `done`, after the plan files are committed, the reply to a `next` after it, and
/// the engine and repository to go on with.
fn plan_with_a_question(label: &str, eval: bool) -> (Value, Value, Engine, Scratch) {
    let repo = support::scratch_repo(label);
    let mut _folder: Option<Scratch> = None;
    // The owner answers planner questions before the plan approval.
    let asking = repo.join(".git/asking-first.json");
    std::fs::write(&asking, support::planning::asking_first(json!({}))).unwrap();
    let mut engine =
        Engine::new(repo.path.clone(), adlc::planning::table()).with_settings(Some(asking));
    if eval {
        // The eval config lives in a sibling folder, never inside the clone.
        let folder = Scratch::under(repo.parent().unwrap(), "eval");
        let path = folder.canonicalize().unwrap().join("config.json");
        std::fs::write(
            &path,
            json!({"schema":"adlc.eval/1","questions":{"policy":"recommended"}}).to_string(),
        )
        .unwrap();
        engine = engine.with_eval(Some(EvalMode::load(&repo, &path).unwrap()));
        _folder = Some(folder);
    }
    let started = support::handle(
        &engine,
        &json!({"op":"start","session":"owner-wait","request":"Synthetic change"}),
    );
    let run = started["run"].as_str().unwrap();
    let run_folder = adlc_evidence::run_folder::name(run, None);
    support::planning::write_plan(&repo, run);
    std::fs::write(
        repo.join(format!(".adlc/changes/{run_folder}/questions.json")),
        json!([{
            "id":"D1","text":"Which format?","options":[{"label":"CSV","effect":"Rows open in any spreadsheet."},{"label":"TSV","effect":"Rows keep commas inside cells."}],
            "recommended":"CSV","reason":"Portable."
        }])
        .to_string(),
    )
    .unwrap();
    let reply = ask(&engine, "done");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["step"], "questions", "{reply}");
    // `next` must build the same packet as the reply to `done`. A question that the session
    // already has only adds the sentence that says so.
    let next = ask(&engine, "next");
    for field in ["waitingFor", "dispatch"] {
        assert_eq!(reply[field], next[field], "{field}: {reply}");
    }
    let again = next["instruction"].as_str().unwrap().replacen(
        "The owner already has D1 from an earlier message: show it again only if the owner asks. ",
        "",
        1,
    );
    assert_eq!(reply["instruction"], again, "{next}");
    (reply, next, engine, repo)
}

fn check_ask(actual: &Value, expected: &Value, run: &str, name: &str) {
    let mut rest = actual.clone();
    let id = actual["id"].as_str().unwrap();
    if expected["freeText"] == true || expected["multiple"] == true {
        let template = rest
            .as_object_mut()
            .unwrap()
            .remove("leaderAnswerTemplate")
            .unwrap();
        assert_eq!(template["action"], "confirm", "{name}: {template}");
        assert_eq!(template["kind"], "remote-run", "{name}: {template}");
        assert_eq!(
            template["params"],
            json!({"run":run,"action":"answer","question":id}),
            "{name}: {template}"
        );
    }
    for option in rest["options"].as_array_mut().unwrap() {
        let leader = option
            .as_object_mut()
            .unwrap()
            .remove("leaderCall")
            .unwrap();
        assert_eq!(leader["action"], "confirm", "{name}: {leader}");
        assert_eq!(leader["kind"], "remote-run", "{name}: {leader}");
        assert_eq!(leader["params"]["run"], run, "{name}: {leader}");
        let action = if option["call"]["action"] == "approve" {
            "approve"
        } else if option["label"] == "stop" {
            "stop"
        } else {
            "answer"
        };
        assert_eq!(leader["params"]["action"], action, "{name}: {leader}");
        if action == "stop" {
            assert!(
                leader["params"].get("question").is_none(),
                "{name}: {leader}"
            );
            assert!(leader["params"].get("answer").is_none(), "{name}: {leader}");
        } else {
            assert_eq!(leader["params"]["question"], id, "{name}: {leader}");
        }
        if action == "answer" {
            assert_eq!(
                leader["params"]["answer"], option["label"],
                "{name}: {leader}"
            );
        }
    }
    assert_eq!(&rest, expected, "{name}: {actual}");
}

fn check(case: &Case, reply: &Value) {
    let expect = case.get("expect");
    if let Some(ask) = expect.get("ask") {
        check_ask(
            &reply["ask"],
            ask,
            reply["run"].as_str().unwrap(),
            &case.at(),
        );
    }
    assert_eq!(reply["waitingFor"], expect["waitingFor"], "{}", case.at());
    match expect["dispatch"].as_str().unwrap() {
        "none" => assert!(reply["dispatch"].is_null(), "{}: {reply}", case.at()),
        role => assert_eq!(reply["dispatch"]["role"], role, "{}: {reply}", case.at()),
    }
    let instruction = reply["instruction"].as_str().unwrap();
    for part in expect["instructionIncludes"].as_array().unwrap() {
        let part = part.as_str().unwrap();
        assert!(
            instruction.contains(part),
            "{}: {part}: {instruction}",
            case.at()
        );
    }
    for part in expect["instructionExcludes"].as_array().unwrap() {
        let part = part.as_str().unwrap();
        assert!(
            !instruction.contains(part),
            "{}: {part}: {instruction}",
            case.at()
        );
    }
    let quiet = reply.get("quiet").cloned().unwrap_or(json!(false));
    assert_eq!(quiet, expect["quiet"], "{}: {reply}", case.at());
    assert_eq!(
        reply.get("nextStep").cloned().unwrap_or(Value::Null),
        expect["nextStep"],
        "{}: {reply}",
        case.at()
    );
    if let Some(line) = expect["nextStep"].as_str() {
        assert!(instruction.ends_with(line), "{}: {instruction}", case.at());
    }
    assert_eq!(
        reply.get("shown").cloned().unwrap_or(Value::Null),
        expect.get("shown").cloned().unwrap_or(Value::Null),
        "{}: {reply}",
        case.at()
    );
}

#[test]
fn planner_questions_wait_for_the_owner_without_a_dispatch() {
    let (reply, next, ..) = plan_with_a_question("owner-wait-questions", false);
    assert_eq!(reply["questions"][0]["id"], "D1", "{reply}");
    check(
        &planning_hygiene_vectors::case(FILE, "planner-questions"),
        &reply,
    );
    // The same session gets the same question again: the owner already has it.
    check(
        &planning_hygiene_vectors::case(FILE, "questions-shown-again"),
        &next,
    );
    // ADLC asks its own questions with the planner questions.
    for scenario in [
        "planner-and-description",
        "planner-description-and-own-call",
    ] {
        follow_the_packet(scenario);
    }
    marked_question_vectors();
}

/// A question that the agent asked: the packet's next step and the refusal of `done` name the
/// route that confirms it, by what the adapter reported (contract §7.2, "Packet field:
/// `nextStep`" and "Refusals").
fn marked_question_vectors() {
    let file = "planning/marked-question-wait.jsonl";
    let (initial, _, engine, repo) = plan_with_a_question("owner-wait-marked-question", false);
    let run = initial["run"].as_str().unwrap();
    let git = adlc::git::discover(&repo.path).unwrap();
    let path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
    let saved = std::fs::read(&path).unwrap();
    let mut seen = 0;
    for case in vectors::load(file).unwrap() {
        schema::check_vector(file, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        seen += 1;
        let mut state = adlc::state::load(&git.common_dir, run).unwrap();
        state.questions = vec![
            serde_json::from_value(json!({
                "id":"D1","text":"Which format?","options":["CSV","TSV"],
                "askedByAgent":case.get("marked")
            }))
            .unwrap(),
        ];
        state.capabilities = serde_json::from_value(case.get("capabilities").clone()).unwrap();
        if case.str("holder") == "planner" {
            state.planner = Some(state.session.clone());
            state.root_session = Some("root-session".into());
        }
        let packet = engine.packet(&state, &git).unwrap();
        let expect = case.get("expect");
        assert_eq!(
            packet.get("nextStep").cloned().unwrap_or(Value::Null),
            expect["nextStep"],
            "{}: {packet}",
            case.at()
        );
        std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let refused = ask(&engine, "done");
        assert_eq!(
            refused["refusal"]["code"],
            "waiting-for-owner",
            "{}: {refused}",
            case.at()
        );
        let next = refused["refusal"]["next"].as_str().unwrap();
        let kind = if next.starts_with("Return to the main agent now") {
            "hand-back"
        } else if next.contains("kind agent-question")
            && next.contains("params.question")
            && next.contains("D1")
        {
            "confirm"
        } else if next.contains("No confirmation tool or page")
            || next.contains("native-question harness")
        {
            "no-route"
        } else if next.contains("submit the reply with answer") {
            "answer"
        } else {
            "other"
        };
        assert_eq!(kind, expect["doneNext"], "{}: {refused}", case.at());
        std::fs::write(&path, &saved).unwrap();
    }
    assert_eq!(seen, 6);
}

#[test]
fn ask_vectors() {
    let (initial, _, engine, repo) = plan_with_a_question("owner-wait-ask-vectors", false);
    let run = initial["run"].as_str().unwrap();
    let git = adlc::git::discover(&repo.path).unwrap();
    let mut state = adlc::state::load(&git.common_dir, run).unwrap();
    for scenario in ["handover", "not-run", "approval"] {
        let case = planning_hygiene_vectors::case("planning/owner-ask.jsonl", scenario);
        state.questions = vec![serde_json::from_value(case.get("question").clone()).unwrap()];
        let packet = engine.packet(&state, &git).unwrap();
        check_ask(&packet["ask"], case.get("expect"), run, &case.at());
    }
    // A marked question must use its own page even when it has no options.
    state.questions = vec![
        serde_json::from_value(
            json!({"id":"D1","text":"Type the format.","options":[],"askedByAgent":true}),
        )
        .unwrap(),
    ];
    let marked = engine.packet(&state, &git).unwrap();
    assert_eq!(marked["ask"]["kind"], "agent-question", "{marked}");
    assert_eq!(
        marked["ask"]["leaderPageCall"]["params"]["kind"], "agent-question",
        "{marked}"
    );
    // A planner option named stop is not permission to stop the run.
    state.questions = vec![
        serde_json::from_value(
            json!({"id":"D1","text":"Which behavior?","options":["stop","continue"]}),
        )
        .unwrap(),
    ];
    let planner = engine.packet(&state, &git).unwrap();
    assert_eq!(
        planner["ask"]["options"][0]["leaderCall"]["params"]["action"], "answer",
        "{planner}"
    );
    assert_eq!(
        planner["ask"]["options"][0]["leaderCall"]["params"]["answer"], "stop",
        "{planner}"
    );
    assert_eq!(
        planner["ask"]["options"][1]["leaderCall"]["params"]["action"], "answer",
        "{planner}"
    );
    let case = planning_hygiene_vectors::case("planning/owner-ask.jsonl", "handover");
    state.questions = vec![serde_json::from_value(case.get("question").clone()).unwrap()];
    let path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
    std::fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
    let refusal = support::handle(
        &engine,
        &json!({"op":"answer","session":"owner-wait", "question":"handover-build", "text":"retry", "reply":"continue"}),
    );
    assert_eq!(refusal["refusal"]["code"], "answer-mismatch", "{refusal}");
    check_ask(&refusal["ask"], case.get("expect"), run, &case.at());
    let next = refusal["refusal"]["next"].as_str().unwrap();
    assert!(
        next.contains("retry") && next.contains("continue"),
        "{refusal}"
    );
    let invalid = support::handle(
        &engine,
        &json!({"op":"answer", "session":"owner-wait", "question":"handover-build", "text":7}),
    );
    assert_eq!(invalid["refusal"]["code"], "bad-request", "{invalid}");
    assert!(invalid.get("ask").is_none(), "{invalid}");
    prompt_vectors(&engine, &repo, run);
}

/// Each run owner-question kind carries the owner-question form with a short fixed header
/// and `questionIds`. Approval questions, marked questions and `inChat` questions never do.
fn prompt_vectors(engine: &Engine, repo: &Scratch, run: &str) {
    let file = "planning/owner-ask.jsonl";
    let git = adlc::git::discover(&repo.path).unwrap();
    let mut seen = 0;
    for case in vectors::load(file).unwrap() {
        if !case.str("id").starts_with("owner-ask.prompt-") {
            continue;
        }
        schema::check_vector(file, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        seen += 1;
        let mut state = adlc::state::load(&git.common_dir, run).unwrap();
        state.questions = vec![serde_json::from_value(case.get("question").clone()).unwrap()];
        state.capabilities.insert("questions".into(), true);
        state.open = 0;
        state.waiting_for = adlc::state::WaitingFor::Owner;
        state.retroactive = (case.value.get("retroactive") == Some(&json!(true)))
            .then(|| json!({"owner":{},"intent":{"source":"none"}}));
        let packet = engine.packet(&state, &git).unwrap();
        let expect = case.get("expect");
        assert_eq!(
            packet["questionPrompt"],
            expect["questionPrompt"],
            "{}: {packet}",
            case.at()
        );
        let instruction = packet["instruction"].as_str().unwrap();
        for part in expect["instructionIncludes"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let part = part.as_str().unwrap();
            assert!(
                instruction.contains(part),
                "{}: {part}: {instruction}",
                case.at()
            );
        }
        for part in expect["instructionExcludes"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let part = part.as_str().unwrap();
            assert!(
                !instruction.contains(part),
                "{}: {part}: {instruction}",
                case.at()
            );
        }
    }
    assert_eq!(seen, 13);
    // Approval questions, marked questions, review-like handovers and questions over the form
    // limits stay out.
    let base = adlc::state::load(&git.common_dir, run).unwrap();
    for (name, question) in [
        (
            "approval",
            json!({"id":"approval-0123456789ab","text":"Approve the plan?","options":["approve","change"]}),
        ),
        (
            "marked",
            json!({"id":"handover-build","text":"The build needs a decision.","options":["retry","stop"],"askedByAgent":true}),
        ),
        (
            "in-chat",
            json!({"id":"handover-build","text":"The build needs a decision.","options":["retry","stop"],"inChat":true}),
        ),
        (
            "over-limit",
            json!({"id":"handover-build","text":"The build needs a decision.","options":["one","two","three","four","five"]}),
        ),
        (
            "long-label",
            json!({"id":"handover-build","text":"The build needs a decision.","options":["one two three four five six","stop"]}),
        ),
        (
            "review-handover",
            json!({"id":"handover-review","text":"Review needs a decision.","options":["accept","stop"]}),
        ),
        (
            "second-opinion-handover",
            json!({"id":"handover-second-opinion","text":"Second opinion needs a decision.","options":["accept","stop"]}),
        ),
    ] {
        let mut state = base.clone();
        state.questions = vec![serde_json::from_value(question).unwrap()];
        state.capabilities.insert("questions".into(), true);
        state.open = 0;
        state.waiting_for = adlc::state::WaitingFor::Owner;
        state.retroactive = None;
        let packet = engine.packet(&state, &git).unwrap();
        assert!(packet.get("questionPrompt").is_none(), "{name}: {packet}");
    }
    // When only some owner questions fit the form, the others stay in chat with their own
    // packet ids, before any form answer can change the open questions.
    for (name, open, omitted, options) in [
        (
            "outside-questions",
            0,
            "mcp-0123abcd-012345",
            json!(["one", "two", "three", "four", "five"]),
        ),
        (
            "at-questions",
            1,
            "link-0123abcd-012345",
            json!(["one two three four five six", "stop"]),
        ),
    ] {
        let mut state = base.clone();
        state.capabilities.insert("questions".into(), true);
        state.open = open;
        state.waiting_for = adlc::state::WaitingFor::Owner;
        state.retroactive = None;
        state.questions = vec![
            serde_json::from_value(json!({
                "id":"handover-build",
                "text":"The build needs a decision.",
                "options":["retry","stop"]
            }))
            .unwrap(),
            serde_json::from_value(json!({
                "id":omitted,
                "text":"Another question needs a decision.",
                "options":options
            }))
            .unwrap(),
        ];
        let packet = engine.packet(&state, &git).unwrap();
        assert_eq!(
            packet["questionPrompt"]["questionIds"],
            json!(["handover-build"]),
            "{name}: {packet}"
        );
        let instruction = packet["instruction"].as_str().unwrap();
        for part in [
            format!("`{omitted}`"),
            "Questions that questionPrompt leaves out stay in chat".into(),
            "not an id from questionPrompt.questionIds".into(),
            "before you submit any form answer that can change the open questions".into(),
        ] {
            assert!(instruction.contains(&part), "{name}: {part}: {instruction}");
        }
    }
    // At `questions`, planner entries keep their own header while an owner question uses the
    // fixed header and `questionIds` names every entry.
    let mut state = base.clone();
    state.capabilities.insert("questions".into(), true);
    state.open = 1;
    state.waiting_for = adlc::state::WaitingFor::Owner;
    state.retroactive = None;
    state.questions = vec![
        serde_json::from_value(json!({"id":"D1","text":"Which format?","options":["CSV","TSV"]}))
            .unwrap(),
        serde_json::from_value(json!({
            "id":"mcp-0123abcd-012345",
            "text":"The planner cannot read a synthetic link.",
            "options":["retry","stop"]
        }))
        .unwrap(),
    ];
    let packet = engine.packet(&state, &git).unwrap();
    let prompt = &packet["questionPrompt"];
    assert_eq!(
        prompt["questionIds"],
        json!(["D1", "mcp-0123abcd-012345"]),
        "{packet}"
    );
    assert_eq!(prompt["args"]["questions"][0]["header"], "D1", "{packet}");
    assert_eq!(
        prompt["args"]["questions"][1]["header"], "Owner question",
        "{packet}"
    );
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .contains("questionPrompt.questionIds"),
        "{packet}"
    );
    // A handover at `questions` still uses the owner-question form.
    state.questions = vec![
        serde_json::from_value(json!({
            "id":"handover-questions",
            "text":"The questions step needs a decision.",
            "options":["retry","stop"]
        }))
        .unwrap(),
    ];
    let packet = engine.packet(&state, &git).unwrap();
    assert_eq!(
        packet["questionPrompt"]["args"]["questions"][0]["header"], "Owner question",
        "{packet}"
    );
    assert_eq!(
        packet["questionPrompt"]["questionIds"],
        json!(["handover-questions"]),
        "{packet}"
    );
    // A subagent holder still hands a blocker back with no owner form.
    let mut held = base.clone();
    held.capabilities.insert("questions".into(), true);
    held.open = 0;
    held.waiting_for = adlc::state::WaitingFor::Owner;
    held.session = "builder".into();
    held.builder = Some("builder".into());
    held.root_session = Some("root".into());
    held.questions = vec![
        serde_json::from_value(json!({
            "id":"handover-mutation",
            "text":"The agent is blocked.",
            "options":["retry","stop"],
            "ownerRequired":true
        }))
        .unwrap(),
    ];
    let packet = engine.packet(&held, &git).unwrap();
    assert!(packet.get("questionPrompt").is_none(), "{packet}");
    assert_eq!(packet["quiet"], true, "{packet}");
    assert!(
        packet["instruction"]
            .as_str()
            .unwrap()
            .starts_with("Return to the main agent now"),
        "{packet}"
    );
}

/// ADLC's questions that the vector scenario adds to the planner's `D1`. `pr-description`
/// shows when the branch had a pull request before the run.
fn core_questions(scenario: &str) -> Value {
    let description = json!({
        "id":"pr-description","text":"Pull request 7 had a description before this run. Keep it as written, or let the run update it?",
        "options":["update","keep"],"recommended":"update","reason":"The run writes a description that matches the change."
    });
    let mcp = json!({
        "id":"mcp-0123abcd-012345","text":"The planner cannot read https://example.test/issue/1: this session has no MCP server for its host.",
        "options":["retry","stop"]
    });
    match scenario {
        "planner-and-description" => json!([description]),
        "planner-description-and-own-call" => json!([description, mcp]),
        other => panic!("no core questions for {other}"),
    }
}

/// The owner answers every question of the packet in one reply. The agent follows the
/// packet's text: one answer call with `answers`, without each question that the packet
/// sends to its own call.
fn follow_the_packet(scenario: &str) {
    let case = planning_hygiene_vectors::case(FILE, scenario);
    let (reply, _, engine, repo) = plan_with_a_question(&format!("owner-wait-{scenario}"), false);
    let run = reply["run"].as_str().unwrap();
    let path = repo.join(format!(".git/adlc-next/runs/{run}/state.json"));
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let questions = state["questions"].as_array_mut().unwrap();
    questions.extend(core_questions(scenario).as_array().unwrap().iter().cloned());
    std::fs::write(&path, state.to_string()).unwrap();
    let packet = ask(&engine, "next");
    check(&case, &packet);
    let instruction = packet["instruction"].as_str().unwrap();
    let own_call = instruction
        .split(". ")
        .find(|sentence| sentence.contains("in its own answer call"))
        .unwrap_or("");
    let answers: Vec<Value> = packet["questions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| !own_call.contains(&format!("`{}`", q["id"].as_str().unwrap())))
        .map(
            |q| json!({"question":q["id"],"text":q["recommended"],"reply":"yes, as you recommend"}),
        )
        .collect();
    let answered = support::handle(
        &engine,
        &json!({"op":"answer","session":"owner-wait","answers":answers}),
    );
    assert_eq!(answered["ok"], true, "{}: {answered}", case.at());
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let recorded: Vec<&Value> = state["answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| &a["question"])
        .collect();
    let expected: Vec<&Value> = case.get("expect")["records"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    assert_eq!(recorded, expected, "{}: {state}", case.at());
}

#[test]
fn eval_answers_name_the_policy_and_dispatch_the_planner() {
    let case = planning_hygiene_vectors::case(FILE, "eval-answered");
    let (reply, ..) = plan_with_a_question("owner-wait-eval", true);
    assert!(reply["questions"].is_null(), "{reply}");
    check(&case, &reply);
}

#[test]
fn a_wake_while_the_planner_runs_gets_a_quiet_packet() {
    let case = planning_hygiene_vectors::case(FILE, "planner-running");
    let repo = support::scratch_repo("owner-wait-running");
    let engine = Engine::new(repo.path.clone(), adlc::planning::table());
    let session = |op: &str, extra: Value| {
        let mut request = extra;
        request["op"] = json!(op);
        request["session"] = json!("owner-wait");
        support::handle(&engine, &request)
    };
    let started = session("start", json!({"request":"Synthetic change"}));
    assert_eq!(started["dispatch"]["role"], "planner", "{started}");
    let dispatched = session(
        "tool-before",
        json!({"tool":"task","args":{"prompt":"Plan."}}),
    );
    assert_eq!(dispatched["decision"], "allow", "{dispatched}");
    let child = support::handle(
        &engine,
        &json!({"op":"tool-before","session":"planner-child","parentSession":"owner-wait","tool":"read","args":{"filePath":"README.md"}}),
    );
    assert_eq!(child["decision"], "allow", "{child}");
    let ended = session("turn-ended", json!({"turnId":"turn-1"}));
    assert!(ended["nudge"].is_null(), "{ended}");
    let wake_id = ended["wakeId"].clone();
    let generation = ended["wakeGeneration"].clone();
    assert!(ended["wakeAfterMs"].is_u64(), "{ended}");
    let woken = session(
        "turn-ended",
        json!({"wake":true,"turnId":wake_id,"wakeGeneration":generation}),
    );
    assert_eq!(
        woken["nudge"].is_null(),
        case.get("expect")["silentWake"] == true,
        "{woken}"
    );
    let packet = session("next", json!({}));
    check(&case, &packet);
}
