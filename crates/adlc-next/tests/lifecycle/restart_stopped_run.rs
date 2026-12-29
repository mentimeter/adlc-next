use crate::support;

use adlc::{
    git, state,
    stop::{self, Confirm},
};
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use support::git;

struct Yes;
impl Confirm for Yes {
    fn confirm(&mut self, _: &str) -> bool {
        true
    }
}

struct Fixture {
    path: PathBuf,
    repo: git::Repo,
    serve: Option<Serve>,
    base: String,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Fixture {
    fn new() -> Self {
        Self::with_config(
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        )
    }

    /// A fixture whose base commit holds `config` as `.adlc/config.json`.
    fn with_config(config: &str) -> Self {
        let scratch = support::scratch_repo("restart");
        let path = scratch.path.clone();
        fs::create_dir(path.join(".adlc")).unwrap();
        fs::write(path.join(".adlc/config.json"), config).unwrap();
        fs::write(path.join("note.txt"), "Base\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-m", "Base"]);
        let base = git(&path, &["rev-parse", "HEAD"]);
        git(&path, &["update-ref", "refs/remotes/origin/main", &base]);
        git(
            &path,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&path, &["checkout", "-b", "topic"]);
        let repo = git::discover(&path).unwrap();
        let serve = Serve::start_with_env(Path::new(support::BIN), &path, &[]).unwrap();
        Self {
            path,
            repo,
            serve: Some(serve),
            base,
            _scratch: scratch,
        }
    }

    fn start(&mut self, request: Option<&str>) -> Value {
        self.serve
            .as_mut()
            .expect("the serve process is running")
            .ask(
                &json!({"id":"start","op":"start","session":"holder","request":request})
                    .to_string(),
                Duration::from_secs(30),
            )
            .unwrap()
    }

    fn start_open(&mut self) -> String {
        let reply = self.start(Some("Add a synthetic note"));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["run"].as_str().unwrap().into()
    }

    fn plan(&self, run: &str) -> String {
        let run_folder = state::folder_of(&self.repo.common_dir, run);
        support::planning::write_plan(&self.path, run);
        let folder = format!(".adlc/changes/{run_folder}");
        let written = support::planning::folder(&self.path, run);
        if written != run_folder {
            fs::rename(
                self.path.join(".adlc/changes").join(written),
                self.path.join(&folder),
            )
            .unwrap();
        }
        git(&self.path, &["add", "-f", "--", &folder]);
        git(
            &self.path,
            &["commit", "-m", "chore(plan): record plan", "--", &folder],
        );
        folder
    }

    fn change(&self, text: &str) {
        fs::write(self.path.join("note.txt"), text).unwrap();
        git(
            &self.path,
            &["commit", "-m", "Update note", "--", "note.txt"],
        );
    }

    fn stop(&self, run: &str) -> Value {
        stop::stop(&self.repo, Some(run), &mut Yes).unwrap()
    }

    /// Records `session` as a top-level chat, as the adapter does on `tool-before`.
    fn root(&mut self, session: &str) {
        let reply = self.ask(
            json!({"op":"tool-before","session":session,"parentSession":null,
            "tool":"read","args":{"filePath":"note.txt"}}),
        );
        assert_eq!(reply["ok"], true, "{reply}");
    }

    fn confirm(&mut self, params: Value) -> Value {
        self.ask(
            json!({"op":"confirm","session":"holder","kind":"remove-stopped-run",
            "params":params,"reason":"Check the earlier work with a new run."}),
        )
    }

    fn ask(&mut self, mut request: Value) -> Value {
        request["id"] = json!("ask");
        self.serve
            .as_mut()
            .expect("the serve process is running")
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    }
}

/// Gives the answered core page to `adlc-next approve --chat`, as the harness plugin does.
fn click(repo: &Path, session: &str, prompt: &Value, button: &str) -> Value {
    use std::io::Write;
    let mut child = support::command()
        .current_dir(repo)
        .args(["approve", "--chat"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"session": session, "tool": "openchamber_render",
        "input": prompt["confirmPage"], "data": {"button": button}, "nonces": [prompt["forward"]]});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    serde_json::from_slice(&child.wait_with_output().unwrap().stdout).unwrap()
}

