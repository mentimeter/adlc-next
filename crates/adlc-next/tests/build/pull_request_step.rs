// adlc-lint-ignore-file run-data-reference -- The tests name synthetic run folder paths in their fixtures.
use crate::fixture;
use crate::pull_request_checks::checks_since;
use adlc::{
    pull_request_step::{PullRequest, PullRequests, check_with, repository_from_origin},
    refusal::Refusal,
    settings::Settings,
    steps::{CheckCtx, Outcome},
};
use fixture::{Repo, git};

struct Host(Vec<PullRequest>);
impl PullRequests for Host {
    fn for_commit(&self, _: &str) -> Result<Vec<PullRequest>, Refusal> {
        Ok(self.0.clone())
    }
}
struct Never;
impl PullRequests for Never {
    fn for_commit(&self, _: &str) -> Result<Vec<PullRequest>, Refusal> {
        panic!("host must not be called")
    }
}
fn scenario(edit: impl FnOnce(&Repo, &mut PullRequest)) -> (Repo, Outcome) {
    scenario_many(|repo, pulls| edit(repo, &mut pulls[0]))
}
fn scenario_many(edit: impl FnOnce(&Repo, &mut Vec<PullRequest>)) -> (Repo, Outcome) {
    scenario_files(&[], edit)
}
/// Commit `text` at `path`, with its folders.
fn commit_file(repo: &Repo, path: &str, text: &str) {
    if let Some(parent) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(repo.0.join(parent)).unwrap();
    }
    repo.commit(path, text);
}
/// The run's id in these scenarios.
const RUN: &str = "T-0000000000000000000000000A";
/// A scenario whose run base and certified commit hold `files`.
fn scenario_files(
    files: &[(&str, &str)],
    edit: impl FnOnce(&Repo, &mut Vec<PullRequest>),
) -> (Repo, Outcome) {
    scenario_files_with(files, Settings::default(), edit)
}
/// A scenario with `settings`, whose run base and certified commit hold `files`.
fn scenario_files_with(
    files: &[(&str, &str)],
    settings: Settings,
    edit: impl FnOnce(&Repo, &mut Vec<PullRequest>),
) -> (Repo, Outcome) {
    let repo = Repo::new();
    for (path, text) in files {
        commit_file(&repo, path, text);
    }
    let run = RUN;
    let dir = repo.0.join(".git/run");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
    adlc_packs::changes::record_base(&repo.0, &dir).unwrap();
    adlc_evidence::close_run(&adlc_evidence::CloseRun {
        repo: &repo.0,
        ticket: run,
        branch: Some("main"),
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    let mut pulls = vec![PullRequest {
        number: 7,
        url: "https://github.com/example/project/pull/7".into(),
        head_ref: "main".into(),
        head_sha: git(&repo.0, &["rev-parse", "HEAD"]),
        state: "open".into(),
        merged: false,
        draft: false,
        title: "Synthetic title".into(),
        body: "Synthetic change".into(),
    }];
    edit(&repo, &mut pulls);
    let ctx_folder = adlc_evidence::run_folder::name(run, None);
    let ctx = CheckCtx {
        eval: None,
        top: &repo.0,
        run,
        folder: &ctx_folder,
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    let result = check_with(&ctx, &Host(pulls), &settings);
    (repo, result)
}
fn next(outcome: Outcome, text: &str) {
    assert!(
        matches!(outcome, Outcome::NotReady { ref next, .. } if next.contains(text)),
        "{outcome:?}"
    );
}
#[test]
fn early_draft_pushes_plan_files_with_first_work_commit() {
    use serde_json::json;
    if std::env::var_os("ADLC_TEST_EARLY_DRAFT_CHILD").is_some() {
        early_draft_child();
        return;
    }
    let server = adlc_conformance::pull_server::Server::new();
    server.respond(json!([]));
    server.respond_path(
        "POST /repos/example/project/pulls",
        201,
        json!({
            "number": 9,
            "html_url": "https://github.com/example/project/pull/9",
            "user": {"login":"owner"},
            "state": "open",
            "draft": true,
            "head": {"ref":"change","repo":{"full_name":"example/project"}}
        }),
    );
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "pull_request_step::early_draft_pushes_plan_files_with_first_work_commit",
            "--nocapture",
        ])
        .env("ADLC_TEST_EARLY_DRAFT_CHILD", "1")
        .env("GH_TOKEN", ["synthetic", "write"].join("-"))
        .env("GITHUB_API_URL", &server.url)
        .env("GITHUB_REPOSITORY", "example/project")
        .env_remove("GITHUB_TOKEN")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let bodies = server.bodies.lock().unwrap().clone();
    let created = bodies
        .iter()
        .find(|body| body["head"] == "change")
        .expect("the early draft pull request");
    let text = created["body"].as_str().unwrap_or_default();
    assert!(
        text.contains(".adlc/changes/") && text.contains("spec.md"),
        "the draft description reads the spec from the pushed branch: {text}"
    );
}

fn early_draft_child() {
    use adlc::engine::Engine;
    use adlc::steps::{Outcome, Step, StepTable};
    use serde_json::{Value, json};
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    std::fs::write(
        repo.0.join(".adlc/config.json"),
        r#"{"signing":{"mode":"unsigned"},"pullRequest":{"earlyDraft":true}}"#,
    )
    .unwrap();
    git(&repo.0, &["add", "--", ".adlc/config.json"]);
    git(&repo.0, &["commit", "--quiet", "-m", "chore: config"]);
    let origin = repo.0.join(".git/origin.git");
    git(
        &repo.0,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            origin.to_str().unwrap(),
        ],
    );
    git(
        &repo.0,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&repo.0, &["push", "--quiet", "origin", "main"]);
    git(&repo.0, &["remote", "set-head", "origin", "main"]);
    git(&repo.0, &["switch", "--quiet", "-c", "change"]);
    let settings = repo.0.join(".git/settings.json");
    std::fs::write(
        &settings,
        r#"{"pullRequest":{"hold":false},"notify":{"waiting":false}}"#,
    )
    .unwrap();
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![
            Step {
                id: "build",
                instruction: "Build.",
                may_write: &["**"],
                why: "Synthetic build",
                check: |_| Outcome::Pass,
                dispatch: None,
            },
            Step {
                id: "review",
                instruction: "Review.",
                may_write: &[],
                why: "Synthetic review",
                check: |_| Outcome::Pass,
                dispatch: None,
            },
        ])
        .unwrap(),
    )
    .with_settings(Some(settings));
    let started = engine.handle(&json!({
        "session":"early", "op":"start", "request":"Add a synthetic guide"
    }));
    assert_eq!(started["step"], "build", "{started}");
    let run = started["run"].as_str().unwrap();
    let discovered = adlc::git::discover(&repo.0).unwrap();
    let folder = adlc::state::load(&discovered.common_dir, run)
        .unwrap()
        .folder()
        .to_owned();
    let changes = repo.0.join(".adlc/changes").join(&folder);
    std::fs::create_dir_all(&changes).unwrap();
    let mut ticket: Value = serde_json::from_str(include_str!(
        "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
    ))
    .unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    ticket["pullRequestTitle"] = json!("feat(core): early draft");
    std::fs::write(changes.join("ticket.json"), ticket.to_string()).unwrap();
    std::fs::write(changes.join("spec.md"), crate::support::planning::SPEC).unwrap();
    adlc_packs::test_record::accept_planner_ticket(
        &repo.0,
        &folder,
        &adlc::state::run_dir(&discovered.common_dir, run),
    )
    .unwrap();
    std::fs::write(repo.0.join("guide.md"), "# Synthetic guide\n").unwrap();
    git(&repo.0, &["add", "--", ".adlc/changes", "guide.md"]);
    git(
        &repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "feat(core): synthetic work",
        ],
    );
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    let done = engine.handle(&json!({"session":"early", "op":"done"}));
    assert_eq!(done["earlyDraft"]["ok"], true, "{done}");
    assert_eq!(done["earlyDraft"]["number"], 9, "{done}");
    assert_eq!(
        git(&origin, &["rev-parse", "refs/heads/change"]),
        head,
        "the draft pushed the first work commit"
    );
    let files = git(
        &origin,
        &["ls-tree", "-r", "--name-only", "refs/heads/change"],
    );
    for name in ["spec.md", "ticket.json"] {
        assert!(
            files.contains(&format!(".adlc/changes/{folder}/{name}")),
            "the pushed first work commit holds {name}: {files}"
        );
    }
}

