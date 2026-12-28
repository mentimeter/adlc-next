//! Contract §10, "Bot accounts": a dependency-only pull request by a listed host account
//! passes without a run. Every other case keeps the normal rules.
// This file needs no run, so it uses no statement helper of the shared support.
#[allow(dead_code)]
use crate::support;
use adlc_evidence::*;
use adlc_gate::bots::{Account, HostCommit, PullRequest};
use adlc_gate::*;
use support::{Host, repo::Repo};

const BOT: &str = "deps-updater[bot]";
const PASSED: &str = "Dependency update by the bot account `deps-updater[bot]` (gate.botAccounts)";
const NOT_APPLIED: &str = "The bot account rule (gate.botAccounts) did not apply";

/// The host's view of the pull request. `None` is a host that cannot report it.
struct FakeHost(Option<PullRequest>);
thread_local! {
    /// The body of the last status comment that the gate created.
    static POSTED: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}
impl Comments for FakeHost {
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
        self.0.clone().ok_or_else(|| Error {
            message: "Synthetic host without pull request facts.".into(),
            next: "Synthetic.".into(),
        })
    }
}

fn account(login: &str, bot: bool) -> Account {
    Account {
        login: login.into(),
        bot,
    }
}
fn by_bot(sha: &str) -> HostCommit {
    HostCommit {
        sha: sha.into(),
        author: Some(account(BOT, true)),
        committer: Some(account("web-flow", false)),
        verified: true,
    }
}

struct Case {
    repo: Repo,
    base: String,
    commits: Vec<String>,
}
impl Case {
    /// A base with `config`, then one commit for each `(path, text)` change.
    fn new(config: &str, changes: &[(&str, &str)]) -> Self {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        std::fs::create_dir_all(repo.0.join("src")).unwrap();
        repo.commit(".adlc/config.json", config);
        repo.commit("src/lib.rs", "pub fn one() -> u8 { 1 }\n");
        let base = repo.commit(
            "Cargo.lock",
            "version = 3\n[[package]]\nname = \"left\"\nversion = \"1.0.0\"\n",
        );
        let commits = changes
            .iter()
            .map(|(path, text)| repo.commit(path, text))
            .collect();
        Self {
            repo,
            base,
            commits,
        }
    }
    fn head(&self) -> &str {
        self.commits.last().unwrap()
    }
    /// The host facts of a pull request that `BOT` opened and wrote.
    fn pull(&self) -> PullRequest {
        PullRequest {
            author: account(BOT, true),
            head: self.head().into(),
            commits: self.commits.iter().map(|sha| by_bot(sha)).collect(),
        }
    }
    fn verify(&self, host: Option<PullRequest>) -> Report {
        verify(
            Input {
                base: &self.base,
                head: self.head(),
                pr: 7,
                mode: Some(Mode::Enforce),
                redactor: &Secret::new(String::new()),
            },
            &SafeGit(self.repo.0.clone()),
            &Host("author@example.org"),
            &FakeHost(host),
        )
    }
}

const LISTED: &str = r#"{"gate":{"mode":"enforce","botAccounts":["deps-updater[bot]"]}}"#;
const BUMP: (&str, &str) = (
    "Cargo.lock",
    "version = 3\n[[package]]\nname = \"left\"\nversion = \"1.0.1\"\n",
);

#[test]
fn a_listed_bot_passes_a_dependency_only_pull_request_without_a_run_contract() {
    let case = Case::new(LISTED, &[BUMP]);
    let report = case.verify(Some(case.pull()));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(report.text.contains(PASSED), "{}", report.text);
    assert!(
        report
            .text
            .contains("the diff raises only `dependency-change`, so the gate required no run"),
        "{}",
        report.text
    );
    // The comment is a Markdown pass with one line of reason and no step table.
    let posted = POSTED.with(|posted| posted.borrow().clone());
    assert!(
        posted.starts_with("<!-- adlc-next:verify -->\n### 🧭 ADLC PR gate\n\n✅ **Passed**\n\n"),
        "{posted}"
    );
    assert!(!posted.contains("| Check |"), "{posted}");
    assert!(posted.contains("gate.botAccounts"), "{posted}");
}