/// Build the leader's request from the removal vector, binding its placeholders to this run.
fn leader_removal_vector_request(run: &str, session: &str) -> Value {
    let file = "planning/owner-ask.jsonl";
    let mut matches = adlc_conformance::vectors::load(file)
        .unwrap()
        .into_iter()
        .filter(|case| case.id() == "owner-ask.confirm-remove-stopped-run");
    let vector = matches.next().expect("missing stopped-run removal vector");
    assert!(
        matches.next().is_none(),
        "duplicate stopped-run removal vector"
    );
    adlc_conformance::schema::check_vector(file, &vector.value).unwrap();
    let confirmation = vector.get("confirmation");
    assert_eq!(confirmation["kind"], "remove-stopped-run");
    let choice = &vector.get("expect")["options"][0];
    assert_eq!(choice["label"], "Yes");
    let mut request = choice["leaderCall"].clone();
    assert_eq!(request["params"]["run"], "$run");
    assert_eq!(request["params"]["kind"], "$kind");
    assert_eq!(request["params"]["params"], "$params");
    request["params"]["run"] = json!(run);
    request["params"]["kind"] = confirmation["kind"].clone();
    request["params"]["params"] = confirmation["params"].clone();
    let action = request.as_object_mut().unwrap().remove("action").unwrap();
    request["op"] = action;
    request["session"] = json!(session);
    request["id"] = json!("confirm");
    request
}