#[test]
fn passes_open_pr_at_certified_head() {
    assert_eq!(scenario(|_, _| {}).1, Outcome::Pass);
}
#[test]
fn personal_draft_and_title_rule_change_publication_instructions() {
    use adlc::{engine::Engine, git::discover, state, steps};
    use serde_json::json;
    // The engine reads the settings file that the test gives it, not the test process's.
    let fixture = Repo::new();
    let top = fixture.0.clone();
    let path = top.join(".git/settings.json");
    let repo = discover(&top).unwrap();
    let pull = adlc::pull_request_step::step();
    let ordinary = pull.instruction.to_owned();
    let builtin = steps::builtin();
    let minimal = builtin
        .steps()
        .iter()
        .find(|step| step.id == "minimal")
        .unwrap();
    let minimal = steps::Step { ..*minimal };
    let table = steps::StepTable::new(vec![pull, minimal]).unwrap();
    let engine = Engine::new(top, table).with_settings(Some(path.clone()));
    let start =
        engine.handle(&json!({"session":"publication","op":"start","request":"Export rows"}));
    assert_eq!(start["ok"], true, "{start}");
    let run = start["run"].as_str().unwrap();
    let mut st = state::load(&repo.common_dir, run).unwrap();
    let packet = |st: &state::RunState| {
        engine.packet(st, &repo).unwrap()["instruction"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let dir = state::run_dir(&repo.common_dir, run);
    let shown = |file: &str| {
        let path = dir.join(file);
        if !cfg!(windows) {
            return path.display().to_string();
        }
        let common = path
            .ancestors()
            .find_map(|dir| {
                let runs = dir.parent()?;
                let adlc = runs.parent()?;
                (runs.file_name()? == "runs" && adlc.file_name()? == "adlc-next")
                    .then(|| adlc.parent())
                    .flatten()
            })
            .unwrap();
        let root = match common.file_name() {
            Some(name) if name == ".git" => common.parent().unwrap_or(common),
            _ => common,
        };
        let relative = path
            .strip_prefix(root)
            .unwrap()
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        format!("{}/{}", root.display(), relative)
    };
    let files = format!(
        "\nPull request guide (run folder): `{}`. Body file: `{}`.",
        shown("pull-request-guide.md"),
        shown("pull-request-body.md")
    );
    for settings in [
        r#"{"pullRequest":{"draft":false}}"#,
        r#"{"pullRequest":{"titleRule":""}}"#,
    ] {
        std::fs::write(&path, settings).unwrap();
        assert_eq!(packet(&st), format!("{ordinary}{files}"));
    }
    let guide = std::fs::read_to_string(dir.join("pull-request-guide.md")).unwrap();
    assert!(
        guide.contains("no pull request template")
            && guide.contains("Why, What it solves, What changes, Evidence, Unknowns"),
        "{guide}"
    );
    assert!(!guide.contains("The owner's description rule"), "{guide}");
    assert!(
        guide.contains(include_str!("../../../adlc/src/diagram_rules.md").trim_end()),
        "{guide}"
    );
    let preferences = r#"{"pullRequest":{"draft":true,"titleRule":"Start with a verb","descriptionRule":"Lead with the user"}}"#;
    std::fs::write(&path, preferences).unwrap();
    assert_eq!(
        packet(&st),
        format!(
            "{}{files}\nTitle rule: Start with a verb",
            ordinary.replace("gh pr create ", "gh pr create --draft ")
        )
    );
    let guide = std::fs::read_to_string(dir.join("pull-request-guide.md")).unwrap();
    assert!(guide.contains("\n> Lead with the user\n"), "{guide}");
    let nudge = engine.handle(&json!({"session":"publication","op":"turn-ended"}));
    let nudge = nudge["nudge"].as_str().unwrap();
    assert!(nudge.contains("gh pr create --draft"), "{nudge}");
    assert!(
        nudge.ends_with("\nTitle rule: Start with a verb"),
        "{nudge}"
    );
    std::fs::write(
        state::run_dir(&repo.common_dir, run).join("plan-review.json"),
        json!({
            "schema":"adlc.plan-review/1","digest":"unused","reviewers":[],"state":"approved",
            "draft":{"number":7,"url":"https://example.test/pull/7","author":"owner"}
        })
        .to_string(),
    )
    .unwrap();
    let kept = packet(&st);
    assert!(
        kept.contains("gh pr edit 7 --title \"…\" --body-file <body file>")
            && kept.contains("Leave it as a draft"),
        "{kept}"
    );
    assert!(!kept.contains("gh pr ready"), "{kept}");
    assert!(kept.ends_with("\nTitle rule: Start with a verb"), "{kept}");
    std::fs::remove_file(&path).unwrap();
    let before = packet(&st);
    assert!(before.contains("gh pr ready 7"), "{before}");
    assert!(
        before.contains("gh pr edit 7 --title \"…\" --body-file <body file>"),
        "{before}"
    );
    std::fs::write(&path, r#"{"pullRequest":{"draft":false}}"#).unwrap();
    assert_eq!(packet(&st), before);
    // The early draft before review is edited and marked ready the same way.
    let run_dir = state::run_dir(&repo.common_dir, run);
    std::fs::remove_file(run_dir.join("plan-review.json")).unwrap();
    std::fs::write(
        run_dir.join("early-draft.json"),
        json!({
            "schema":"adlc.early-draft/1","commit":"unused",
            "pull":{"number":7,"url":"https://example.test/pull/7","author":"owner"}
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(packet(&st), before);
    std::fs::write(&path, r#"{"pullRequest":{"draft":true}}"#).unwrap();
    let kept = packet(&st);
    assert!(
        kept.contains("gh pr edit 7") && !kept.contains("gh pr ready"),
        "{kept}"
    );
    std::fs::write(&path, r#"{"pullRequest":{"draft":false}}"#).unwrap();
    // The title rule shapes the pull request title only, never a commit subject.
    st.open = 1;
    let before = packet(&st);
    assert!(
        before.contains(adlc::pull_request_step::COMMIT_SUBJECT_LINE),
        "{before}"
    );
    std::fs::write(&path, r#"{"pullRequest":{"titleRule":""}}"#).unwrap();
    assert_eq!(packet(&st), before);
    std::fs::write(&path, preferences).unwrap();
    assert_eq!(packet(&st), before);
    st.open = 0;
    st.eval = true;
    assert_eq!(packet(&st), ordinary);
    st.open = 1;
    assert_eq!(packet(&st), before);
}

#[test]
fn no_pr_names_gh_pr_create() {
    next(
        scenario(|_, p| p.head_ref = "other".into()).1,
        "gh pr create --head main --title \"…\" --body-file ",
    );
}
#[test]
fn stale_pr_head_names_push() {
    next(scenario(|_, p| p.head_sha = "0".repeat(40)).1, "push");
}
#[test]
fn head_moved_after_certificate() {
    next(
        scenario(|r, _| {
            r.commit("later.txt", "later\n");
        })
        .1,
        "reset",
    );
    // Releasing a held pull request needs the certified commit too: a moved HEAD refuses and
    // names the way back, a HEAD on the certificate gives the certified commit.
    use adlc::pull_request_step::release::certified_head;
    let (repo, _) = scenario(|_, _| {});
    let certified = git(&repo.0, &["rev-parse", "HEAD"]);
    assert_eq!(
        certified_head(&repo.0, RUN, Some("main")).unwrap(),
        certified
    );
    repo.commit("later.txt", "later\n");
    let moved = certified_head(&repo.0, RUN, Some("main")).unwrap_err();
    assert_eq!(moved.code, "pull-request-moved", "{moved:?}");
    assert!(moved.next.contains(&certified), "{moved:?}");
    assert_eq!(
        certified_head(&repo.0, "T-0000000000000000000000000B", Some("main"))
            .unwrap_err()
            .code,
        "pull-request-release"
    );
}
/// Which commit the run log names as `planCommit`.
#[derive(Clone, Copy)]
enum Plan {
    /// No approval: the run log names none.
    None,
    /// The commit before the files of `now`.
    Approved,
    /// A revised plan, approved at the certified commit.
    Revised,
    /// A commit that the repository does not hold.
    Missing,
}

/// The latest feedback round.
enum Round {
    None,
    /// A record with these fields.
    Fields(serde_json::Value),
    /// A record that knows the current checks, as `reopen` writes it. With `stale`, it knows
    /// the check before its last change. With `r1`, it also knows the design change R1.
    Checks {
        draft: bool,
        r1: bool,
        stale: bool,
    },
}

/// Contract §6, "Review: design changes", and §4, "Appendix checks at build": while the run
/// leaves a design change or a changed Appendix check for the owner, the check keeps the pull
/// request a draft. After a feedback round, the owner may already have marked it ready to keep
/// them as built.
#[test]
fn a_design_change_keeps_the_pull_request_a_draft() {
    use serde_json::json;
    let folder = adlc_evidence::run_folder::name(RUN, None);
    let spec = format!(".adlc/changes/{folder}/spec.md");
    let spec_text = |checks: &[&str]| {
        let lines: String = checks
            .iter()
            .enumerate()
            .map(|(index, check)| format!("Check {}: `{check}`\n", index + 1))
            .collect();
        format!(
            "# Checks\n\n## Intent\nVerify the change.\n\n## Done when\nFirst outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\n{lines}"
        )
    };
    let script = "scripts/check.sh";
    let (one, two) = (
        "#!/bin/sh\ntrue\n".to_string(),
        "#!/bin/sh\nexit 0\n".to_string(),
    );
    let checks_true = spec_text(&["true"]);
    let checks_false = spec_text(&["false"]);
    let checks_exit = spec_text(&["exit 1"]);
    let checks_two = spec_text(&["true", "false"]);
    let checks_unnamed = spec_text(&["sh \"$SCRIPT\""]);
    let checks_script = spec_text(&["sh scripts/check.sh"]);
    let changed: Vec<(&str, &String)> = vec![(&spec, &checks_false)];
    let ready_r1 = Round::Fields(json!({"draftAtReopen": false, "decisionsAtReopen": ["R1"]}));
    let draft_r1 = Round::Fields(json!({"draftAtReopen": true, "decisionsAtReopen": ["R1"]}));
    let ready_none = || Round::Fields(json!({"draftAtReopen": false, "decisionsAtReopen": []}));
    let known = |draft, r1| Round::Checks {
        draft,
        r1,
        stale: false,
    };
    struct Row<'a> {
        name: &'a str,
        decision: bool,
        approved: Vec<(&'a str, &'a String)>,
        now: Vec<(&'a str, &'a String)>,
        plan: Plan,
        draft: bool,
        round: Round,
        held: bool,
    }
    let design = |name, draft, round, held| Row {
        name,
        decision: true,
        approved: vec![],
        now: vec![],
        plan: Plan::None,
        draft,
        round,
        held,
    };
    let row = |name, approved, now, plan, draft, round, held| Row {
        name,
        decision: false,
        approved,
        now,
        plan,
        draft,
        round,
        held,
    };
    let approved_true = || vec![(spec.as_str(), &checks_true)];
    let rows = vec![
        design("ready with a design change", false, Round::None, true),
        design("draft with a design change", true, Round::None, false),
        design(
            "ready at the reopen, same design changes",
            false,
            ready_r1,
            false,
        ),
        design("draft at the reopen, then ready", false, draft_r1, true),
        design("a design change after the round", false, ready_none(), true),
        design(
            "a round record without the fields",
            false,
            Round::Fields(json!({})),
            true,
        ),
        Row {
            decision: false,
            ..design(
                "ready with only a not-fixed finding",
                false,
                Round::None,
                false,
            )
        },
        row(
            "ready with a changed check",
            approved_true(),
            changed.clone(),
            Plan::Approved,
            false,
            Round::None,
            true,
        ),
        row(
            "draft with a changed check",
            approved_true(),
            changed.clone(),
            Plan::Approved,
            true,
            Round::None,
            false,
        ),
        row(
            "ready at the reopen, same changed check",
            approved_true(),
            changed.clone(),
            Plan::Approved,
            false,
            known(false, false),
            false,
        ),
        row(
            "draft at the reopen with a changed check, then ready",
            approved_true(),
            changed.clone(),
            Plan::Approved,
            false,
            known(true, false),
            true,
        ),
        row(
            "the round knew the check, then it changed again",
            approved_true(),
            vec![(&spec, &checks_false), (&spec, &checks_exit)],
            Plan::Approved,
            false,
            Round::Checks {
                draft: false,
                r1: false,
                stale: true,
            },
            true,
        ),
        row(
            "a changed check after the round",
            approved_true(),
            changed.clone(),
            Plan::Approved,
            false,
            ready_none(),
            true,
        ),
        Row {
            decision: true,
            ..row(
                "a changed check and a design change at a draft round",
                approved_true(),
                changed.clone(),
                Plan::Approved,
                false,
                known(true, true),
                true,
            )
        },
        Row {
            decision: true,
            ..row(
                "ready at the reopen with the check, a design change after",
                approved_true(),
                changed.clone(),
                Plan::Approved,
                false,
                known(false, false),
                true,
            )
        },
        Row {
            decision: true,
            ..row(
                "ready at the reopen with the check and the design change",
                approved_true(),
                changed.clone(),
                Plan::Approved,
                false,
                known(false, true),
                false,
            )
        },
        row(
            "a removed check is held",
            vec![(&spec, &checks_two)],
            vec![(&spec, &checks_true)],
            Plan::Approved,
            false,
            Round::None,
            true,
        ),
        row(
            "an added check is held",
            approved_true(),
            vec![(&spec, &checks_two)],
            Plan::Approved,
            false,
            Round::None,
            true,
        ),
        row(
            "a revised plan empties the list",
            approved_true(),
            changed.clone(),
            Plan::Revised,
            false,
            Round::None,
            false,
        ),
        row(
            "an unchanged check ADLC cannot name is not held",
            vec![(&spec, &checks_unnamed)],
            vec![],
            Plan::Approved,
            false,
            Round::None,
            false,
        ),
        row(
            "a changed script is held",
            vec![(script, &one), (&spec, &checks_script)],
            vec![(script, &two)],
            Plan::Approved,
            false,
            Round::None,
            true,
        ),
        row(
            "a plan commit that ADLC cannot read is held",
            approved_true(),
            changed.clone(),
            Plan::Missing,
            false,
            Round::None,
            true,
        ),
        row(
            "no plan approval is not held",
            approved_true(),
            changed.clone(),
            Plan::None,
            false,
            Round::None,
            false,
        ),
    ];
    for row in &rows {
        let files: Vec<(&str, &str)> = row
            .approved
            .iter()
            .chain(&row.now)
            .map(|(path, text)| (*path, text.as_str()))
            .collect();
        let (_, outcome) = scenario_files(&files, |repo, pulls| {
            pulls[0].draft = row.draft;
            let dir = repo.0.join(".git/run");
            let plan = match row.plan {
                Plan::None => None,
                Plan::Approved => Some(git(
                    &repo.0,
                    &["rev-parse", &format!("HEAD~{}", row.now.len())],
                )),
                Plan::Revised => Some(git(&repo.0, &["rev-parse", "HEAD"])),
                Plan::Missing => Some("d".repeat(40)),
            };
            if let Some(plan) = plan {
                std::fs::write(
                    dir.join("log.jsonl"),
                    format!(
                        "{}\n",
                        json!({"event": "plan-approved", "planCommit": plan.trim()})
                    ),
                )
                .unwrap();
            }
            if row.name.starts_with("an unchanged check ADLC cannot name") {
                // The review still sees the check. It does not hold the draft.
                let since = checks_since(&repo.0, &dir, RUN, &folder);
                assert!(
                    since.changed.is_empty() && since.review.len() == 1,
                    "{since:?}"
                );
            }
            let mut entry = json!({"id": "R1", "group": "not-fixed", "reason": "design-change: In the request.",
                "finding": {"id": "F-1", "reviewer": "review", "severity": "high", "path": "src/lib.rs", "line": 3, "text": "Times out."}});
            if row.decision {
                entry["decision"] = json!({"approved": "The export keeps no stored state.",
                    "observed": "It times out.", "remedy": "Queue it.", "consequence": "A queue to own."});
            }
            let review = json!({
                "schema": "adlc.review/1", "round": 1, "phase": "passed", "from": "a", "to": "b",
                "documents_from": "b", "reviewers": ["review"], "may_write": [], "frozen": [],
                "results": [], "history": [], "verdicts": [], "follow_ups": [], "confirmed": [],
                "evidence": [], "last_id": 1, "unfixed": [entry],
            });
            std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
            let fields = match &row.round {
                Round::None => None,
                Round::Fields(fields) => Some(fields.clone()),
                Round::Checks { draft, r1, stale } => {
                    let current = checks_since(&repo.0, &dir, RUN, &folder);
                    let known = if *stale {
                        // The tree as it was at the round: the check before its last change.
                        let path = repo.0.join(&spec);
                        let now = std::fs::read_to_string(&path).unwrap();
                        std::fs::write(&path, &checks_false).unwrap();
                        let before = checks_since(&repo.0, &dir, RUN, &folder);
                        std::fs::write(&path, now).unwrap();
                        // The same words, so only the key tells the second change.
                        let lines = |since: &adlc_packs::steps::ChecksSinceApproval| {
                            since
                                .changed
                                .iter()
                                .map(|c| c.owner.clone())
                                .collect::<Vec<_>>()
                        };
                        assert_eq!(lines(&before), lines(&current));
                        before
                    } else {
                        current
                    };
                    assert!(!known.changed.is_empty(), "{}", row.name);
                    let checks: Vec<_> = known
                        .changed
                        .iter()
                        .map(|c| json!({"line": c.owner, "key": c.key}))
                        .collect();
                    let decisions = if *r1 { json!(["R1"]) } else { json!([]) };
                    Some(
                        json!({"draftAtReopen": draft, "decisionsAtReopen": decisions,
                        "checksAtReopen": checks}),
                    )
                }
            };
            if let Some(fields) = fields {
                let mut record =
                    json!({"schema": "adlc.feedback-round/1", "round": 1, "items": []});
                for (key, value) in fields.as_object().unwrap() {
                    record[key] = value.clone();
                }
                std::fs::write(dir.join("feedback-round.json"), record.to_string()).unwrap();
            }
        });
        let undo = matches!(&outcome, Outcome::NotReady { next, .. } if next.contains("gh pr ready 7 --undo"));
        assert_eq!(undo, row.held, "{}: {outcome:?}", row.name);
    }
}

/// The final check refuses a draft that the run opened and wants ready for review, and accepts
/// a draft that the owner's setting or an open decision holds. A draft that the run did not
/// open still passes.
#[test]
fn the_final_check_follows_the_draft_state_of_the_run() {
    use serde_json::json;
    struct Row {
        name: &'static str,
        /// The number of the pull request the run opened as a draft, when it opened one.
        opened: Option<u64>,
        draft: bool,
        setting: bool,
        hold: bool,
        decision: bool,
        kept: bool,
        next: Option<&'static str>,
    }
    let rows = [
        Row {
            name: "run-opened draft, setting off",
            opened: Some(7),
            draft: true,
            setting: false,
            hold: false,
            decision: false,
            kept: false,
            next: Some("Run `gh pr ready 7`, then call done."),
        },
        Row {
            name: "run-opened ready, setting off",
            opened: Some(7),
            draft: false,
            setting: false,
            hold: false,
            decision: false,
            kept: false,
            next: None,
        },
        Row {
            name: "run-opened draft, setting on",
            opened: Some(7),
            draft: true,
            setting: true,
            hold: false,
            decision: false,
            kept: false,
            next: None,
        },
        Row {
            name: "run-opened ready, setting on",
            opened: Some(7),
            draft: false,
            setting: true,
            hold: false,
            decision: false,
            kept: false,
            next: None,
        },
        Row {
            name: "run-opened draft, open decision",
            opened: Some(7),
            draft: true,
            setting: false,
            hold: false,
            decision: true,
            kept: false,
            next: None,
        },
        Row {
            name: "run-opened ready, open decision",
            opened: Some(7),
            draft: false,
            setting: false,
            hold: false,
            decision: true,
            kept: false,
            next: Some("Run `gh pr ready 7 --undo` to keep it a draft, then call done."),
        },
        Row {
            name: "run-opened draft, decision kept as built",
            opened: Some(7),
            draft: true,
            setting: false,
            hold: false,
            decision: true,
            kept: true,
            next: None,
        },
        Row {
            name: "run-opened ready, decision kept as built",
            opened: Some(7),
            draft: false,
            setting: false,
            hold: false,
            decision: true,
            kept: true,
            next: None,
        },
        Row {
            name: "draft the run did not open",
            opened: None,
            draft: true,
            setting: false,
            hold: false,
            decision: false,
            kept: false,
            next: None,
        },
        Row {
            name: "draft with another number than the run-opened one",
            opened: Some(6),
            draft: true,
            setting: false,
            hold: false,
            decision: false,
            kept: false,
            next: None,
        },
        Row {
            name: "run-opened draft, held",
            opened: Some(7),
            draft: true,
            setting: false,
            hold: true,
            decision: false,
            kept: false,
            next: None,
        },
    ];
    for row in &rows {
        let settings = Settings {
            pull_request_hold: row.hold,
            pull_request_draft: row.setting,
            ..Settings::default()
        };
        let (repo, mut outcome) = scenario_files_with(&[], settings.clone(), |repo, pulls| {
            pulls[0].draft = row.draft;
            let dir = repo.0.join(".git/run");
            if let Some(number) = row.opened {
                std::fs::write(
                    dir.join("early-draft.json"),
                    json!({
                        "schema": "adlc.early-draft/1",
                        "commit": "unused",
                        "pull": {"number": number, "url": format!("https://example.test/pull/{number}"), "author": "owner"}
                    })
                    .to_string(),
                )
                .unwrap();
            }
            if row.decision {
                pulls[0].body = "Synthetic change R1".into();
                let review = json!({
                    "schema": "adlc.review/1", "round": 1, "phase": "passed", "from": "a", "to": "b",
                    "documents_from": "b", "reviewers": ["review"], "may_write": [], "frozen": [],
                    "results": [], "history": [], "verdicts": [], "follow_ups": [], "confirmed": [],
                    "evidence": [], "last_id": 1,
                    "unfixed": [{
                        "id": "R1", "group": "not-fixed", "reason": "design-change: In the request.",
                        "finding": {"id": "F-1", "reviewer": "review", "severity": "high", "path": "src/lib.rs", "line": 3, "text": "Times out."},
                        "decision": {"approved": "The export keeps no stored state.", "observed": "It times out.", "remedy": "Queue it.", "consequence": "A queue to own."}
                    }],
                });
                std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
            }
            if row.kept {
                std::fs::write(
                    dir.join("feedback-round.json"),
                    json!({
                        "schema": "adlc.feedback-round/1", "round": 1, "items": [],
                        "draftAtReopen": false, "decisionsAtReopen": ["R1"]
                    })
                    .to_string(),
                )
                .unwrap();
            }
        });
        if row.next.is_none()
            && matches!(&outcome, Outcome::NotReady { message, .. } if message.contains("does not end with ADLC's current footer block"))
        {
            let dir = repo.0.join(".git/run");
            let body = std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap();
            let pulls = vec![PullRequest {
                number: 7,
                url: "https://github.com/example/project/pull/7".into(),
                head_ref: "main".into(),
                head_sha: git(&repo.0, &["rev-parse", "HEAD"]),
                state: "open".into(),
                merged: false,
                draft: row.draft,
                title: "Synthetic title".into(),
                body,
            }];
            let folder = adlc_evidence::run_folder::name(RUN, None);
            let ctx = CheckCtx {
                eval: None,
                top: &repo.0,
                run: RUN,
                folder: &folder,
                state_dir: &dir,
                answers: &[],
                on_done: true,
            };
            outcome = check_with(&ctx, &Host(pulls), &settings);
        }
        match (row.next, &outcome) {
            (None, Outcome::Pass) => {}
            (Some(next), Outcome::NotReady { next: text, .. }) if text.contains(next) => {}
            _ => panic!("{}: {outcome:?}", row.name),
        }
    }
}
#[test]
fn empty_body_not_ready() {
    next(
        scenario(|_, p| p.body = " \n".into()).1,
        "gh pr edit 7 --body-file ",
    );
}
#[test]
fn closed_unmerged_pr_is_not_an_open_match() {
    next(
        scenario(|_, p| p.state = "closed".into()).1,
        "gh pr create --head main",
    );
}
#[test]
fn merged_pr_asks_owner() {
    assert!(
        matches!(scenario(|_, p| p.merged = true).1, Outcome::Ask { questions } if questions[0].id == "pull-request-merged" && questions[0].options == ["stop"])
    );
}
#[test]
fn held_passes_without_host() {
    let repo = Repo::new();
    let ctx = CheckCtx {
        eval: None,
        top: &repo.0,
        run: "unused",
        folder: "unused",
        state_dir: &repo.0,
        answers: &[],
        on_done: true,
    };
    assert_eq!(
        check_with(
            &ctx,
            &Never,
            &Settings {
                pull_request_hold: true,
                ..Settings::default()
            }
        ),
        Outcome::Pass
    );
}
#[test]
fn probe_does_not_call_host() {
    let repo = Repo::new();
    let ctx = CheckCtx {
        eval: None,
        top: &repo.0,
        run: "unused",
        folder: "unused",
        state_dir: &repo.0,
        answers: &[],
        on_done: false,
    };
    next(check_with(&ctx, &Never, &Settings::default()), "done");
}
#[test]
fn repository_from_origin_url() {
    for url in [
        "git@github.com:example/project.git",
        "https://github.com/example/project.git",
        "https://github.com/example/project",
        "ssh://git@github.com/example/project.git",
    ] {
        assert_eq!(
            repository_from_origin(url).as_deref(),
            Some("example/project")
        );
    }
    assert_eq!(
        repository_from_origin("https://example.org/example/project.git"),
        None
    );
}

#[test]
fn missing_origin_names_the_commands_to_add_fetch_and_set_its_head() {
    let repo = Repo::new();
    let error = adlc::pull_request_step::GitHubPullRequests::from_env(&repo.0)
        .err()
        .expect("a clone without origin refuses");
    assert_eq!(error.code, "pull-request-host");
    assert_eq!(
        error.message,
        "No origin is configured. Add it with `git remote add origin <url of the GitHub repository>`, fetch it with `git fetch origin`, and set its head with `git remote set-head origin --auto`, then retry."
    );
}

#[test]
fn missing_token_names_gh_token() {
    const CHILD: &str = "ADLC_PULL_REQUEST_MISSING_TOKEN_TEST";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pull_request_step::missing_token_names_gh_token",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GITHUB_API_URL")
            .env(
                "ADLC_NEXT_GH",
                // scratch: allow; this gh path must not exist, and nothing creates it.
                std::env::temp_dir().join(format!("missing-gh-{}", std::process::id())),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        return;
    }
    let repo = Repo::new();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/project.git",
        ],
    );
    let error = adlc::pull_request_step::GitHubPullRequests::from_env(&repo.0)
        .err()
        .expect("missing token refuses");
    assert_eq!(error.code, "pull-request-host");
    assert!(error.message.contains("No GH_TOKEN or GITHUB_TOKEN"));
    assert!(
        error
            .message
            .contains("gh auth token --hostname github.com")
    );
    assert!(error.next.contains("GH_TOKEN"));
    assert!(error.next.contains("gh auth token"));
    assert!(error.next.contains("gh auth login"));
}

#[cfg(unix)]
#[test]
fn token_lookup_uses_origin_and_api_hosts() {
    const CHILD: &str = "ADLC_PULL_REQUEST_GH_HOST_TEST";
    if let Some(repo) = std::env::var_os(CHILD) {
        let result =
            adlc::pull_request_step::GitHubPullRequests::from_env(std::path::Path::new(&repo));
        assert!(result.is_ok(), "{:?}", result.err());
        return;
    }
    let repo = Repo::new();
    let tools = adlc_conformance::fixture::Scratch::temp("fake-gh");
    let gh = tools.join("fake-gh");
    fixture::write_executable(
        &gh,
        "#!/bin/sh\nprintf '%s' \"$4\" > \"$TEST_GH_HOST_FILE\"\nprintf '%s\\n' \"$TEST_GH_VALUE\"\n",
        0o700,
    );
    let marker = repo.0.join(".git/gh-host");
    let token = ["synthetic", "read", "value"].join("-");
    for (origin, api, expected) in [
        ("https://github.com/example/project.git", None, "github.com"),
        (
            "git@enterprise.example:example/project.git",
            Some("https://enterprise.example/api/v3"),
            "enterprise.example",
        ),
        (
            "https://person@enterprise.example/example/project.git",
            Some("https://enterprise.example/api/v3"),
            "enterprise.example",
        ),
        (
            "git@enterprise.example:example/project.git",
            Some("https://other.example/api/v3"),
            "other.example",
        ),
    ] {
        if repo.0.join(".git/config").exists() {
            let _ = adlc_conformance::test_env::git()
                .current_dir(&repo.0)
                .args(["remote", "remove", "origin"])
                .output();
        }
        git(&repo.0, &["remote", "add", "origin", origin]);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "pull_request_step::token_lookup_uses_origin_and_api_hosts",
                "--nocapture",
            ])
            .env(CHILD, &repo.0)
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GITHUB_API_URL")
            .env("ADLC_NEXT_GH", &gh)
            .env("TEST_GH_HOST_FILE", &marker)
            .env("TEST_GH_VALUE", &token);
        if let Some(api) = api {
            child.env("GITHUB_API_URL", api);
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), expected);
        assert!(!String::from_utf8_lossy(&output.stdout).contains(&token));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&token));
    }
    std::fs::remove_file(gh).unwrap();
}

