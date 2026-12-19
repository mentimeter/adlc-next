use crate::support;

use adlc_conformance::core::Serve;
use adlc_core::{
    git, state,
    stop::{self, Confirm},
};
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
    serve: Serve,
    base: String,
    // Keep the guard last so its dependents drop first.
    _scratch: adlc_conformance::fixture::Scratch,
}

impl Fixture {
    fn new() -> Self {
        let scratch = support::scratch_repo("restart");
        let path = scratch.path.clone();
        fs::create_dir(path.join(".adlc")).unwrap();
        fs::write(
            path.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git status --short"}}"#,
        )
        .unwrap();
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
            serve,
            base,
            _scratch: scratch,
        }
    }

    fn start(&mut self, request: Option<&str>) -> Value {
        self.serve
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
        let run_folder = adlc_evidence::run_folder::name(run, None);
        support::planning::write_plan(&self.path, run);
        let folder = format!(".adlc/changes/{run_folder}");
        git(&self.path, &["add", "-f", "--", &folder]);
        git(&self.path, &["commit", "-m", "Record plan", "--", &folder]);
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
    // The owner removes the folder on the core's page instead of writing the commit.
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
    assert!(html.contains(&folder) && html.contains(&run), "{html}");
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
}

#[test]
fn stop_and_restart_explain_when_the_chain_has_no_closing_statement() {
    for closing in [None, Some("certificate"), Some("minimal")] {
        let mut f = Fixture::new();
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
        let reply = f.stop(&run);
        assert_eq!(reply["step"], "build", "{reply}");
        let notice = reply["notice"]
            .as_str()
            .expect("stop reply must include a notice");
        assert!(notice.contains(&format!("`{folder}/`")), "{notice}");
        assert!(notice.contains("It removes nothing and certifies nothing."));
        // The branch holds the folder, so the notice names the page that removes it.
        assert!(
            notice.contains(&format!(
                "confirm with kind remove-stopped-run, params.run `{run}`"
            )),
            "{notice}"
        );
        let sentence = format!(
            "Run {run} stopped before certification. A pull request check that needs a run's certificate stays failing until a run on this branch is certified."
        );
        assert_eq!(notice.contains(&sentence), closing.is_none(), "{notice}");
        let reply = f.start(None);
        assert_eq!(
            reply["refusal"]["code"], "retroactive-stopped-run",
            "{reply}"
        );
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert_eq!(next.contains(&sentence), closing.is_none(), "{next}");
        assert!(f.path.join(folder).join("ticket.json").is_file());
    }
}