/// A leader shows the page in its checkout, but the action belongs to the child checkout.
fn leader_removal_in_linked_worktree() {
    for case in [
        "current",
        "human prompt",
        "remote current",
        "remote vector",
        "head moved",
        "worktree moved",
        "worktree removed",
        "branch changed",
        "leader changed",
        "missing before request",
        "unrelated root",
    ] {
        let mut f = Fixture::new();
        let leader = f.path.clone();
        let child = leader.join("child-worktree");
        git(&leader, &["checkout", "--detach"]);
        git(
            &leader,
            &["worktree", "add", child.to_str().unwrap(), "topic"],
        );
        f.path = child.clone();
        f.repo = git::discover(&child).unwrap();
        f.serve = Some(Serve::start_with_env(Path::new(support::BIN), &child, &[]).unwrap());
        f.root("leader");
        let link = f.ask(
            json!({"op":"tool-before","session":"holder","parentSession":null,
            "leaderSession":"leader","tool":"read","args":{"filePath":"note.txt"}}),
        );
        assert_eq!(link["ok"], true, "{case}: {link}");
        let run = f.start_open();
        let folder = f.plan(&run);
        f.stop(&run);
        let old_child_head = git(&child, &["rev-parse", "HEAD"]);
        let session = if case == "unrelated root" {
            git(&leader, &["checkout", "-b", "other", &old_child_head]);
            f.root("other");
            "other"
        } else {
            "leader"
        };
        let old_leader_head = git(&leader, &["rev-parse", "HEAD"]);
        fs::write(leader.join("note.txt"), "Leader's own work\n").unwrap();
        git(&leader, &["add", "note.txt"]);
        fs::write(child.join("unrelated.txt"), "Child's own work\n").unwrap();
        let mut leader_serve =
            Serve::start_with_env(Path::new(support::BIN), &leader, &[]).unwrap();
        if case == "missing before request" {
            if cfg!(windows) {
                // Windows cannot move or remove a folder that is the working folder of a live process.
                f.serve = None;
            }
            git(
                &leader,
                &["worktree", "remove", "--force", child.to_str().unwrap()],
            );
        }
        let request = if case == "remote vector" {
            leader_removal_vector_request(&run, session)
        } else if case == "remote current" {
            json!({"id":"confirm","op":"confirm","session":session,"kind":"remote-run",
                "params":{"run":run,"action":"confirm","kind":"remove-stopped-run","params":{}},
                "reason":"Check earlier work."})
        } else {
            json!({"id":"confirm","op":"confirm","session":session,
                "kind":"remove-stopped-run","params":{"run":run},"reason":"Check earlier work."})
        };
        let mut prompt = leader_serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap();
        if case == "missing before request" {
            assert_eq!(
                prompt["refusal"]["code"], "remote-worktree-missing",
                "{case}: {prompt}"
            );
            assert_eq!(git(&leader, &["rev-parse", "HEAD"]), old_leader_head);
            continue;
        }
        assert_eq!(prompt["ok"], true, "{case}: {prompt}");
        if case == "human prompt" {
            let question = prompt["confirmPrompt"]["args"]["questions"][0]["question"]
                .as_str()
                .unwrap();
            assert!(question.starts_with("Confirmation C-"), "{question}");
            assert!(!question.contains("##"), "{question}");
            assert!(
                question.contains("Remove the old run folder for run"),
                "{question}"
            );
            assert!(
                question.contains("Your saved state and commits stay."),
                "{question}"
            );
            assert!(!question.contains("Worktree:"), "{question}");
            assert!(!question.contains(&run), "{question}");
            let next = leader_serve
                .ask(&request.to_string(), Duration::from_secs(30))
                .unwrap();
            assert_ne!(prompt["confirmPrompt"], next["confirmPrompt"]);
            let stale = click(&leader, session, &prompt, "Yes, remove this folder");
            assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
            assert!(child.join(&folder).is_dir());
            prompt = next;
        }
        let html = prompt["confirmPage"]["parameters"]["html"]
            .as_str()
            .unwrap();
        let shown_worktree = if case == "unrelated root" {
            &leader
        } else {
            &child
        };
        assert!(
            !html.contains(shown_worktree.to_str().unwrap()),
            "{case}: {html}"
        );
        assert!(
            html.contains("Remove the old run folder for run")
                && html.contains("Your saved state and commits stay."),
            "{case}: {html}"
        );
        match case {
            "head moved" => {
                git(&child, &["commit", "--allow-empty", "-m", "Later"]);
            }
            "worktree moved" => {
                if cfg!(windows) {
                    f.serve = None;
                }
                git(
                    &leader,
                    &[
                        "worktree",
                        "move",
                        child.to_str().unwrap(),
                        leader.join("moved").to_str().unwrap(),
                    ],
                );
            }
            "worktree removed" => {
                if cfg!(windows) {
                    f.serve = None;
                }
                git(
                    &leader,
                    &["worktree", "remove", "--force", child.to_str().unwrap()],
                );
            }
            "branch changed" => {
                git(&child, &["checkout", "--detach"]);
            }
            "leader changed" => {
                f.root("other");
                let changed = f.ask(
                    json!({"op":"tool-before","session":"holder","parentSession":null,
                    "leaderSession":"other","tool":"read","args":{"filePath":"note.txt"}}),
                );
                assert_eq!(changed["ok"], true, "{case}: {changed}");
            }
            _ => {}
        }
        let reply = click(&leader, session, &prompt, "Yes, remove this folder");
        if case != "unrelated root" {
            assert_eq!(
                git(&leader, &["rev-parse", "HEAD"]),
                old_leader_head,
                "{case}"
            );
        }
        assert_eq!(
            git(&leader, &["diff", "--cached", "--name-only"]),
            "note.txt",
            "{case}"
        );
        if case == "unrelated root" {
            assert_eq!(reply["ok"], true, "{case}: {reply}");
            assert_eq!(reply["commit"], git(&leader, &["rev-parse", "HEAD"]));
            assert_eq!(git(&leader, &["rev-parse", "HEAD~1"]), old_leader_head);
            assert_eq!(git(&child, &["rev-parse", "HEAD"]), old_child_head);
            assert!(child.join(&folder).is_dir());
            assert!(!leader.join(&folder).exists());
        } else if matches!(
            case,
            "current" | "human prompt" | "remote current" | "remote vector"
        ) {
            assert_eq!(reply["ok"], true, "{case}: {reply}");
            assert_eq!(
                reply["commit"],
                git(&child, &["rev-parse", "HEAD"]),
                "{case}"
            );
            assert_eq!(
                git(&child, &["rev-parse", "HEAD~1"]),
                old_child_head,
                "{case}"
            );
            assert_eq!(
                git(&child, &["log", "-1", "--format=%s"]),
                format!("chore: remove stopped run {run}")
            );
            assert!(!child.join(&folder).exists());
            assert!(child.join("unrelated.txt").exists());
        } else {
            assert_eq!(
                reply["refusal"]["code"], "confirmation-stale",
                "{case}: {reply}"
            );
            assert!(
                !git(
                    &leader,
                    &["ls-tree", "--name-only", "refs/heads/topic", "--", &folder]
                )
                .is_empty(),
                "{case}"
            );
        }
    }
}