#[test]
fn unknown_network_origin_never_falls_back_to_github_com() {
    const CHILD: &str = "ADLC_UNKNOWN_ORIGIN_TEST";
    if let Some(repo) = std::env::var_os(CHILD) {
        let token = std::env::var("GH_TOKEN").unwrap();
        let error =
            adlc::pull_request_step::GitHubPullRequests::from_env(std::path::Path::new(&repo))
                .err()
                .expect("unknown origin must be refused");
        assert_eq!(error.code, "pull-request-host");
        assert!(error.message.contains("GITHUB_API_URL"));
        assert!(!format!("{error:?}").contains(&token));
        return;
    }
    let repo = Repo::new();
    git(&repo.0, &["remote", "add", "origin", "/local/project"]);
    let token = ["synthetic", "credential"].join("-");
    for origin in [
        "http://enterprise.example/example/project.git",
        "enterprise.example:example/project.git",
        "enterprise.example:invalid",
    ] {
        git(&repo.0, &["remote", "set-url", "origin", origin]);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pull_request_step::unknown_network_origin_never_falls_back_to_github_com",
                "--nocapture",
            ])
            .env(CHILD, &repo.0)
            .env("GH_TOKEN", &token)
            .env("GITHUB_REPOSITORY", "example/project")
            .env_remove("GITHUB_API_URL")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{origin}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        assert!(!String::from_utf8_lossy(&output.stdout).contains(&token));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&token));
    }
}

#[cfg(unix)]
#[test]
fn origin_binding_accounts_for_rewrites_push_urls_local_paths_and_git_failures() {
    const CHILD: &str = "ADLC_BINDING_TEST_CHILD";
    if let Some(repo) = std::env::var_os(CHILD) {
        let result =
            adlc::pull_request_step::GitHubPullRequests::from_env(std::path::Path::new(&repo));
        if std::env::var_os("EXPECT_SUCCESS").is_some() {
            assert!(result.is_ok(), "{:?}", result.err());
        } else {
            let error = result.err().expect("unbound origin must refuse");
            assert!(
                error
                    .message
                    .contains(&std::env::var("EXPECT_ERROR").unwrap()),
                "{error:?}"
            );
        }
        return;
    }
    struct Case {
        origin: Option<&'static str>,
        push: Option<&'static str>,
        extra_fetch: Option<&'static str>,
        global: &'static str,
        api: Option<&'static str>,
        repository: Option<&'static str>,
        expected_host: Option<&'static str>,
        error: &'static str,
    }
    let cases = [
        Case {
            origin: None,
            push: None,
            extra_fetch: None,
            global: "",
            api: Some("https://api.github.com"),
            repository: Some("example/project"),
            expected_host: None,
            error: "No origin",
        },
        Case {
            origin: Some("https://github.com/example/project.git"),
            push: None,
            extra_fetch: None,
            global: "[broken",
            api: Some("https://api.github.com"),
            repository: Some("example/project"),
            expected_host: None,
            error: "Cannot read origin",
        },
        Case {
            origin: Some("github.com:example/project.git"),
            push: None,
            extra_fetch: None,
            global: "[url \"https://enterprise.example/\"]\n    insteadOf = github.com:\n",
            api: None,
            repository: None,
            expected_host: None,
            error: "GITHUB_API_URL",
        },
        Case {
            origin: Some("github.com:example/project.git"),
            push: None,
            extra_fetch: None,
            global: "[url \"https://enterprise.example/\"]\n    pushInsteadOf = github.com:\n",
            api: None,
            repository: None,
            expected_host: None,
            error: "GITHUB_API_URL",
        },
        Case {
            origin: Some("https://github.com/example/project.git"),
            push: Some("https://enterprise.example/example/project.git"),
            extra_fetch: None,
            global: "",
            api: Some("https://enterprise.example/api/v3"),
            repository: None,
            expected_host: None,
            error: "explicit repository",
        },
        Case {
            origin: Some("https://github.com/example/project.git"),
            push: Some("https://enterprise.example/example/project.git"),
            extra_fetch: None,
            global: "",
            api: Some("https://enterprise.example/api/v3"),
            repository: Some("example/project"),
            expected_host: Some("enterprise.example"),
            error: "",
        },
        Case {
            origin: Some("https://github.com/example/project.git"),
            push: None,
            extra_fetch: Some("https://enterprise.example/example/project.git"),
            global: "",
            api: None,
            repository: None,
            expected_host: None,
            error: "GITHUB_API_URL",
        },
        Case {
            origin: Some("/local/name@example/project"),
            push: None,
            extra_fetch: None,
            global: "",
            api: None,
            repository: Some("example/project"),
            expected_host: None,
            error: "GITHUB_API_URL",
        },
        Case {
            origin: Some("file:///local/name@example/project"),
            push: None,
            extra_fetch: None,
            global: "",
            api: Some("https://enterprise.example/api/v3"),
            repository: Some("example/project"),
            expected_host: Some("enterprise.example"),
            error: "",
        },
        Case {
            origin: Some("https://github.com/example/project.git"),
            push: None,
            extra_fetch: None,
            global: "",
            api: Some("https://api.github.com:8443"),
            repository: None,
            expected_host: Some("api.github.com:8443"),
            error: "",
        },
        Case {
            origin: Some("https://github.com/example/project.git"),
            push: None,
            extra_fetch: None,
            global: "",
            api: None,
            repository: None,
            expected_host: Some("github.com"),
            error: "",
        },
    ];
    let token = ["synthetic", "read", "value"].join("-");
    for case in cases {
        let repo = Repo::new();
        if let Some(origin) = case.origin {
            git(&repo.0, &["remote", "add", "origin", origin]);
        }
        if let Some(push) = case.push {
            git(&repo.0, &["config", "remote.origin.pushurl", push]);
        }
        if let Some(fetch) = case.extra_fetch {
            git(&repo.0, &["config", "--add", "remote.origin.url", fetch]);
        }
        let tools = adlc_conformance::fixture::Scratch::temp("binding-gh");
        let gh = tools.join("binding-gh");
        fixture::write_executable(
            &gh,
            "#!/bin/sh\nprintf '%s' \"$4\" > \"$TEST_GH_HOST_FILE\"\nprintf '%s\\n' \"$TEST_GH_VALUE\"\n",
            0o700,
        );
        let marker = repo.0.join(".git/gh-host");
        let config = repo.0.join(".git/test-global-config");
        std::fs::write(&config, case.global).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "pull_request_step::origin_binding_accounts_for_rewrites_push_urls_local_paths_and_git_failures",
                "--nocapture",
            ])
            .env(CHILD, &repo.0)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GITHUB_API_URL")
            .env_remove("GITHUB_REPOSITORY")
            .env("ADLC_NEXT_GH", &gh)
            .env("TEST_GH_HOST_FILE", &marker)
            .env("TEST_GH_VALUE", &token)
            .env("EXPECT_ERROR", case.error);
        if let Some(api) = case.api {
            child.env("GITHUB_API_URL", api);
        }
        if let Some(repository) = case.repository {
            child.env("GITHUB_REPOSITORY", repository);
        }
        if case.expected_host.is_some() {
            child.env("EXPECT_SUCCESS", "1");
        } else {
            child.env_remove("EXPECT_SUCCESS");
        }
        let output = child.output().unwrap();
        assert!(
            output.status.success(),
            "origin {:?}: {}",
            case.origin,
            String::from_utf8_lossy(&output.stdout)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        if let Some(host) = case.expected_host {
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), host);
        } else {
            assert!(
                !marker.exists(),
                "credential lookup must not start on an unbound origin"
            );
        }
        assert!(!String::from_utf8_lossy(&output.stdout).contains(&token));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(&token));
        std::fs::remove_file(gh).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn destination_preflight_never_runs_clone_configured_helpers() {
    const CHILD: &str = "ADLC_BINDING_HELPER_CHILD";
    if let Some(repo) = std::env::var_os(CHILD) {
        let error =
            adlc::pull_request_step::GitHubPullRequests::from_env(std::path::Path::new(&repo))
                .err()
                .expect("clone-configured helpers must refuse");
        assert!(error.message.contains("Cannot read origin"), "{error:?}");
        return;
    }
    let repo = Repo::new();
    git(
        &repo.0,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/project.git",
        ],
    );
    let helper = repo.0.join("helper");
    let marker = repo.0.join(".git/helper-called");
    fixture::write_executable(
        &helper,
        "#!/bin/sh\nprintf called > \"$TEST_HELPER_MARKER\"\n",
        0o700,
    );
    git(
        &repo.0,
        &[
            "config",
            "remote.origin.uploadpack",
            helper.to_str().unwrap(),
        ],
    );
    let tools = adlc_conformance::fixture::Scratch::temp("helper-test-gh");
    let gh = tools.join("helper-test-gh");
    fixture::write_executable(
        &gh,
        "#!/bin/sh\nprintf called > \"$TEST_GH_MARKER\"\n",
        0o700,
    );
    let gh_marker = repo.0.join(".git/gh-called");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "pull_request_step::destination_preflight_never_runs_clone_configured_helpers",
            "--nocapture",
        ])
        .env(CHILD, &repo.0)
        .env("TEST_HELPER_MARKER", &marker)
        .env("TEST_GH_MARKER", &gh_marker)
        .env("ADLC_NEXT_GH", &gh)
        .env("GITHUB_API_URL", "https://api.github.com")
        .env("GITHUB_REPOSITORY", "example/project")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    adlc_conformance::test_env::assert_ran_one_test(&output);
    assert!(!marker.exists() && !gh_marker.exists());
    std::fs::remove_file(gh).unwrap();
}

