//! Statements from a newer adlc-next: `gate.newerWriter` and the "Not checked" row.
use crate::support;
use adlc_evidence::*;
use adlc_gate::*;
use repo::{Repo, git, git_bytes};
use serde_json::json;
use std::cell::RefCell;
use std::path::Path;
use support::{Host, ID, repo, subject};

const STEPS: &[&str] = &[
    "test-first",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];

#[derive(Default)]
struct FakeComments {
    entries: RefCell<Vec<Comment>>,
}

impl Comments for FakeComments {
    fn author(&self) -> Result<Option<String>, Error> {
        Ok(Some("gate-bot".into()))
    }
    fn list(&self, _: u64) -> Result<Vec<Comment>, Error> {
        Ok(self
            .entries
            .borrow()
            .iter()
            .map(|comment| Comment {
                id: comment.id,
                author: comment.author.clone(),
                bot: comment.bot,
                body: comment.body.clone(),
            })
            .collect())
    }
    fn create(&self, _: u64, body: &str) -> Result<(), Error> {
        self.entries.borrow_mut().push(Comment {
            id: 42,
            author: "gate-bot".into(),
            bot: true,
            body: body.into(),
        });
        Ok(())
    }
    fn edit(&self, id: u64, body: &str) -> Result<(), Error> {
        if let Some(comment) = self
            .entries
            .borrow_mut()
            .iter_mut()
            .find(|comment| comment.id == id)
        {
            comment.body = body.into();
        }
        Ok(())
    }
    fn created(&self, _: u64) -> Result<String, Error> {
        Ok("2026-11-01T00:00:00Z".into())
    }
    fn release_tag_commit(&self, _: &str) -> Result<Option<String>, Error> {
        Ok(None)
    }
}

struct Fixture {
    repo: Repo,
    base: String,
    first: String,
    head: String,
    comments: FakeComments,
}

