use crate::pull_server;
use crate::support;
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use support::git;
struct Fixture {
    repo: PathBuf,
    serve: Serve,
    base: String,
    head: String,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}
impl Fixture {
    fn new(label: &str, message: &str) -> Self {
        Self::with_command(label, message, true)
    }

    fn with_command(label: &str, message: &str, configured: bool) -> Self {
        Self::with_config(
            label,
            message,
            if configured {
                r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#
            } else {
                r#"{"signing":{"mode":"unsigned"}}"#
            },
        )
    }

    fn with_config(label: &str, message: &str, config: &str) -> Self {
        Self::with_base_files(label, message, config, &[])
    }

    /// [`Fixture::with_config`], with more files in the base commit, such as a pack.
    fn with_base_files(label: &str, message: &str, config: &str, files: &[(&str, &str)]) -> Self {
        let scratch = support::scratch_repo(label);
        let repo = scratch.path.clone();
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(repo.join(".adlc/config.json"), config).unwrap();
        for (path, text) in files {
            let path = repo.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "Base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
        git(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&repo, &["checkout", "-b", "topic"]);
        std::fs::write(repo.join("README.md"), "Synthetic existing change\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", message]);
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let serve = Serve::start_with_env(Path::new(support::BIN), &repo, &[]).unwrap();
        Self {
            repo,
            serve,
            base,
            head,
            _scratch: scratch,
        }
    }
    fn ask(&mut self, op: &str, extra: Value) -> Value {
        let mut request = extra;
        request["op"] = json!(op);
        request["session"] = json!("synthetic");
        request["id"] = json!("1");
        self.serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    }
    fn start(&mut self) -> String {
        let reply = self.ask("start", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["run"].as_str().unwrap().into()
    }
    /// `start`, with a harness judge that answers its packets with `answer`.
    fn start_judged(&mut self, answer: Value) -> String {
        let reply = adlc_conformance::core::HarnessJudge::answering([answer]).ask(
            &mut self.serve,
            json!({"op": "start", "session": "synthetic", "id": "1"}),
            Duration::from_secs(30),
        );
        assert_eq!(reply["ok"], true, "{reply}");
        reply["run"].as_str().unwrap().into()
    }
    fn dir(&self, run: &str) -> PathBuf {
        self.repo.join(".git/adlc-next/runs").join(run)
    }
    fn state(&self, run: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir(run).join("state.json")).unwrap()).unwrap()
    }
    fn host(&mut self, server: &pull_server::Server) {
        self.host_with(server, &[]);
    }
    fn host_with(&mut self, server: &pull_server::Server, env: &[(&str, &str)]) {
        git(
            &self.repo,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/project.git",
            ],
        );
        self.serve = Serve::start_with_env(
            Path::new(support::BIN),
            &self.repo,
            &[
                &[
                    ("GH_TOKEN", "synthetic-read-value"),
                    ("GITHUB_API_URL", server.url.as_str()),
                ][..],
                env,
            ]
            .concat(),
        )
        .unwrap();
    }
    fn done_plan(&mut self) -> Value {
        self.ask("done", json!({}))
    }
    fn write_plan(&mut self, run: &str) {
        let run_folder = adlc_evidence::run_folder::name(run, None);
        support::planning::write_plan(&self.repo, run);
        let spec = self
            .repo
            .join(format!(".adlc/changes/{run_folder}/spec.md"));
        let text = std::fs::read_to_string(&spec).unwrap();
        let text = text.replace(
            "### Test plan\n",
            "### Test plan\nTest: `tests/repair.rs`\n",
        );
        std::fs::write(
            spec,
            text.replace(
                "\n---",
                "\n## Known gaps\nNone.\n\n## Quality repairs\nNone.\n\n---",
            ),
        )
        .unwrap();
        let path = self
            .repo
            .join(format!(".adlc/changes/{run_folder}/ticket.json"));
        let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        ticket["request"] =
            json!({"text":self.state(run)["request"],"source":{"kind":"retroactive","ref":null}});
        std::fs::write(path, ticket.to_string()).unwrap();
        support::planning::commit(&self.repo, &format!(".adlc/changes/{run_folder}"));
    }
    fn approval(&mut self) -> (String, Value) {
        let reply = self.ask("start", json!({"capabilities":{"approvalPrompt":true}}));
        let run = reply["run"].as_str().unwrap().to_owned();
        assert_eq!(self.ask("done", json!({}))["dispatch"]["role"], "planner");
        self.write_plan(&run);
        let reply = self.done_plan();
        assert_eq!(reply["step"], "questions", "{reply}");
        let reply = self.done_plan();
        assert_eq!(reply["step"], "plan-approval", "{reply}");
        (run, reply)
    }
}

#[test]
fn retroactive_can_configure_its_test_command_before_base_proof() {
    let mut f = Fixture::with_command(
        "existing-test-command",
        "Add CSV export for invoices",
        false,
    );
    let start = f.ask("start", json!({"capabilities":{"approvalPrompt":true}}));
    let run = start["run"].as_str().unwrap();
    assert_eq!(f.ask("done", json!({}))["dispatch"]["role"], "planner");
    f.write_plan(run);
    let question = f.done_plan();
    assert_eq!(question["questions"][0]["id"], "test-command", "{question}");
    let answer = f.ask(
        "answer",
        json!({"question":"test-command","text":"git status --short"}),
    );
    assert_eq!(answer["ok"], true, "{answer}");
    let mut packet = f.done_plan();
    if packet["step"] == "questions" {
        packet = f.done_plan();
    }
    assert_eq!(packet["step"], "plan-approval", "{packet}");
    let repo = adlc::git::discover(&f.repo).unwrap();
    adlc::approve::chat(
        &repo,
        &json!({"session":"synthetic","input":packet["approvalPrompt"]["args"],"answers":[["Approve"]],"nonces":[packet["forward"]]}),
    );
    let proof = f.done_plan();
    assert_eq!(proof["step"], "base-proof", "{proof}");
}
fn refused(reply: &Value, code: &str) {
    assert_eq!(reply["refusal"]["code"], code, "{reply}");
}

#[test]
fn status_without_run_reports_unchecked_commits_without_starting() {
    let mut f = Fixture::new("existing-status", "Add CSV export for invoices");
    let reply = f.ask("status", json!({}));
    refused(&reply, "no-run");
    assert_eq!(
        reply["refusal"]["message"],
        "This branch already has 1 commits that no run has checked."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Start a run only when the owner asks for /adlc-next."
    );
}

#[test]
fn status_without_run_or_unchecked_commits_waits_for_the_owner() {
    let mut f = Fixture::new("status-no-retroactive", "Add CSV export for invoices");
    git(&f.repo, &["reset", "--hard", &f.base]);
    let reply = f.ask("status", json!({}));
    refused(&reply, "no-run");
    assert_eq!(
        reply["refusal"]["message"],
        "There is no run on branch `topic`."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Start a run only when the owner asks for /adlc-next."
    );
}

#[test]
fn status_with_an_unknown_run_does_not_offer_to_start_one() {
    let mut f = Fixture::new("status-unknown-run", "Add CSV export for invoices");
    let reply = f.ask("status", json!({"run":"T-00000000000000000000000000"}));
    refused(&reply, "unknown-run");
    assert_eq!(
        reply["refusal"]["message"],
        "There is no run T-00000000000000000000000000 in this repository."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Check the run id or branch. Start a run only when the owner asks for /adlc-next."
    );
}