#[test]
fn merged_pull_request_stop_stops_the_run() {
    use adlc::{
        engine::Engine,
        state::Question,
        steps::{Step, StepTable},
    };
    use serde_json::json;
    let repo = Repo::new();
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![Step {
            id: "pull-request",
            instruction: "Call done.",
            may_write: &[],
            why: "Synthetic merged pull request.",
            check: |_| Outcome::Ask {
                questions: vec![Question {
                    id: "pull-request-merged".into(),
                    text: "The pull request was merged. Stop?".into(),
                    options: vec!["stop".into()],
                    recommended: None,
                    reason: None,
                    ..Default::default()
                }],
            },
            dispatch: None,
        }])
        .unwrap(),
    );
    let start =
        engine.handle(&json!({"session":"merged-test","op":"start","request":"Synthetic change"}));
    assert_eq!(start["ok"], true, "{start}");
    let answer = engine.handle(&json!({"session":"merged-test","op":"answer","question":"pull-request-merged","text":"stop"}));
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(answer["step"].is_null(), "{answer}");
    let status = engine.handle(&json!({"session":"merged-test","op":"status"}));
    assert_eq!(status["status"], "stopped", "{status}");
}

#[test]
fn open_match_takes_priority_over_merged_matches() {
    assert_eq!(
        scenario_many(|_, pulls| {
            let mut merged = pulls[0].clone();
            merged.merged = true;
            merged.state = "closed".into();
            pulls.insert(0, merged);
        })
        .1,
        Outcome::Pass
    );
}

#[test]
fn repeated_check_logs_one_pull_request_event() {
    let mut saved = Vec::new();
    let (repo, outcome) = scenario_many(|_, pulls| saved = pulls.clone());
    assert_eq!(outcome, Outcome::Pass);
    let dir = repo.0.join(".git/run");
    let ctx = CheckCtx {
        eval: None,
        top: &repo.0,
        run: "T-0000000000000000000000000A",
        folder: "T-0000000000000000000000000A",
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    assert_eq!(
        check_with(&ctx, &Host(saved), &Settings::default()),
        Outcome::Pass
    );
    let count = std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap()
        .lines()
        .filter(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["event"] == "pull-request"
        })
        .count();
    assert_eq!(count, 1);
}

#[test]
fn only_create_and_edit_replies_name_the_body_file() {
    for outcome in [
        scenario(|_, p| p.head_sha = "0".repeat(40)).1,
        scenario(|r, _| {
            r.commit("later.txt", "later\n");
        })
        .1,
        scenario(|repo, _| corrupt_certificate(repo, |st| st["subject"] = serde_json::json!([]))).1,
    ] {
        assert!(
            matches!(outcome, Outcome::NotReady { ref next, .. } if !next.contains("--body-file")),
            "{outcome:?}"
        );
    }
    next(
        scenario(|_, p| p.head_ref = "other".into()).1,
        "Call done with `text`",
    );
    next(scenario(|_, p| p.body = " \n".into()).1, "--body-file");
}

#[test]
fn hold_set_while_the_step_is_open_passes_without_host() {
    let (repo, outcome) = scenario_many(|_, pulls| pulls.clear());
    next(outcome, "gh pr create");
    let dir = repo.0.join(".git/run");
    let ctx = CheckCtx {
        eval: None,
        top: &repo.0,
        run: "T-0000000000000000000000000A",
        folder: "T-0000000000000000000000000A",
        state_dir: &dir,
        answers: &[],
        on_done: true,
    };
    assert_eq!(
        check_with(
            &ctx,
            &Never,
            &Settings {
                pull_request_hold: true,
                ..Settings::default()
            }
        ),
        Outcome::Pass
    );
}

fn corrupt_certificate(repo: &Repo, edit: impl FnOnce(&mut serde_json::Value)) {
    let reference = "refs/adlc/cert/T-0000000000000000000000000A";
    let mut statement: serde_json::Value = serde_json::from_str(&git(
        &repo.0,
        &["show", &format!("{reference}:statement.json")],
    ))
    .unwrap();
    edit(&mut statement);
    let blob = String::from_utf8(fixture::git_bytes(
        &repo.0,
        &["hash-object", "-w", "--stdin"],
        statement.to_string().as_bytes(),
    ))
    .unwrap();
    let tree = String::from_utf8(fixture::git_bytes(
        &repo.0,
        &["mktree"],
        format!("100644 blob {}\tstatement.json\n", blob.trim()).as_bytes(),
    ))
    .unwrap();
    let commit = git(
        &repo.0,
        &[
            "commit-tree",
            tree.trim(),
            "-m",
            "Synthetic malformed certificate",
        ],
    );
    git(&repo.0, &["update-ref", reference, &commit]);
}

#[test]
fn empty_certificate_subject_refuses_without_panicking() {
    next(
        scenario(|repo, _| corrupt_certificate(repo, |st| st["subject"] = serde_json::json!([]))).1,
        "Restore the certificate",
    );
}

#[test]
fn invalid_certificate_commit_refuses_before_lookup() {
    for sha in [
        "a".repeat(39),
        "A".repeat(40),
        "g".repeat(64),
        "../other".into(),
    ] {
        next(
            scenario(|repo, _| {
                corrupt_certificate(repo, |st| {
                    st["subject"][0]["digest"]["gitCommit"] = serde_json::json!(sha)
                })
            })
            .1,
            "Restore the certificate",
        );
    }
}

#[test]
fn instruction_names_the_guide_the_check_and_the_body_file() {
    let step = adlc::pull_request_step::step();
    assert!(
        step.instruction
            .contains("--title \"…\" --body-file <body file>")
    );
    assert!(step.instruction.contains("Call done with `text`"));
    assert!(step.instruction.contains("pull request guide"));
    assert!(step.instruction.contains("ask the owner before changing"));
    assert!(adlc::steps::word_count(step.instruction) <= adlc::steps::MAX_INSTRUCTION_WORDS);
}

