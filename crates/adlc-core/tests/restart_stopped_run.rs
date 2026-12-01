mod support;

use adlc_conformance::core::Serve;
use adlc_core::{
    git, state,
    stop::{self, Confirm},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn git(path: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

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
        support::planning::write_plan(&self.path, run);
        let folder = format!(".adlc/changes/{run}");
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
            reply["refusal"]["code"], "existing-work-stopped-run",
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
    }
    git(&f.path, &["rm", "-r", "--", &folder]);
    git(
        &f.path,
        &["commit", "-m", "Remove stopped plan", "--", &folder],
    );

    let mut reply = f.start(Some("Check the earlier work and extend the note"));
    if reply["questions"][0]["id"]
        .as_str()
        .is_some_and(|id| id.starts_with("existing-work-choice-"))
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
    let work = st.existing_work.unwrap();
    assert_eq!(work["base"], f.base);
    assert_eq!(work["head"], git(&f.path, &["rev-parse", "HEAD"]));
    let dir = state::run_dir(&f.repo.common_dir, new);
    assert_eq!(fs::read_to_string(dir.join("base")).unwrap().trim(), f.base);
}

#[test]
fn unrelated_ticket_with_finished_or_missing_state_keeps_the_old_entry_decision() {
    for status in [
        Some(state::RunStatus::Finished),
        Some(state::RunStatus::Open),
        None,
    ] {
        let mut f = Fixture::new();
        let run = f.start_open();
        f.plan(&run);
        f.change("Branch work\n");
        let dir = state::run_dir(&f.repo.common_dir, &run);
        if let Some(status) = status {
            let mut st = state::load(&f.repo.common_dir, &run).unwrap();
            st.status = status;
            st.branch = Some("another-branch".into());
            state::save_atomic(&dir, &st).unwrap();
        } else {
            fs::remove_file(dir.join("state.json")).unwrap();
        }
        let reply = f.start(None);
        assert_eq!(
            reply["refusal"]["code"], "existing-work-has-ticket",
            "{reply}"
        );
        let reply = f.start(Some("Add another synthetic note"));
        assert_eq!(reply["ok"], true, "{reply}");
        let st = state::load(&f.repo.common_dir, reply["run"].as_str().unwrap()).unwrap();
        assert!(st.existing_work.is_none());
    }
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
        assert!(notice.contains(&format!(
            "Stopping keeps run {run}'s commits and its folder `{folder}/`."
        )));
        assert!(notice.contains("It removes nothing and certifies nothing."));
        assert!(notice.contains("remove it in a commit"));
        let sentence = format!(
            "Run {run} stopped before certification. A pull request check that needs a run's certificate stays failing until a run on this branch is certified."
        );
        assert_eq!(notice.contains(&sentence), closing.is_none(), "{notice}");
        let reply = f.start(None);
        assert_eq!(
            reply["refusal"]["code"], "existing-work-stopped-run",
            "{reply}"
        );
        let next = reply["refusal"]["next"].as_str().unwrap();
        assert_eq!(next.contains(&sentence), closing.is_none(), "{next}");
        assert!(f.path.join(folder).join("ticket.json").is_file());
    }
}