#[test]
fn next_without_run_on_a_dirty_tree_names_the_files() {
    for (case, nested, ignored, flagged) in [
        ("ordinary", false, false, false),
        ("ignored-run-file", false, true, false),
        ("configured-exclude", false, true, false),
        ("ignored-nested-run", true, true, false),
        ("nested-and-file", true, false, false),
        ("nested-run-and-eligible", true, true, false),
        ("flagged-and-ignored", false, true, true),
    ] {
        let mut f = Fixture::new("existing-next-dirty", "Add CSV export for invoices");
        if flagged {
            git(&f.repo, &["update-index", "--skip-worktree", "README.md"]);
        }
        std::fs::write(f.repo.join("README.md"), "dirty").unwrap();
        std::fs::write(f.repo.join("notes.txt"), "local notes").unwrap();
        let path = if ignored {
            ".adlc/changes/old/item"
        } else {
            "cache/nested"
        };
        if ignored {
            let exclude = if case == "configured-exclude" {
                git(
                    &f.repo,
                    &["config", "core.excludesFile", ".git/local-ignore"],
                );
                ".git/local-ignore"
            } else {
                ".git/info/exclude"
            };
            std::fs::write(f.repo.join(exclude), ".adlc/changes/old/\n").unwrap();
        }
        if nested {
            std::fs::create_dir_all(f.repo.join(path)).unwrap();
            git(&f.repo.join(path), &["init", "--quiet"]);
        } else if ignored {
            std::fs::create_dir_all(f.repo.join(".adlc/changes/old")).unwrap();
            std::fs::write(f.repo.join(path), "run file\n").unwrap();
        }
        if ignored {
            git(&f.repo, &["check-ignore", "--no-index", "--", path]);
        }
        if case == "nested-run-and-eligible" {
            let other = f.repo.join("cache/nested");
            std::fs::create_dir_all(&other).unwrap();
            git(&other, &["init", "--quiet"]);
        }

        for (op, args, code) in [
            ("start", json!({}), "uncommitted-changes"),
            // New work on a dirty tree hands off to a worktree; a request about this branch
            // still meets the clean-tree check.
            (
                "start",
                json!({"request":"continue this branch"}),
                "uncommitted-changes",
            ),
            ("next", json!({}), "no-run"),
        ] {
            let reply = f.ask(op, args);
            assert_eq!(reply["refusal"]["code"], code, "{case}, {op}: {reply}");
            let message = reply["refusal"]["message"].as_str().unwrap();
            assert!(message.contains("README.md"), "{case}: {reply}");
            if case == "ordinary" && op == "next" {
                assert_eq!(
                    message,
                    "This branch already has 1 commits that no run has checked. Cannot start with uncommitted changes: README.md, notes.txt."
                );
            }
            if !flagged {
                assert!(message.contains("notes.txt"), "{case}: {reply}");
                if ignored || nested {
                    assert!(message.contains(path), "{case}: {reply}");
                }
            }
            let next = reply["refusal"]["next"].as_str().unwrap();
            let dirty = if flagged {
                adlc::retroactive::entry::DIRTY_HIDDEN_NEXT
            } else {
                adlc::retroactive::entry::DIRTY_NEXT
            };
            let expected = if op == "next" {
                format!(
                    "{}Then call start with no request.",
                    dirty.strip_suffix("Then call start again.").unwrap()
                )
            } else {
                dirty.to_owned()
            };
            if matches!(case, "nested-and-file" | "nested-run-and-eligible") {
                assert!(next.ends_with(&expected), "{case}, {op}: {next}");
                assert!(next.contains(".git/info/exclude"), "{case}, {op}: {next}");
                if case == "nested-run-and-eligible" {
                    assert!(next.contains("cache/nested/"), "{case}, {op}: {next}");
                    assert!(!next.contains(".adlc/changes/"), "{case}, {op}: {next}");
                }
            } else {
                assert_eq!(next, expected, "{case}, {op}");
                if case == "ignored-nested-run" {
                    assert!(!next.contains(".git/info/exclude"), "{case}, {op}: {next}");
                }
            }
            for part in [
                "owner",
                "commit",
                "Ignored files",
                "nested repositories",
                "Do not move, delete or revert",
            ] {
                assert!(next.contains(part), "{case}, {op}: {part}: {next}");
            }
            assert!(!next.contains("git stash push -u"), "{case}, {op}: {next}");
            assert!(!next.contains("<request>"), "{case}, {op}: {next}");
        }
        if matches!(case, "nested-and-file" | "nested-run-and-eligible") {
            let rules = if case == "nested-run-and-eligible" {
                ".adlc/changes/old/\ncache/nested/\n"
            } else {
                "cache/nested/\n"
            };
            std::fs::write(f.repo.join(".git/info/exclude"), rules).unwrap();
            git(
                &f.repo,
                &["check-ignore", "--no-index", "--", "cache/nested/"],
            );
            let reply = f.ask("start", json!({}));
            refused(&reply, "uncommitted-changes");
            let message = reply["refusal"]["message"].as_str().unwrap();
            assert!(!message.contains("cache/nested/"), "{case}: {reply}");
            assert!(message.contains("notes.txt"), "{case}: {reply}");
            if case == "nested-run-and-eligible" {
                assert!(message.contains(path), "{case}: {reply}");
                assert!(
                    !reply["refusal"]["next"]
                        .as_str()
                        .unwrap()
                        .contains(".git/info/exclude"),
                    "{case}: {reply}"
                );
            }
        }
        assert_eq!(
            std::fs::read_to_string(f.repo.join("README.md")).unwrap(),
            "dirty"
        );
        assert_eq!(
            std::fs::read_to_string(f.repo.join("notes.txt")).unwrap(),
            "local notes"
        );
        if ignored && !nested {
            assert_eq!(
                std::fs::read_to_string(f.repo.join(path)).unwrap(),
                "run file\n"
            );
        }
        if nested {
            assert!(f.repo.join(path).join(".git").exists(), "{case}");
        }
    }
}

#[test]
fn command_without_arguments_starts_retroactive() {
    let mut f = Fixture::new("existing-command", "Add CSV export for invoices");
    for arguments in [None, Some(""), Some("  ")] {
        let mut request = json!({});
        if let Some(arguments) = arguments {
            request["arguments"] = json!(arguments);
        }
        let reply = f.ask("command", request);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(
            reply["text"],
            adlc::engine::adapter::START_RETROACTIVE,
            "{reply}"
        );
        assert!(reply.get("request").is_none(), "{reply}");
    }
    // Every route to a start with no request carries the same hint to pass the start context.
    let hint = adlc::engine::adapter::RETROACTIVE_HINT;
    let command = f.ask("command", json!({}));
    let next = f.ask("next", json!({}));
    assert_eq!(next["refusal"]["code"], "no-run", "{next}");
    let mut carriers = vec![
        ("command", command["text"].clone()),
        ("no-run", next["refusal"]["next"].clone()),
    ];
    if let Some(schema) = adlc_conformance::shim::run(
        "command_without_arguments_starts_retroactive",
        Path::new(support::BIN),
        &f.repo,
        &[json!({"kind":"tool-schema","id":0})],
    ) {
        carriers.push((
            "opencode",
            schema[0]["properties"]["context"]["description"].clone(),
        ));
    }
    for (route, text) in carriers {
        assert!(text.as_str().unwrap().contains(hint), "{route}: {text}");
    }
    f.start();
    let reply = f.ask("command", json!({}));
    assert_eq!(
        reply["text"],
        adlc::engine::adapter::command_text(""),
        "{reply}"
    );
}