#[test]
fn the_description_follows_the_template_and_the_spec_of_the_run() {
    let spec = format!(".adlc/changes/{RUN}/spec.md");
    let template =
        "## 🧩 Summary\n\n<!-- One or two lines. -->\n\n## 🧪 Testing\n\n## ❓ Unknowns\n";
    let files = [
        (".github/PULL_REQUEST_TEMPLATE.md", template),
        (spec.as_str(), "# Spec\n"),
    ];
    let body = |repo: &Repo, headings: [&str; 3], commit: Option<&str>| {
        let commit = commit.map_or_else(|| git(&repo.0, &["rev-parse", "HEAD"]), str::to_owned);
        format!(
            "## {}\n\nSynthetic change for a reader.\n\n- See [spec](https://github.com/example/project/blob/{commit}/{spec}).\n\n## {}\n\n- CI proved it.\n\n## {}\n\n- None known.\n",
            headings[0], headings[1], headings[2]
        )
    };
    type Edit = fn(&Repo) -> ([&'static str; 3], Option<&'static str>);
    let cases: [(&str, Edit, Option<&str>); 5] = [
        (
            "every heading and the spec line",
            |_| (["🧩 Summary", "🧪 Testing", "❓ Unknowns"], None),
            None,
        ),
        (
            "headings without emoji or case",
            |_| (["summary", "TESTING", "unknowns"], None),
            None,
        ),
        (
            "a missing heading",
            |_| (["Summary", "Evidence", "Unknowns"], None),
            Some("\"🧪 Testing\""),
        ),
        (
            "headings out of order",
            |_| (["Summary", "Unknowns", "Testing"], None),
            Some("`template-headings`"),
        ),
        (
            "a spec link at a branch",
            |_| (["Summary", "Testing", "Unknowns"], Some("main")),
            Some("`spec-link`"),
        ),
    ];
    for (name, edit, refused) in cases {
        let (_, outcome) = scenario_files(&files, |repo, pulls| {
            let (headings, commit) = edit(repo);
            pulls[0].body = body(repo, headings, commit);
        });
        match refused {
            None => assert_eq!(outcome, Outcome::Pass, "{name}"),
            Some(text) => {
                let Outcome::NotReady { message, next } = &outcome else {
                    panic!("{name}: {outcome:?}");
                };
                assert!(message.contains(text), "{name}: {message}");
                assert!(next.contains("gh pr edit 7 --body-file"), "{name}: {next}");
            }
        }
    }
    // Without the spec in the certified commit, the spec rules do not apply.
    let (_, outcome) = scenario_files(&files[..1], |_, pulls| {
        pulls[0].body = "## Summary\n\nSynthetic change.\n\n## Testing\n\n## Unknowns\n".into();
    });
    assert_eq!(outcome, Outcome::Pass);
}

#[test]
fn done_with_text_adds_the_core_sections_for_the_findings_the_run_did_not_fix() {
    use adlc::{engine::Engine, git::discover, state, steps::StepTable};
    use serde_json::json;
    let repo = Repo::new();
    commit_file(&repo, ".github/pull_request_template.md", "## Why\n");
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![adlc::pull_request_step::step()]).unwrap(),
    );
    let start =
        engine.handle(&json!({"session":"sections","op":"start","request":"Synthetic change"}));
    let run = start["run"].as_str().unwrap();
    let dir = state::run_dir(&discover(&repo.0).unwrap().common_dir, run);
    // The record that the finish committed holds the run's stats.
    let sha = "0123456789abcdef".repeat(3)[..40].to_owned();
    let stats = json!({"coveredUntil": "finish", "usageStatus": "not-recorded", "reapprovals": [],
        "adlcBuilds": [{"build": format!("0.1.0+commit.{sha}"), "commitTime": 1_797_540_000_u64}], "steps": [
        {"step": "plan", "phase": 1, "wallMs": 2000, "ownerWaitMs": 0, "agentMs": 1950, "adlcMs": 50, "refusals": {}, "rounds": [], "usage": []},
    ]});
    commit_file(
        &repo,
        &adlc::run_record::path(start["folder"].as_str().unwrap()),
        &json!({"schema": adlc::run_record::SCHEMA, "run": run, "decisions": [], "stats": stats})
            .to_string(),
    );
    let finding = |id: &str, severity: &str| json!({"id": id, "reviewer": "review", "severity": severity, "path": "src/lib.rs", "line": 3, "text": "Name the <limit>."});
    let mut review = json!({
        "schema": "adlc.review/1", "round": 1, "phase": "passed", "from": "a", "to": "b",
        "documents_from": "b", "reviewers": ["review"], "may_write": [], "frozen": [],
        "results": [], "history": [], "verdicts": [], "follow_ups": [], "confirmed": [],
        "evidence": [], "last_id": 2,
        "unfixed": [
            {"id": "R1", "group": "follow-up", "finding": finding("F-1", "low")},
            {"id": "R2", "group": "disputed", "finding": finding("F-2", "high"), "reason": "Locked."},
        ],
    });
    std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
    let done = |text: &str| engine.handle(&json!({"session":"sections","op":"done","text":text}));

    // Without the sections, the agent's text passes: ADLC adds them.
    let text = "## Why\n\nSynthetic change for a reader.\n";
    let saved = done(text);
    assert_eq!(saved["ok"], true, "{saved}");
    assert!(
        saved["notice"]
            .as_str()
            .unwrap()
            .contains("ADLC added the sections"),
        "{saved}"
    );
    // The disputed finding (R2) is in the records and never in the description. The ADLC
    // block comes last: the folded follow-ups, the duration and the version.
    assert_eq!(
        std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap(),
        format!(
            "{}\n\n<!-- adlc-next:footer -->\n\n---\n\n## 🧭 ADLC\n\n<details><summary>ADLC follow-ups (suggestions: 🟡 1 low)</summary>\n\n<small>To act on a follow-up, ask your agent to \"fix R1\".</small>\n\n- **R1** (🟡 low): src/lib.rs:3\n    - **Problem:** Name the &lt;limit&gt;.\n    <details><summary>Full reviewer text</summary>Name the &lt;limit&gt;.</details>\n\n</details>\n\n- ⏱️ Duration: 2s machine + 0s waiting for you = 2s total\n\n<sub>ADLC [0123456](https://github.com/mentimeter/adlc-next/commit/{sha}) (Dec 17, 2026)</sub>\n\n<!-- /adlc-next:footer -->\n",
            text.trim_end(),
        )
    );
    // The agent does not write the ADLC block or an earlier footer's stats block.
    for (forgery, line) in [
        (
            "<details><summary>adlc  run stats</summary>\n\nx\n\n</details>",
            5,
        ),
        ("## ADLC\n\nNothing to see.", 5),
    ] {
        let forged = done(&format!("{text}\n{forgery}\n"));
        assert!(
            forged["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains(&format!("`core-sections` (line {line})")),
            "{forged}"
        );
    }
    let own = done("## Why\n\nSynthetic change for a reader.\n\n## ADLC follow-ups\n\n- R1\n");
    assert_eq!(own["refusal"]["code"], "pull-request-description", "{own}");
    assert!(
        own["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("`core-sections` (line 5)"),
        "{own}"
    );

    // Low text is omitted first. IDs, the other prose and the author text stay.
    review["unfixed"][0]["finding"]["text"] = json!("Long finding. ".repeat(6000));
    std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
    let compact = done(text);
    assert_eq!(compact["ok"], true, "{compact}");
    let saved_body = std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap();
    assert!(saved_body.starts_with(text));
    assert!(saved_body.contains("- **R1** (🟡 low): src/lib.rs:3\n\nLow finding text is omitted."));
    assert!(saved_body.contains("Low finding text is omitted."));
    assert!(!saved_body.contains("Locked."));
    assert!(!saved_body.contains("Long finding."));

    // Without a summary-capable harness, refuse rather than overwrite the saved body. A card
    // is short whatever the finding's text, so a long reason makes the footer too long.
    review["unfixed"][0]["finding"]["severity"] = json!("high");
    review["unfixed"][0]["reason"] = json!("Long reason. ".repeat(6000));
    std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
    let oversized = done(text);
    assert_eq!(
        oversized["refusal"]["code"], "pull-request-description",
        "{oversized}"
    );
    let message = oversized["refusal"]["message"].as_str().unwrap();
    assert!(message.contains("`description-size`"), "{oversized}");
    assert!(message.contains("footer alone"), "{oversized}");
    assert_eq!(
        std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap(),
        saved_body
    );
}

#[test]
fn an_oversized_footer_takes_one_checked_cheap_summary_and_reuses_it() {
    use adlc::{engine::Engine, git::discover, state, steps::StepTable};
    use serde_json::json;
    let repo = Repo::new();
    commit_file(&repo, ".github/pull_request_template.md", "## Why\n");
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![adlc::pull_request_step::step()]).unwrap(),
    );
    let start = engine.handle(
        &json!({"session":"summary","op":"start","request":"Synthetic change",
        "capabilities":{"judgeDispatch":true,"modelPerDispatch":true}}),
    );
    let run = start["run"].as_str().unwrap();
    let dir = state::run_dir(&discover(&repo.0).unwrap().common_dir, run);
    let long = "Long finding. ".repeat(3000);
    let finding = |id: &str| json!({"id": id, "reviewer": "review", "severity": "high", "path": "src/lib.rs", "line": 3, "text": long});
    let review = json!({
        "schema": "adlc.review/1", "round": 1, "phase": "passed", "from": "a", "to": "b",
        "documents_from": "b", "reviewers": ["review"], "may_write": [], "frozen": [],
        "results": [], "history": [], "verdicts": [], "follow_ups": [], "confirmed": [],
        "evidence": [], "last_id": 2,
        "unfixed": [
            {"id": "R1", "group": "follow-up", "finding": finding("F-1"), "reason": long},
            {"id": "R2", "group": "not-fixed", "finding": finding("F-2"), "reason": long},
        ],
    });
    std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
    let text = "## Why\n\nSynthetic change for a reader.\n";
    let done = |replies: serde_json::Value| {
        engine.handle(&json!({"session":"summary","op":"done","text":text,"judgeReplies":replies}))
    };

    let asked = done(json!({}));
    assert_eq!(asked["refusal"]["code"], "judge-dispatch", "{asked}");
    let brief = asked["refusal"]["dispatch"]["brief"].as_str().unwrap();
    let path = brief
        .split_once("Read the file ")
        .and_then(|(_, rest)| rest.split_once(" and follow it."))
        .map(|(path, _)| std::path::PathBuf::from(path))
        .expect("the brief names the packet file");
    let packet = std::fs::read_to_string(&path).unwrap();
    assert!(packet.contains("Long finding."), "{packet}");
    let id = path.file_stem().unwrap().to_str().unwrap().to_owned();
    let reply = json!({"findings": {
        "R1": {"text": "Name the limit.", "reason": "Needs a plan."},
        "R2": {"text": "Keep the lock.", "reason": "Locked."},
    }})
    .to_string();
    let saved = done(json!({ id: reply }));
    assert_eq!(saved["ok"], true, "{saved}");
    let body = std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap();
    assert!(body.starts_with(text), "{body}");
    assert!(
        body.contains("Name the limit.") && body.contains("Keep the lock."),
        "{body}"
    );
    assert!(body.contains("Findings are shortened."), "{body}");
    assert!(!body.contains("Long finding."), "{body}");

    // The checked summary stays in use while the findings stay the same.
    let again = done(json!({}));
    assert_eq!(again["ok"], true, "{again}");
    assert_eq!(
        std::fs::read_to_string(dir.join("pull-request-body.md")).unwrap(),
        body
    );
}

