//! Stacked pull requests (contract §10, "Stacked pull requests").
use crate::support;
use adlc_conformance::{schema, vectors};
use adlc_evidence::*;
use adlc_gate::stack::{self, Candidate, select};
use adlc_gate::*;
use repo::{Repo, git};
use serde_json::json;
use support::{Host, ID, repo, subject};

const FILE: &str = "gate/stack.jsonl";
const CHILD: &str = ID;
const PARENT: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YA";
const CONFIG: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;
const STEPS: &[&str] = &[
    "test-first",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];

#[test]
fn stack_vectors_pass() {
    let cases = vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/gate/stack.jsonl"),
    )
    .expect("read stack vectors");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let candidates: Vec<_> = case
            .get("tickets")
            .as_array()
            .unwrap()
            .iter()
            .map(|t| Candidate {
                id: t["id"].as_str().unwrap().into(),
                parent: t["parent"].as_str().map(String::from),
                merged: t["merged"].as_bool().unwrap(),
            })
            .collect();
        let expect = case.get("expect");
        let actual = match select(&candidates) {
            Ok(stacked) => json!({"child": stacked.child, "merged": stacked.merged}),
            Err(refusal) => json!({"refusal": refusal.name()}),
        };
        if &actual != expect {
            failures.push(format!("{}: expected {expect}, got {actual}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn stacked_base_vectors_pass() {
    const STACKED: &str = "gate/stacked-base.jsonl";
    let cases = vectors::parse(
        STACKED,
        include_str!("../../../../conformance/vectors/gate/stacked-base.jsonl"),
    )
    .expect("read stacked-base vectors");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        schema::check_vector(STACKED, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let flag = |name: &str| case.get(name).as_bool().unwrap();
        let facts = stack::ParentFacts {
            run: case.get("parent") == "run",
            ticket_on_base: flag("ticketOnBase"),
            tip_on_base: flag("tipOnBase"),
            changes_on_base: flag("changesOnBase"),
            tip_on_head: flag("tipOnHead"),
            conflict: flag("conflict"),
        };
        let actual = json!({
            "gate": stack::gate_outcome(&facts).name(),
            "restack": stack::restack_outcome(&facts).name(),
        });
        let expect = case.get("expect");
        if &actual != expect {
            failures.push(format!("{}: expected {expect}, got {actual}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn stack_schema_rejects_bad_shapes() {
    let base = json!({
        "id": "stack.schema", "section": "10", "issue": 446,
        "tickets": [
            {"id": "T-A", "parent": null, "merged": true},
            {"id": "T-B", "parent": "T-A", "merged": false}
        ],
        "expect": {"child": "T-B", "merged": ["T-A"]}
    });
    schema::check_vector(FILE, &base).unwrap();
    let mut one = base.clone();
    one["tickets"] = json!([{"id": "T-A", "parent": null, "merged": false}]);
    let mut duplicate = base.clone();
    duplicate["tickets"][1]["id"] = json!("T-A");
    let mut no_parent = base.clone();
    no_parent["tickets"][0]
        .as_object_mut()
        .unwrap()
        .remove("parent");
    let mut refusal = base.clone();
    refusal["expect"] = json!({"refusal": "unknown"});
    for value in [one, duplicate, no_parent, refusal] {
        assert!(schema::check_vector(FILE, &value).is_err(), "{value}");
    }
}

fn ticket(id: &str, parent: Option<&str>) -> String {
    json!({"schema":"adlc.ticket/1","id":id,"title":"Synthetic change","request":{"text":"Change behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":parent}}}).to_string()
}

fn ticket_path(id: &str) -> String {
    format!(".adlc/changes/{id}/ticket.json")
}

fn write(repo: &Repo, path: &str, text: &str) {
    let path = repo.0.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

struct Stack {
    repo: Repo,
    base: String,
    head: String,
    /// The parent's last commit on the branch.
    parent_tip: String,
}

/// A parent run, then a child run stacked on it. With `merged`, the base holds one
/// squash commit of the parent, as after a squash-merge and a retarget.
fn stack(child_parent: Option<&str>, merged: bool) -> Stack {
    let repo = Repo::new();
    write(&repo, ".adlc/config.json", CONFIG);
    let fork = repo.commit(".adlc/config.json", CONFIG);
    let parent_ticket = ticket(PARENT, None);
    write(&repo, &ticket_path(PARENT), &parent_ticket);
    repo.commit(&ticket_path(PARENT), &parent_ticket);
    let parent_tip = repo.commit("parent.rs", "fn parent() -> u8 { 1 }\n");
    write(&repo, &ticket_path(CHILD), "");
    repo.commit(&ticket_path(CHILD), &ticket(CHILD, child_parent));
    write(&repo, "tests/behavior.rs", "");
    let first = repo.commit(
        "tests/behavior.rs",
        "#[test] fn behavior() { assert!(false); }\n",
    );
    let head = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
    let base = if merged {
        git(&repo.0, &["checkout", "--quiet", "-b", "squash", &fork]);
        write(&repo, &ticket_path(PARENT), &parent_ticket);
        write(&repo, "parent.rs", "fn parent() -> u8 { 1 }\n");
        git(&repo.0, &["add", "--", &ticket_path(PARENT), "parent.rs"]);
        git(
            &repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Parent (squash)",
            ],
        );
        let base = git(&repo.0, &["rev-parse", "HEAD"]);
        git(&repo.0, &["checkout", "--quiet", "main"]);
        base
    } else {
        fork.clone()
    };
    chain(&repo, &fork, &first, &head);
    Stack {
        repo,
        base,
        head,
        parent_tip,
    }
}

/// The child's chain. Its subjects use the fork point, which is the child run's base.
fn chain(repo: &Repo, fork: &str, first: &str, head: &str) {
    let mut resigner = support::Resigner::new(&repo.0);
    for step in STEPS {
        let at = if *step == "test-first" { first } else { head };
        let st = Statement {
            _type: STATEMENT_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: subject(&repo.0, at, Some(fork)).unwrap(),
            }],
            predicate_type: PREDICATE_TYPE.into(),
            predicate: Predicate {
                eval: false,
                ticket: CHILD.into(),
                step: (*step).into(),
                result: StepResult::Pass,
                signals: vec!["behavior-change".into()],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: Tool {
                    version: "0.0.0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-11-12T00:00:00Z".into(),
            },
        };
        let commit = append(&repo.0, CHILD, st, &Signer::Unsigned).unwrap();
        // Synthetic signature: the fake host, not a local signing tool, checks it.
        resigner.sign(&commit, &format!("refs/adlc/cert/{CHILD}"));
    }
}

struct NoComments;
impl Comments for NoComments {
    fn author(&self) -> Result<Option<String>, Error> {
        Ok(Some("gate-bot".into()))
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

fn report(s: &Stack, mode: Mode) -> Report {
    verify(
        Input {
            base: &s.base,
            head: &s.head,
            pr: 7,
            mode: Some(mode),
            redactor: &Secret::new(String::new()),
        },
        &SafeGit(s.repo.0.clone()),
        &Host("author@example.org"),
        &NoComments,
    )
}

const REBASE: &str = "Rebase this branch onto the base without the parent's commits, for example `git rebase --onto main <parent branch>`, then retry verify.";

#[test]
fn squash_merged_parent_judges_the_child_only() {
    let s = stack(Some(PARENT), true);
    let r = report(&s, Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains(&format!(
            "Stacked pull request: judged run `{CHILD}` only. Its merged parent runs: `{PARENT}`.\n"
        )),
        "{}",
        r.text
    );
}

#[test]
fn a_single_ticket_gets_no_stack_line() {
    let s = stack(Some(PARENT), true);
    // With the parent's tip as the base, only the child's ticket changes.
    let r = verify(
        Input {
            base: &s.parent_tip,
            head: &s.head,
            pr: 7,
            mode: Some(Mode::Warn),
            redactor: &Secret::new(String::new()),
        },
        &SafeGit(s.repo.0.clone()),
        &Host("author@example.org"),
        &NoComments,
    );
    assert!(!r.text.contains("Stacked pull request"), "{}", r.text);
    assert!(!r.text.contains("ticket.json"), "{}", r.text);
}

#[test]
fn missing_parent_link_fails_closed() {
    let s = stack(None, true);
    for (mode, verdict) in [(Mode::Warn, Verdict::Warn), (Mode::Enforce, Verdict::Fail)] {
        let r = report(&s, mode);
        assert_eq!(r.verdict, verdict, "{}", r.text);
        assert!(
            r.text.contains(&format!(
                "Run `{CHILD}` has no links.stack.parent, but the branch also changes the merged tickets of `{PARENT}`."
            )),
            "{}",
            r.text
        );
        assert!(r.text.contains(REBASE), "{}", r.text);
        assert!(!r.text.contains("Stacked pull request:"), "{}", r.text);
    }
}

#[test]
fn wrong_parent_link_fails_closed() {
    let s = stack(Some("T-01M9ZK3V7Q4X8N2B6D0R5WJ1YB"), true);
    let r = report(&s, Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains(&format!(
            "The links.stack.parent of run `{CHILD}` (`T-01M9ZK3V7Q4X8N2B6D0R5WJ1YB`) does not match the merged tickets on the branch (`{PARENT}`)."
        )),
        "{}",
        r.text
    );
    assert!(r.text.contains(REBASE), "{}", r.text);
}

/// A child of a parent run that main squash-merged, while the child branch still carries
/// the parent's commits. With `main_change`, a later commit on main edits or reverts the
/// parent's change. With `Some("merged")`, main adds an unrelated commit and the child
/// merges main after its certificate. The child's statements certify parent_tip..head.
fn squash_merged_child(main_change: Option<&str>) -> Stack {
    let repo = Repo::new();
    write(&repo, ".adlc/config.json", CONFIG);
    let fork = repo.commit(".adlc/config.json", CONFIG);
    let parent_ticket = ticket(PARENT, None);
    write(&repo, &ticket_path(PARENT), &parent_ticket);
    repo.commit(&ticket_path(PARENT), &parent_ticket);
    let parent_tip = repo.commit("parent.rs", "fn parent() -> u8 { 1 }\n");
    let child_ticket = json!({"schema":"adlc.ticket/1","id":CHILD,"title":"Synthetic change","request":{"text":"Change behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":PARENT,"branch":"parent","base":parent_tip}}}).to_string();
    write(&repo, &ticket_path(CHILD), &child_ticket);
    repo.commit(&ticket_path(CHILD), &child_ticket);
    write(&repo, "tests/behavior.rs", "");
    let first = repo.commit(
        "tests/behavior.rs",
        "#[test] fn behavior() { assert!(false); }\n",
    );
    let head = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
    git(&repo.0, &["checkout", "--quiet", "-b", "squash", &fork]);
    write(&repo, &ticket_path(PARENT), &parent_ticket);
    write(&repo, "parent.rs", "fn parent() -> u8 { 1 }\n");
    git(&repo.0, &["add", "--", &ticket_path(PARENT), "parent.rs"]);
    git(
        &repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Parent (squash)",
        ],
    );
    match main_change {
        Some("modified") => {
            write(&repo, "parent.rs", "fn parent() -> u8 { 2 }\n");
            git(&repo.0, &["add", "--", "parent.rs"]);
            git(
                &repo.0,
                &[
                    "commit",
                    "--quiet",
                    "--no-gpg-sign",
                    "-m",
                    "Main edits parent",
                ],
            );
        }
        Some("reverted") => {
            git(&repo.0, &["rm", "--quiet", "--", "parent.rs"]);
            git(
                &repo.0,
                &[
                    "commit",
                    "--quiet",
                    "--no-gpg-sign",
                    "-m",
                    "Main reverts parent",
                ],
            );
        }
        Some("merged") => {
            write(&repo, "main.rs", "fn main_change() -> u8 { 7 }\n");
            git(&repo.0, &["add", "--", "main.rs"]);
            git(
                &repo.0,
                &["commit", "--quiet", "--no-gpg-sign", "-m", "Main change"],
            );
        }
        _ => {}
    }
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    git(&repo.0, &["checkout", "--quiet", "main"]);
    chain(&repo, &parent_tip, &first, &head);
    let head = if main_change == Some("merged") {
        git(
            &repo.0,
            &["merge", "--quiet", "--no-ff", "--no-edit", "squash"],
        );
        git(&repo.0, &["rev-parse", "HEAD"])
    } else {
        head
    };
    Stack {
        repo,
        base,
        head,
        parent_tip,
    }
}

#[test]
fn merged_parent_commits_stay_out_of_the_judged_range() {
    let s = squash_merged_child(None);
    let r = report(&s, Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!r.text.contains("restack"), "{}", r.text);
    assert!(
        r.text.contains(&format!(
            "Stacked pull request: judged run `{CHILD}` only. Its merged parent runs: `{PARENT}`.\n"
        )),
        "{}",
        r.text
    );
}

/// A child of a parent run that main merged with a merge commit. Main later adds a commit,
/// and the child merges main into its branch. The gate judges only the child's own commits,
/// not main's earlier commit.
#[test]
fn merged_parent_after_later_base_merge_judges_child_only() {
    let repo = Repo::new();
    write(&repo, ".adlc/config.json", CONFIG);
    repo.commit(".adlc/config.json", CONFIG);
    let parent_ticket = ticket(PARENT, None);
    git(&repo.0, &["checkout", "--quiet", "-b", "parent"]);
    write(&repo, &ticket_path(PARENT), &parent_ticket);
    repo.commit(&ticket_path(PARENT), &parent_ticket);
    let parent_tip = repo.commit("parent.rs", "fn parent() -> u8 { 1 }\n");
    git(&repo.0, &["checkout", "--quiet", "main"]);
    git(
        &repo.0,
        &["merge", "--quiet", "--no-ff", "--no-edit", "parent"],
    );
    write(&repo, "main.rs", "fn main_change() -> u8 { 7 }\n");
    git(&repo.0, &["add", "--", "main.rs"]);
    git(
        &repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "-m", "Main change"],
    );
    let base = git(&repo.0, &["rev-parse", "HEAD"]);
    git(
        &repo.0,
        &["checkout", "--quiet", "-b", "child", &parent_tip],
    );
    let child_ticket = json!({"schema":"adlc.ticket/1","id":CHILD,"title":"Synthetic change","request":{"text":"Change behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":PARENT,"branch":"parent","base":parent_tip}}}).to_string();
    write(&repo, &ticket_path(CHILD), &child_ticket);
    repo.commit(&ticket_path(CHILD), &child_ticket);
    write(&repo, "tests/behavior.rs", "");
    let first = repo.commit(
        "tests/behavior.rs",
        "#[test] fn behavior() { assert!(false); }\n",
    );
    let _ = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
    git(
        &repo.0,
        &["merge", "--quiet", "--no-ff", "--no-edit", "main"],
    );
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    chain(&repo, &base, &first, &head);
    let s = Stack {
        repo,
        base,
        head,
        parent_tip,
    };
    let r = report(&s, Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!r.text.contains("restack"), "{}", r.text);
}

#[test]
fn squash_merged_parent_with_later_main_merge_judges_child_only() {
    let s = squash_merged_child(Some("merged"));
    let r = report(&s, Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!r.text.contains("restack"), "{}", r.text);
}

#[test]
fn main_change_after_squash_merge_asks_for_restack() {
    for change in ["modified", "reverted"] {
        let s = squash_merged_child(Some(change));
        let r = report(&s, Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{change}: {}", r.text);
        assert!(
            r.text.contains(
                "The pull request still carries the commits of its parent branch `parent`; merge the parent pull request first, then run adlc-next restack on this branch."
            ),
            "{change}: {}",
            r.text
        );
    }
}

#[test]
fn unmerged_parent_fails_closed() {
    let s = stack(Some(PARENT), false);
    let r = report(&s, Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains(&format!(
            "These changed tickets are not on the base: `{PARENT}`, `{CHILD}`."
        )) || r.text.contains(&format!(
            "These changed tickets are not on the base: `{CHILD}`, `{PARENT}`."
        )),
        "{}",
        r.text
    );
    assert!(
        r.text
            .contains("For a stacked branch, merge the parent pull request first."),
        "{}",
        r.text
    );
    assert!(r.text.contains(REBASE), "{}", r.text);
}
