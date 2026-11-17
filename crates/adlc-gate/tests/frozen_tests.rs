mod support;
use adlc_evidence::*;
use adlc_gate::*;
use serde_json::json;
use support::{
    Host, ID,
    repo::{Repo, git, git_bytes},
    subject,
};

struct NoComments;
impl Comments for NoComments {
    fn author(&self) -> Result<Option<String>, Error> {
        Ok(Some("synthetic-bot".into()))
    }
    fn list(&self, _: u64) -> Result<Vec<Comment>, Error> {
        Ok(vec![])
    }
    fn create(&self, _: u64, _: &str) -> Result<(), Error> {
        Ok(())
    }
    fn edit(&self, _: u64, _: &str) -> Result<(), Error> {
        Ok(())
    }
}

fn sign_chain(repo: &Repo, steps: &[(&str, &str)], base: &str) {
    for (step, at) in steps {
        let st = Statement {
            _type: STATEMENT_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: subject(&repo.0, at, Some(base)).unwrap(),
            }],
            predicate_type: PREDICATE_TYPE.into(),
            predicate: Predicate {
                eval: false,
                ticket: ID.into(),
                step: (*step).into(),
                result: StepResult::Pass,
                signals: vec!["sensitive-code".into()],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: Tool {
                    version: "0.0.0".into(),
                    policy: None,
                },
                previous: None,
                time: "2026-11-12T00:00:00Z".into(),
            },
        };
        let commit = append(&repo.0, ID, st, &Signer::Unsigned).unwrap();
        let raw = String::from_utf8(git_bytes(&repo.0, &["cat-file", "commit", &commit], &[]))
            .unwrap()
            .replacen("\n\n", "\ngpgsig synthetic-signature\n\n", 1);
        let signed = String::from_utf8(git_bytes(
            &repo.0,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            raw.as_bytes(),
        ))
        .unwrap();
        git(
            &repo.0,
            &["update-ref", &format!("refs/adlc/cert/{ID}"), signed.trim()],
        );
    }
}

fn report(deleted_test: bool) -> Report {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(format!(".adlc/changes/{ID}"))).unwrap();
    std::fs::create_dir_all(repo.0.join("tests")).unwrap();
    repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    );
    let base = repo.commit("tests/deleted.rs", "#[test] fn old() {}\n");
    let steps = [
        "test-first",
        "build",
        "static-checks",
        "review",
        "certificate",
    ];
    let ticket = json!({"schema":"adlc.ticket/1","id":ID,"title":"Synthetic change","request":{"text":"Docs","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"sensitive-code","from":"request","reason":"Synthetic"}],"steps":steps,"size":"standard","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}}});
    repo.commit(
        &format!(".adlc/changes/{ID}/ticket.json"),
        &ticket.to_string(),
    );
    if deleted_test {
        git(&repo.0, &["rm", "tests/deleted.rs"]);
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        repo.commit("tests/changed.rs", "#[test] fn changed() {}\n");
    }
    let first = repo.commit("guide.md", "Synthetic guide\n");
    let head = if deleted_test {
        repo.commit("tests/deleted.rs", "#[test] fn old() {}\n")
    } else {
        repo.commit("guide.md", "Synthetic guide, longer\n")
    };
    let chain: Vec<_> = steps
        .iter()
        .map(|s| {
            (
                *s,
                if *s == "test-first" {
                    first.as_str()
                } else {
                    head.as_str()
                },
            )
        })
        .collect();
    sign_chain(&repo, &chain, &base);
    verify(
        Input {
            base: &base,
            head: &head,
            pr: 7,
            mode: Some(Mode::Enforce),
            secret: &Secret::new(String::new()),
        },
        &SafeGit(repo.0.clone()),
        &Host("author@example.org"),
        &NoComments,
    )
}

#[test]
fn test_first_with_no_changed_test_is_still_a_finding_without_behavior_change() {
    let r = report(false);
    assert!(
        r.text.contains("No changed frozen test at test-first"),
        "{}",
        r.text
    );
}

#[test]
fn deleted_then_readded_test_at_test_first_has_no_finding() {
    let r = report(true);
    assert!(
        !r.text.contains("Changed frozen file `tests/deleted.rs`"),
        "{}",
        r.text
    );
}