#[test]
fn done_with_text_checks_the_description_and_saves_the_body_file() {
    use adlc::{engine::Engine, git::discover, state, steps::StepTable};
    use serde_json::json;
    let repo = Repo::new();
    commit_file(
        &repo,
        ".github/pull_request_template.md",
        "## Why\n\n## Unknowns\n",
    );
    let engine = Engine::new(
        repo.0.clone(),
        StepTable::new(vec![adlc::pull_request_step::step()]).unwrap(),
    );
    let start =
        engine.handle(&json!({"session":"body-file","op":"start","request":"Synthetic change"}));
    assert_eq!(start["ok"], true, "{start}");
    let run = start["run"].as_str().unwrap();
    let dir = state::run_dir(&discover(&repo.0).unwrap().common_dir, run);
    let body = dir.join("pull-request-body.md");
    let done = |text: &str| engine.handle(&json!({"session":"body-file","op":"done","text":text}));
    let refused = done("## Why\n\n- A list first.\n");
    assert_eq!(
        refused["refusal"]["code"], "pull-request-description",
        "{refused}"
    );
    let message = refused["refusal"]["message"].as_str().unwrap();
    assert!(
        message.contains("`lead`") && message.contains("\"Unknowns\""),
        "{message}"
    );
    assert!(!body.exists());
    // A JSON object with `items` is the issue comment's list, never a description. With the
    // owner's setting off, it refuses and saves nothing.
    let list = done(r#"{"items":[]}"#);
    assert_eq!(list["refusal"]["code"], "issue-comment", "{list}");
    assert!(!body.exists());
    assert!(!dir.join("issue-comment.json").exists());
    let long = format!(
        "## Why\n\nSynthetic change for a reader.\n\n{}\n\n## Unknowns\n\n- None known.\n",
        (0..30)
            .map(|item| format!("- Item {item} has ten words in it for the length check."))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let saved = done(&long);
    assert_eq!(saved["ok"], true, "{saved}");
    assert_eq!(saved["step"], "pull-request", "{saved}");
    let notice = saved["notice"].as_str().unwrap();
    assert!(notice.contains("`body-length`"), "{notice}");
    assert!(notice.contains("--body-file"), "{notice}");
    assert_eq!(std::fs::read_to_string(&body).unwrap(), long);
    // A check of the description adds no try.
    let status = engine.handle(&json!({"session":"body-file","op":"status"}));
    assert_eq!(status["ok"], true, "{status}");
    assert_eq!(
        state::load(&discover(&repo.0).unwrap().common_dir, run)
            .unwrap()
            .flail
            .get("pull-request"),
        None
    );
}

/// After the description passes for a draft that the run opened, the reply still tells the
/// agent to mark the pull request ready, exactly when the first instruction did.
#[test]
fn a_passed_description_keeps_the_ready_step_of_an_early_draft() {
    use adlc::{engine::Engine, git::discover, state, steps::StepTable};
    use serde_json::json;
    let text = "## Why\n\nSynthetic change for a reader.\n\n## Unknowns\n\n- None known.\n";
    for (name, early, setting, decision, ready) in [
        ("early draft, setting off", true, false, false, true),
        ("no early draft", false, false, false, false),
        ("early draft, setting on", true, true, false, false),
        ("early draft, open decision", true, false, true, false),
    ] {
        let fixture = Repo::new();
        let top = fixture.0.clone();
        commit_file(
            &fixture,
            ".github/pull_request_template.md",
            "## Why\n\n## Unknowns\n",
        );
        let settings_path = top.join(".git/settings.json");
        std::fs::write(
            &settings_path,
            format!(r#"{{"pullRequest":{{"draft":{setting}}}}}"#),
        )
        .unwrap();
        let engine = Engine::new(
            top.clone(),
            StepTable::new(vec![adlc::pull_request_step::step()]).unwrap(),
        )
        .with_settings(Some(settings_path));
        let start = engine
            .handle(&json!({"session":"ready-step","op":"start","request":"Synthetic change"}));
        assert_eq!(start["ok"], true, "{name}: {start}");
        let run = start["run"].as_str().unwrap();
        let dir = state::run_dir(&discover(&top).unwrap().common_dir, run);
        if early {
            std::fs::write(
                dir.join("early-draft.json"),
                json!({
                    "schema": "adlc.early-draft/1", "commit": "unused",
                    "pull": {"number": 7, "url": "https://example.test/pull/7", "author": "owner"}
                })
                .to_string(),
            )
            .unwrap();
        }
        if decision {
            let review = json!({
                "schema": "adlc.review/1", "round": 1, "phase": "passed", "from": "a", "to": "b",
                "documents_from": "b", "reviewers": ["review"], "may_write": [], "frozen": [],
                "results": [], "history": [], "verdicts": [], "follow_ups": [], "confirmed": [],
                "evidence": [], "last_id": 1,
                "unfixed": [{
                    "id": "R1", "group": "not-fixed", "reason": "design-change: In the request.",
                    "finding": {"id": "F-1", "reviewer": "review", "severity": "high", "path": "src/lib.rs", "line": 3, "text": "Times out."},
                    "decision": {"approved": "The export keeps no stored state.", "observed": "It times out.", "remedy": "Queue it.", "consequence": "A queue to own."}
                }],
            });
            std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
        }
        let saved = engine.handle(&json!({"session":"ready-step","op":"done","text":text}));
        assert_eq!(saved["ok"], true, "{name}: {saved}");
        let notice = saved["notice"].as_str().unwrap();
        assert_eq!(
            notice.contains("then run `gh pr ready 7`"),
            ready,
            "{name}: {notice}"
        );
    }
}

/// At `complex`, the first `done` of `pull-request` asks the judge through the harness whether
/// a change across modules wants an architecture tour, once per tree. A usable answer above
/// the threshold asks for the tour; any other answer, or none, publishes no tour.
#[test]
fn the_judge_decides_the_tour_at_the_first_done_of_pull_request() {
    use adlc::{engine::Engine, git::discover, state, steps};
    use serde_json::json;
    let yes = |confidence: f64| json!({"answer": "yes", "confidence": confidence}).to_string();
    // (name, level for the run, judge reply, judge asked, tour asked)
    for (name, level, reply, asked, tour) in [
        ("complex, sure yes", "complex", Some(yes(0.95)), true, true),
        (
            "complex, unsure yes",
            "complex",
            Some(yes(0.7)),
            true,
            false,
        ),
        ("most, unsure yes", "most", Some(yes(0.7)), true, true),
        (
            "complex, no reply",
            "complex",
            Some(String::new()),
            true,
            false,
        ),
        ("every asks no judge", "every", None, false, true),
        ("off asks no judge", "off", None, false, false),
    ] {
        let fixture = Repo::new();
        let top = fixture.0.clone();
        commit_file(
            &fixture,
            "src/billing/invoice.ts",
            "export const total = (n: number) => n;\n",
        );
        let repo = discover(&top).unwrap();
        let builtin = steps::builtin();
        let minimal = builtin.steps().iter().find(|s| s.id == "minimal").unwrap();
        let table = steps::StepTable::new(vec![
            adlc::pull_request_step::step(),
            steps::Step { ..*minimal },
        ])
        .unwrap();
        let engine = Engine::new(top.clone(), table).with_settings(None);
        let start = engine.handle(
            &json!({"session":"tour","op":"start","request":"Round invoice totals",
            "artifacts": level, "capabilities": {"judgeDispatch": true}}),
        );
        assert_eq!(start["ok"], true, "{name}: {start}");
        let run = start["run"].as_str().unwrap().to_owned();
        // The change adds a call from billing to a new money module.
        commit_file(
            &fixture,
            "src/money/round.ts",
            "export const round = (n: number) => Math.round(n);\n",
        );
        commit_file(
            &fixture,
            "src/billing/invoice.ts",
            "import { round } from \"../money/round\";\nexport const total = (n: number) => round(n);\n",
        );
        let first = engine.handle(&json!({"session":"tour","op":"done"}));
        assert_eq!(
            first["refusal"]["code"] == "judge-dispatch",
            asked,
            "{name}: {first}"
        );
        let after = if asked {
            let brief = first["refusal"]["dispatch"]["brief"].as_str().unwrap();
            let path = brief
                .split("Read the file ")
                .nth(1)
                .and_then(|rest| rest.split(" and follow it.").next())
                .unwrap();
            let packet = std::fs::read_to_string(path).unwrap();
            assert!(packet.contains("Architecture tour question"), "{name}");
            assert!(packet.contains("src/money/round.ts"), "{name}");
            assert!(packet.contains("import { round }"), "{name}");
            // The packet file is named by its id.
            let id = std::path::Path::new(path)
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            let answered = engine.handle(&json!({"session":"tour","op":"done",
                "judgeReplies": {id: reply.clone().unwrap()}}));
            // The judge is asked once per tree.
            let again = engine.handle(&json!({"session":"tour","op":"next"}));
            assert_ne!(
                again["refusal"]["code"], "judge-dispatch",
                "{name}: {again}"
            );
            answered
        } else {
            first
        };
        let st = state::load(&repo.common_dir, &run).unwrap();
        let instruction = engine.packet(&st, &repo).unwrap()["instruction"]
            .as_str()
            .unwrap()
            .to_owned();
        if tour {
            let dir = state::run_dir(&repo.common_dir, &run);
            let packet = std::fs::read_to_string(dir.join("artifacts/tour-packet.md")).unwrap();
            assert!(
                packet.contains(include_str!("../../../adlc/src/diagram_rules.md").trim_end()),
                "{name}: {packet}"
            );
        }
        assert_eq!(
            instruction.contains("Architecture tour:"),
            tour,
            "{name}: {instruction}"
        );
        if asked && tour {
            assert!(
                after["notice"]
                    .as_str()
                    .is_some_and(|n| n.contains("asks for an architecture tour")),
                "{name}: {after}"
            );
        }
    }
}

/// A step table with only `pull-request` and `minimal`, to drive the packet directly.
fn pull_request_table() -> adlc::steps::StepTable {
    use adlc::steps;
    let pull = adlc::pull_request_step::step();
    let builtin = steps::builtin();
    let minimal = builtin
        .steps()
        .iter()
        .find(|step| step.id == "minimal")
        .unwrap();
    let minimal = steps::Step { ..*minimal };
    steps::StepTable::new(vec![pull, minimal]).unwrap()
}

/// A run in its own worktree whose Appendix checks did not change after approval compares
/// them from the worktree, also when a turn ends in the main checkout.
#[test]
fn turn_end_in_the_main_checkout_gives_the_draft_decision_of_the_worktree() {
    use adlc::{engine::Engine, git::discover, state};
    use serde_json::json;
    use std::io::Write;
    let fixture = Repo::new();
    let main = fixture.0.clone();
    let scratch = adlc_conformance::fixture::Scratch::temp("pr-worktree");
    let worktree = scratch.path.join("wt");
    let branch = "topic";
    git(
        &main,
        &["worktree", "add", "-b", branch, worktree.to_str().unwrap()],
    );
    let run_engine = Engine::new(worktree.clone(), pull_request_table());
    let start =
        run_engine.handle(&json!({"session":"publication","op":"start","request":"Export rows"}));
    assert_eq!(start["ok"], true, "{start}");
    let run = start["run"].as_str().unwrap().to_owned();
    let repo = discover(&worktree).unwrap();
    let st = state::load(&repo.common_dir, &run).unwrap();
    assert_eq!(st.branch.as_deref(), Some(branch));
    let dir = state::run_dir(&repo.common_dir, &run);
    // The test writes a synthetic approved spec in the run's worktree.
    // adlc-lint-ignore run-data-reference -- The test builds a synthetic spec, not run data.
    let relative = format!(".adlc/changes/{}/spec.md", st.folder());
    let spec = worktree.join(&relative);
    std::fs::create_dir_all(spec.parent().unwrap()).unwrap();
    std::fs::write(
        &spec,
        "# Checks\n\n## Intent\nVerify the change.\n\n## Done when\nFirst outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `true`\n",
    )
    .unwrap();
    git(&worktree, &["add", "--", &relative]);
    git(
        &worktree,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic plan"],
    );
    let plan = git(&worktree, &["rev-parse", "HEAD"]);
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("log.jsonl"))
        .unwrap();
    writeln!(
        log,
        "{}",
        json!({"event": "plan-approved", "planCommit": plan})
    )
    .unwrap();
    drop(log);
    let next = run_engine.handle(&json!({"session":"publication","op":"next"}));
    assert_eq!(next["ok"], true, "{next}");
    let instruction = next["instruction"]
        .as_str()
        .unwrap_or_else(|| panic!("{next}"));
    let main_engine = Engine::new(main, pull_request_table());
    let ended = main_engine.handle(&json!({"session":"publication","op":"turn-ended"}));
    let nudge = ended["nudge"].as_str().unwrap_or_else(|| panic!("{ended}"));
    let draft = |text: &str| text.contains("gh pr create --draft");
    assert_eq!(
        draft(nudge),
        draft(instruction),
        "nudge: {nudge}\nnext: {instruction}"
    );
    assert!(!draft(instruction), "next: {instruction}");
    for text in [nudge, instruction] {
        assert!(!text.contains("could not compare"), "{text}");
        assert!(text.contains("gh pr create --head"), "{text}");
    }
}

/// A finished run with a recorded pull request names a draft hold, its reason and the next
/// action. Without a held check, the finished message stays as it is.
#[test]
fn finished_message_names_the_draft_hold() {
    use adlc::{engine::Engine, git::discover, state};
    use serde_json::json;
    use std::io::Write;
    let fixture = Repo::new();
    let top = fixture.0.clone();
    let repo = discover(&top).unwrap();
    let engine = Engine::new(top, pull_request_table());
    let start =
        engine.handle(&json!({"session":"publication","op":"start","request":"Export rows"}));
    assert_eq!(start["ok"], true, "{start}");
    let run = start["run"].as_str().unwrap().to_owned();
    let dir = state::run_dir(&repo.common_dir, &run);
    let url = "https://github.com/example/project/pull/7";
    std::fs::write(
        dir.join("pull-request.json"),
        json!({
            "schema": "adlc.pull-request/1",
            "number": 7,
            "url": url,
            "headRef": "main",
            "headSha": "0".repeat(40),
        })
        .to_string(),
    )
    .unwrap();
    let plan = "d".repeat(40);
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("log.jsonl"))
        .unwrap();
    writeln!(
        log,
        "{}",
        json!({"event": "plan-approved", "planCommit": plan})
    )
    .unwrap();
    drop(log);
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.status = state::RunStatus::Finished;
    let instruction = engine.packet(&st, &repo).unwrap()["instruction"]
        .as_str()
        .unwrap()
        .to_owned();
    let message = format!("🎉 The run is finished.\n\n🔗 Pull request: {url}");
    let today = format!("Tell the owner the run is finished with this exact message:\n\n{message}");
    assert!(
        instruction.starts_with("The pull request stays a draft"),
        "{instruction}"
    );
    assert!(
        instruction.ends_with(&format!(
            "Last, end your reply with this exact message:\n\n{message}"
        )),
        "{instruction}"
    );
    assert!(instruction.contains("draft"), "{instruction}");
    assert!(
        instruction.contains(
            "ADLC could not compare the Appendix checks with the approved plan. The reason: Cannot read spec.md at the approved plan commit"
        ),
        "{instruction}"
    );
    assert!(
        instruction.contains("`next`") && instruction.contains("restore the named state"),
        "{instruction}"
    );
    // Without a held check, the finished message stays as it is.
    std::fs::remove_file(dir.join("log.jsonl")).unwrap();
    let plain = engine.packet(&st, &repo).unwrap()["instruction"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(plain, today);
}

/// A finished run shows its finished message and findings once in each chat. A repeat in a
/// chat that already got the same finished message is quiet.
#[test]
fn finished_message_reaches_each_session_once() {
    const CHILD: &str = "ADLC_FINISHED_MESSAGE_OPENCHAMBER_TEST";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pull_request_step::finished_message_reaches_each_session_once",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("OPENCHAMBER_RUNTIME", "1")
            .output()
            .unwrap();
        adlc_conformance::test_env::assert_ran_one_test(&output);
        return;
    }
    use adlc::{engine::Engine, git::discover, state};
    use serde_json::json;
    let fixture = Repo::new();
    let top = fixture.0.clone();
    let repo = discover(&top).unwrap();
    let engine = Engine::new(top, pull_request_table());
    let start = engine.handle(&json!({"session":"chat-a","op":"start","request":"Export rows"}));
    assert_eq!(start["ok"], true, "{start}");
    let run = start["run"].as_str().unwrap().to_owned();
    let dir = state::run_dir(&repo.common_dir, &run);
    let url = "https://github.com/example/project/pull/7";
    std::fs::write(
        dir.join("pull-request.json"),
        json!({
            "schema": "adlc.pull-request/1",
            "number": 7,
            "url": url,
            "headRef": "main",
            "headSha": "0".repeat(40),
        })
        .to_string(),
    )
    .unwrap();
    let write_review = |text: &str| {
        let review = json!({
            "schema": "adlc.review/1", "round": 1, "phase": "passed", "from": "a", "to": "b",
            "documents_from": "b", "reviewers": ["review"], "may_write": [], "frozen": [],
            "results": [], "history": [], "verdicts": [], "follow_ups": [], "confirmed": [],
            "evidence": [], "last_id": 1,
            "unfixed": [{
                "id": "R1", "group": "follow-up",
                "finding": {
                    "id": "F-1", "reviewer": "review", "severity": "low",
                    "path": "src/lib.rs", "line": 3, "text": text
                }
            }],
        });
        std::fs::write(dir.join("review.json"), review.to_string()).unwrap();
    };
    let findings_for = |text: &str| {
        json!({
            "followUps": [{
                "id": "R1", "step": "review", "severity": "low", "reviewer": "review",
                "path": "src/lib.rs", "line": 3, "text": text
            }]
        })
    };
    let mut finding_text = "Name the case.";
    write_review(finding_text);
    let mut st = state::load(&repo.common_dir, &run).unwrap();
    st.status = state::RunStatus::Finished;
    st.waiting_for = state::WaitingFor::Owner;
    st.pull_request = state::PullRequestRef::read(&dir);
    state::save_atomic(&dir, &st).unwrap();
    let message = format!("🎉 The run is finished.\n\n🔗 Pull request: {url}");
    let check_openchamber = |label: &str, instruction: &str| {
        assert!(
            instruction.contains("In OpenChamber, link the pull request to this chat"),
            "{label}: {instruction}"
        );
        assert!(
            instruction.contains("action \"session.link\""),
            "{label}: {instruction}"
        );
        assert!(
            instruction.contains(&format!("\"url\":\"{url}\"")),
            "{label}: {instruction}"
        );
        assert!(
            instruction.contains("\"title\":\"Pull request #7\""),
            "{label}: {instruction}"
        );
        assert!(
            instruction.contains("action \"wait.start\""),
            "{label}: {instruction}"
        );
        assert!(
            instruction.contains("\"source\":\"adlc/pr-feedback\""),
            "{label}: {instruction}"
        );
        assert!(
            instruction.contains(&format!("\"run\":\"{run}\"")),
            "{label}: {instruction}"
        );
        assert!(
            instruction.contains("and end your turn"),
            "{label}: {instruction}"
        );
    };
    let cases = [
        ("next in chat A is full", "chat-a", "next", "full", None),
        (
            "a second next in A is quiet",
            "chat-a",
            "next",
            "quiet",
            None,
        ),
        ("next in chat B is full", "chat-b", "next", "full", None),
        ("done in chat C is full", "chat-c", "done", "full", None),
        (
            "next in chat C after done is quiet",
            "chat-c",
            "next",
            "quiet",
            None,
        ),
        (
            "status in A still has review findings",
            "chat-a",
            "status",
            "status",
            None,
        ),
        (
            "next in chat A after changed findings is full",
            "chat-a",
            "next",
            "full",
            Some("Name the other case."),
        ),
        (
            "a second next in A after changed findings is quiet",
            "chat-a",
            "next",
            "quiet",
            None,
        ),
    ];
    for (label, session, op, kind, changed) in cases {
        if let Some(text) = changed {
            finding_text = text;
            write_review(finding_text);
        }
        let findings = findings_for(finding_text);
        let reply = engine.handle(&json!({"session": session, "op": op}));
        assert_eq!(reply["ok"], true, "{label}: {reply}");
        // The run id is random base32 text, so it can hold the finding id `R1`. Look for the
        // finding id only in the rest of the instruction.
        let without_run = reply["instruction"]
            .as_str()
            .unwrap_or_default()
            .replace(&run, "");
        match kind {
            "full" => {
                assert!(
                    reply.get("quiet").and_then(|quiet| quiet.as_bool()) != Some(true),
                    "{label}: {reply}"
                );
                let instruction = reply["instruction"].as_str().unwrap_or_default();
                assert!(instruction.contains(&message), "{label}: {reply}");
                assert!(
                    instruction.contains("Show each finding as a short card"),
                    "{label}: {reply}"
                );
                assert!(without_run.contains("R1"), "{label}: {reply}");
                assert!(instruction.contains(finding_text), "{label}: {reply}");
                assert_eq!(reply["reviewFindings"], findings, "{label}: {reply}");
                check_openchamber(label, instruction);
            }
            "quiet" => {
                assert_eq!(reply["quiet"], true, "{label}: {reply}");
                let instruction = reply["instruction"].as_str().unwrap_or_default();
                assert!(
                    !instruction.contains("🎉 The run is finished."),
                    "{label}: {reply}"
                );
                assert!(!instruction.contains("short card"), "{label}: {reply}");
                assert!(!without_run.contains("R1"), "{label}: {reply}");
                assert!(!instruction.contains(finding_text), "{label}: {reply}");
                assert!(
                    instruction.contains("The owner already has the finished message and findings"),
                    "{label}: {reply}"
                );
                assert!(
                    instruction.contains("Report only what a wake brought"),
                    "{label}: {reply}"
                );
                check_openchamber(label, instruction);
            }
            "status" => {
                assert_eq!(reply["reviewFindings"], findings, "{label}: {reply}");
                assert_eq!(reply["finished"], true, "{label}: {reply}");
            }
            _ => unreachable!(),
        }
    }
}

/// A certified run on branch `change`, with origin a bare repository and a certified change to
/// `src/lib.rs`. `default_changes` advance origin's default branch `main` in a clone.
struct BaseSyncRepo {
    repo: Repo,
    dir: std::path::PathBuf,
    base: String,
    certified: String,
    default_tip: String,
}

fn base_sync_repo(default_changes: &[(&str, &str)]) -> BaseSyncRepo {
    let repo = Repo::new();
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    let remote = repo.bare();
    git(&repo.0, &["push", "--quiet", "origin", "main"]);
    git(&repo.0, &["checkout", "--quiet", "-b", "change"]);
    let dir = repo.0.join(".git/run");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("state.json"), r#"{"branch":"change"}"#).unwrap();
    adlc_packs::changes::record_base(&repo.0, &dir).unwrap();
    commit_file(&repo, "src/lib.rs", "pub fn run() -> u32 { 1 }\n");
    let certified = git(&repo.0, &["rev-parse", "HEAD"]);
    adlc_evidence::close_run(&adlc_evidence::CloseRun {
        repo: &repo.0,
        ticket: RUN,
        branch: Some("change"),
        signals: &[],
        signer: &adlc_evidence::Signer::Unsigned,
        namespace: adlc_evidence::Namespace::Adlc,
    });
    let default_tip = if default_changes.is_empty() {
        git(&remote, &["rev-parse", "refs/heads/main"])
    } else {
        let clone = repo.0.join(".git/person");
        git(
            &repo.0,
            &[
                "clone",
                "--quiet",
                remote.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        git(&clone, &["config", "user.name", "Person"]);
        git(&clone, &["config", "user.email", "person@example.org"]);
        git(&clone, &["config", "commit.gpgsign", "false"]);
        for (path, text) in default_changes {
            if let Some(parent) = std::path::Path::new(path).parent() {
                std::fs::create_dir_all(clone.join(parent)).unwrap();
            }
            std::fs::write(clone.join(path), text).unwrap();
            git(&clone, &["add", "--", path]);
            git(
                &clone,
                &[
                    "commit",
                    "--quiet",
                    "-m",
                    "Change the default branch",
                    "--",
                    path,
                ],
            );
        }
        git(&clone, &["push", "--quiet", "origin", "main"]);
        git(&clone, &["rev-parse", "HEAD"])
    };
    BaseSyncRepo {
        repo,
        dir,
        base,
        certified,
        default_tip,
    }
}

/// Advances origin's default branch `main` again in the fixture's clone.
fn advance_default(fixture: &BaseSyncRepo, path: &str, text: &str) -> String {
    let clone = fixture.repo.0.join(".git/person");
    if let Some(parent) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(clone.join(parent)).unwrap();
    }
    std::fs::write(clone.join(path), text).unwrap();
    git(&clone, &["add", "--", path]);
    git(
        &clone,
        &[
            "commit",
            "--quiet",
            "-m",
            "Advance the default branch",
            "--",
            path,
        ],
    );
    git(&clone, &["push", "--quiet", "origin", "main"]);
    git(&clone, &["rev-parse", "HEAD"])
}

/// Rewrites origin's default branch `main` from `fixture.base` with one change at `path`.
fn rewrite_default(fixture: &BaseSyncRepo, path: &str, text: &str) -> String {
    let clone = fixture.repo.0.join(".git/person");
    git(&clone, &["reset", "--quiet", "--hard", &fixture.base]);
    if let Some(parent) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(clone.join(parent)).unwrap();
    }
    std::fs::write(clone.join(path), text).unwrap();
    git(&clone, &["add", "--", path]);
    git(
        &clone,
        &[
            "commit",
            "--quiet",
            "-m",
            "Rewrite the default branch",
            "--",
            path,
        ],
    );
    git(&clone, &["push", "--quiet", "--force", "origin", "main"]);
    git(&clone, &["rev-parse", "HEAD"])
}

fn base_sync_pull(head: &str, draft: bool) -> PullRequest {
    PullRequest {
        number: 7,
        url: "https://github.com/example/project/pull/7".into(),
        head_ref: "change".into(),
        head_sha: head.into(),
        state: "open".into(),
        merged: false,
        draft,
        title: "Synthetic title".into(),
        body: "Synthetic change".into(),
    }
}

struct SyncHost {
    pulls: Vec<PullRequest>,
    puts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl PullRequests for SyncHost {
    fn for_commit(&self, _: &str) -> Result<Vec<PullRequest>, Refusal> {
        Ok(self.pulls.clone())
    }

    fn put_artifact(
        &self,
        _: u64,
        name: &str,
        _: &serde_json::Value,
    ) -> Result<serde_json::Value, Refusal> {
        self.puts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(serde_json::json!({"number": 3, "name": name}))
    }
}

fn base_sync_check_on(
    fixture: &BaseSyncRepo,
    pulls: Vec<PullRequest>,
    settings: Settings,
    puts: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
) -> Outcome {
    let ctx_folder = adlc_evidence::run_folder::name(RUN, None);
    let ctx = CheckCtx {
        eval: None,
        top: &fixture.repo.0,
        run: RUN,
        folder: &ctx_folder,
        state_dir: &fixture.dir,
        answers: &[],
        on_done: true,
    };
    check_with(
        &ctx,
        &SyncHost {
            pulls,
            puts: puts.clone(),
        },
        &settings,
    )
}

fn base_sync_check(fixture: &BaseSyncRepo, pulls: Vec<PullRequest>, settings: Settings) -> Outcome {
    let ctx_folder = adlc_evidence::run_folder::name(RUN, None);
    let ctx = CheckCtx {
        eval: None,
        top: &fixture.repo.0,
        run: RUN,
        folder: &ctx_folder,
        state_dir: &fixture.dir,
        answers: &[],
        on_done: true,
    };
    check_with(&ctx, &Host(pulls), &settings)
}

fn base_sync_puts() -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0))
}