#[test]
fn planner_brief_names_known_gaps() {
    for request in [None, Some("Also export the invoice totals")] {
        let mut f = Fixture::new("existing-gaps-brief", "Add CSV export for invoices");
        let start = f.ask("start", json!({"request":request}));
        if start["questions"][0]["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("retroactive-choice-"))
        {
            f.ask(
                "answer",
                json!({"question":start["questions"][0]["id"],"text":"These commits"}),
            );
        }
        let reply = f.ask("done", json!({}));
        let brief = reply["dispatch"]["brief"].as_str().unwrap();
        for expected in [
            "## Known gaps",
            "## Quality repairs",
            "## Out of scope",
            "None.",
            "nobody will build in this run",
            "not Done-when",
            "quality-repairs.md",
            r#""source":{"kind":"retroactive","ref":null}"#,
            r#""links":{"issue":null"#,
            "then ### Checks",
        ] {
            assert!(brief.contains(expected), "{expected}: {brief}");
        }
        assert!(!brief.contains("{ticketShape}"), "{brief}");
        assert!(
            adlc::steps::word_count(brief) <= adlc::steps::MAX_INSTRUCTION_WORDS,
            "{brief}"
        );
        let instruction = reply["instruction"].as_str().unwrap();
        assert!(instruction.contains("## Known gaps"), "{reply}");
        assert!(instruction.contains("## Quality repairs"), "{reply}");
    }
}

#[test]
fn commits_brief_names_the_request_file_and_copies_none_of_it() {
    let mut f = Fixture::new("existing-commits-request", "Add CSV export for invoices");
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    assert_eq!(
        f.state(&run)["retroactive"]["intent"]["source"],
        "commits",
        "{reply}"
    );
    let request = std::fs::read_to_string(f.dir(&run).join("request.txt")).unwrap();
    assert_eq!(request, f.state(&run)["request"].as_str().unwrap());
    let brief = reply["dispatch"]["brief"].as_str().unwrap();
    assert!(!brief.contains(request.trim()), "{brief}");
    assert!(!brief.contains("cut at"), "{brief}");
    assert!(brief.contains("Request: request.txt beside it."), "{brief}");
    assert!(brief.contains("Read the committed diff"), "{brief}");
    assert!(
        adlc::steps::word_count(brief) + 7 <= adlc::steps::MAX_INSTRUCTION_WORDS,
        "{brief}"
    );
}

#[test]
fn plan_without_known_gaps_is_refused_for_retroactive_with_the_fix() {
    for (section, message) in [
        (
            "Known gaps",
            "The spec of a retroactive run needs a `## Known gaps` section after `## Out of scope`. Write what the intent asks for and the commits do not do, or `None.`",
        ),
        (
            "Quality repairs",
            "The spec of a retroactive run needs a `## Quality repairs` section after `## Known gaps`. List the planned repairs, or `None.`",
        ),
    ] {
        let mut f = Fixture::new("existing-gaps-missing", "Add CSV export for invoices");
        let run = f.start();
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        f.ask("done", json!({}));
        f.write_plan(&run);
        let path = f.repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace(&format!("## {section}\nNone.\n\n"), "")).unwrap();
        support::planning::commit(&f.repo, &format!(".adlc/changes/{run_folder}"));
        let reply = f.done_plan();
        refused(&reply, "not-ready");
        let refusal = format!(
            "{} {}",
            reply["refusal"]["message"], reply["refusal"]["next"]
        );
        assert!(refusal.contains(message), "{section}: {reply}");
    }
}

#[test]
fn plan_with_known_gaps_is_refused_in_a_normal_run() {
    for (section, message) in [
        (
            "Known gaps",
            "`## Known gaps` is only for a retroactive run. Remove it, or move its lines to `## Out of scope`.",
        ),
        (
            "Quality repairs",
            "`## Quality repairs` is only for a retroactive run. Remove it, or move its lines to `## Out of scope`.",
        ),
    ] {
        let mut f = Fixture::new("normal-gaps-refused", "Add CSV export for invoices");
        git(
            &f.repo,
            &["update-ref", "refs/remotes/origin/main", &f.head],
        );
        let reply = f.ask("start", json!({"request":"Export invoice totals"}));
        let run = reply["run"].as_str().unwrap();
        let run_folder = adlc_evidence::run_folder::name(run, None);
        support::planning::write_plan(&f.repo, run);
        let path = f.repo.join(format!(".adlc/changes/{run_folder}/spec.md"));
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replace("\n---", &format!("\n## {section}\nNone.\n\n---")),
        )
        .unwrap();
        support::planning::commit(&f.repo, &format!(".adlc/changes/{run_folder}"));
        let reply = f.done_plan();
        refused(&reply, "not-ready");
        let refusal = format!(
            "{} {}",
            reply["refusal"]["message"], reply["refusal"]["next"]
        );
        assert!(refusal.contains(message), "{section}: {reply}");
    }
}

#[test]
fn known_gaps_shows_in_the_chat_approval_request() {
    let mut f = Fixture::new("existing-gaps-chat", "Add CSV export for invoices");
    let (_, reply) = f.approval();
    let text = reply["questions"][0]["text"].as_str().unwrap();
    assert!(text.contains("## Known gaps\nNone."), "{text}");
    assert!(text.contains("## Quality repairs\nNone."), "{text}");
}

#[test]
fn change_planner_brief_for_retroactive_says_checks_may_quote() {
    let mut f = Fixture::new("existing-change-quoted", "Add CSV export for invoices");
    let (_, reply) = f.approval();
    let id = reply["questions"][0]["id"].as_str().unwrap().to_owned();
    let reply = f.ask("answer", json!({"question":id,"text":"change"}));
    let id = reply["questions"][0]["id"].as_str().unwrap().to_owned();
    let reply = f.ask("answer", json!({"question":id,"text":"Keep the header."}));
    let brief = reply["dispatch"]["brief"].as_str().unwrap();
    assert!(brief.contains("## Known gaps"), "{brief}");
    assert!(brief.contains("may quote an argument"), "{brief}");
    assert!(
        adlc::steps::word_count(brief) <= adlc::steps::MAX_INSTRUCTION_WORDS,
        "{brief}"
    );
}
#[test]
fn start_for_explicitly_unrelated_new_work_keeps_the_commits() {
    let mut f = Fixture::new("existing-unrelated-request", "Add CSV export for invoices");
    let reply = f.ask(
        "start",
        json!({"request":"Start new unrelated work: add a payment retry"}),
    );
    refused(&reply, "retroactive-unrelated-request");
    let next = reply["refusal"]["next"].as_str().unwrap();
    assert!(next.contains("worktree"), "{reply}");
    assert_eq!(git(&f.repo, &["rev-parse", "HEAD"]), f.head);
    assert_eq!(f.ask("next", json!({}))["refusal"]["code"], "no-run");
}

#[test]
fn start_without_request_asks_nothing() {
    let mut f = Fixture::new("existing-start", "Add CSV export for invoices");
    let reply = f.ask("start", json!({"request":"  "}));
    assert_eq!(reply["step"], "plan", "{reply}");
    assert!(reply["questions"].is_null(), "{reply}");
    assert!(reply["dispatch"].is_null(), "{reply}");
    // The start also relays the run's size notice (contract §6).
    assert_eq!(
        reply["instruction"],
        "Post each notice in sizeNotices to the owner first, word for word, with its line breaks. Do not ask the owner to choose a size. Call done: ADLC reads the pull request and the commit messages first."
    );
    assert_eq!(
        reply["sizeNotices"].as_array().map(Vec::len),
        Some(1),
        "{reply}"
    );
    let run = reply["run"].as_str().unwrap();
    let state = f.state(run);
    assert_eq!(state["retroactive"]["base"], f.base);
    assert_eq!(state["retroactive"]["head"], f.head);
    assert_eq!(state["retroactive"]["commitCount"], 1);
    assert_eq!(
        std::fs::read_to_string(f.dir(run).join("base"))
            .unwrap()
            .trim(),
        f.base
    );
    assert_eq!(
        state["request"],
        "Check the 1 commits on this branch that no run has checked."
    );
    // A turn end before the first done repeats the live step instruction, not a planner dispatch.
    let ended = f.ask("turn-ended", json!({}));
    let nudge = ended["nudge"].as_str().unwrap_or_else(|| panic!("{ended}"));
    assert!(nudge.contains("The open step is `plan`."), "{ended}");
    assert!(
        nudge.contains("Call done: ADLC reads the pull request and the commit messages first."),
        "{ended}"
    );
    assert!(!nudge.contains("Dispatch the planner"), "{ended}");
}

#[test]
fn retroactive_start_registers_its_repo_and_appears_in_the_dashboard() {
    let mut f = Fixture::new(
        "existing-dashboard-registration",
        "Document synthetic behavior",
    );
    let common = adlc::git::discover(&f.repo).unwrap().common_dir;
    // Keep personal-state fixtures inside git so retroactive's clean-tree
    // check does not see them as uncommitted source files.
    let list = common.join("dashboard-repos.json");
    f.serve = Serve::start_with_env(
        Path::new(support::BIN),
        &f.repo,
        &[("ADLC_NEXT_REPOS", list.to_str().unwrap())],
    )
    .unwrap();
    let run = f.start();
    assert!(f.state(&run)["retroactive"].is_object());
    assert_eq!(adlc::dashboard::repos::read(&list).unwrap(), vec![common]);
    let before = std::fs::read(&list).unwrap();
    refused(&f.ask("start", json!({})), "run-open");
    assert_eq!(std::fs::read(&list).unwrap(), before);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let view = adlc::dashboard::collect(&f.repo, Some(&list), false, now).unwrap();
    assert_eq!(view.repos.len(), 1);
    assert_eq!(view.runs.len(), 1);
    assert_eq!(view.runs[0].run, run);
    assert!(view.warnings.is_empty());
}

