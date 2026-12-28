//! Contract §10, "Exempt paths": a pull request whose every changed path matches
//! `gate.exemptPaths` of the trusted base passes without a run. Every other case keeps the
//! normal rules.
// This file needs no run, so it uses no statement helper of the shared support.
#[allow(dead_code)]
use crate::support;
use adlc_evidence::*;
use adlc_gate::bots::PullRequest;
use adlc_gate::*;
use support::{Host, repo::Repo};

const PASSED: &str = "Every changed path matches gate.exemptPaths of the trusted base";
const NOT_APPLIED: &str = "The exempt path rule (gate.exemptPaths) did not apply";

/// A host that reports no pull request facts; the rule never reads them.
struct NoHost;
thread_local! {
    /// The body of the last status comment that the gate created.
    static POSTED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}
impl Comments for NoHost {
    fn author(&self) -> Result<Option<String>, Error> {
        Ok(Some("synthetic-gate".into()))
    }
    fn list(&self, _: u64) -> Result<Vec<Comment>, Error> {
        Ok(vec![])
    }
    fn create(&self, _: u64, body: &str) -> Result<(), Error> {
        POSTED.with(|posted| *posted.borrow_mut() = body.into());
        Ok(())
    }
    fn edit(&self, _: u64, _: &str) -> Result<(), Error> {
        Ok(())
    }
    fn pull_request(&self, _: u64) -> Result<PullRequest, Error> {
        Err(Error {
            message: "Synthetic host without pull request facts.".into(),
            next: "Synthetic.".into(),
        })
    }
}

/// Verifies a pull request with `changes` on a base with `config`.
fn verify_change(config: &str, changes: &[(&str, &str)]) -> Report {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc/specs")).unwrap();
    std::fs::create_dir_all(repo.0.join("docs")).unwrap();
    std::fs::create_dir_all(repo.0.join("src")).unwrap();
    repo.commit(".adlc/config.json", config);
    repo.commit("src/lib.rs", "pub fn one() -> u8 { 1 }\n");
    let base = repo.commit("docs/guide.md", "# Guide\n");
    let mut head = base.clone();
    for (path, text) in changes {
        head = repo.commit(path, text);
    }
    verify(
        Input {
            base: &base,
            head: &head,
            pr: 7,
            mode: Some(Mode::Enforce),
            redactor: &Secret::new(String::new()),
        },
        &SafeGit(repo.0.clone()),
        &Host("author@example.org"),
        &NoHost,
    )
}

const LISTED: &str = r#"{"gate":{"mode":"enforce","exemptPaths":["docs/**"]}}"#;
const DOCS: (&str, &str) = ("docs/guide.md", "# Guide\n\nMore words.\n");

#[test]
fn a_pull_request_of_only_exempt_paths_passes_without_a_run_contract() {
    let report = verify_change(LISTED, &[DOCS]);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(report.text.contains(PASSED), "{}", report.text);
    // The comment is a Markdown pass with one line of reason and no step table.
    let posted = POSTED.with(|posted| posted.borrow().clone());
    assert!(
        posted.starts_with("<!-- adlc-next:verify -->\n### 🧭 ADLC PR gate\n\n✅ **Passed**\n\n"),
        "{posted}"
    );
    assert!(!posted.contains("| Check |"), "{posted}");
    assert!(posted.contains("gate.exemptPaths"), "{posted}");
}

#[test]
fn a_living_spec_is_an_exempt_path_contract() {
    // A living spec under `.adlc/specs/` is documentation, so it does not void the list.
    let report = verify_change(
        r#"{"gate":{"mode":"enforce","exemptPaths":["docs/**",".adlc/specs/**"]}}"#,
        &[DOCS, (".adlc/specs/auth.md", "# Auth\n")],
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(report.text.contains(PASSED), "{}", report.text);
}

#[test]
fn other_pull_requests_keep_the_normal_rules_contract() {
    // (name, base config, changes, the rule names why it did not apply)
    type Row<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)], bool);
    let rows: [Row; 6] = [
        ("no list", r#"{"gate":{"mode":"enforce"}}"#, &[DOCS], false),
        (
            "a path outside the globs",
            LISTED,
            &[DOCS, ("src/lib.rs", "pub fn one() -> u8 { 2 }\n")],
            false,
        ),
        (
            "a trust root",
            r#"{"gate":{"exemptPaths":["docs/**"]},"signals":{"trust-root-change":{"paths":["docs/guide.md"]}}}"#,
            &[DOCS],
            true,
        ),
        (
            "adlc-next data",
            r#"{"gate":{"exemptPaths":["**"]}}"#,
            &[(".adlc/notes.md", "Synthetic\n")],
            true,
        ),
        (
            "a trust root under the living specs",
            r#"{"gate":{"exemptPaths":["**"]}}"#,
            &[(".adlc/specs/AGENTS.md", "Synthetic\n")],
            true,
        ),
        (
            "a list in the pull request's config",
            r#"{"gate":{"mode":"enforce"}}"#,
            &[(".adlc/config.json", LISTED), DOCS],
            false,
        ),
    ];
    for (name, config, changes, noted) in rows {
        let report = verify_change(config, changes);
        assert_eq!(report.verdict, Verdict::Fail, "{name}: {}", report.text);
        assert!(!report.text.contains(PASSED), "{name}: {}", report.text);
        assert_eq!(
            report.text.contains(NOT_APPLIED),
            noted,
            "{name}: {}",
            report.text
        );
    }
}

#[test]
fn an_invalid_list_refuses_verification_contract() {
    let report = verify_change(r#"{"gate":{"exemptPaths":["/abs/**"]}}"#, &[DOCS]);
    assert_eq!(report.verdict, Verdict::Refused, "{}", report.text);
}