#[test]
fn refuses_mixed_restart_then_checks_from_the_merge_base_after_removal() {
    let mut f = Fixture::new();
    let run = f.start_open();
    let folder = f.plan(&run);
    f.change("Base\nEarlier work\n");
    f.stop(&run);
    f.change("Base\nEarlier work\nNew work\n");
    for request in [Some("Check the earlier work and extend the note"), None] {
        let reply = f.start(request);
        assert_eq!(
            reply["refusal"]["code"], "retroactive-stopped-run",
            "{reply}"
        );
        assert!(
            reply["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(&folder)
        );
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.contains(&format!("git rm -r -- {folder}")), "{next}");
        assert!(
            next.contains(&format!(
                "git commit -m \"chore: remove stopped run {run}\" -- {folder}"
            )),
            "{next}"
        );
        assert!(next.contains("every commit since the merge-base"), "{next}");
        assert!(next.contains("stopped before certification"), "{next}");
        assert!(next.contains("kind remove-stopped-run"), "{next}");
    }
    // The owner removes the folder on ADLC's page instead of writing the commit.
    f.root("holder");
    fs::write(f.path.join("unrelated.txt"), "Owner's work\n").unwrap();
    let ticket = f.path.join(&folder).join("ticket.json");
    let committed = fs::read_to_string(&ticket).unwrap();
    let cases: [(&str, &str, Option<&str>); 4] = [
        (
            "an extra field",
            "{\"run\":\"RUN\",\"folder\":\"src\"}",
            Some("bad-request"),
        ),
        (
            "a run that is not stopped",
            "{\"run\":\"T-00000000000000000000000001\"}",
            Some("stopped-run-folder"),
        ),
        (
            "a change in the folder",
            "{\"run\":\"RUN\"}",
            Some("uncommitted-changes"),
        ),
        ("the stopped run's folder", "{\"run\":\"RUN\"}", None),
    ];
    let mut prompt = Value::Null;
    for (name, params, refused) in cases {
        let dirty = name == "a change in the folder";
        if dirty {
            fs::write(&ticket, "{}").unwrap();
        }
        let params: Value = serde_json::from_str(&params.replace("RUN", &run)).unwrap();
        let reply = f.confirm(params);
        if dirty {
            fs::write(&ticket, &committed).unwrap();
        }
        match refused {
            Some(code) => assert_eq!(reply["refusal"]["code"], code, "{name}: {reply}"),
            None => prompt = reply,
        }
    }
    assert_eq!(prompt["ok"], true, "{prompt}");
    let html = prompt["confirmPage"]["parameters"]["html"]
        .as_str()
        .unwrap();
    assert!(
        html.contains("Remove the old run folder for run")
            && html.contains("3 files in one commit")
            && !html.contains(&run),
        "{html}"
    );
    // A page shown before HEAD moved removes nothing.
    let head = git(&f.path, &["rev-parse", "HEAD"]);
    git(&f.path, &["commit", "--allow-empty", "-q", "-m", "Later"]);
    let stale = click(&f.path, "holder", &prompt, "Yes, remove this folder");
    assert_eq!(stale["refusal"]["code"], "confirmation-stale", "{stale}");
    assert!(ticket.is_file());
    let prompt = f.confirm(json!({"run": run}));
    let removed = click(&f.path, "holder", &prompt, "Yes, remove this folder");
    assert_eq!(removed["ok"], true, "{removed}");
    assert_eq!(
        git(&f.path, &["log", "-1", "--format=%s"]),
        format!("chore: remove stopped run {run}")
    );
    // The commit removes exactly the folder and leaves other work alone.
    assert_eq!(
        git(&f.path, &["diff", "--name-only", "HEAD~1", "HEAD"]),
        git(
            &f.path,
            &["ls-tree", "-r", "--name-only", "HEAD~1", "--", &folder]
        )
    );
    assert_ne!(git(&f.path, &["rev-parse", "HEAD~1"]), head);
    assert!(!f.path.join(&folder).exists());
    assert_eq!(git(&f.path, &["status", "--porcelain"]), "?? unrelated.txt");
    assert_eq!(
        state::load(&f.repo.common_dir, &run).unwrap().status,
        state::RunStatus::Stopped
    );
    fs::remove_file(f.path.join("unrelated.txt")).unwrap();

    // A start with no request asks what the unchecked commits were for. The stopped run made
    // them, so the question names that run and its request.
    let reply = f.ask(json!({"op":"start","session":"holder","context":"Finish the note."}));
    assert_eq!(reply["ok"], true, "{reply}");
    let asked = f.ask(json!({"op":"done","session":"holder"}));
    assert_eq!(asked["questions"][0]["id"], "D1", "{asked}");
    let text = asked["questions"][0]["text"].as_str().unwrap();
    assert!(
        text.contains(&format!("Stopped run {run} made "))
            && text.contains("`Add a synthetic note`"),
        "{text}"
    );
    let stopped = f.ask(json!({"op":"answer","session":"holder","question":"D1","text":"stop"}));
    assert!(stopped["step"].is_null(), "{stopped}");

    let mut reply = f.start(Some("Check the earlier work and extend the note"));
    if reply["questions"][0]["id"]
        .as_str()
        .is_some_and(|id| id.starts_with("retroactive-choice-"))
    {
        reply = f
            .serve
            .as_mut()
            .expect("the serve process is running")
            .ask(
                &json!({"id":"answer","op":"answer","session":"holder","question":reply["questions"][0]["id"],"text":"These commits"}).to_string(),
                Duration::from_secs(30),
            )
            .unwrap();
    }
    assert_eq!(reply["ok"], true, "{reply}");
    let new = reply["run"].as_str().unwrap();
    let st = state::load(&f.repo.common_dir, new).unwrap();
    let work = st.retroactive.unwrap();
    assert_eq!(work["base"], f.base);
    assert_eq!(work["head"], git(&f.path, &["rev-parse", "HEAD"]));
    let dir = state::run_dir(&f.repo.common_dir, new);
    assert_eq!(fs::read_to_string(dir.join("base")).unwrap().trim(), f.base);

    leader_removal_in_linked_worktree();
}