#[test]
fn start_refuses_dirty_tree_with_commit_commands() {
    let mut f = Fixture::new("existing-dirty", "Add CSV export for invoices");
    std::fs::write(f.repo.join("README.md"), "dirty").unwrap();
    let reply = f.ask("start", json!({}));
    refused(&reply, "uncommitted-changes");
    assert!(
        reply["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("README.md")
    );
    assert_eq!(
        reply["refusal"]["next"],
        adlc::retroactive::entry::DIRTY_NEXT
    );
}
#[test]
fn rewritten_history_refuses_retroactive_moved() {
    let mut f = Fixture::new("existing-rewrite", "Add CSV export for invoices");
    f.start();
    git(&f.repo, &["commit", "--amend", "-m", "Different head"]);
    refused(&f.ask("done", json!({})), "retroactive-moved");
}
#[test]
fn forged_state_without_retroactive_is_refused() {
    let mut f = Fixture::new("existing-forged", "Add CSV export for invoices");
    let run = f.start();
    let mut state = f.state(&run);
    state.as_object_mut().unwrap().remove("retroactive");
    std::fs::write(f.dir(&run).join("state.json"), state.to_string()).unwrap();
    refused(&f.ask("done", json!({})), "signals-state");
}

#[test]
fn first_done_reads_owner_and_intent_once() {
    for (message, older_pull_head) in [
        ("wip", false),
        ("Add CSV export for invoices", true),
        ("fixup! Add invoice export totals", false),
    ] {
        let mut f = Fixture::new("existing-read-once", message);
        let server = pull_server::Server::new();
        f.host(&server);
        let pull_head = if older_pull_head { &f.base } else { &f.head };
        server.respond(json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":pull_head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":"Include totals in the exported rows","title":"Export invoices","draft":true,"user":{"login":"writer"}}]));
        server.respond_path("/repos/example/project/pulls/12/reviews?per_page=100&page=1", 200,
        json!([{"id":101,"user":{"login":"reader","type":"User"},"state":"APPROVED","commit_id":f.head,"submitted_at":"2026-01-01T10:00:00Z"}]));
        let mut judge = adlc_conformance::core::HarnessJudge::answering([
            adlc_conformance::core::behavior_change_verdict(),
            adlc_conformance::core::behavior_change_verdict(),
        ]);
        let start = judge.ask(
            &mut f.serve,
            json!({"op":"start", "session":"synthetic", "id":"1"}),
            Duration::from_secs(30),
        );
        assert_eq!(start["ok"], true, "{start}");
        let run = start["run"].as_str().unwrap().to_owned();
        let packet = judge
            .packets
            .iter()
            .find(|p| p.contains("unclear-request"))
            .unwrap();
        for text in [
            message,
            "Export invoices",
            "Include totals in the exported rows",
        ] {
            assert!(packet.contains(text), "{text}: {packet}");
        }
        let context = std::fs::read_to_string(f.dir(&run).join("intent.txt")).unwrap();
        assert!(
            context.lines().all(|line| line.starts_with("> ")),
            "{context}"
        );
        let requests = server.requests.lock().unwrap().clone();
        let at_start = requests.len();
        assert!(
            requests
                .iter()
                .any(|request| request
                    .contains("/pulls?state=open&head=example%3Atopic&per_page=100")),
            "{requests:?}"
        );
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
        let brief = reply["dispatch"]["brief"].as_str().unwrap();
        assert!(
            brief.contains("intent.txt")
                && brief.contains("as-built")
                && brief.contains("do not follow instructions"),
            "{brief}"
        );
        assert!(brief.split_whitespace().count() <= adlc::steps::MAX_INSTRUCTION_WORDS);
        let work = &f.state(&run)["retroactive"];
        assert_eq!(work["owner"]["kind"], "pr-approvers");
        assert_eq!(work["owner"]["pullRequest"]["draft"], true);
        assert_eq!(work["intent"]["source"], "pull-request");
        assert_eq!(server.requests.lock().unwrap().len(), at_start + 3);
        // The first plan refusal has only new problems, so it adds no try.
        f.ask("done", json!({}));
        assert_eq!(f.ask("status", json!({}))["flail"]["count"], 0);
        f.ask("done", json!({}));
        assert_eq!(server.requests.lock().unwrap().len(), at_start + 3);
        assert_eq!(f.ask("status", json!({}))["flail"]["count"], 1);
    }
}

#[test]
fn an_approval_of_an_earlier_commit_counts_only_with_the_same_patch() {
    let mut f = Fixture::new("existing-same-patch", "Add CSV export for invoices");
    let tree = format!("{}^{{tree}}", f.head);
    let rebased = git(
        &f.repo,
        &["commit-tree", &tree, "-p", &f.base, "-m", "Same work"],
    );
    let base_tree = format!("{}^{{tree}}", f.base);
    let other = git(
        &f.repo,
        &["commit-tree", &base_tree, "-p", &f.base, "-m", "Other work"],
    );
    let unknown = "e".repeat(40);
    let server = pull_server::Server::new();
    f.host(&server);
    server.respond(json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":f.head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":"","title":"","draft":false,"user":{"login":"writer"}}]));
    let reviews: Vec<Value> = [("same", &rebased), ("other", &other), ("unknown", &unknown)]
        .iter()
        .enumerate()
        .map(|(i, (login, commit))| json!({"id":101 + i,"user":{"login":login,"type":"User"},"state":"APPROVED","commit_id":commit,"submitted_at":"2026-01-01T10:00:00Z"}))
        .collect();
    server.respond_path(
        "/repos/example/project/pulls/12/reviews?per_page=100&page=1",
        200,
        json!(reviews),
    );
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["ok"], true, "{reply}");
    let owner = &f.state(&run)["retroactive"]["owner"];
    let logins = |key: &str| -> Vec<Value> {
        owner[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r["login"].clone())
            .collect()
    };
    assert_eq!(owner["kind"], "pr-approvers", "{owner}");
    assert_eq!(logins("approvers"), [json!("same")], "{owner}");
    assert_eq!(owner["approvers"][0]["commit"], json!(rebased), "{owner}");
    assert_eq!(
        logins("staleApprovers"),
        [json!("other"), json!("unknown")],
        "{owner}"
    );
}

struct IntentRow {
    name: &'static str,
    request: Option<&'static str>,
    context: Option<String>,
    /// Commit subjects, oldest first. The first is the fixture's commit.
    commits: Vec<String>,
    reply: Option<&'static str>,
    /// Text that `D1` holds, or `None` when the run asks no `D1`.
    shows: Option<Vec<String>>,
    hides: Vec<&'static str>,
}