impl Fixture {
    fn new(config: &str, policy: Option<&str>) -> Self {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(ID)).unwrap(); // adlc-lint-ignore run-data-reference -- The test builds a synthetic run folder for its fixture.
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        if let Some(policy) = policy {
            repo.commit(".adlc/policy.json", policy);
        }
        let base = repo.commit(".adlc/config.json", config);
        let ticket = json!({"schema":"adlc.ticket/1","id":ID,"title":"Synthetic change","request":{"text":"Change behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}}});
        repo.commit(
            // adlc-lint-ignore run-data-reference -- The test commits a synthetic run ticket to its fixture.
            &format!(".adlc/changes/{ID}/ticket.json"),
            &ticket.to_string(),
        );
        let first = repo.commit(
            "tests/behavior.rs",
            "#[test] fn behavior() { assert!(false); }\n",
        );
        let head = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
        Self {
            repo,
            base,
            first,
            head,
            comments: FakeComments::default(),
        }
    }

    fn chain(&self) -> Vec<(String, Vec<u8>)> {
        self.chain_with(None)
    }

    /// Builds the chain, and after `extra`'s step inserts a newer `future-step` statement.
    fn chain_with(&self, extra: Option<(&str, &str)>) -> Vec<(String, Vec<u8>)> {
        let mut resigner = support::Resigner::new(&self.repo.0);
        let mut append_step = |step: &str, version: &str, head: &str| {
            let st = Statement {
                _type: STATEMENT_TYPE.into(),
                subject: vec![Subject {
                    name: "change".into(),
                    digest: subject(&self.repo.0, head, Some(&self.base)).unwrap(),
                }],
                predicate_type: PREDICATE_TYPE.into(),
                predicate: Predicate {
                    eval: false,
                    ticket: ID.into(),
                    step: step.into(),
                    result: StepResult::Pass,
                    signals: vec!["behavior-change".into()],
                    reviewers: vec![],
                    missing_capabilities: vec![],
                    evidence: vec![],
                    tool: Tool {
                        version: version.into(),
                        policy: None,
                        build: None,
                    },
                    previous: None,
                    time: "2026-11-12T00:00:00Z".into(),
                },
            };
            let commit = append(&self.repo.0, ID, st, &Signer::Unsigned).unwrap();
            resigner.sign(&commit, &format!("refs/adlc/cert/{ID}"));
        };
        for step in STEPS {
            let head = if *step == "test-first" {
                &self.first
            } else {
                &self.head
            };
            append_step(step, "0.0.0", head);
            if let Some((after, version)) = extra
                && after == *step
            {
                append_step("future-step", version, head);
            }
        }
        read_chain(&self.repo.0, ID).unwrap()
    }

    fn report(&self, mode: Mode) -> Report {
        let input = Input {
            base: &self.base,
            head: &self.head,
            pr: 7,
            mode: Some(mode),
            redactor: &Secret::new(String::new()),
        };
        verify(
            input,
            &SafeGit(self.repo.0.clone()),
            &Host("author@example.org"),
            &self.comments,
        )
    }

    fn comment(&self) -> String {
        self.comments
            .entries
            .borrow()
            .last()
            .map(|comment| comment.body.clone())
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy)]
enum Edit {
    PredicateField,
    ToolField,
    Result,
    Step,
    Fail,
}

/// Edits a canonical statement while keeping its known fields in canonical order.
fn edited_bytes(bytes: &[u8], edit: Edit, version: &str, previous: Option<&str>) -> Vec<u8> {
    let value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    let old_version = value["predicate"]["tool"]["version"].as_str().unwrap();
    let mut text = String::from_utf8(bytes.to_vec()).unwrap();
    text.pop();
    if let Some(previous) = previous {
        let marker = "\"previous\":";
        let start = text.find(marker).unwrap() + marker.len();
        let end = text[start..].find(",\"time\":").unwrap() + start;
        text.replace_range(start..end, &serde_json::to_string(previous).unwrap());
    }
    text = text.replacen(
        &format!("\"version\":\"{old_version}\""),
        &format!("\"version\":\"{version}\""),
        1,
    );
    match edit {
        Edit::PredicateField => {
            text = text.replacen("\"predicate\":{", "\"predicate\":{\"futureField\":true,", 1);
        }
        Edit::ToolField => {
            text = text.replacen("\"tool\":{", "\"tool\":{\"futureField\":true,", 1);
        }
        Edit::Result => {
            let old = value["predicate"]["result"].as_str().unwrap();
            text = text.replacen(
                &format!("\"result\":\"{old}\""),
                "\"result\":\"future-result\"",
                1,
            );
        }
        Edit::Fail => {
            let old = value["predicate"]["result"].as_str().unwrap();
            text = text.replacen(&format!("\"result\":\"{old}\""), "\"result\":\"fail\"", 1);
        }
        Edit::Step => {
            let old = value["predicate"]["step"].as_str().unwrap();
            text = text.replacen(
                &format!("\"step\":\"{old}\""),
                "\"step\":\"future-step\"",
                1,
            );
        }
    }
    let mut bytes = text.into_bytes();
    bytes.push(b'\n');
    bytes
}

fn rewrite(repo: &Path, entries: &[(String, Vec<u8>)], changes: &[(usize, Edit, &str)]) {
    rewrite_with(repo, entries, changes, true);
}

fn rewrite_with(
    repo: &Path,
    entries: &[(String, Vec<u8>)],
    changes: &[(usize, Edit, &str)],
    sign: bool,
) {
    let Some(start) = changes.iter().map(|(index, _, _)| *index).min() else {
        return;
    };
    let mut new_bytes: Vec<Vec<u8>> = entries.iter().map(|(_, bytes)| bytes.clone()).collect();
    for i in start..entries.len() {
        if let Some((_, edit, version)) = changes.iter().find(|(index, _, _)| *index == i) {
            let previous = (i > start).then(|| sha256(&new_bytes[i - 1]));
            new_bytes[i] = edited_bytes(&entries[i].1, *edit, version, previous.as_deref());
        } else {
            let mut st: Statement = serde_json::from_slice(&entries[i].1).unwrap();
            st.predicate.previous = Some(sha256(&new_bytes[i - 1]));
            let mut bytes = serde_json::to_vec(&st).unwrap();
            bytes.push(b'\n');
            new_bytes[i] = bytes;
        }
    }
    let mut parent = if start == 0 {
        None
    } else {
        Some(entries[start - 1].0.clone())
    };
    let mut resigner = sign.then(|| support::Resigner::new(repo));
    for bytes in &new_bytes[start..] {
        let blob =
            String::from_utf8(git_bytes(repo, &["hash-object", "-w", "--stdin"], bytes)).unwrap();
        let tree = String::from_utf8(git_bytes(
            repo,
            &["mktree"],
            format!("100644 blob {}\tstatement.json\n", blob.trim()).as_bytes(),
        ))
        .unwrap();
        let tree = tree.trim().to_string();
        let mut args = vec![
            "commit-tree",
            "--no-gpg-sign",
            tree.as_str(),
            "-m",
            "Record statement",
        ];
        if let Some(parent) = &parent {
            args.extend(["-p", parent.as_str()]);
        }
        let commit = git(repo, &args);
        parent = Some(match resigner.as_mut() {
            Some(resigner) => resigner.sign_commit(&commit, &format!("refs/adlc/cert/{ID}")),
            None => commit,
        });
    }
    git(
        repo,
        &[
            "update-ref",
            &format!("refs/adlc/cert/{ID}"),
            parent.as_deref().unwrap(),
        ],
    );
}

fn config(gate: &serde_json::Value, policy: bool) -> String {
    let mut value = json!({"signing":{"mode":"git","emailDomain":"example.org"}});
    if !gate.is_null() {
        value["gate"] = gate.clone();
    }
    if policy {
        value["policy"] = json!(".adlc/policy.json");
    }
    value.to_string()
}

const GATE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[test]
fn newer_writer_follows_the_setting_contract() {
    struct Row {
        name: &'static str,
        gate: serde_json::Value,
        policy: Option<&'static str>,
        mode: Mode,
        changes: Vec<(usize, Edit, &'static str)>,
        verdict: Verdict,
        has: &'static [&'static str],
        lacks: &'static [&'static str],
    }
    let newest = || vec![(5, Edit::PredicateField, "999.0.0")];
    let rows = vec![
        Row {
            name: "unset setting reads as warn",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: newest(),
            verdict: Verdict::Warn,
            has: &[
                "Newer writer",
                "999.0.0",
                GATE_VERSION,
                "Update the gate pin",
                "publish a release that reads the data",
            ],
            lacks: &["not-canonical"],
        },
        Row {
            name: "warn setting warns in enforce mode",
            gate: json!({"newerWriter":"warn"}),
            policy: None,
            mode: Mode::Enforce,
            changes: newest(),
            verdict: Verdict::Warn,
            has: &["Newer writer", "999.0.0", GATE_VERSION],
            lacks: &[],
        },
        Row {
            name: "fail setting fails in enforce mode",
            gate: json!({"newerWriter":"fail"}),
            policy: None,
            mode: Mode::Enforce,
            changes: newest(),
            verdict: Verdict::Fail,
            has: &["Newer writer", "999.0.0", GATE_VERSION],
            lacks: &[],
        },
        Row {
            name: "fail setting warns in warn mode",
            gate: json!({"newerWriter":"fail"}),
            policy: None,
            mode: Mode::Warn,
            changes: newest(),
            verdict: Verdict::Warn,
            has: &["Newer writer", "999.0.0", GATE_VERSION],
            lacks: &[],
        },
        Row {
            name: "policy lock fail wins over warn",
            gate: json!({"newerWriter":"warn"}),
            policy: Some(r#"{"lock":{"gate.newerWriter":"fail"}}"#),
            mode: Mode::Enforce,
            changes: newest(),
            verdict: Verdict::Fail,
            has: &["Newer writer"],
            lacks: &[],
        },
        Row {
            name: "policy lock warn wins over fail",
            gate: json!({"newerWriter":"fail"}),
            policy: Some(r#"{"lock":{"gate.newerWriter":"warn"}}"#),
            mode: Mode::Enforce,
            changes: newest(),
            verdict: Verdict::Warn,
            has: &["Newer writer"],
            lacks: &[],
        },
        Row {
            name: "unknown tool field from newer writer warns",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: vec![(5, Edit::ToolField, "999.0.0")],
            verdict: Verdict::Warn,
            has: &["Newer writer", "999.0.0"],
            lacks: &[],
        },
        Row {
            name: "unknown result from newer writer warns",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: vec![(5, Edit::Result, "999.0.0")],
            verdict: Verdict::Warn,
            has: &["Newer writer", "999.0.0"],
            lacks: &[],
        },
        Row {
            name: "unknown step from newer writer warns",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: vec![(5, Edit::Step, "999.0.0")],
            verdict: Verdict::Warn,
            has: &["Newer writer", "999.0.0"],
            lacks: &[],
        },
        Row {
            name: "same version unknown field fails as today",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: vec![(5, Edit::PredicateField, GATE_VERSION)],
            verdict: Verdict::Fail,
            has: &["not-canonical"],
            lacks: &["Newer writer", "Update the gate pin"],
        },
        Row {
            name: "older version unknown field fails as today",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: vec![(5, Edit::PredicateField, "0.0.0")],
            verdict: Verdict::Fail,
            has: &["not-canonical"],
            lacks: &["Newer writer"],
        },
        Row {
            name: "same version unknown step fails as today",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: vec![(5, Edit::Step, GATE_VERSION)],
            verdict: Verdict::Fail,
            has: &["Unknown statement step"],
            lacks: &["Newer writer"],
        },
        Row {
            name: "known data passes",
            gate: json!({}),
            policy: None,
            mode: Mode::Enforce,
            changes: vec![],
            verdict: Verdict::Pass,
            has: &[],
            lacks: &["Newer writer", "not-canonical"],
        },
    ];
    for row in rows {
        let has_policy = row.policy.is_some();
        let f = Fixture::new(&config(&row.gate, has_policy), row.policy);
        let entries = f.chain();
        if !row.changes.is_empty() {
            rewrite(&f.repo.0, &entries, &row.changes);
        }
        let report = f.report(row.mode);
        assert_eq!(report.verdict, row.verdict, "{}: {}", row.name, report.text);
        for text in row.has {
            assert!(
                report.text.contains(text),
                "{}: missing {text:?}: {}",
                row.name,
                report.text
            );
        }
        for text in row.lacks {
            assert!(
                !report.text.contains(text),
                "{}: unexpected {text:?}: {}",
                row.name,
                report.text
            );
        }
    }
    // A newer-writer record from an unsigned commit fails the signature check.
    let f = Fixture::new(&config(&json!({}), false), None);
    let entries = f.chain();
    rewrite_with(
        &f.repo.0,
        &entries,
        &[(5, Edit::PredicateField, "999.0.0")],
        false,
    );
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains("Signatures:"), "{}", report.text);
    // A newer-writer record does not hide a failed step in the readable chain.
    let f = Fixture::new(&config(&json!({}), false), None);
    let entries = f.chain();
    rewrite(
        &f.repo.0,
        &entries,
        &[
            (2, Edit::Fail, GATE_VERSION),
            (5, Edit::PredicateField, "999.0.0"),
        ],
    );
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains("Missing passing"), "{}", report.text);
    assert!(report.text.contains("Newer writer"), "{}", report.text);
}

#[test]
fn newer_writer_is_never_certified_contract() {
    struct Row {
        name: &'static str,
        gate: serde_json::Value,
        changes: Vec<(usize, Edit, &'static str)>,
        extra: Option<(&'static str, &'static str)>,
        verdict: Verdict,
        rows: &'static [(&'static str, &'static str)],
        checked: &'static [&'static str],
    }
    let rows = vec![
        Row {
            name: "warn default",
            gate: json!({}),
            changes: vec![(5, Edit::PredicateField, "999.0.0")],
            extra: None,
            verdict: Verdict::Warn,
            rows: &[("certificate", "⚠️")],
            checked: &[],
        },
        Row {
            name: "warn explicit",
            gate: json!({"newerWriter":"warn"}),
            changes: vec![(5, Edit::PredicateField, "999.0.0")],
            extra: None,
            verdict: Verdict::Warn,
            rows: &[("certificate", "⚠️")],
            checked: &[],
        },
        Row {
            name: "fail",
            gate: json!({"newerWriter":"fail"}),
            changes: vec![(5, Edit::PredicateField, "999.0.0")],
            extra: None,
            verdict: Verdict::Fail,
            rows: &[("certificate", "❌")],
            checked: &[],
        },
        Row {
            name: "unknown closing step leaves the certificate not checked",
            gate: json!({}),
            changes: vec![(5, Edit::Step, "999.0.0")],
            extra: None,
            verdict: Verdict::Warn,
            rows: &[("future-step", "⚠️"), ("certificate", "⚠️")],
            checked: &[],
        },
        Row {
            name: "unknown closing step marks the skipped certificate failed",
            gate: json!({"newerWriter":"fail"}),
            changes: vec![(5, Edit::Step, "999.0.0")],
            extra: None,
            verdict: Verdict::Fail,
            rows: &[("future-step", "❌"), ("certificate", "❌")],
            checked: &[],
        },
        Row {
            name: "unknown step in the middle keeps a readable certificate checked",
            gate: json!({}),
            changes: vec![],
            extra: Some(("review", "999.0.0")),
            verdict: Verdict::Warn,
            rows: &[("future-step", "⚠️")],
            checked: &["certificate"],
        },
        Row {
            name: "two newer steps each get a row",
            gate: json!({}),
            changes: vec![
                (4, Edit::PredicateField, "999.0.0"),
                (5, Edit::ToolField, "888.0.0"),
            ],
            extra: None,
            verdict: Verdict::Warn,
            rows: &[("review", "⚠️"), ("certificate", "⚠️")],
            checked: &[],
        },
    ];
    for row in rows {
        let f = Fixture::new(&config(&row.gate, false), None);
        let entries = match row.extra {
            Some(extra) => f.chain_with(Some(extra)),
            None => f.chain(),
        };
        rewrite(&f.repo.0, &entries, &row.changes);
        let report = f.report(Mode::Enforce);
        let comment = f.comment();
        assert_eq!(report.verdict, row.verdict, "{}: {}", row.name, report.text);
        for (step, mark) in row.rows {
            let expected = format!("| `{step}` | {mark} | Not checked |");
            assert!(
                comment.contains(&expected),
                "{}: missing {expected:?}: {comment}",
                row.name
            );
            let passed = format!("| `{step}` | ✅ |");
            assert!(
                !comment.contains(&passed),
                "{}: a newer-writer step passed: {comment}",
                row.name
            );
        }
        for step in row.checked {
            let expected = format!("| `{step}` | ✅ | Valid on `{}` |", &f.head[..7]);
            assert!(
                comment.contains(&expected),
                "{}: missing {expected:?}: {comment}",
                row.name
            );
        }
    }
}