/// Each row stops a run whose branch holds its folder, then starts again. The notice reads the
/// gate mode of the run base, and the notice and both refusals name the same removal routes.
#[test]
fn stop_and_restart_explain_the_folder_the_gate_mode_and_kept_findings() {
    for (name, closing, mode, pre_review) in [
        (
            "enforce, no closing statement, a pre-review finding",
            None,
            "enforce",
            true,
        ),
        ("warn, a certificate", Some("certificate"), "warn", false),
        (
            "off, a minimal closing statement",
            Some("minimal"),
            "off",
            false,
        ),
    ] {
        let mut f = Fixture::with_config(&format!(
            r#"{{"signing":{{"mode":"unsigned"}},"test":{{"command":"git status --short"}},"gate":{{"mode":"{mode}"}}}}"#
        ));
        let run = f.start_open();
        let folder = f.plan(&run);
        f.change("Branch work\n");
        let statement = |step: &str| adlc_evidence::Statement {
            _type: adlc_evidence::STATEMENT_TYPE.into(),
            subject: vec![adlc_evidence::Subject {
                name: "change".into(),
                digest: adlc_evidence::subject(&f.path, "HEAD", None).unwrap(),
            }],
            predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
            predicate: adlc_evidence::Predicate {
                ticket: run.clone(),
                step: step.into(),
                eval: false,
                result: adlc_evidence::StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: adlc_evidence::Tool {
                    version: "0.0.0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-01-01T00:00:00Z".into(),
            },
        };
        adlc_evidence::append_local(
            &f.path,
            &run,
            statement("build"),
            &adlc_evidence::Signer::Unsigned,
        )
        .unwrap();
        if let Some(step) = closing {
            adlc_evidence::append_local(
                &f.path,
                &run,
                statement(step),
                &adlc_evidence::Signer::Unsigned,
            )
            .unwrap();
        }
        git(&f.path, &["pack-refs", "--all"]);
        let dir = state::run_dir(&f.repo.common_dir, &run);
        let mut st = state::load(&f.repo.common_dir, &run).unwrap();
        st.open = state::step_ids(&dir)
            .unwrap()
            .iter()
            .position(|step| step == "build")
            .unwrap();
        state::save_atomic(&dir, &st).unwrap();
        if pre_review {
            // A pre-review reviewer answered with one finding, and the run stops before review.
            let drop = dir.join("drop");
            fs::create_dir_all(dir.join("pre-review")).unwrap();
            fs::create_dir_all(&drop).unwrap();
            fs::write(
                dir.join("pre-review/meta.json"),
                json!({"schema":"adlc.pre-review/1","base":f.base,
                    "tree":git(&f.path, &["rev-parse", "HEAD"]),"nonTestDiffHash":"synthetic",
                    "reviewers":["correctness"],"manifest":{},"drop":drop,"adopted":false})
                .to_string(),
            )
            .unwrap();
            fs::write(
                drop.join("correctness.json"),
                json!({"findings":[{"severity":"medium","path":"note.txt","line":1,
                    "text":"The note loses the base text.","risk":null}],"complete":true})
                .to_string(),
            )
            .unwrap();
        }
        let reply = f.stop(&run);
        assert_eq!(reply["step"], "build", "{name}: {reply}");
        let notice = reply["notice"]
            .as_str()
            .expect("stop reply must include a notice");
        assert!(notice.contains(&format!("`{folder}/`")), "{name}: {notice}");
        assert!(notice.contains("It removes nothing and certifies nothing."));
        let gate = if mode == "enforce" {
            "is in enforce mode, so its pull request check fails while this folder is in the branch"
                .to_owned()
        } else {
            format!(
                "is in {mode} mode, so its pull request check reports this folder and does not fail"
            )
        };
        assert!(notice.contains(&gate), "{name}: {notice}");
        // The notice names both removal routes, and the refusals name the same ones.
        let routes = &notice[notice
            .find("In a session that can show ADLC's page")
            .expect("the notice names the page route")..];
        let routes = &routes[..routes.find("-- ").unwrap()];
        assert!(
            routes.contains(&format!(
                "confirm with kind remove-stopped-run, params.run `{run}`"
            )),
            "{name}: {notice}"
        );
        assert!(
            notice.contains(&format!(
                "`git rm -r -- {folder}`, then `git commit -m \"chore: remove stopped run {run}\" -- {folder}`"
            )),
            "{name}: {notice}"
        );
        assert!(!notice.contains("by hand"), "{name}: {notice}");
        let sentence = format!(
            "Run {run} stopped before certification. A pull request check that needs a run's certificate stays failing until a run on this branch is certified."
        );
        assert_eq!(
            notice.contains(&sentence),
            closing.is_none(),
            "{name}: {notice}"
        );
        // A pre-review finding stays in the run record as not fixed, and the reply counts it.
        if pre_review {
            let record: Value = serde_json::from_str(&git(
                &f.path,
                &[
                    "show",
                    &format!("refs/adlc/record/{run}:{folder}/run-record.json"),
                ],
            ))
            .unwrap();
            assert_eq!(reply["keptFindings"]["count"], 1, "{name}: {reply}");
            assert_eq!(
                reply["keptFindings"]["record"],
                format!("{folder}/run-record.json"),
                "{name}: {reply}"
            );
            let kept = &record["followUps"][0];
            assert_eq!(
                (
                    kept["id"].as_str(),
                    kept["group"].as_str(),
                    kept["path"].as_str()
                ),
                (Some("R1"), Some("notFixed"), Some("note.txt")),
                "{name}: {record}"
            );
        } else {
            assert!(reply.get("keptFindings").is_none(), "{name}: {reply}");
        }
        // A session that relays words cannot use the page. Its refusal names the same routes.
        let relay = f.ask(
            json!({"op":"confirm","session":"holder","kind":"remove-stopped-run",
            "params":{"run":run},"reply":"yes, remove it"}),
        );
        assert_eq!(
            relay["refusal"]["code"], "confirmation-kind",
            "{name}: {relay}"
        );
        let next = relay["refusal"]["next"].as_str().unwrap();
        assert!(next.contains(routes), "{name}: {next}");
        assert!(
            next.contains(&format!("git rm -r -- {folder}")),
            "{name}: {next}"
        );
        let reply = f.start(None);
        assert_eq!(
            reply["refusal"]["code"], "retroactive-stopped-run",
            "{name}: {reply}"
        );
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert!(next.contains(routes), "{name}: {next}");
        assert_eq!(
            next.contains(&sentence),
            closing.is_none(),
            "{name}: {next}"
        );
        assert!(f.path.join(folder).join("ticket.json").is_file());
    }
}