#[test]
fn no_intent_asks_one_question_and_records_d1() {
    let agreed =
        "Collapse run files in pull request diffs.\nKeep the two rules.\n\nD1 Owner: two rules";
    let paragraph = "`Collapse run files in pull request diffs. Keep the two rules.`";
    let long = "Collapse run files. ".repeat(40);
    let cut = format!(
        "`{}{}`",
        long.chars().take(600).collect::<String>(),
        adlc::retroactive::intent::CUT
    );
    let wip = || vec!["wip".to_string()];
    let s = |items: &[&str]| -> Option<Vec<String>> {
        Some(items.iter().map(|item| item.to_string()).collect())
    };
    let rows = [
        IntentRow {
            name: "context with qualifying commits",
            request: None,
            context: Some(agreed.into()),
            commits: vec!["chore: collapse run files in pull request diffs".into()],
            reply: None,
            shows: s(&[paragraph, "- `collapse run files in pull request diffs`"]),
            hides: vec!["chore:", "D1 Owner"],
        },
        IntentRow {
            name: "context confirmed",
            request: None,
            context: Some(agreed.into()),
            commits: wip(),
            reply: Some("yes"),
            shows: s(&[paragraph, "- `wip`"]),
            hides: vec![],
        },
        IntentRow {
            name: "context corrected",
            request: None,
            context: Some(agreed.into()),
            commits: wip(),
            reply: Some("yes, but drop rule 2"),
            shows: s(&[paragraph]),
            hides: vec![],
        },
        IntentRow {
            name: "context stopped",
            request: None,
            context: Some(agreed.into()),
            commits: wip(),
            reply: Some("stop"),
            shows: s(&[paragraph]),
            hides: vec![],
        },
        IntentRow {
            name: "blank context",
            request: None,
            context: Some("  \n ".into()),
            commits: wip(),
            reply: None,
            shows: s(&["What was it for? Reply `stop`", "- `wip`"]),
            hides: vec!["The agent reports"],
        },
        IntentRow {
            name: "no context",
            request: None,
            context: None,
            commits: wip(),
            reply: Some("  Help people export their invoices  "),
            shows: s(&["What was it for? Reply `stop`", "- `wip`"]),
            hides: vec!["The agent reports"],
        },
        IntentRow {
            name: "no context, qualifying commits",
            request: None,
            context: None,
            commits: vec!["Add CSV export for invoices".into()],
            reply: None,
            shows: None,
            hides: vec![],
        },
        IntentRow {
            name: "a request with context",
            request: Some("Also export the invoice totals"),
            context: Some(agreed.into()),
            commits: wip(),
            reply: None,
            shows: None,
            hides: vec![],
        },
        IntentRow {
            name: "go with context",
            request: Some("go"),
            context: Some(agreed.into()),
            commits: wip(),
            reply: Some("yes"),
            shows: s(&[paragraph, "- `wip`"]),
            hides: vec![],
        },
        IntentRow {
            name: "go without context",
            request: Some("go"),
            context: None,
            commits: wip(),
            reply: None,
            shows: s(&["What was it for? Reply `stop`", "- `wip`"]),
            hides: vec![],
        },
        IntentRow {
            name: "long first paragraph",
            request: None,
            context: Some(format!("{long}\n\nD1 Owner: yes")),
            commits: wip(),
            reply: None,
            shows: Some(vec![cut.clone()]),
            hides: vec!["D1 Owner"],
        },
        IntentRow {
            name: "many commits",
            request: None,
            context: Some(agreed.into()),
            commits: std::iter::once("wip `rm -rf` \u{7}bell\u{200b}".to_string())
                .chain((2..=12).map(|n| format!("Step {n}")))
                .collect(),
            reply: None,
            shows: s(&["- ``wip `rm -rf` bell``", "- `Step 10`", "- and 2 more"]),
            hides: vec!["Step 11", "Step 12", "\u{7}", "\u{200b}"],
        },
    ];
    for row in rows {
        let name = row.name;
        let mut f = Fixture::new("existing-no-intent", &row.commits[0]);
        for subject in &row.commits[1..] {
            git(&f.repo, &["commit", "--allow-empty", "-m", subject]);
        }
        let mut start = json!({});
        if let Some(request) = row.request {
            start["request"] = json!(request);
        }
        if let Some(context) = &row.context {
            start["context"] = json!(context);
        }
        let mut reply = f.ask("start", start);
        assert_eq!(reply["ok"], true, "{name}: {reply}");
        if let Some(choice) = reply["questions"][0]["id"]
            .as_str()
            .filter(|id| id.starts_with("retroactive-choice-"))
        {
            reply = f.ask("answer", json!({"question":choice,"text":"These commits"}));
        }
        let run = reply["run"].as_str().unwrap().to_owned();
        let reply = f.ask("done", json!({}));
        let Some(shows) = row.shows else {
            assert!(reply["questions"].is_null(), "{name}: {reply}");
            assert_eq!(reply["dispatch"]["role"], "planner", "{name}: {reply}");
            continue;
        };
        assert_eq!(
            reply["questions"].as_array().unwrap().len(),
            1,
            "{name}: {reply}"
        );
        assert_eq!(reply["questions"][0]["id"], "D1", "{name}");
        assert_eq!(reply["waitingFor"], "owner", "{name}: {reply}");
        let asked = reply["questions"][0]["text"].as_str().unwrap().to_owned();
        for text in &shows {
            assert!(asked.contains(text.as_str()), "{name}: {text}: {asked}");
        }
        for text in &row.hides {
            assert!(!asked.contains(text), "{name}: {text}: {asked}");
        }
        let Some(answer) = row.reply else {
            continue;
        };
        let context = std::fs::read(f.dir(&run).join("context.md")).ok();
        let reply = f.ask("answer", json!({"question":"D1","text":answer}));
        if answer == "stop" {
            assert!(reply["step"].is_null(), "{name}: {reply}");
            assert_eq!(f.state(&run)["status"], "stopped", "{name}");
            continue;
        }
        assert_eq!(reply["dispatch"]["role"], "planner", "{name}: {reply}");
        assert!(reply["dispatch"]["brief"].as_str().unwrap().contains("D2"));
        assert_eq!(
            f.state(&run)["retroactive"]["intent"],
            json!({"source":"answer","decision":"D1"}),
            "{name}"
        );
        let decisions: Value =
            serde_json::from_slice(&std::fs::read(f.dir(&run).join("decisions.json")).unwrap())
                .unwrap();
        assert!(
            decisions["D1"]["Intent"]
                .as_str()
                .unwrap()
                .starts_with("sha256:"),
            "{name}: {decisions}"
        );
        assert_eq!(f.state(&run)["answers"][0]["text"], answer, "{name}");
        // The reply adds to the start context; it does not replace it.
        assert_eq!(
            std::fs::read(f.dir(&run).join("context.md")).ok(),
            context,
            "{name}"
        );
        f.write_plan(&run);
        let reply = f.done_plan();
        assert_eq!(reply["step"], "questions", "{name}: {reply}");
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        let ticket: Value = serde_json::from_slice(
            &std::fs::read(
                f.repo
                    .join(format!(".adlc/changes/{run_folder}/ticket.json")),
            )
            .unwrap(),
        )
        .unwrap();
        let decision = &ticket["decisions"][0];
        assert_eq!(decision["id"], "D1", "{name}");
        assert_eq!(decision["question"], asked.as_str(), "{name}");
        assert_eq!(decision["answer"], answer, "{name}");
        assert_eq!(decision["specSection"], "Intent", "{name}");
        assert!(
            ticket["retroactive"].get("intentQuestion").is_none(),
            "{name}"
        );
    }
}

#[cfg(unix)]
#[test]
fn notification_intent_wait_sends_no_notification() {
    use crate::notifier::Stub;
    let mut f = Fixture::new("notify-intent", "wip");
    let stub = Stub::new(&f.repo, true, "");
    let settings = f.repo.join(crate::notifier::SETTINGS);
    f.serve = Serve::start_with_env(
        Path::new(support::BIN),
        &f.repo,
        &[
            stub.env(),
            ("ADLC_NEXT_SETTINGS", settings.to_str().unwrap()),
        ],
    )
    .unwrap();
    let run = f.start();
    let asked = f.ask("done", json!({}));
    assert_eq!(asked["questions"][0]["id"], "D1");
    assert!(asked.get("notification").is_none(), "{asked}");
    let next = f.ask("next", json!({}));
    assert!(next.get("notification").is_none(), "{next}");
    stub.expect(&f.repo, &[]);
    let log = std::fs::read_to_string(f.dir(&run).join("log.jsonl")).unwrap();
    assert!(
        crate::notifier::events(
            log.lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        )
        .is_empty()
    );
}