#[test]
fn a_listed_login_matches_without_regard_to_letter_case_contract() {
    let case = Case::new(r#"{"gate":{"botAccounts":["Deps-Updater[bot]"]}}"#, &[BUMP]);
    let report = case.verify(Some(case.pull()));
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

#[test]
fn host_facts_that_do_not_prove_the_listed_bot_keep_the_normal_rules_contract() {
    type Edit = fn(&Case, &mut PullRequest);
    let rows: [(&str, Edit, &str); 6] = [
        (
            "unlisted author",
            |_, pull| {
                pull.author = account("someone-else", false);
                for commit in &mut pull.commits {
                    commit.author = Some(account("someone-else", false));
                }
            },
            "the author `someone-else` is not in gate.botAccounts",
        ),
        (
            "unlisted bot type",
            |_, pull| pull.author = account("other-updater[bot]", true),
            "not in gate.botAccounts",
        ),
        (
            "committed by a person",
            |_, pull| pull.commits[0].committer = Some(account("a-person", false)),
            "is not committed by",
        ),
        (
            "unverified commit",
            |_, pull| pull.commits[0].verified = false,
            "the host did not verify commit",
        ),
        (
            "other host commits",
            |_, pull| pull.commits.push(by_bot(&"a".repeat(40))),
            "the host lists other commits",
        ),
        (
            "another head",
            |case, pull| pull.head = case.base.clone(),
            "the host reports another head commit",
        ),
    ];
    for (name, edit, reason) in rows {
        let case = Case::new(LISTED, &[BUMP]);
        let mut pull = case.pull();
        edit(&case, &mut pull);
        let report = case.verify(Some(pull));
        assert_eq!(report.verdict, Verdict::Fail, "{name}: {}", report.text);
        assert!(!report.text.contains(PASSED), "{name}: {}", report.text);
        assert!(report.text.contains(reason), "{name}: {}", report.text);
    }
}

#[test]
fn a_bot_diff_with_another_signal_keeps_the_normal_rules_contract() {
    let case = Case::new(
        LISTED,
        &[BUMP, ("src/lib.rs", "pub fn one() -> u8 { 2 }\n")],
    );
    let report = case.verify(Some(case.pull()));
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(!report.text.contains(PASSED), "{}", report.text);
}

#[test]
fn a_bot_diff_on_a_trust_root_path_keeps_the_normal_rules_contract() {
    let case = Case::new(
        r#"{"gate":{"botAccounts":["deps-updater[bot]"]},"signals":{"trust-root-change":{"paths":["Cargo.lock"]}}}"#,
        &[BUMP],
    );
    let report = case.verify(Some(case.pull()));
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(!report.text.contains(PASSED), "{}", report.text);
    assert!(
        report.text.contains(NOT_APPLIED) && report.text.contains("`trust-root-change`"),
        "{}",
        report.text
    );
}

#[test]
fn a_human_commit_in_a_bot_pull_request_keeps_the_normal_rules_contract() {
    let case = Case::new(
        LISTED,
        &[
            BUMP,
            (
                "Cargo.lock",
                "version = 3\n[[package]]\nname = \"left\"\nversion = \"1.0.2\"\n",
            ),
        ],
    );
    let mut pull = case.pull();
    pull.commits[1].author = Some(account("a-person", false));
    let report = case.verify(Some(pull));
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains(NOT_APPLIED), "{}", report.text);
    assert!(
        report.text.contains("is not authored by"),
        "{}",
        report.text
    );
}

#[test]
fn a_host_without_pull_request_facts_keeps_the_normal_rules_contract() {
    let case = Case::new(LISTED, &[BUMP]);
    let report = case.verify(None);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains(NOT_APPLIED), "{}", report.text);
}

#[test]
fn a_list_in_the_pull_request_config_is_not_read_contract() {
    let case = Case::new(
        r#"{"gate":{"mode":"enforce"}}"#,
        &[(".adlc/config.json", LISTED), BUMP],
    );
    let report = case.verify(Some(case.pull()));
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(!report.text.contains(PASSED), "{}", report.text);
}

#[test]
fn no_list_keeps_the_normal_rules_contract() {
    let case = Case::new(r#"{"gate":{"mode":"enforce"}}"#, &[BUMP]);
    let report = case.verify(Some(case.pull()));
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(!report.text.contains("gate.botAccounts"), "{}", report.text);
}

#[test]
fn an_invalid_list_refuses_verification_contract() {
    let case = Case::new(r#"{"gate":{"botAccounts":["not a login"]}}"#, &[BUMP]);
    let report = case.verify(Some(case.pull()));
    assert_eq!(report.verdict, Verdict::Refused, "{}", report.text);
    assert!(
        report
            .text
            .contains("Set gate.botAccounts to a list of host logins"),
        "{}",
        report.text
    );
}
