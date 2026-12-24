use crate::support;

use adlc_models::ModelsConfig;
use adlc_review::pre_review;
use adlc_review::step::{self, Action, Context, Kind};
use serde_json::json;
use support::{RUN, Repo};

fn context<'a>(repo: &'a Repo, config: &'a ModelsConfig) -> Context<'a> {
    Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        folder: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into(), "tests".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        changed_checks: vec![],
        plan_warnings: vec![],
        deferred_checks: vec![],
        fix_size: None,
        eval: false,
        signals: vec!["behavior-change".into()],
        config,
        provider: None,
        autofix: Default::default(),
        covered: None,
        production: None,
    }
}

fn roles(repo: &Repo) -> Vec<String> {
    step::reviewer_dispatches_kind(&repo.dir, Kind::Review)
        .unwrap()
        .into_iter()
        .map(|handoff| handoff.role)
        .collect()
}

/// The pre-review reviewers run while mutation runs. Round 1 of review takes a valid answer
/// for an unchanged change outside tests, and always dispatches `tests` itself.
#[test]
fn review_takes_pre_review_answers_only_for_an_unchanged_change_outside_tests() {
    let finished = support::finished(json!({"findings": []})).to_string();
    for (name, answer, change, adopted) in [
        (
            "a test added at mutation",
            finished.as_str(),
            "tests/added.rs",
            true,
        ),
        (
            "the code changed again",
            finished.as_str(),
            "src/a.rs",
            false,
        ),
        ("an invalid answer", "not JSON", "tests/added.rs", false),
    ] {
        let repo = Repo::default();
        repo.write("src/a.rs", "built\n");
        let config = ModelsConfig::builtin();
        let ctx = context(&repo, &config);
        let drop = repo.dir.join("drop");
        std::fs::create_dir_all(&drop).unwrap();

        // Entering mutation: only the reviewers other than `tests` get a packet.
        let handoffs = pre_review::prepare(&ctx, &drop).unwrap();
        assert_eq!(
            handoffs.iter().map(|h| h.role.as_str()).collect::<Vec<_>>(),
            ["reviewer.correctness"],
            "{name}"
        );
        let answer_file = drop.join("correctness.json");
        assert!(
            handoffs[0].brief.contains(answer_file.to_str().unwrap()),
            "{name}"
        );
        assert!(handoffs[0].file.is_file(), "{name}");
        // A second packet for the same change writes nothing new and names no answered reviewer.
        std::fs::write(&answer_file, answer).unwrap();
        assert!(
            pre_review::prepare(&ctx, &drop).unwrap().is_empty(),
            "{name}"
        );

        // Mutation, or a later step, changes the tree; then review starts.
        repo.write(change, "changed again\n");
        assert_eq!(step::advance(&ctx).unwrap(), Action::Continue, "{name}");
        let staged = repo
            .top
            .join(format!(".adlc/changes/{RUN}/review-r1-correctness.json"));
        if adopted {
            assert_eq!(roles(&repo), ["reviewer.tests"], "{name}");
            assert_eq!(std::fs::read_to_string(&staged).unwrap(), answer, "{name}");
            repo.write(
                &format!(".adlc/changes/{RUN}/review-r1-tests.json"),
                &finished,
            );
            assert_eq!(step::advance(&ctx).unwrap(), Action::Pass, "{name}");
            let terminal = step::terminal(&repo.dir).unwrap().unwrap();
            assert_eq!(terminal.reviewers.len(), 2, "{name}");
        } else {
            assert_eq!(
                roles(&repo),
                ["reviewer.correctness", "reviewer.tests"],
                "{name}"
            );
            assert!(!staged.exists(), "{name}");
        }
    }
}