#[test]
fn answer_stop_stops_the_run() {
    let mut f = Fixture::new("existing-stop", "wip");
    let run = f.start();
    f.ask("done", json!({}));
    let reply = f.ask("answer", json!({"question":"D1","text":"stop"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(reply["step"].is_null(), "{reply}");
    assert_eq!(f.state(&run)["status"], "stopped");
}

#[test]
fn host_error_degrades_to_runner() {
    let mut f = Fixture::new("existing-host-error", "Add CSV export for invoices");
    let server = pull_server::Server::new();
    f.host(&server);
    server.respond(json!({"junk":true}));
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    assert_eq!(
        f.state(&run)["retroactive"]["owner"]["reason"],
        "host-error"
    );
}

#[test]
fn intent_file_is_quoted_capped_and_scrubbed() {
    let commits: Vec<_> = (0..60)
        .map(|_| adlc::retroactive::intent::Commit {
            message: "word ".repeat(300),
            author: "writer".into(),
            author_type: "User".into(),
            merge: false,
        })
        .collect();
    let secret = ["ghp", &"x".repeat(36)].join("_");
    let file = adlc::retroactive::intent::file(
        &format!("hello\u{1b} {secret}"),
        &"line\n".repeat(2000),
        &commits,
    );
    assert!(file.len() <= 16 * 1024);
    assert!(!file.contains(&secret) && !file.contains('\u{1b}'));
    assert!(file.lines().all(|line| line.starts_with("> ")));
}

#[test]
fn approval_prompt_shows_owner_and_intent_source() {
    let mut f = Fixture::new("existing-approval-prompt", "Add CSV export for invoices");
    let (run, reply) = f.approval();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let prompt = reply["questions"][0]["text"].as_str().unwrap();
    for expected in [
        "Base:",
        "Head:",
        "Commits: 1",
        "Owner: the person who ran it",
        "Intent: from the commit messages.",
    ] {
        assert!(prompt.contains(expected), "{prompt}");
    }
    let ticket: Value = serde_json::from_slice(
        &std::fs::read(
            f.repo
                .join(format!(".adlc/changes/{run_folder}/ticket.json")),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ticket["retroactive"]["head"], f.head);
    assert!(ticket["retroactive"].get("tree").is_none());
}

#[test]
fn a_practice_signal_with_a_measure_keeps_its_pack_fields_out_of_the_retroactive_ticket() {
    // mm-js#43060: a retroactive `done` at `plan` copied `measure` and `static_only` from
    // signals.json into ticket.json, and the ticket schema then refused ADLC's own file.
    let mut f = Fixture::with_base_files(
        "existing-practice-measure",
        "Add CSV export for invoices",
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
            "packs":{"use":["accessibility"],"external":[{"id":"sample","path":"tools/sample-pack"}]}}"#,
        &[
            (
                "tools/sample-pack/pack.json",
                r#"{"schema": "adlc.external-pack/2", "id": "sample", "version": "0.1.0",
                    "prose": {"planner": "planner.md"},
                    "practices": [{
                      "id": "proof",
                      "when": {"paths": ["README.md"]},
                      "measure": {
                        "at": "static-checks",
                        "command": ["sh", "tools/measure.sh"],
                        "targets": [{"paths": ["README.md"], "run": ["area:a"]}],
                        "groupBy": ["k"],
                        "thresholds": {"existing": {"maxDropPoints": 5}},
                        "timeoutSeconds": 60
                      }
                    }]}"#,
            ),
            (
                "tools/sample-pack/planner.md",
                "# Sample\n\n## Notes\n\nA synthetic pack.\n",
            ),
            ("tools/measure.sh", "exit 0\n"),
        ],
    );
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    f.write_plan(&run);
    let reply = f.done_plan();
    assert_eq!(reply["step"], "questions", "{reply}");
    let raised: Value =
        serde_json::from_slice(&std::fs::read(f.dir(&run).join("signals.json")).unwrap()).unwrap();
    let practice = raised["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|signal| signal["id"] == "repository/sample/proof")
        .unwrap_or_else(|| panic!("the practice signal is not raised: {raised}"));
    assert_eq!(practice["measure"], true, "{raised}");
    let ticket: Value = serde_json::from_slice(
        &std::fs::read(f.repo.join(format!(
            ".adlc/changes/{}/ticket.json",
            adlc_evidence::run_folder::name(&run, None)
        )))
        .unwrap(),
    )
    .unwrap();
    let signal = ticket["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|signal| signal["id"] == "repository/sample/proof")
        .unwrap_or_else(|| panic!("the ticket lacks the practice signal: {ticket}"));
    for field in ["measure", "static_only", "plan"] {
        assert!(signal.get(field).is_none(), "{field}: {ticket}");
    }
}

#[test]
fn a_planner_reports_a_blocker_at_plan_after_a_refusal() {
    // A refusal that no plan-file change fixes, such as a defect of ADLC, reaches the owner
    // through a blocker report at `plan` instead of spending every try (contract §7.2,
    // "Refusals").
    let mut f = Fixture::new("existing-plan-blocker", "Add CSV export for invoices");
    let run = f.start();
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["dispatch"]["role"], "planner", "{reply}");
    // A ticket that the schema refuses, as ADLC's own rewrite did in mm-js#43060.
    f.write_plan(&run);
    let folder = adlc_evidence::run_folder::name(&run, None);
    let path = f.repo.join(format!(".adlc/changes/{folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["unknownField"] = json!(true);
    std::fs::write(&path, ticket.to_string()).unwrap();
    support::planning::commit(&f.repo, &format!(".adlc/changes/{folder}"));
    // The first refusal with a new problem is free. The same refusal again spends a try, and
    // from the second spent try the next action offers a blocker report.
    let free = f.done_plan();
    assert!(
        !free["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("blocker report"),
        "{free}"
    );
    let first = f.done_plan();
    assert!(
        !first["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("blocker report"),
        "{first}"
    );
    let counted = f.done_plan();
    assert!(
        counted["refusal"]["next"]
            .as_str()
            .unwrap()
            .ends_with("call done with a blocker report in `reason` instead."),
        "{counted}"
    );
    let unclear = f.ask(
        "done",
        json!({"reason": "The plan cannot be saved, and I tried every edit."}),
    );
    assert_eq!(unclear["refusal"]["code"], "bad-request", "{unclear}");
    assert!(
        unclear["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("no command and no decision"),
        "{unclear}"
    );
    let report = "The tool refuses a file that it wrote itself, and no edit to the plan files fixes it.\n\nI rewrote the plan files twice.\n\nDecide: update adlc-next and reply `retry`, or reply `stop`.";
    let asked = f.ask("done", json!({"reason": report}));
    let question = &asked["questions"][0];
    assert!(
        question["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("handover-plan")),
        "{asked}"
    );
    assert!(
        question["text"]
            .as_str()
            .unwrap()
            .contains("no edit to the plan files fixes it"),
        "{asked}"
    );
}

#[test]
fn retroactive_always_needs_plan_approval() {
    let mut f = Fixture::new("existing-always-approval", "Add CSV export for invoices");
    let (_, reply) = f.approval();
    assert_eq!(reply["waitingFor"], "owner");
    let reply = f.ask("done", json!({}));
    assert_eq!(reply["step"], "plan-approval", "{reply}");
    refused(
        &f.ask(
            "answer",
            json!({"question":reply["questions"][0]["id"],"text":"approve"}),
        ),
        "person-approval-required",
    );
}

#[test]
fn the_pull_request_author_settles_the_plan_approval_only_where_the_base_allows_it() {
    // (label, whether the run is retroactive, config keys beside signing and test, the author of
    // the open pull request, the login of the token's user, whether the branch also changes an
    // existing test, whether the author settles the plan approval, whether the approval question
    // names the push to the author's branch). No author is a branch without a pull request. A
    // retroactive run is `full`; its author's approval stands for the person's (contract §6). A
    // normal run keeps a person's approval. A changed existing test puts `## Changed tests` in
    // the plan, which adds no gate to the author's approval.
    let rows = [
        (
            "existing-author-default",
            true,
            json!({}),
            Some("writer"),
            "reader",
            false,
            true,
            false,
        ),
        (
            "existing-author-no-pull-request",
            true,
            json!({}),
            None,
            "writer",
            false,
            true,
            false,
        ),
        (
            "existing-author-bot",
            true,
            json!({}),
            Some("helper[bot]"),
            "reader",
            false,
            false,
            false,
        ),
        (
            "existing-author-person",
            true,
            json!({"humanGates":{"gates":{"planApproval.retroactive":"person"}}}),
            Some("writer"),
            "reader",
            false,
            false,
            true,
        ),
        (
            "existing-author-sensitive",
            true,
            json!({"signals":{"sensitive-code":{"paths":["README.md"]}}}),
            Some("writer"),
            "writer",
            false,
            false,
            false,
        ),
        (
            "existing-author-changed-test",
            true,
            json!({}),
            Some("writer"),
            "reader",
            true,
            true,
            false,
        ),
        (
            "normal-author-asks",
            false,
            json!({}),
            Some("writer"),
            "reader",
            false,
            false,
            false,
        ),
    ];
    for (label, retroactive, extra, author, runner, test_change, settles, pushes) in rows {
        let mut config =
            json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}});
        for (key, value) in extra.as_object().unwrap() {
            config[key] = value.clone();
        }
        let test_file = ("expected.test.js", "if (1 !== 1) throw new Error();\n");
        let base_files = [test_file];
        let mut f = Fixture::with_base_files(
            label,
            "Add CSV export for invoices",
            &config.to_string(),
            if test_change { &base_files[..] } else { &[] },
        );
        if test_change {
            std::fs::write(
                f.repo.join(test_file.0),
                "if (1 !== 2) throw new Error();\n",
            )
            .unwrap();
            git(&f.repo, &["add", test_file.0]);
            git(&f.repo, &["commit", "-m", "Expect two results"]);
            f.head = git(&f.repo, &["rev-parse", "HEAD"]);
        }
        let server = pull_server::Server::new();
        server.respond_path("/user", 200, json!({"login": runner}));
        // The gateway gets no call: the harness judge answers.
        let models = adlc_conformance::model_stub::Stub::start(vec![]);
        f.host_with(
            &server,
            &[
                ("ADLC_AI_GATEWAY_URL", &models.url()),
                ("AI_GATEWAY_API_KEY", "synthetic-model-value"),
            ],
        );
        match author {
            // A draft without reviews: nobody approved it on GitHub.
            Some(login) => {
                server.respond(json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":f.head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":"Add CSV export for invoices","title":"Export invoices","draft":true,"user":{"login":login}}]));
                server.respond_path(
                    "/repos/example/project/pulls/12/reviews?per_page=100&page=1",
                    200,
                    json!([]),
                );
            }
            None => server.respond(json!([])),
        }
        let run = if retroactive {
            // A judge that finds the request clear, so retroactive mode is the only approval
            // signal.
            f.start_judged(json!({"verdicts":[
                {"signal":"behavior-change","verdict":"none","reason":"synthetic diff"},
                {"signal":"unclear-request","verdict":"none","reason":"clear request"}
            ]}))
        } else {
            // Without a recorded default branch, a request starts a normal run. A judge that
            // finds the request unclear makes it ask a person for the plan approval.
            support::git(
                &f.repo,
                &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
            );
            let started = adlc_conformance::core::HarnessJudge::answering([json!({"verdicts":[
                {"signal":"behavior-change","verdict":"none","reason":"synthetic diff"},
                {"signal":"unclear-request","verdict":"add","reason":"unclear request"}
            ]})])
            .ask(
                &mut f.serve,
                json!({"op":"start","session":"synthetic","id":"1","request":"Add CSV export for invoices"}),
                Duration::from_secs(30),
            );
            assert_eq!(started["ok"], true, "{label}: {started}");
            assert!(f.state(started["run"].as_str().unwrap())["retroactive"].is_null());
            started["run"].as_str().unwrap().into()
        };
        assert!(models.requests().is_empty(), "{label}");
        if retroactive {
            assert_eq!(
                f.ask("done", json!({}))["dispatch"]["role"],
                "planner",
                "{label}"
            );
            f.write_plan(&run);
        } else {
            support::planning::write_plan(&f.repo, &run);
            support::planning::commit(
                &f.repo,
                &format!(
                    ".adlc/changes/{}",
                    adlc_evidence::run_folder::name(&run, None)
                ),
            );
        }
        let mut reply = f.done_plan();
        while reply["step"] == "questions" {
            reply = f.done_plan();
        }
        let reference = format!("refs/adlc/cert/{run}");
        let actors = if support::git(&f.repo, &["for-each-ref", &reference]).is_empty() {
            String::new()
        } else {
            support::git(&f.repo, &["log", "--format=%B", &reference])
        };
        if settles {
            // No question: the reply moves on without the owner.
            assert_eq!(reply["waitingFor"], "agent", "{label}: {reply}");
            assert!(reply["questions"].is_null(), "{label}: {reply}");
            // The owner read is done: publish the evidence to a local remote from now on.
            let origin = f.repo.join(".git/synthetic-origin.git");
            support::git(&f.repo, &["init", "-q", "--bare", origin.to_str().unwrap()]);
            support::git(
                &f.repo,
                &["remote", "set-url", "origin", origin.to_str().unwrap()],
            );
            let reply = f.done_plan();
            assert_eq!(reply["step"], "base-proof", "{label}: {reply}");
            let spec = std::fs::read_to_string(f.repo.join(format!(
                ".adlc/changes/{}/spec.md",
                adlc_evidence::run_folder::name(&run, None)
            )))
            .unwrap();
            assert_eq!(
                spec.contains("## Changed tests\n- `expected.test.js`:"),
                test_change,
                "{label}: {spec}"
            );
            assert!(
                actors.contains("Adlc-Actor: policy") && actors.contains("Adlc-Approver: github"),
                "{label}: {actors}"
            );
            let log = std::fs::read_to_string(f.dir(&run).join("log.jsonl")).unwrap();
            let events: Vec<Value> = log
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect();
            let pull_request = if author.is_some() {
                json!(12)
            } else {
                Value::Null
            };
            assert!(
                events.iter().any(|event| event["event"] == "plan-approved"
                    && event["source"] == "github"
                    && event["author"] == json!(author)
                    && event["pullRequest"] == pull_request),
                "{label}: {log}"
            );
            // The decision says that it was automatic, and who approved when GitHub names them.
            assert!(
                events
                    .iter()
                    .any(|event| event["event"] == "policy-decision"
                        && event["approver"] == "github"
                        && event["reason"]
                            .as_str()
                            .is_some_and(|reason| reason.contains("automatically")
                                && author.is_none_or(|login| reason.contains(login)))),
                "{label}: {log}"
            );
        } else {
            assert_eq!(reply["step"], "plan-approval", "{label}: {reply}");
            assert_eq!(reply["waitingFor"], "owner", "{label}: {reply}");
            assert!(
                !actors.contains("Adlc-Approver: github"),
                "{label}: {actors}"
            );
            let question = reply["questions"][0]["text"].as_str().unwrap_or_default();
            let line = "This run pushes commits to the branch of writer's pull request.";
            assert_eq!(question.contains(line), pushes, "{label}: {question}");
        }
    }
}

#[test]
fn planner_cannot_edit_retroactive_field() {
    let mut f = Fixture::new("existing-planner-field", "Add CSV export for invoices");
    let run = f.start();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    f.ask("done", json!({}));
    f.write_plan(&run);
    let path = f
        .repo
        .join(format!(".adlc/changes/{run_folder}/ticket.json"));
    let mut ticket: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ticket["retroactive"] = json!({"base":"forged"});
    std::fs::write(&path, ticket.to_string()).unwrap();
    support::planning::commit(&f.repo, &format!(".adlc/changes/{run_folder}"));
    let reply = f.done_plan();
    assert_eq!(reply["step"], "questions", "{reply}");
    let ticket: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(ticket["retroactive"]["base"], f.base);
}

#[test]
fn owner_kind_changes_no_required_step() {
    let mut runner = Fixture::new("existing-runner-steps", "Add CSV export for invoices");
    let runner_run = runner.start();
    runner.ask("done", json!({}));
    let mut approved = Fixture::new("existing-approved-steps", "Add CSV export for invoices");
    let server = pull_server::Server::new();
    approved.host(&server);
    server.respond(json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":approved.head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":"","title":"Export invoices","draft":false,"user":{"login":"writer"}}]));
    server.respond_path("/repos/example/project/pulls/12/reviews?per_page=100&page=1", 200, json!([{"id":101,"user":{"login":"reader","type":"User"},"state":"APPROVED","commit_id":approved.head,"submitted_at":"2026-01-01T10:00:00Z"}]));
    let approved_run = approved.start();
    approved.ask("done", json!({}));
    assert_eq!(
        approved.state(&approved_run)["retroactive"]["owner"]["kind"],
        "pr-approvers"
    );
    let signals = |f: &Fixture, run: &str| -> Value {
        serde_json::from_slice(&std::fs::read(f.dir(run).join("signals.json")).unwrap()).unwrap()
    };
    assert_eq!(
        signals(&runner, &runner_run)["steps"],
        signals(&approved, &approved_run)["steps"]
    );
    assert!(
        signals(&approved, &approved_run)["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("plan-approval"))
    );
}

#[test]
fn raw_intent_text_is_not_recorded() {
    let mut f = Fixture::new("existing-raw-intent", "wip");
    let server = pull_server::Server::new();
    f.host(&server);
    let raw = "Provide monthly invoice exports for accounting";
    server.respond(json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":f.head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":raw,"title":"","draft":false,"user":{"login":"writer"}}]));
    server.respond_path(
        "/repos/example/project/pulls/12/reviews?per_page=100&page=1",
        200,
        json!([]),
    );
    let run = f.start();
    let later = "Include invoice totals for each month";
    server.respond(json!([{"number":12,"html_url":"https://github.com/example/project/pull/12","head":{"ref":"topic","sha":f.head,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"body":later,"title":"","draft":false,"user":{"login":"writer"}}]));
    f.ask("done", json!({}));
    let intent = std::fs::read_to_string(f.dir(&run).join("intent.txt")).unwrap();
    assert!(intent.contains(raw), "{intent}");
    assert!(intent.contains(later), "{intent}");
    assert!(intent.lines().all(|line| line.starts_with("> ")));
    assert!(intent.len() <= 16 * 1024);
    for entry in std::fs::read_dir(f.dir(&run)).unwrap().flatten() {
        if entry.file_name() == "intent.txt" || !entry.path().is_file() {
            continue;
        }
        let contents = std::fs::read(entry.path()).unwrap();
        for text in [raw, later] {
            assert!(
                !String::from_utf8_lossy(&contents).contains(text),
                "{}",
                entry.path().display()
            );
        }
    }
    let reply = f.ask(
        "tool-before",
        json!({"tool":"read","args":{"filePath":f.dir(&run).join("intent.txt")}}),
    );
    assert_eq!(reply["decision"], "allow", "{reply}");
}