fn base_sync_events(dir: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["event"] == "base-sync")
        .collect()
}

fn pull_request_log_lines(dir: &std::path::Path) -> usize {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["event"] == "pull-request")
        .count()
}

fn stack_signals(dir: &std::path::Path, base: &str) {
    let signals = serde_json::json!({
        "base": base,
        "signals": [],
        "steps": [],
        "notRun": [],
        "reviewers": [],
        "size": "full",
        "stackBase": {"branch": "parent", "tip": base},
    });
    std::fs::write(dir.join("signals.json"), signals.to_string()).unwrap();
}

#[test]
fn base_sync_before_ready() {
    // Behind: ADLC merges origin's default branch, pushes the merge, keeps HEAD at the
    // certified commit and goes on in the same call with the pushed head.
    let behind = base_sync_repo(&[("default-only.md", "# Default branch\n")]);
    let puts = base_sync_puts();
    let outcome = base_sync_check_on(
        &behind,
        vec![base_sync_pull(&behind.certified, false)],
        Settings::default(),
        &puts,
    );
    assert_eq!(outcome, Outcome::Pass, "{outcome:?}");
    let pushed = git(&behind.repo.0, &["rev-parse", "refs/heads/change"]);
    let remote_path = behind.repo.0.join(".git/remote.git");
    let remote = git(&remote_path, &["rev-parse", "refs/heads/change"]);
    assert_eq!(pushed, behind.certified);
    assert_ne!(remote, behind.certified);
    assert_eq!(
        git(&remote_path, &["rev-parse", "refs/heads/change^1"]),
        behind.certified
    );
    assert_eq!(
        git(&remote_path, &["rev-parse", "refs/heads/change^2"]),
        behind.default_tip
    );
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(behind.dir.join("pull-request.json")).unwrap())
            .unwrap();
    assert_eq!(record["headSha"], remote.as_str());
    assert_eq!(
        puts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the run report is published once"
    );
    let events = base_sync_events(&behind.dir);
    let event = events.last().expect("base-sync event");
    assert_eq!(event["result"], "updated");
    assert_eq!(event["certified"], behind.certified.as_str());
    assert_eq!(event["defaultTip"], behind.default_tip.as_str());
    assert_eq!(event["head"], remote.as_str());
    assert!(
        event["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file == "default-only.md"),
        "{event}"
    );
    assert!(event["ms"].is_u64(), "{event}");
    // A second done on the pushed head asks for the footer link and changes neither the log
    // nor the artifacts.
    let outcome = base_sync_check_on(
        &behind,
        vec![base_sync_pull(&remote, false)],
        Settings::default(),
        &puts,
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, .. }
            if message.contains("current footer block")),
        "{outcome:?}"
    );
    let behind_body = std::fs::read_to_string(behind.dir.join("pull-request-body.md")).unwrap();
    let mut pull = base_sync_pull(&remote, false);
    pull.body = behind_body;
    let outcome = base_sync_check_on(&behind, vec![pull], Settings::default(), &puts);
    assert_eq!(outcome, Outcome::Pass, "{outcome:?}");
    assert_eq!(puts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(pull_request_log_lines(&behind.dir), 1);

    // A second update builds on the earlier update merge on origin and the run accepts it.
    // The record carries the new pushed head without a second log line or a publish.
    let chained = base_sync_repo(&[("default-only.md", "one\n")]);
    let puts = base_sync_puts();
    let outcome = base_sync_check_on(
        &chained,
        vec![base_sync_pull(&chained.certified, false)],
        Settings::default(),
        &puts,
    );
    assert_eq!(outcome, Outcome::Pass, "{outcome:?}");
    let remote_path = chained.repo.0.join(".git/remote.git");
    let first_update = git(&remote_path, &["rev-parse", "refs/heads/change"]);
    let outcome = base_sync_check_on(
        &chained,
        vec![base_sync_pull(&first_update, false)],
        Settings::default(),
        &puts,
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, .. }
            if message.contains("current footer block")),
        "{outcome:?}"
    );
    let chained_body = std::fs::read_to_string(chained.dir.join("pull-request-body.md")).unwrap();
    let second_default_tip = advance_default(&chained, "more-default.md", "two\n");
    let mut pull = base_sync_pull(&first_update, false);
    pull.body = chained_body.clone();
    let outcome = base_sync_check_on(&chained, vec![pull], Settings::default(), &puts);
    assert_eq!(outcome, Outcome::Pass, "{outcome:?}");
    let second_update = git(&remote_path, &["rev-parse", "refs/heads/change"]);
    assert_ne!(second_update, first_update);
    assert_eq!(
        git(&remote_path, &["rev-parse", "refs/heads/change^1"]),
        first_update
    );
    assert_eq!(
        git(&remote_path, &["rev-parse", "refs/heads/change^2"]),
        second_default_tip
    );
    assert_eq!(
        git(&chained.repo.0, &["rev-parse", "refs/heads/change"]),
        chained.certified
    );
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(chained.dir.join("pull-request.json")).unwrap())
            .unwrap();
    assert_eq!(record["headSha"], second_update.as_str());
    assert_eq!(puts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(pull_request_log_lines(&chained.dir), 1);
    let mut pull = base_sync_pull(&second_update, false);
    pull.body = chained_body;
    let outcome = base_sync_check_on(&chained, vec![pull], Settings::default(), &puts);
    assert_eq!(outcome, Outcome::Pass, "{outcome:?}");
    assert_eq!(puts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(pull_request_log_lines(&chained.dir), 1);

    // Current: the default branch tip is already in the run branch, and the step passes.
    let current = base_sync_repo(&[]);
    let outcome = base_sync_check(
        &current,
        vec![base_sync_pull(&current.certified, false)],
        Settings::default(),
    );
    assert_eq!(outcome, Outcome::Pass);
    let events = base_sync_events(&current.dir);
    let event = events.last().expect("base-sync event");
    assert_eq!(event["result"], "current");
    assert_eq!(event["certified"], current.certified.as_str());
    assert_eq!(
        git(
            &current.repo.0.join(".git/remote.git"),
            &["rev-parse", "refs/heads/change"]
        ),
        current.certified
    );

    // A draft that the owner's setting holds is not updated and logs no base-sync event.
    let held = base_sync_repo(&[("default-only.md", "# Default branch\n")]);
    let settings = Settings {
        pull_request_draft: true,
        ..Settings::default()
    };
    let outcome = base_sync_check(&held, vec![base_sync_pull(&held.certified, true)], settings);
    assert_eq!(outcome, Outcome::Pass);
    assert!(base_sync_events(&held.dir).is_empty());
    assert_eq!(
        git(
            &held.repo.0.join(".git/remote.git"),
            &["rev-parse", "refs/heads/change"]
        ),
        held.certified
    );

    // A stacked run is not updated and records the skip.
    let stacked = base_sync_repo(&[("default-only.md", "# Default branch\n")]);
    stack_signals(&stacked.dir, &stacked.base);
    let mut outcome = base_sync_check(
        &stacked,
        vec![base_sync_pull(&stacked.certified, false)],
        Settings::default(),
    );
    if matches!(outcome, Outcome::NotReady { ref message, .. } if message.contains("footer block"))
    {
        let body = std::fs::read_to_string(stacked.dir.join("pull-request-body.md")).unwrap();
        let mut pull = base_sync_pull(&stacked.certified, false);
        pull.body = body;
        outcome = base_sync_check(&stacked, vec![pull], Settings::default());
    }
    assert_eq!(outcome, Outcome::Pass);
    let events = base_sync_events(&stacked.dir);
    let event = events.last().expect("base-sync event");
    assert_eq!(event["result"], "skipped");
    assert_eq!(event["certified"], stacked.certified.as_str());
    assert_eq!(
        git(
            &stacked.repo.0.join(".git/remote.git"),
            &["rev-parse", "refs/heads/change"]
        ),
        stacked.certified
    );

    // A conflict on a draft: the pull request stays a draft, ADLC writes the conflict file and
    // asks the agent to resolve it.
    let conflict = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let outcome = base_sync_check(
        &conflict,
        vec![base_sync_pull(&conflict.certified, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, ref next }
            if message.contains("conflicts") && message.contains("src/lib.rs")
                && next.contains("git merge origin/main")
                && next.contains("git merge --abort")
                && next.contains("blocker")),
        "{outcome:?}"
    );
    let file: serde_json::Value = serde_json::from_slice(
        &std::fs::read(conflict.dir.join("base-sync-conflict.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(file["files"], serde_json::json!(["src/lib.rs"]));
    assert_eq!(file["default"], "main");
    assert_eq!(file["defaultTip"], conflict.default_tip.as_str());
    let events = base_sync_events(&conflict.dir);
    let event = events.last().expect("base-sync event");
    assert_eq!(event["result"], "conflict");
    assert_eq!(event["certified"], conflict.certified.as_str());
    assert_eq!(event["defaultTip"], conflict.default_tip.as_str());
    assert_eq!(event["files"], serde_json::json!(["src/lib.rs"]));
    let ctx_folder = adlc_evidence::run_folder::name(RUN, None);
    let may_write =
        adlc::pull_request_step::step().may_write_for(RUN, &ctx_folder, Some(&conflict.dir));
    assert_eq!(may_write, vec!["src/lib.rs".to_string()]);
    assert!(
        adlc::pull_request_step::step()
            .may_write_for(RUN, &ctx_folder, None)
            .is_empty()
    );
    assert_eq!(
        git(
            &conflict.repo.0.join(".git/remote.git"),
            &["rev-parse", "refs/heads/change"]
        ),
        conflict.certified
    );
}

/// Resolve the open base-sync conflict in `fixture` with `text`, optionally add `extra`, and
/// return the resolution commit without pushing it.
fn resolve_base_sync_locally(
    fixture: &BaseSyncRepo,
    text: &str,
    extra: Option<(&str, &str)>,
) -> String {
    let started = fixture::output(
        &fixture.repo.0,
        &[
            "merge",
            "--quiet",
            "--no-edit",
            "--no-ff",
            "--no-gpg-sign",
            "origin/main",
        ],
        &[],
    );
    assert!(!started.status.success(), "the two sides conflict");
    std::fs::write(fixture.repo.0.join("src/lib.rs"), text).unwrap();
    git(&fixture.repo.0, &["add", "--", "src/lib.rs"]);
    if let Some((path, content)) = extra {
        std::fs::write(fixture.repo.0.join(path), content).unwrap();
        git(&fixture.repo.0, &["add", "--", path]);
    }
    git(
        &fixture.repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "--no-edit"],
    );
    git(&fixture.repo.0, &["rev-parse", "HEAD"])
}

/// Resolve the open base-sync conflict in `fixture` with `text`, optionally add `extra`, push
/// the merge and return its commit.
fn resolve_base_sync(fixture: &BaseSyncRepo, text: &str, extra: Option<(&str, &str)>) -> String {
    let resolution = resolve_base_sync_locally(fixture, text, extra);
    git(
        &fixture.repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/change"],
    );
    resolution
}

#[test]
fn base_sync_conflict_asks_the_agent_to_resolve() {
    // A conflict on a ready pull request is refused, and names the undo command.
    let ready = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let outcome = base_sync_check(
        &ready,
        vec![base_sync_pull(&ready.certified, false)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, ref next }
            if message.contains("src/lib.rs") && message.contains("ready for review")
                && next.contains("gh pr ready 7 --undo")),
        "{outcome:?}"
    );

    // A hard conflict: after the agent aborts, the conflict is still reported as hard until it
    // is resolved.
    let hard = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &hard,
        vec![base_sync_pull(&hard.certified, true)],
        Settings::default(),
    );
    let _ = fixture::output(
        &hard.repo.0,
        &[
            "merge",
            "--quiet",
            "--no-edit",
            "--no-ff",
            "--no-gpg-sign",
            "origin/main",
        ],
        &[],
    );
    git(&hard.repo.0, &["merge", "--abort"]);
    assert_eq!(git(&hard.repo.0, &["rev-parse", "HEAD"]), hard.certified);
    let outcome = base_sync_check(
        &hard,
        vec![base_sync_pull(&hard.certified, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref next, .. }
            if next.contains("git merge --abort") && next.contains("blocker")),
        "{outcome:?}"
    );

    // A conflict followed by a clean update clears the old conflict record.
    let cleared = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let outcome = base_sync_check(
        &cleared,
        vec![base_sync_pull(&cleared.certified, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, .. }
            if message.contains("conflicts") && message.contains("src/lib.rs")),
        "{outcome:?}"
    );
    assert!(cleared.dir.join("base-sync-conflict.json").exists());
    let _ = rewrite_default(&cleared, "default-only.md", "two\n");
    let outcome = base_sync_check(
        &cleared,
        vec![base_sync_pull(&cleared.certified, true)],
        Settings::default(),
    );
    assert_eq!(outcome, Outcome::Pass, "{outcome:?}");
    assert!(!cleared.dir.join("base-sync-conflict.json").exists());
    let event = base_sync_events(&cleared.dir)
        .last()
        .cloned()
        .expect("base-sync event");
    assert_eq!(event["result"], "updated");

    // A conflict followed by a current branch clears the old conflict record.
    let current = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &current,
        vec![base_sync_pull(&current.certified, true)],
        Settings::default(),
    );
    assert!(current.dir.join("base-sync-conflict.json").exists());
    let current_clone = current.repo.0.join(".git/person");
    git(
        &current_clone,
        &["reset", "--quiet", "--hard", &current.base],
    );
    git(
        &current_clone,
        &["push", "--quiet", "--force", "origin", "main"],
    );
    let _ = base_sync_check(
        &current,
        vec![base_sync_pull(&current.certified, true)],
        Settings::default(),
    );
    assert!(!current.dir.join("base-sync-conflict.json").exists());
    let event = base_sync_events(&current.dir)
        .last()
        .cloned()
        .expect("base-sync event");
    assert_eq!(event["result"], "current");

    // A conflict followed by a stacked skip clears the old conflict record.
    let skipped = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &skipped,
        vec![base_sync_pull(&skipped.certified, true)],
        Settings::default(),
    );
    assert!(skipped.dir.join("base-sync-conflict.json").exists());
    stack_signals(&skipped.dir, &skipped.base);
    let _ = base_sync_check(
        &skipped,
        vec![base_sync_pull(&skipped.certified, false)],
        Settings::default(),
    );
    assert!(!skipped.dir.join("base-sync-conflict.json").exists());
    let event = base_sync_events(&skipped.dir)
        .last()
        .cloned()
        .expect("base-sync event");
    assert_eq!(event["result"], "skipped");

    // Mechanical resolution: taking one side passes, and the conflict file is cleared.
    let mechanical = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &mechanical,
        vec![base_sync_pull(&mechanical.certified, true)],
        Settings::default(),
    );
    let resolution = resolve_base_sync(&mechanical, "pub fn run() -> u32 { 1 }\n", None);
    let outcome = base_sync_check(
        &mechanical,
        vec![base_sync_pull(&resolution, true)],
        Settings::default(),
    );
    assert_eq!(outcome, Outcome::Pass);
    assert!(!mechanical.dir.join("base-sync-conflict.json").exists());
    assert!(
        base_sync_events(&mechanical.dir)
            .iter()
            .any(|event| event["result"] == "resolved" && event["head"] == resolution.as_str())
    );

    // Edited resolution: new lines in a conflicted file hold the draft and pass with the
    // resolution flag.
    let edited = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &edited,
        vec![base_sync_pull(&edited.certified, true)],
        Settings::default(),
    );
    let resolution = resolve_base_sync(
        &edited,
        "pub fn run() -> u32 { 1 } // Keeps the change.\n",
        None,
    );
    let outcome = base_sync_check(
        &edited,
        vec![base_sync_pull(&resolution, true)],
        Settings::default(),
    );
    assert_eq!(outcome, Outcome::PullRequestResolution);
    assert!(!edited.dir.join("base-sync-conflict.json").exists());

    // Edited resolution on a ready pull request is refused, and names the undo command.
    let edited_ready = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &edited_ready,
        vec![base_sync_pull(&edited_ready.certified, true)],
        Settings::default(),
    );
    let resolution = resolve_base_sync(
        &edited_ready,
        "pub fn run() -> u32 { 1 } // Keeps the change.\n",
        None,
    );
    let outcome = base_sync_check(
        &edited_ready,
        vec![base_sync_pull(&resolution, false)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref next, .. }
            if next.contains("gh pr ready 7 --undo")),
        "{outcome:?}"
    );

    // Outside resolution: a change to another file is refused and names the reset.
    let outside = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &outside,
        vec![base_sync_pull(&outside.certified, true)],
        Settings::default(),
    );
    let resolution = resolve_base_sync(
        &outside,
        "pub fn run() -> u32 { 1 }\n",
        Some(("NOTES.md", "# Notes\n")),
    );
    let outcome = base_sync_check(
        &outside,
        vec![base_sync_pull(&resolution, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref next, .. }
            if next.contains(&format!("git reset --keep {}", outside.certified))),
        "{outcome:?}"
    );

    // A conflict after an earlier update: ADLC moves the checkout onto origin's update
    // merge, so the resolution builds on it and the plain push is a fast-forward.
    let chained = base_sync_repo(&[("default-only.md", "one\n")]);
    let _ = base_sync_check(
        &chained,
        vec![base_sync_pull(&chained.certified, false)],
        Settings::default(),
    );
    let chained_remote = chained.repo.0.join(".git/remote.git");
    let earlier = git(&chained_remote, &["rev-parse", "refs/heads/change"]);
    assert_ne!(earlier, chained.certified);
    let default_tip = advance_default(&chained, "src/lib.rs", "pub fn run() -> u32 { 7 }\n");
    let outcome = base_sync_check(
        &chained,
        vec![base_sync_pull(&earlier, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, ref next }
            if message.contains("src/lib.rs") && next.contains("git merge origin/main")),
        "{outcome:?}"
    );
    assert_eq!(git(&chained.repo.0, &["rev-parse", "HEAD"]), earlier);
    assert_eq!(
        git(&chained.repo.0, &["rev-parse", "refs/heads/change"]),
        earlier
    );
    assert_eq!(
        git(&chained_remote, &["rev-parse", "refs/heads/change"]),
        earlier
    );
    let record: serde_json::Value = serde_json::from_slice(
        &std::fs::read(chained.dir.join("base-sync-conflict.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(record["default"], "main");
    assert_eq!(record["defaultTip"], default_tip.as_str());
    let resolution = resolve_base_sync(&chained, "pub fn run() -> u32 { 1 }\n", None);
    assert_eq!(
        git(&chained_remote, &["rev-parse", "refs/heads/change"]),
        resolution
    );
    let outcome = base_sync_check(
        &chained,
        vec![base_sync_pull(&resolution, true)],
        Settings::default(),
    );
    assert_eq!(outcome, Outcome::Pass);
    assert!(!chained.dir.join("base-sync-conflict.json").exists());

    // A chained resolution committed locally but not pushed asks for the push, not a reset.
    let unpushed = base_sync_repo(&[("default-only.md", "one\n")]);
    let _ = base_sync_check(
        &unpushed,
        vec![base_sync_pull(&unpushed.certified, false)],
        Settings::default(),
    );
    let earlier = git(
        &unpushed.repo.0.join(".git/remote.git"),
        &["rev-parse", "refs/heads/change"],
    );
    let _ = advance_default(&unpushed, "src/lib.rs", "pub fn run() -> u32 { 7 }\n");
    let outcome = base_sync_check(
        &unpushed,
        vec![base_sync_pull(&earlier, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, ref next }
            if message.contains("src/lib.rs") && next.contains("git merge origin/main")),
        "{outcome:?}"
    );
    let resolution = resolve_base_sync_locally(&unpushed, "pub fn run() -> u32 { 1 }\n", None);
    let outcome = base_sync_check(
        &unpushed,
        vec![base_sync_pull(&earlier, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, ref next }
            if next.contains("git push origin HEAD")
                && !next.contains("git reset")
                && !message.contains("Check out")),
        "{outcome:?}"
    );
    assert_eq!(git(&unpushed.repo.0, &["rev-parse", "HEAD"]), resolution);
    let event = base_sync_events(&unpushed.dir)
        .last()
        .cloned()
        .expect("base-sync event");
    assert_eq!(event["result"], "conflict");
    // The same unpushed resolution on a ready pull request first asks for the draft.
    let outcome = base_sync_check(
        &unpushed,
        vec![base_sync_pull(&earlier, false)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, ref next }
        if message.contains("ready for review")
            && next.find("gh pr ready 7 --undo").is_some_and(|undo| {
                next.find("git push origin HEAD").is_some_and(|push| undo < push)
            })),
        "{outcome:?}"
    );
    git(
        &unpushed.repo.0,
        &["push", "--quiet", "origin", "HEAD:refs/heads/change"],
    );
    let outcome = base_sync_check(
        &unpushed,
        vec![base_sync_pull(&resolution, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref message, ref next }
            if message.contains("still a draft")
                && next.contains("gh pr ready 7")),
        "{outcome:?}"
    );
    let outcome = base_sync_check(
        &unpushed,
        vec![base_sync_pull(&resolution, false)],
        Settings::default(),
    );
    assert_eq!(outcome, Outcome::Pass);
    // A later draft made by the owner stays a draft.
    let outcome = base_sync_check(
        &unpushed,
        vec![base_sync_pull(&resolution, true)],
        Settings::default(),
    );
    assert_eq!(outcome, Outcome::Pass);

    // A hard conflict after an earlier update can still be aborted from the moved checkout.
    let chained_hard = base_sync_repo(&[("default-only.md", "one\n")]);
    let _ = base_sync_check(
        &chained_hard,
        vec![base_sync_pull(&chained_hard.certified, false)],
        Settings::default(),
    );
    let earlier = git(
        &chained_hard.repo.0.join(".git/remote.git"),
        &["rev-parse", "refs/heads/change"],
    );
    let _ = advance_default(&chained_hard, "src/lib.rs", "pub fn run() -> u32 { 7 }\n");
    let _ = base_sync_check(
        &chained_hard,
        vec![base_sync_pull(&earlier, true)],
        Settings::default(),
    );
    let started = fixture::output(
        &chained_hard.repo.0,
        &[
            "merge",
            "--quiet",
            "--no-edit",
            "--no-ff",
            "--no-gpg-sign",
            "origin/main",
        ],
        &[],
    );
    assert!(!started.status.success());
    git(&chained_hard.repo.0, &["merge", "--abort"]);
    assert_eq!(git(&chained_hard.repo.0, &["rev-parse", "HEAD"]), earlier);
    let outcome = base_sync_check(
        &chained_hard,
        vec![base_sync_pull(&earlier, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref next, .. }
            if next.contains("git merge --abort") && next.contains("blocker")),
        "{outcome:?}"
    );
    assert_eq!(git(&chained_hard.repo.0, &["rev-parse", "HEAD"]), earlier);

    // A rewritten default branch updates origin's local tracking ref to the new tip.
    let rewritten = base_sync_repo(&[("src/lib.rs", "pub fn run() -> u32 { 7 }\n")]);
    let _ = base_sync_check(
        &rewritten,
        vec![base_sync_pull(&rewritten.certified, true)],
        Settings::default(),
    );
    assert_eq!(
        git(
            &rewritten.repo.0,
            &["rev-parse", "refs/remotes/origin/main"]
        ),
        rewritten.default_tip
    );
    let rewritten_tip = rewrite_default(&rewritten, "src/lib.rs", "pub fn run() -> u32 { 9 }\n");
    let outcome = base_sync_check(
        &rewritten,
        vec![base_sync_pull(&rewritten.certified, true)],
        Settings::default(),
    );
    assert!(
        matches!(outcome, Outcome::NotReady { ref next, .. }
            if next.contains("git merge origin/main")),
        "{outcome:?}"
    );
    assert_eq!(
        git(
            &rewritten.repo.0,
            &["rev-parse", "refs/remotes/origin/main"]
        ),
        rewritten_tip
    );
    let events = base_sync_events(&rewritten.dir);
    let event = events.last().expect("base-sync event");
    assert_eq!(event["result"], "conflict");
    assert_eq!(event["defaultTip"], rewritten_tip.as_str());
}