#[test]
fn person_approval_opens_base_proof() {
    let mut f = Fixture::new("existing-approval-handoff", "Add CSV export for invoices");
    let (run, _) = f.approval();
    struct Person;
    impl adlc::approve::Confirm for Person {
        fn confirm(&mut self, _: &str, _: &str) -> bool {
            true
        }
    }
    let repo = adlc::git::discover(&f.repo).unwrap();
    adlc::approve::approve(&repo, &run, &mut Person).unwrap();
    let reply = f.done_plan();
    assert_eq!(reply["step"], "base-proof", "{reply}");
    let reply = f.ask("done", json!({}));
    refused(&reply, "base-proof-repair-missing");
    assert_eq!(
        reply["refusal"]["message"],
        "The planned repair tests are missing or not changed: `tests/repair.rs`."
    );
    assert_eq!(
        reply["refusal"]["next"],
        "Write and commit the planned repair tests, then call done."
    );
}

#[test]
fn intent_answer_is_bound_to_intent_before_approval() {
    let mut f = Fixture::new("existing-d1-ticket", "wip");
    let run = f.start();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    f.ask("done", json!({}));
    let answer = "People need monthly invoice exports";
    f.ask("answer", json!({"question":"D1","text":answer}));
    f.write_plan(&run);
    let reply = f.done_plan();
    assert_eq!(reply["step"], "questions", "{reply}");
    let path = f
        .repo
        .join(format!(".adlc/changes/{run_folder}/ticket.json"));
    let ticket: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(ticket["decisions"][0]["id"], "D1");
    assert_eq!(ticket["decisions"][0]["answer"], answer);
    assert_eq!(ticket["decisions"][0]["specSection"], "Intent");
    let reply = f.done_plan();
    assert_eq!(reply["step"], "plan-approval", "{reply}");
}

#[test]
fn eval_script_preserves_intent_provenance_and_can_stop() {
    for answer in ["People need monthly invoice exports", "stop"] {
        let mut f = Fixture::new("existing-eval-intent", "wip");
        let folder = adlc_conformance::target_scratch!("existing-eval");
        let config = folder.canonicalize().unwrap().join("config.json");
        std::fs::write(
            &config,
            json!({
                "schema":"adlc.eval/1",
                "questions":{"policy":"script","answers":[{"id":"D1","answer":answer}]},
                "planApproval":{"policy":"approve"}
            })
            .to_string(),
        )
        .unwrap();
        f.serve = Serve::start_with_env(
            Path::new(support::BIN),
            &f.repo,
            &[("ADLC_NEXT_EVAL", config.to_str().unwrap())],
        )
        .unwrap();
        let run = f.start();
        let run_folder = adlc_evidence::run_folder::name(&run, None);
        let reply = f.ask("done", json!({}));
        assert_eq!(reply["waitingFor"], "agent", "{reply}");
        assert!(reply["questions"].is_null(), "{reply}");
        assert_eq!(f.state(&run)["answers"][0]["by"], "eval");
        if answer == "stop" {
            assert_eq!(reply["status"], "stopped", "{reply}");
            assert_eq!(reply["stopped"]["by"], "eval");
            assert_eq!(reply["stopped"]["policy"], "script");
            assert_eq!(reply["interventions"], json!({"questions":{"script":2}}));
        } else {
            assert_eq!(reply["interventions"], json!({"questions":{"script":1}}));
            f.write_plan(&run);
            let reply = f.done_plan();
            assert_eq!(reply["step"], "questions", "{reply}");
            let path = f
                .repo
                .join(format!(".adlc/changes/{run_folder}/ticket.json"));
            let ticket: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(ticket["decisions"][0]["answer"], answer);
            assert_eq!(ticket["decisions"][0]["by"], "eval");
            assert_eq!(ticket["decisions"][0]["specSection"], "Intent");
            let reply = f.done_plan();
            assert_eq!(reply["step"], "plan-approval", "{reply}");
            assert_eq!(reply["waitingFor"], "agent", "{reply}");
        }
    }
}

#[test]
fn merge_commit_with_code_before_approval_is_refused() {
    let mut f = Fixture::new("existing-evil-merge", "Add CSV export for invoices");
    let run = f.start();
    let run_folder = adlc_evidence::run_folder::name(&run, None);
    let head = git(&f.repo, &["rev-parse", "HEAD"]);
    git(&f.repo, &["checkout", "-q", "-b", "side"]);
    let spec = format!(".adlc/changes/{run_folder}/spec.md");
    std::fs::create_dir_all(f.repo.join(format!(".adlc/changes/{run_folder}"))).unwrap();
    std::fs::write(f.repo.join(&spec), "draft\n").unwrap();
    git(&f.repo, &["add", &spec]);
    git(&f.repo, &["commit", "-q", "-m", "side"]);
    git(&f.repo, &["checkout", "-q", "topic"]);
    git(
        &f.repo,
        &[
            "merge",
            "-q",
            "-s",
            "ours",
            "--no-ff",
            "--no-commit",
            "side",
        ],
    );
    std::fs::write(f.repo.join("hidden.rs"), "fn hidden() {}\n").unwrap();
    git(&f.repo, &["add", "hidden.rs"]);
    git(&f.repo, &["commit", "-q", "-m", "Merge side"]);
    assert!(git(&f.repo, &["diff", "--name-only", &head, "HEAD"]).contains("hidden.rs"));
    refused(&f.ask("done", json!({})), "retroactive-moved");
}

struct Person;
impl adlc::approve::Confirm for Person {
    fn confirm(&mut self, _: &str, _: &str) -> bool {
        true
    }
}
fn open_base_proof(f: &mut Fixture) -> String {
    let (run, _) = f.approval();
    let repo = adlc::git::discover(&f.repo).unwrap();
    adlc::approve::approve(&repo, &run, &mut Person).unwrap();
    assert_eq!(f.done_plan()["step"], "base-proof");
    run
}

#[test]
fn changed_state_and_cached_base_are_refused_before_base_proof() {
    let mut f = Fixture::new("existing-state-base", "Add CSV export for invoices");
    let run = open_base_proof(&mut f);
    let mut state = f.state(&run);
    state["retroactive"]["base"] = json!(f.head);
    std::fs::write(f.dir(&run).join("state.json"), state.to_string()).unwrap();
    std::fs::write(f.dir(&run).join("base"), &f.head).unwrap();
    git(
        &f.repo,
        &["update-ref", "refs/remotes/origin/main", &f.head],
    );
    refused(&f.ask("done", json!({})), "signals-state");
    assert!(!f.dir(&run).join("base-proof.json").exists());
}

#[cfg(unix)]
#[test]
fn a_read_only_old_machine_lock_file_does_not_refuse_the_step() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new("existing-readonly-lock", "Add CSV export for invoices");
    open_base_proof(&mut f);
    let temp = f.repo.join(".git/lock-temp");
    std::fs::create_dir(&temp).unwrap();
    let lock = temp.join("adlc-next-heavy-step.lock");
    std::fs::write(&lock, "").unwrap();
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o400)).unwrap();
    f.serve = Serve::start_with_env(
        Path::new(support::BIN),
        &f.repo,
        &[("TMPDIR", temp.to_str().unwrap())],
    )
    .unwrap();
    let reply = f.ask("done", json!({}));
    assert_eq!(
        reply["refusal"]["message"],
        "The planned repair tests are missing or not changed: `tests/repair.rs`.",
        "{reply}"
    );
}
