// adlc-lint-ignore-file run-data-reference -- The tests name synthetic run folder paths in their fixtures.
use crate::support;
use adlc_conformance::{schema, vectors};
use adlc_evidence::*;
use adlc_gate::*;
use repo::{Repo, git, git_bytes};
use serde_json::json;
use std::cell::RefCell;
use support::{Host, ID, repo, subject, template};

use adlc_evidence_fixtures::run_data as run_data_vectors;

#[path = "gate_practices.rs"]
mod gate_practices;

#[test]
fn run_data_verbatim_patch_id_vectors() {
    run_data_vectors::check("--verbatim");
}

#[test]
fn run_data_after_build_passes_verify() {
    let mut f = Fixture::standard();
    let built = f.head.clone();
    f.head = f
        .repo
        .commit(&format!(".adlc/changes/{ID}/review-verdicts.json"), "{}\n");
    f.chain_steps(STEPS, true, |_, st| {
        if ["build", "static-checks", "mutation"].contains(&st.predicate.step.as_str()) {
            st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
        }
    });
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

#[test]
fn run_data_only_change_fails_verify() {
    let mut f = Fixture::standard();
    f.base = f.head.clone();
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["title"] = json!("Updated synthetic change");
    f.head = f.repo.commit(&path, &ticket.to_string());
    assert_eq!(
        subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().patch_id,
        None
    );
    f.chain(None, None, true);
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report
            .text
            .contains("Missing or different patch id for `build`"),
        "{}",
        report.text
    );
}

#[test]
fn run_data_after_rebase_matches_verbatim_subject() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    f.rebase();
    f.head = f.repo.commit(
        &format!(".adlc/changes/{ID}/review-r2-security.json"),
        "Reviewed.\n",
    );
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

#[test]
fn run_data_amended_into_head_matches_verbatim_subject() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    let recorded = f.head.clone();
    let path = format!(".adlc/changes/{ID}/review-verdicts.json");
    std::fs::write(f.repo.0.join(&path), "{}\n").unwrap();
    git(&f.repo.0, &["add", "--", &path]);
    git(
        &f.repo.0,
        &["commit", "--quiet", "--no-gpg-sign", "--amend", "--no-edit"],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    assert_eq!(
        git(&f.repo.0, &["rev-parse", &format!("{recorded}^{{commit}}")]),
        recorded
    );
    assert_ne!(recorded, f.head);
    assert_eq!(
        git(&f.repo.0, &["merge-base", &recorded, &f.head]),
        git(&f.repo.0, &["rev-parse", &format!("{recorded}^")])
    );
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

#[test]
fn code_named_like_run_data_after_build_fails_verify() {
    let standard = Fixture::standard();
    for suffix in ["code.rs", "spec.md/code.rs"] {
        let mut f = standard.copy();
        let built = f.head.clone();
        let path = format!(".adlc/changes/{ID}/{suffix}");
        std::fs::create_dir_all(f.repo.0.join(&path).parent().unwrap()).unwrap();
        f.head = f.repo.commit(&path, "fn hidden() {}\n");
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "build" {
                st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
            }
        });
        let report = f.report(Mode::Enforce);
        assert_eq!(report.verdict, Verdict::Fail, "{suffix}: {}", report.text);
        assert!(
            report.text.contains("patch id for `build`"),
            "{}",
            report.text
        );
    }
}

#[test]
fn run_folders_certify_readable_and_legacy_forms_and_refuse_conflicts() {
    let code = adlc_evidence::run_folder::code(ID).unwrap();
    let other_id = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1Y0";
    let config = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;
    let ticket_for = |id: &str| {
        json!({"schema":"adlc.ticket/1","id":id,"title":"Synthetic change","request":{"text":"Change behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}}}).to_string()
    };

    // Valid folder forms all certify cleanly.
    for (label, folder) in [
        ("linear", format!("ABC-12-{code}")),
        ("github", format!("242-{code}")),
        ("fallback", format!("t-{code}")),
        ("legacy", ID.to_string()),
    ] {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(&folder)).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        let base = repo.commit(".adlc/config.json", config);
        repo.commit(
            &format!(".adlc/changes/{folder}/ticket.json"),
            &ticket_for(ID),
        );
        let first = repo.commit(
            "tests/behavior.rs",
            "#[test] fn behavior() { assert!(false); }\n",
        );
        let head = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
        let mut f = Fixture {
            repo,
            base,
            head,
            first,
            comments: FakeComments::default(),
        };
        let built = f.head.clone();
        // Committing run data in the run's own readable folder keeps the patch id.
        f.head = f
            .repo
            .commit(&format!(".adlc/changes/{folder}/spec.md"), "# Spec\n");
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "build" {
                st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
            }
        });
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Pass, "{label}: {}", r.text);
    }

    // Readable folder holding a ticket with another id refuses.
    {
        let folder = format!("ABC-12-{code}");
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(&folder)).unwrap();
        let base = repo.commit(".adlc/config.json", config);
        let head = repo.commit(
            &format!(".adlc/changes/{folder}/ticket.json"),
            &ticket_for(other_id),
        );
        let f = Fixture {
            repo,
            base,
            head: head.clone(),
            first: head,
            comments: FakeComments::default(),
        };
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
        assert!(r.text.contains("does not hold its run"), "{}", r.text);
    }

    // Two changed folders for the same run refuse.
    {
        let folder = format!("ABC-12-{code}");
        let mut f = Fixture::standard();
        std::fs::create_dir_all(f.repo.0.join(".adlc/changes").join(&folder)).unwrap();
        f.head = f.repo.commit(
            &format!(".adlc/changes/{folder}/ticket.json"),
            &ticket_for(ID),
        );
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
        assert!(r.text.contains("Two folders hold run"), "{}", r.text);
    }

    // One unchanged folder on base + one added folder on head for the same run refuse.
    {
        let folder = format!("ABC-12-{code}");
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(ID)).unwrap();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(&folder)).unwrap();
        repo.commit(".adlc/config.json", config);
        let base = repo.commit(&format!(".adlc/changes/{ID}/ticket.json"), &ticket_for(ID));
        let head = repo.commit(
            &format!(".adlc/changes/{folder}/ticket.json"),
            &ticket_for(ID),
        );
        let f = Fixture {
            repo,
            base,
            head: head.clone(),
            first: head,
            comments: FakeComments::default(),
        };
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
        assert!(r.text.contains("Two folders hold run"), "{}", r.text);
    }

    // A sibling folder with the same 6-char code is NOT exempt from the patch id.
    {
        let own = format!("ABC-12-{code}");
        let sibling = format!("XYZ-9-{code}");
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(&own)).unwrap();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(&sibling)).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        let base = repo.commit(".adlc/config.json", config);
        repo.commit(&format!(".adlc/changes/{own}/ticket.json"), &ticket_for(ID));
        let first = repo.commit(
            "tests/behavior.rs",
            "#[test] fn behavior() { assert!(false); }\n",
        );
        let built = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
        let head = repo.commit(&format!(".adlc/changes/{sibling}/spec.md"), "other\n");
        let f = Fixture {
            repo,
            base,
            head,
            first,
            comments: FakeComments::default(),
        };
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "build" {
                st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
            }
        });
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
        assert!(r.text.contains("patch id for `build`"), "{}", r.text);
    }
}

#[cfg(unix)]
#[test]
fn symlink_named_like_run_data_after_build_fails_verify() {
    let mut f = Fixture::standard();
    let built = f.head.clone();
    let path = format!(".adlc/changes/{ID}/questions.json");
    std::os::unix::fs::symlink("../../../src.rs", f.repo.0.join(&path)).unwrap();
    git(&f.repo.0, &["add", "--", &path]);
    f.commit_index();
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "build" {
            st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
        }
    });
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("patch id for `build`"),
        "{}",
        report.text
    );
}

#[test]
fn unlisted_run_data_after_build_fails_verify() {
    let standard = Fixture::standard();
    for name in [
        "package.json",
        "project.json",
        "AGENTS.override.md",
        "CLAUDE.local.md",
        "Spec.md",
        "Ticket.json",
    ] {
        let mut f = standard.copy();
        let built = f.head.clone();
        let mut tree = run_data_vectors::Tree::head(&f.repo);
        tree.entry(
            &f.repo,
            format!(".adlc/changes/{ID}/{name}").as_bytes(),
            "100644",
            b"{}\n",
        );
        f.head = tree.commit(&f.repo);
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "build" {
                st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
            }
        });
        let report = f.report(Mode::Enforce);
        assert_eq!(report.verdict, Verdict::Fail, "{name}: {}", report.text);
        assert!(
            report.text.contains("patch id for `build`"),
            "{}",
            report.text
        );
    }
}

#[test]
fn symlink_into_run_data_disables_exclusions_after_build() {
    let mut f = Fixture::standard();
    let mut tree = run_data_vectors::Tree::head(&f.repo);
    tree.entry(&f.repo, b"src/data", "120000", b"../.adlc");
    f.head = tree.commit(&f.repo);
    let built = f.head.clone();
    tree.entry(
        &f.repo,
        format!(".adlc/changes/{ID}/review-verdicts.json").as_bytes(),
        "100644",
        b"{}\n",
    );
    f.head = tree.commit(&f.repo);
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "build" {
            st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
        }
    });
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("patch id for `build`"),
        "{}",
        report.text
    );
}

#[test]
fn head_gitlink_keeps_run_data_after_build_and_fails_verify() {
    let mut f = Fixture::standard();
    let mut tree = run_data_vectors::Tree::head(&f.repo);
    tree.entry(&f.repo, b"vendor/dependency", "160000", b"");
    let built = tree.commit(&f.repo);
    tree.entry(
        &f.repo,
        format!(".adlc/changes/{ID}/review-verdicts.json").as_bytes(),
        "100644",
        b"{}\n",
    );
    f.head = tree.commit(&f.repo);
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "build" {
            st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
        }
    });
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("patch id for `build`"),
        "{}",
        report.text
    );
}

pub(crate) const STEPS: &[&str] = &[
    "test-first",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];
#[derive(Default)]
pub(crate) struct FakeComments {
    entries: RefCell<Vec<Comment>>,
    calls: RefCell<Vec<String>>,
    edited: RefCell<Vec<u64>>,
    hidden_author: bool,
    fail_edit: bool,
    edit_failures: Vec<(u64, u16)>,
    failure: Option<String>,
    reads: RefCell<usize>,
    /// The gate's clock. `None` reads the real clock.
    now: Option<String>,
    /// The CI checks the host reports. `None`: the host cannot report them.
    ci_checks: Option<Vec<CiCheck>>,
    /// The release tag lookup the host reports. `None`: the host cannot look it up.
    pub(crate) release_lookup: Option<Result<Option<String>, String>>,
    /// The login that the host reports as the verified committer of each statement.
    pub(crate) verified_committer: Option<String>,
}
/// The creation time of the fixture's pull request, before every fixture statement.
const OPENED: &str = "2026-11-01T00:00:00Z";

/// What the fixture host reports as the creation time of the pull request.
#[derive(Clone)]
enum Created {
    At(String),
    /// The host does not report it.
    Hidden,
}

/// The host times of the current test, when it sets them.
#[derive(Default)]
struct HostTimes {
    /// `None` reads as [`OPENED`].
    created: Option<Created>,
    /// The gate's clock. `None` leaves the fixture's own clock.
    now: Option<String>,
}

thread_local! {
    static HOST_TIMES: RefCell<HostTimes> = RefCell::new(HostTimes::default());
}

/// Runs `run` with the fixture host's creation time of the pull request and the gate's
/// clock set for this test thread.
fn with_host_times<T>(created: Option<Created>, now: Option<&str>, run: impl FnOnce() -> T) -> T {
    HOST_TIMES.set(HostTimes {
        created,
        now: now.map(str::to_owned),
    });
    let result = run();
    HOST_TIMES.set(HostTimes::default());
    result
}
impl Comments for FakeComments {
    fn ci_checks(&self, _: &str) -> Result<Vec<CiCheck>, Error> {
        self.ci_checks.clone().ok_or_else(|| Error {
            message: "The host did not report CI checks.".into(),
            next: "Rerun the job.".into(),
        })
    }
    fn release_tag_commit(&self, _: &str) -> Result<Option<String>, Error> {
        match &self.release_lookup {
            Some(Ok(commit)) => Ok(commit.clone()),
            Some(Err(message)) => Err(Error {
                message: message.clone(),
                next: "Check the release lookup and retry.".into(),
            }),
            None => Err(Error {
                message: "The host did not look up the adlc-next release.".into(),
                next: "Run the gate with a host that can read the adlc-next releases, then rerun the job.".into(),
            }),
        }
    }
    fn verified_committer(&self, _: &str) -> Result<String, Error> {
        self.verified_committer.clone().ok_or_else(|| Error {
            message: "The host did not report the verified committer of a statement commit.".into(),
            next: "Run the gate with a host that reports GitHub commit verification, then rerun the job.".into(),
        })
    }
    fn created(&self, _: u64) -> Result<String, Error> {
        match HOST_TIMES.with_borrow(|times| times.created.clone()) {
            Some(Created::Hidden) => Err(Error {
                message: "The host did not report when the pull request was opened.".into(),
                next: "Rerun the job.".into(),
            }),
            Some(Created::At(time)) => Ok(time),
            None => Ok(OPENED.into()),
        }
    }
    fn author(&self) -> Result<Option<String>, Error> {
        *self.reads.borrow_mut() += 1;
        Ok((!self.hidden_author).then(|| "gate-bot".into()))
    }
    fn list(&self, _: u64) -> Result<Vec<Comment>, Error> {
        *self.reads.borrow_mut() += 1;
        Ok(self
            .entries
            .borrow()
            .iter()
            .map(|c| Comment {
                id: c.id,
                author: c.author.clone(),
                bot: c.bot,
                body: c.body.clone(),
            })
            .collect())
    }
    fn create(&self, _: u64, body: &str) -> Result<(), Error> {
        self.calls.borrow_mut().push("POST".into());
        self.check_failure()?;
        self.entries.borrow_mut().push(Comment {
            id: 42,
            author: if self.hidden_author {
                "synthetic-ci[bot]"
            } else {
                "gate-bot"
            }
            .into(),
            bot: true,
            body: body.into(),
        });
        Ok(())
    }
    fn edit(&self, id: u64, body: &str) -> Result<(), Error> {
        self.calls.borrow_mut().push("PATCH".into());
        self.edited.borrow_mut().push(id);
        let status = if self.fail_edit {
            Some(403)
        } else {
            self.edit_failures
                .iter()
                .find_map(|(comment, status)| (*comment == id).then_some(*status))
        };
        if let Some(status) = status {
            return Err(Error {
                message: format!("GitHub returned HTTP {status}; check access and retry."),
                next: "Create a new comment.".into(),
            });
        }
        self.check_failure()?;
        self.entries
            .borrow_mut()
            .iter_mut()
            .find(|c| c.id == id)
            .unwrap()
            .body = body.into();
        Ok(())
    }
}
impl FakeComments {
    pub(crate) fn body(&self) -> String {
        self.entries
            .borrow()
            .first()
            .map(|comment| comment.body.clone())
            .unwrap_or_default()
    }

    fn check_failure(&self) -> Result<(), Error> {
        match &self.failure {
            Some(message) => Err(Error {
                message: message.clone(),
                next: "Retry the comment request.".into(),
            }),
            None => Ok(()),
        }
    }
}
/// A digest of `text` for a template name.
fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

pub(crate) struct Fixture {
    pub(crate) repo: Repo,
    pub(crate) base: String,
    pub(crate) head: String,
    pub(crate) first: String,
    pub(crate) comments: FakeComments,
}
impl Fixture {
    /// A fixture with `config` at the base. A test binary builds the repository once for each
    /// config and copies it for each test, with no git start.
    pub(crate) fn new(config: &str) -> Self {
        let template = Self::template(config);
        let [base, first, head] = template
            .note
            .split(' ')
            .map(String::from)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        // `Repo` removes its folder in Drop, so the template folder gets no `Repo` of its own.
        let repo = std::mem::ManuallyDrop::new(Repo(template.path)).copy();
        Self {
            repo,
            base,
            head,
            first,
            comments: FakeComments::default(),
        }
    }
    /// The template of [`Self::new`] for `config`. Its note holds the base, first and head ids.
    fn template(config: &str) -> template::Template {
        template::prepared(
            &format!("gate-fixture-{:016x}", text_hash(config)),
            |tree| {
                let built = Self::build(config);
                template::copy(&built.repo.0, tree);
                [built.base, built.first, built.head].join(" ")
            },
        )
    }
    fn build(config: &str) -> Self {
        Self::build_with(config, &[])
    }
    /// Like [`Self::build`], with `files` committed on the base before its config.
    fn build_with(config: &str, files: &[(&str, &str)]) -> Self {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc/changes").join(ID)).unwrap();
        std::fs::create_dir_all(repo.0.join("tests")).unwrap();
        for (path, text) in files {
            if let Some(parent) = std::path::Path::new(path).parent() {
                std::fs::create_dir_all(repo.0.join(parent)).unwrap();
            }
            repo.commit(path, text);
        }
        let base = repo.commit(".adlc/config.json", config);
        let ticket = json!({"schema":"adlc.ticket/1","id":ID,"title":"Synthetic change","request":{"text":"Change behavior","source":{"kind":"test","ref":null}},"scope":[],"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic behavior"}],"steps":STEPS,"size":"full","decisions":[],"tests":{"required":true,"skipReason":null},"links":{"issue":null,"stack":{"parent":null}}});
        repo.commit(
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
            head,
            first,
            comments: FakeComments::default(),
        }
    }
    pub(crate) fn standard() -> Self {
        Self::new(STANDARD)
    }
    /// A fixture in a copy of this fixture's repository. A test that checks many cases
    /// builds the setup commits once and copies them for each case, with no git start.
    fn copy(&self) -> Self {
        Self {
            repo: self.repo.copy(),
            base: self.base.clone(),
            head: self.head.clone(),
            first: self.first.clone(),
            comments: FakeComments::default(),
        }
    }
    fn rebase(&mut self) {
        let old_base = self.base.clone();
        git(
            &self.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &old_base],
        );
        self.base = self
            .repo
            .commit("upstream.md", "# Independent base change\n");
        git(&self.repo.0, &["checkout", "--quiet", "main"]);
        git(
            &self.repo.0,
            &["rebase", "--quiet", "--onto", &self.base, &old_base],
        );
        self.head = git(&self.repo.0, &["rev-parse", "HEAD"]);
    }
    fn prune_old_objects(&self) {
        git(&self.repo.0, &["reflog", "expire", "--expire=now", "--all"]);
        git(&self.repo.0, &["prune", "--expire=now"]);
        assert!(
            !repo::output(&self.repo.0, &["cat-file", "-e", &self.first], &[])
                .status
                .success()
        );
    }
    fn rewrite_first(&mut self) {
        self.rewrite_first_with("#[test] fn rewritten_behavior() { assert!(false); }\n");
    }
    fn rewrite_first_with(&mut self, content: &str) {
        let old_head = self.head.clone();
        git(
            &self.repo.0,
            &[
                "checkout",
                "--quiet",
                "--detach",
                &format!("{}^", self.first),
            ],
        );
        std::fs::create_dir_all(self.repo.0.join("tests")).unwrap();
        self.repo.commit("tests/behavior.rs", content);
        git(&self.repo.0, &["cherry-pick", &old_head]);
        git(&self.repo.0, &["checkout", "--quiet", "-B", "main"]);
        self.head = git(&self.repo.0, &["rev-parse", "HEAD"]);
    }
    fn commit_index(&mut self) {
        git(
            &self.repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic mode change",
            ],
        );
        self.head = git(&self.repo.0, &["rev-parse", "HEAD"]);
    }
    pub(crate) fn chain(&self, omit: Option<&str>, wrong: Option<&str>, signed: bool) {
        let steps: Vec<_> = STEPS.iter().copied().filter(|s| Some(*s) != omit).collect();
        self.chain_steps(&steps, signed, |_, st| {
            if st.predicate.step == "review" && wrong == Some("subject") {
                let tree = git(
                    &self.repo.0,
                    &["rev-parse", &format!("{}^{{tree}}", self.base)],
                );
                let unrelated = git(
                    &self.repo.0,
                    &["commit-tree", &tree, "-m", "Synthetic unrelated root"],
                );
                st.subject[0].digest = subject(&self.repo.0, &unrelated, None).unwrap();
            }
            if st.predicate.step == "certificate" && wrong == Some("patch") {
                st.subject[0].digest.patch_id =
                    subject(&self.repo.0, &self.first, Some(&self.base))
                        .unwrap()
                        .patch_id;
            }
        });
    }
    pub(crate) fn chain_steps(
        &self,
        steps: &[&str],
        signed: bool,
        edit: impl Fn(usize, &mut Statement),
    ) {
        reuse_object_reads(|| self.chain_steps_scoped(steps, signed, false, edit));
    }
    fn chain_steps_scoped(
        &self,
        steps: &[&str],
        signed: bool,
        express: bool,
        edit: impl Fn(usize, &mut Statement),
    ) {
        self.chain_steps_by(
            steps,
            signed,
            if express { "express" } else { "person" },
            edit,
        );
    }
    /// Appends `steps`; `approver` is the actor of the plan approval: `person`,
    /// `express`, `policy` (approver `rules`) or `model` (actor `policy`, approver `model`).
    fn chain_steps_by(
        &self,
        steps: &[&str],
        signed: bool,
        approver: &str,
        edit: impl Fn(usize, &mut Statement),
    ) {
        self.chain_steps_with(steps, signed, approver, &Signer::Unsigned, edit);
    }
    /// Like [`Self::chain_steps_by`]. `signer` signs every statement.
    fn chain_steps_with(
        &self,
        steps: &[&str],
        signed: bool,
        approver: &str,
        signer: &Signer,
        edit: impl Fn(usize, &mut Statement),
    ) {
        // Appending statements changes the certificate ref, not these commit objects.
        let mut digests = std::collections::BTreeMap::new();
        let mut resigner = signed.then(|| support::Resigner::new(&self.repo.0));
        for (index, step) in steps.iter().enumerate() {
            let head = if *step == "test-first" {
                &self.first
            } else {
                &self.head
            };
            let digest = digests
                .entry(head)
                .or_insert_with(|| subject(&self.repo.0, head, Some(&self.base)).unwrap())
                .clone();
            let mut st = Statement {
                _type: STATEMENT_TYPE.into(),
                subject: vec![Subject {
                    name: "change".into(),
                    digest,
                }],
                predicate_type: PREDICATE_TYPE.into(),
                predicate: Predicate {
                    eval: false,
                    ticket: ID.into(),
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
            edit(index, &mut st);
            let commit = if *step == "plan-approval" && approver == "express" {
                append_express(&self.repo.0, ID, st, signer)
            } else if *step == "plan-approval" && approver == "policy" {
                append_policy(&self.repo.0, ID, st, signer, Approver::Rules)
            } else if *step == "plan-approval" && approver == "model" {
                append_policy(&self.repo.0, ID, st, signer, Approver::Model)
            } else if *step == "plan-approval" && approver == "leader" {
                append_leader(&self.repo.0, ID, st, signer)
            } else if *step == "plan-approval" && approver == "prompt" {
                append_person_from(&self.repo.0, ID, st, signer, ApprovalSource::Prompt)
            } else if *step == "plan-approval" && matches!(approver, "remote" | "remote-all") {
                append_person_from(&self.repo.0, ID, st, signer, ApprovalSource::Remote)
            } else if *step == "plan-approval" {
                append_person(&self.repo.0, ID, st, signer)
            } else if *step == WAIVER_STEP && approver == "policy-waiver" {
                // The human gate policy's waiver, after the model approver.
                append_policy(&self.repo.0, ID, st, signer, Approver::Model)
            } else if *step == WAIVER_STEP {
                append_waiver(&self.repo.0, ID, st, signer)
            } else if *step == FEEDBACK_ROUND_STEP {
                // `remote-reopen` writes each feedback round from a remote decision, and
                // `remote-all` writes the plan approval and each round from one.
                let source = if matches!(approver, "remote-reopen" | "remote-all") {
                    ApprovalSource::Remote
                } else {
                    ApprovalSource::Terminal
                };
                append_feedback_round(&self.repo.0, ID, st, signer, source)
            } else {
                append(&self.repo.0, ID, st, signer)
            }
            .unwrap();
            if let Some(resigner) = resigner.as_mut() {
                // Synthetic signature: the fake host, not a local signing tool, checks it.
                resigner.sign(&commit, &format!("refs/adlc/cert/{ID}"));
            }
        }
    }
    fn run(&self, mode: Mode, host: &dyn HostVerifier, redactor: &Secret) -> Report {
        let input = Input {
            base: &self.base,
            head: &self.head,
            pr: 7,
            mode: Some(mode),
            redactor,
        };
        let git = SafeGit(self.repo.0.clone());
        let now = HOST_TIMES
            .with_borrow(|times| times.now.clone())
            .or_else(|| self.comments.now.clone());
        match &now {
            Some(now) => adlc_gate::verify_at(input, &git, host, &self.comments, false, now),
            None => verify(input, &git, host, &self.comments),
        }
    }
    pub(crate) fn report(&self, mode: Mode) -> Report {
        self.run(
            mode,
            &Host("author@example.org"),
            &Secret::new(String::new()),
        )
    }
    pub(crate) fn report_builders(&self, mode: Mode, builders: Option<&str>) -> Report {
        let input = Input {
            base: &self.base,
            head: &self.head,
            pr: 7,
            mode: Some(mode),
            redactor: &Secret::new(String::new()),
        };
        let git = SafeGit(self.repo.0.clone());
        verify_with_eval_builders(
            input,
            &git,
            &Host("author@example.org"),
            &self.comments,
            false,
            builders,
        )
    }
}
#[test]
fn next_action_unknown_ticket_step() {
    let mut f = Fixture::standard();
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!("unknown-step"));
    f.head = f.repo.commit(&path, &ticket.to_string());
    f.chain(None, None, true);
    assert_ticket_finding(
        &f,
        "Unknown ticket step; use only supported workflow steps and regenerate the ticket.",
        "Use supported workflow steps, regenerate the ticket, then retry verify.",
    );
}

#[test]
fn next_action_symlinked_data_file() {
    let mut f = Fixture::standard();
    let mut tree = run_data_vectors::Tree::head(&f.repo);
    tree.entry(
        &f.repo,
        format!(".adlc/changes/{ID}/ticket.json").as_bytes(),
        "120000",
        b"other-ticket.json",
    );
    f.head = tree.commit(&f.repo);
    assert_ticket_finding(
        &f,
        "Expected a regular data file; remove the symlink or submodule.",
        "Replace the symlink or submodule with a regular data file, commit it, then retry verify.",
    );
}

#[test]
fn next_action_invalid_statement_blob() {
    let f = Fixture::standard();
    let blob = String::from_utf8(git_bytes(
        &f.repo.0,
        &["hash-object", "-w", "--stdin"],
        b"not JSON\n",
    ))
    .unwrap();
    let tree = String::from_utf8(git_bytes(
        &f.repo.0,
        &["mktree"],
        format!("100644 blob {}\tstatement.json\n", blob.trim()).as_bytes(),
    ))
    .unwrap();
    let commit = git(
        &f.repo.0,
        &[
            "commit-tree",
            tree.trim(),
            "-m",
            "Synthetic invalid statement",
        ],
    );
    git(
        &f.repo.0,
        &["update-ref", &format!("refs/adlc/cert/{ID}"), &commit],
    );
    assert_ticket_finding(
        &f,
        "statement is not valid JSON.",
        "Restore the original certificate ref, then check the chain again.",
    );
}

#[test]
fn next_action_missing_spec() {
    let f = Fixture::standard();
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, true, |_, _| {});
    assert_ticket_finding(
        &f,
        "Restore spec.md before checking plan approval.",
        "Restore spec.md on the pull request branch, commit it, then retry verify.",
    );
}

#[test]
fn next_action_invalid_spec() {
    let mut f = Fixture::standard();
    f.head = f
        .repo
        .commit(&format!(".adlc/changes/{ID}/spec.md"), "Invalid spec\n");
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, true, |_, _| {});
    assert_ticket_finding(
        &f,
        "Fix the required headings in spec.md before checking plan approval.",
        "Fix spec.md on the pull request branch, commit it, then retry verify.",
    );
}

#[test]
fn next_action_missing_local_certificate() {
    let f = Fixture::standard();
    assert_ticket_finding(
        &f,
        "Missing certificate ref; publish refs/adlc/cert for this ticket and check the remote and job token.",
        "Publish the ticket's certificate ref and check the remote and job token, then retry verify.",
    );
}

#[test]
fn next_action_unknown_statement() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "unknown-step");
    f.chain_steps(&steps, true, |_, _| {});
    assert_ticket_finding(
        &f,
        "Unknown statement step; use only contract 9.2 statement kinds and regenerate the certificate.",
        "Use supported statement kinds and regenerate the certificate, then retry verify.",
    );
}

#[test]
fn next_action_non_utf8_spec() {
    let mut f = Fixture::standard();
    let path = format!(".adlc/changes/{ID}/spec.md");
    std::fs::write(f.repo.0.join(&path), [0xff]).unwrap();
    git(&f.repo.0, &["add", "--", &path]);
    f.commit_index();
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, true, |_, _| {});
    assert_ticket_finding(
        &f,
        "Fix spec.md: it must be UTF-8.",
        "Save spec.md as UTF-8 on the pull request branch, commit it, then retry verify.",
    );
}

#[test]
fn next_action_policy_unchanged() {
    let f = Fixture::new("not json");
    let report = f.report(Mode::Enforce);
    assert_eq!(report.verdict, Verdict::Refused);
    assert!(
        report
            .text
            .contains("Cannot parse trusted base config or policy; fix its JSON."),
        "{}",
        report.text
    );
    assert!(report.text.contains("Fetch the base, head and certificate objects, fix the trusted base settings, then retry verify."), "{}", report.text);
}

fn assert_ticket_finding(f: &Fixture, message: &str, next: &str) {
    for (mode, verdict) in [(Mode::Warn, Verdict::Warn), (Mode::Enforce, Verdict::Fail)] {
        let report = f.report(mode);
        assert_eq!(report.verdict, verdict, "{}", report.text);
        assert!(report.text.contains(message), "{}", report.text);
        assert!(report.text.contains(next), "{}", report.text);
        assert!(
            !report.text.contains("fix the trusted base settings"),
            "{}",
            report.text
        );
    }
}

#[test]
fn missing_ticket_finding_names_its_next_action() {
    let mut f = Fixture::standard();
    f.base = f.head.clone();
    f.head = f.repo.commit("src.rs", "fn changed() {}\n");
    assert_ticket_finding(
        &f,
        "Expected one changed ticket.json; run adlc-next on this branch and commit its ticket.",
        "Make the change through an adlc-next run on this branch and commit its ticket, or ignore this finding in warn mode.",
    );
}

#[test]
fn several_tickets_finding_names_its_next_action() {
    let mut f = Fixture::standard();
    std::fs::create_dir_all(f.repo.0.join(".adlc/changes/other")).unwrap();
    f.head = f.repo.commit(".adlc/changes/other/ticket.json", "{}\n");
    assert_ticket_finding(
        &f,
        "Expected one changed ticket.json",
        "Keep only one run's ticket.json changed on this branch, then retry verify.",
    );
}

#[test]
fn deleted_ticket_finding_names_its_next_action() {
    let mut f = Fixture::standard();
    f.base = f.head.clone();
    git(
        &f.repo.0,
        &["rm", "--", &format!(".adlc/changes/{ID}/ticket.json")],
    );
    f.commit_index();
    assert_ticket_finding(
        &f,
        "The changed ticket was deleted; restore ticket.json.",
        "Restore the run's ticket.json from its commit, then retry verify.",
    );
}

#[test]
fn invalid_ticket_finding_names_its_next_action() {
    let mut f = Fixture::standard();
    f.head = f
        .repo
        .commit(&format!(".adlc/changes/{ID}/ticket.json"), "{}\n");
    assert_ticket_finding(
        &f,
        "Invalid ticket.json; fix it against adlc.ticket/1.",
        "Fix ticket.json against adlc.ticket/1, commit it, then retry verify.",
    );
}

#[test]
fn complete_chain_passes() {
    let f = Fixture::standard();
    // The chain and the gate write refs and objects into the copy, never into its template.
    let template = Fixture::template(STANDARD).path;
    let before = template::digest(&template);
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(r.text.contains("not-checked"));
    assert_eq!(template::digest(&template), before);
}

const PRODUCER_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PRODUCER_OTHER_SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn producer_fixture(gate: serde_json::Value, policy: Option<&str>) -> Fixture {
    let mut config = json!({
        "signing": {"mode": "git", "emailDomain": "example.org"},
        "gate": gate,
    });
    if policy.is_some() {
        config["policy"] = json!(".adlc/policy.json");
    }
    let mut f = Fixture::new(&config.to_string());
    if let Some(policy) = policy {
        git(
            &f.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
        );
        let base = f.repo.commit(".adlc/policy.json", policy);
        git(&f.repo.0, &["checkout", "--quiet", "main"]);
        git(&f.repo.0, &["rebase", "--quiet", "--onto", &base, &f.base]);
        f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
        f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
        f.base = base;
    }
    f
}

#[test]
fn producer_disclosure_warns_or_fails_from_base_policy() {
    #[derive(Clone, Copy)]
    enum Lookup {
        Same,
        Other,
        None,
        Fail,
    }
    struct Row {
        name: &'static str,
        gate: serde_json::Value,
        policy: Option<&'static str>,
        version: &'static str,
        build: Option<String>,
        lookup: Lookup,
        mode: Mode,
        verdict: Verdict,
        has: &'static [&'static str],
        lacks: &'static [&'static str],
    }
    let gate = |require: Option<bool>, min: Option<&str>| {
        let mut value = serde_json::Map::new();
        if let Some(require) = require {
            value.insert("requireOfficialBuild".into(), json!(require));
        }
        if let Some(min) = min {
            value.insert("minToolVersion".into(), json!(min));
        }
        serde_json::Value::Object(value)
    };
    let official = |version: &str| Some(format!("{version}+commit.{PRODUCER_SHA}"));
    let rows = vec![
        Row {
            name: "absent build warns",
            gate: gate(None, None),
            policy: None,
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &["Producer disclosure", "without tool.build"],
            lacks: &["gate.requireOfficialBuild"],
        },
        Row {
            name: "absent build fails with requireOfficialBuild",
            gate: gate(Some(true), None),
            policy: None,
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Warn,
            verdict: Verdict::Fail,
            has: &[
                "Producer disclosure",
                "gate.requireOfficialBuild",
                "Update adlc-next",
            ],
            lacks: &[],
        },
        Row {
            name: "official build passes",
            gate: gate(Some(true), None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Same,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &[],
            lacks: &["Producer disclosure"],
        },
        Row {
            name: "official build passes by default",
            gate: gate(None, None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Same,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &[],
            lacks: &["Producer disclosure"],
        },
        Row {
            name: "unpublished build warns",
            gate: gate(None, None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &["Producer disclosure", "not an official adlc-next"],
            lacks: &["gate.requireOfficialBuild"],
        },
        Row {
            name: "unpublished build fails with requireOfficialBuild",
            gate: gate(Some(true), None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::None,
            mode: Mode::Warn,
            verdict: Verdict::Fail,
            has: &["Producer disclosure", "gate.requireOfficialBuild"],
            lacks: &[],
        },
        Row {
            name: "tag at another commit warns",
            gate: gate(None, None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Other,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &[
                "Producer disclosure",
                "not the commit of release tag `v1.2.3`",
            ],
            lacks: &[],
        },
        Row {
            name: "tag at another commit fails with requireOfficialBuild",
            gate: gate(Some(true), None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Other,
            mode: Mode::Enforce,
            verdict: Verdict::Fail,
            has: &[
                "Producer disclosure",
                "not the commit of release tag `v1.2.3`",
            ],
            lacks: &[],
        },
        Row {
            name: "lookup failure warns even in enforce mode",
            gate: gate(None, None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Fail,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &[
                "Producer disclosure",
                "cannot check whether build",
                "offline",
            ],
            lacks: &["gate.requireOfficialBuild"],
        },
        Row {
            name: "lookup failure fails with requireOfficialBuild",
            gate: gate(Some(true), None),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Fail,
            mode: Mode::Warn,
            verdict: Verdict::Fail,
            has: &[
                "Producer disclosure",
                "cannot check whether build",
                "gate.requireOfficialBuild",
            ],
            lacks: &[],
        },
        Row {
            name: "below minToolVersion warns",
            gate: gate(None, Some("1.3.0")),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Same,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &[
                "Producer disclosure",
                "below gate.minToolVersion",
                "update adlc-next and add the missing step in a feedback round",
            ],
            lacks: &[],
        },
        Row {
            name: "below minToolVersion fails with requireOfficialBuild",
            gate: gate(Some(true), Some("1.3.0")),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Same,
            mode: Mode::Warn,
            verdict: Verdict::Fail,
            has: &[
                "Producer disclosure",
                "below gate.minToolVersion",
                "update adlc-next and add the missing step in a feedback round",
            ],
            lacks: &[],
        },
        Row {
            name: "at minToolVersion passes",
            gate: gate(None, Some("1.2.3")),
            policy: None,
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Same,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &[],
            lacks: &["Producer disclosure"],
        },
        Row {
            name: "malformed build warns",
            gate: gate(None, None),
            policy: None,
            version: "1.2.3",
            build: Some("1.2.3+commit.abc".into()),
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &[
                "Producer disclosure",
                "not an official adlc-next `1.2.3` release build",
            ],
            lacks: &[],
        },
        Row {
            name: "malformed build fails with requireOfficialBuild",
            gate: gate(Some(true), None),
            policy: None,
            version: "1.2.3",
            build: Some("1.2.3+commit.abc".into()),
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Fail,
            has: &["Producer disclosure", "gate.requireOfficialBuild"],
            lacks: &[],
        },
        Row {
            name: "policy locks requireOfficialBuild on",
            gate: gate(Some(false), None),
            policy: Some(r#"{"lock":{"gate.requireOfficialBuild":true}}"#),
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Warn,
            verdict: Verdict::Fail,
            has: &["Producer disclosure", "gate.requireOfficialBuild"],
            lacks: &[],
        },
        Row {
            name: "policy locks requireOfficialBuild off",
            gate: gate(Some(true), None),
            policy: Some(r#"{"lock":{"gate.requireOfficialBuild":false}}"#),
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Pass,
            has: &["Producer disclosure", "without tool.build"],
            lacks: &["gate.requireOfficialBuild"],
        },
        Row {
            name: "policy locks minToolVersion",
            gate: gate(Some(true), Some("1.0.0")),
            policy: Some(r#"{"lock":{"gate.minToolVersion":"1.3.0"}}"#),
            version: "1.2.3",
            build: official("1.2.3"),
            lookup: Lookup::Same,
            mode: Mode::Warn,
            verdict: Verdict::Fail,
            has: &["Producer disclosure", "below gate.minToolVersion"],
            lacks: &[],
        },
        Row {
            name: "invalid requireOfficialBuild refuses",
            gate: json!({"requireOfficialBuild": "yes"}),
            policy: None,
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Refused,
            has: &["Set gate.requireOfficialBuild to a boolean"],
            lacks: &[],
        },
        Row {
            name: "invalid minToolVersion refuses",
            gate: json!({"minToolVersion": "next"}),
            policy: None,
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Refused,
            has: &["Set gate.minToolVersion to a version"],
            lacks: &[],
        },
        Row {
            name: "invalid lock requireOfficialBuild refuses",
            gate: gate(Some(false), None),
            policy: Some(r#"{"lock":{"gate.requireOfficialBuild":"yes"}}"#),
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Refused,
            has: &["Fix lock[\"gate.requireOfficialBuild\"]"],
            lacks: &[],
        },
        Row {
            name: "invalid lock minToolVersion refuses",
            gate: gate(None, None),
            policy: Some(r#"{"lock":{"gate.minToolVersion":"next"}}"#),
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Refused,
            has: &["Fix lock[\"gate.minToolVersion\"]"],
            lacks: &[],
        },
        Row {
            name: "invalid newerWriter refuses",
            gate: json!({"newerWriter": "maybe"}),
            policy: None,
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Refused,
            has: &["Set gate.newerWriter to warn or fail"],
            lacks: &[],
        },
        Row {
            name: "invalid lock newerWriter refuses",
            gate: gate(None, None),
            policy: Some(r#"{"lock":{"gate.newerWriter":"maybe"}}"#),
            version: "1.2.3",
            build: None,
            lookup: Lookup::None,
            mode: Mode::Enforce,
            verdict: Verdict::Refused,
            has: &["Fix lock[\"gate.newerWriter\"]"],
            lacks: &[],
        },
    ];
    for row in rows {
        let mut f = producer_fixture(row.gate, row.policy);
        f.comments.release_lookup = Some(match row.lookup {
            Lookup::Same => Ok(Some(PRODUCER_SHA.into())),
            Lookup::Other => Ok(Some(PRODUCER_OTHER_SHA.into())),
            Lookup::None => Ok(None),
            Lookup::Fail => Err("Synthetic release lookup failure (offline)".into()),
        });
        let version = row.version.to_owned();
        let build = row.build;
        f.chain_steps(STEPS, true, |_, st| {
            st.predicate.tool.version = version.clone();
            st.predicate.tool.build = build.clone();
        });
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
        let comment = f
            .comments
            .entries
            .borrow()
            .first()
            .map(|comment| comment.body.clone())
            .unwrap_or_default();
        if row.name.starts_with("tag at another commit") {
            if row.verdict == Verdict::Fail {
                assert!(
                    comment.contains(
                        "| An unofficial adlc-next build wrote statements | Ask your agent to update adlc-next to a published release, then certify in a new run. |"
                    ),
                    "{}: {comment}",
                    row.name
                );
            } else {
                assert!(
                    comment.contains(&format!(
                        "Producer disclosure: `build 1.2.3+commit.{PRODUCER_SHA}` is not the commit of release tag `v1.2.3`; a local or fork build may have written the statement."
                    )),
                    "{}: {comment}",
                    row.name
                );
            }
            assert!(
                !comment.contains(PRODUCER_OTHER_SHA),
                "{}: {comment}",
                row.name
            );
        }
    }
}

/// A build of a test binary that makes a template removes the templates of its older builds
/// that no process uses. Its own processes share one template.
#[test]
fn template_removes_unused_builds() {
    let scratch = Repo::empty();
    let tmp = scratch.0.join("tmp");
    let names = || {
        let mut names = std::fs::read_dir(&tmp)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| cfg!(unix) || entry.file_type().unwrap().is_dir())
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    // A root of a helper that took no use lock, and a template of another test binary.
    std::fs::create_dir_all(tmp.join("templates-it-0/fixture/tree")).unwrap();
    std::fs::create_dir_all(tmp.join("templates-it-other-1/fixture")).unwrap();
    // A build whose processes ended, and a build that a process still uses.
    drop((
        template::in_use(&tmp, "it", 1),
        template::prepared_in(&tmp, "it", 1, "fixture", |_| "one".into()),
    ));
    let running = template::in_use(&tmp, "it", 2);
    template::prepared_in(&tmp, "it", 2, "fixture", |_| "two".into());

    let _use = template::in_use(&tmp, "it", 3);
    let first = template::prepared_in(&tmp, "it", 3, "fixture", |tree| {
        std::fs::write(tree.join("file"), "three").unwrap();
        "three".into()
    });
    let mut kept = vec!["templates-it-2", "templates-it-3", "templates-it-other-1"];
    if cfg!(unix) {
        kept.extend(["templates-it-2.lock", "templates-it-3.lock"]);
        kept.sort();
    }
    assert_eq!(names(), kept);
    // A second process of the same build reads the same template.
    let second = template::prepared_in(&tmp, "it", 3, "fixture", |_| panic!("built twice"));
    assert_eq!((second.path, second.note), (first.path, "three".to_owned()));

    drop(running);
    adlc_conformance::test_env::wait_until_lock_free(&tmp.join("templates-it-2.lock"));
    template::prepared_in(&tmp, "it", 3, "other", |_| String::new());
    kept.retain(|name| !name.starts_with("templates-it-2"));
    assert_eq!(names(), kept);
}

/// The gate does not read the endpoint evidence of review and second-opinion. A chain from
/// before the harness-only review route names a gateway host there, and still passes.
#[test]
fn review_endpoint_evidence_of_either_route_passes() {
    for endpoint in [
        "review-endpoint:harness",
        "review-endpoint:gateway.example.test",
    ] {
        let f = Fixture::standard();
        let mut steps = STEPS.to_vec();
        steps.insert(steps.len() - 1, "second-opinion");
        f.chain_steps(&steps, true, |_, st| {
            if matches!(st.predicate.step.as_str(), "review" | "second-opinion") {
                st.predicate
                    .evidence
                    .push(entry(endpoint, format!("sha256:{}", "a".repeat(64))));
            }
        });
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Pass, "{endpoint}: {}", r.text);
    }
}

fn replace_with_eval(f: &Fixture) {
    f.chain(None, None, false);
    convert_to_eval(f);
}

fn convert_to_eval(f: &Fixture) {
    let entries = read_chain(&f.repo.0, ID).unwrap();
    git(
        &f.repo.0,
        &["update-ref", "-d", &format!("refs/adlc/cert/{ID}")],
    );
    for (_, bytes) in entries {
        let st: Statement = serde_json::from_slice(&bytes).unwrap();
        append(&f.repo.0, ID, st, &Signer::Eval { key: None }).unwrap();
    }
}
#[test]
fn usage_entry_does_not_change_eval_gate() {
    let f = Fixture::new(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"allowEval":true}}"#,
    );
    let mut usage = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        br#"{"schema":"adlc.usage/1","usage":"unknown","reason":"synthetic"}"#,
    )
    .unwrap();
    usage.name = "usage".into();
    f.chain_steps(STEPS, false, |_, st| {
        if st.predicate.step == "certificate" {
            st.predicate.evidence.push(usage.clone());
        }
    });
    convert_to_eval(&f);
    check_chain(&f.repo.0, ID, &Verify::Unsigned).unwrap();
    let report = verify_with_eval(
        Input {
            base: &f.base,
            head: &f.head,
            pr: 7,
            mode: Some(Mode::Enforce),
            redactor: &Secret::new(String::new()),
        },
        &SafeGit(f.repo.0.clone()),
        &Host("author@example.org"),
        &f.comments,
        true,
    );
    assert_eq!(report.verdict, Verdict::Eval, "{}", report.text);
}

#[test]
fn gate_refuses_an_eval_certificate() {
    let f = Fixture::standard();
    replace_with_eval(&f);
    for mode in [Mode::Warn, Mode::Enforce] {
        let report = f.report(mode);
        assert_eq!(report.verdict, Verdict::Refused, "{}", report.text);
        assert_eq!(report.exit_code(), 1);
        assert!(report.text.contains("--allow-eval"), "{}", report.text);
        // The refusal replaces any earlier status comment, so a stale pass never stays.
        let entries = f.comments.entries.borrow();
        assert_eq!(entries.len(), 1);
        assert!(
            entries[0].body.contains("❌ **Refused**"),
            "{}",
            entries[0].body
        );
    }
    assert_eq!(f.report(Mode::Off).verdict, Verdict::Off);
}
#[test]
fn gate_allow_eval_reports_eval_and_checks_the_plan() {
    let mut f = Fixture::new(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"allowEval":true}}"#,
    );
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, false, |_, _| {});
    convert_to_eval(&f);
    let report = verify_with_eval(
        Input {
            base: &f.base,
            head: &f.head,
            pr: 7,
            mode: Some(Mode::Enforce),
            redactor: &Secret::new(String::new()),
        },
        &SafeGit(f.repo.0.clone()),
        &Host("author@example.org"),
        &f.comments,
        true,
    );
    // This fixture intentionally has no covered-plan evidence.
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains("Eval evidence:"), "{}", report.text);
    assert!(
        report.text.contains("Plan approval does not cover"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("certified"), "{}", report.text);
    // A failed eval chain still updates the status comment.
    assert_eq!(f.comments.entries.borrow().len(), 1);
    assert!(
        f.comments.entries.borrow()[0]
            .body
            .contains("❌ **Failed**")
    );
    let calls_before_eval = f.comments.calls.borrow().len();
    git(
        &f.repo.0,
        &["update-ref", "-d", &format!("refs/adlc/cert/{ID}")],
    );
    let covered = head_covered(&f.repo.0, spec);
    f.chain_steps(&steps, false, |_, st| {
        if st.predicate.step == "plan-approval" {
            st.predicate.evidence = vec![EvidenceRef {
                name: "approved-plan".into(),
                digest: covered.hash(),
            }];
        }
    });
    convert_to_eval(&f);
    let report = verify_with_eval(
        Input {
            base: &f.base,
            head: &f.head,
            pr: 7,
            mode: Some(Mode::Enforce),
            redactor: &Secret::new(String::new()),
        },
        &SafeGit(f.repo.0.clone()),
        &Host("author@example.org"),
        &f.comments,
        true,
    );
    assert_eq!(report.verdict, Verdict::Eval, "{}", report.text);
    assert_eq!(report.exit_code(), 0);
    assert!(!report.text.contains("Pass"), "{}", report.text);
    assert!(!report.text.contains("certified"), "{}", report.text);
    // An eval verdict never posts or edits a status comment.
    assert_eq!(f.comments.calls.borrow().len(), calls_before_eval);
    assert!(
        f.comments.entries.borrow()[0]
            .body
            .contains("❌ **Failed**")
    );
}

#[test]
fn trusted_base_refuses_allow_eval_by_default_and_head_cannot_enable_it() {
    let mut f = Fixture::standard();
    f.head = f.repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"allowEval":true}}"#,
    );
    replace_with_eval(&f);
    for mode in [Mode::Warn, Mode::Enforce] {
        let report = verify_with_eval(
            Input {
                base: &f.base,
                head: &f.head,
                pr: 7,
                mode: Some(mode),
                redactor: &Secret::new(String::new()),
            },
            &SafeGit(f.repo.0.clone()),
            &Host("author@example.org"),
            &f.comments,
            true,
        );
        assert_eq!(report.verdict, Verdict::Refused, "{}", report.text);
        assert_eq!(report.exit_code(), 1);
        assert!(
            report.text.contains("trusted base refuses"),
            "{}",
            report.text
        );
        assert!(f.comments.calls.borrow().is_empty());
    }
}

#[test]
fn verify_reads_each_statement_object_once() {
    const CHILD: &str = "ADLC_GATE_OBJECT_READS_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let f = Fixture::standard();
        f.chain(None, None, true);
        let entries = read_chain(&f.repo.0, ID).unwrap();
        let expected = repo::chain_objects(&f.repo.0, &entries);
        let trace = std::env::var_os("GIT_TRACE2_EVENT").unwrap();
        std::fs::write(&trace, "").unwrap();
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
        // One batch for each repository and read phase (contract §9.2): the clone answers the
        // ref reads, and the gate's view of the chain answers the statement objects.
        repo::assert_batch_trace_phases(std::path::Path::new(&trace), &expected, 2);
        return;
    }
    let home = Repo::new();
    let trace = home.0.join("object-reads.jsonl");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "gate::verify_reads_each_statement_object_once",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("GIT_TRACE2_EVENT", &trace);
    let out = repo::run_command(&mut child, &[], repo::command::ISOLATED_TIMEOUT).unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed;"));
}

#[test]
fn verify_names_failed_certificate_fetch_with_and_without_a_token() {
    check_failed_certificate_fetch("no token", None);
    check_failed_certificate_fetch("token", Some(["gh", "p_", &"x".repeat(36)].concat()));
}

fn check_failed_certificate_fetch(row: &str, token: Option<String>) {
    struct FailedFetch(adlc_gate::git::FetchingGit);
    impl GitRead for FailedFetch {
        fn repo(&self) -> &std::path::Path {
            self.0.repo()
        }
        fn certificate(&self, view: &std::path::Path, id: &str) -> Result<(), Error> {
            // Invalid view config makes the real fetch fail before any network access.
            std::fs::write(view.join("config"), "[synthetic invalid\n").unwrap();
            self.0.certificate(view, id)
        }
    }
    let f = Fixture::standard();
    git(
        &f.repo.0,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/synthetic.git",
        ],
    );
    let (message, next) = if token.is_some() {
        (
            format!("Cannot fetch refs/adlc/cert/{ID} with GITHUB_TOKEN."),
            format!(
                "Check that refs/adlc/cert/{ID} is on the remote, that GITHUB_TOKEN has contents: read on this repository, and that the runner can reach github.com over HTTPS without a proxy or custom CA, then retry verify."
            ),
        )
    } else {
        (
            format!("Cannot fetch refs/adlc/cert/{ID}, and GITHUB_TOKEN is not set."),
            format!(
                "Set GITHUB_TOKEN with contents: read and check that refs/adlc/cert/{ID} is on the remote, then retry verify."
            ),
        )
    };
    let redactor = Secret::new(token.clone().unwrap_or_default());
    let r = verify(
        Input {
            base: &f.base,
            head: &f.head,
            pr: 7,
            mode: Some(Mode::Enforce),
            redactor: &redactor,
        },
        &FailedFetch(adlc_gate::git::FetchingGit {
            top: f.repo.0.clone(),
            remote: "origin".into(),
            token: token.clone(),
        }),
        &Host("author@example.org"),
        &f.comments,
    );
    assert_eq!(r.verdict, Verdict::Fail, "{row}: {}", r.text);
    assert!(r.text.contains(&message), "{row}: {}", r.text);
    assert!(r.text.contains(&next), "{row}: {}", r.text);
    assert!(
        !r.text.contains("Missing certificate ref"),
        "{row}: {}",
        r.text
    );
    assert!(
        !r.text.contains("fix the trusted base settings"),
        "{}",
        r.text
    );
    assert!(!r.text.contains("bad config"), "{row}: {}", r.text);
    if let Some(token) = token {
        assert!(!r.text.contains(&token), "{row}: {}", r.text);
    }
}

#[test]
fn missing_local_certificate_names_the_ref() {
    let f = Fixture::standard();
    git(
        &f.repo.0,
        &["update-ref", "-d", &format!("refs/adlc/cert/{ID}")],
    );
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains("Missing certificate ref"), "{}", r.text);
}

#[test]
fn verify_refuses_non_https_certificate_remote() {
    let f = Fixture::standard();
    let remote = f.repo.bare();
    git(
        &f.repo.0,
        &[
            "remote",
            "set-url",
            "origin",
            &format!("file://{}", remote.display()),
        ],
    );
    let r = verify(
        Input {
            base: &f.base,
            head: &f.head,
            pr: 7,
            mode: Some(Mode::Enforce),
            redactor: &Secret::new(String::new()),
        },
        &adlc_gate::git::FetchingGit {
            top: f.repo.0.clone(),
            remote: "origin".into(),
            token: None,
        },
        &Host("author@example.org"),
        &f.comments,
    );
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text
            .contains("Set the certificate remote to a GitHub HTTPS URL"),
        "{}",
        r.text
    );
    assert!(!r.text.contains("Missing certificate ref"), "{}", r.text);
}

#[test]
fn a_missing_review_or_a_wrong_subject_fails_enforce_and_warns_in_warn() {
    for (name, missing, broken, mode, exit, word) in [
        (
            "missing review, enforce",
            Some("review"),
            None,
            Mode::Enforce,
            1,
            "review",
        ),
        (
            "missing review, warn",
            Some("review"),
            None,
            Mode::Warn,
            0,
            "review",
        ),
        (
            "subject of another commit",
            None,
            Some("subject"),
            Mode::Enforce,
            1,
            "subject",
        ),
        (
            "wrong patch id",
            None,
            Some("patch"),
            Mode::Enforce,
            1,
            "patch",
        ),
    ] {
        let f = Fixture::standard();
        f.chain(missing, broken, true);
        let r = f.report(mode);
        assert_eq!(r.exit_code(), exit, "{name}: {}", r.text);
        assert!(r.text.contains(word), "{name}: {}", r.text);
        if mode == Mode::Warn {
            assert_eq!(r.verdict, Verdict::Warn, "{name}");
            assert_eq!(f.comments.calls.borrow().len(), 1, "{name}");
        }
    }
}
#[test]
fn a_test_edit_after_test_first_passes_and_the_comment_names_it() {
    // A test that a review fix changed is named once. The non-caveat `fix-paths` entry
    // silences the test-first line without a capability line; the legacy `fix-review` entry
    // works only with its mark.
    // (name, paths, evidence name and schema, has the legacy mark, the test-first line shows,
    // the capability line shows)
    for (name, fixed, evidence_name, mark, named, capability) in [
        (
            "a test edit without a review fix",
            None,
            adlc_evidence::FIX_PATHS_EVIDENCE,
            false,
            true,
            false,
        ),
        (
            "a fix-paths entry of the test without a mark",
            Some(vec!["tests/behavior.rs"]),
            adlc_evidence::FIX_PATHS_EVIDENCE,
            false,
            false,
            false,
        ),
        (
            "a fix-paths entry of another file",
            Some(vec!["src/lib.rs"]),
            adlc_evidence::FIX_PATHS_EVIDENCE,
            false,
            true,
            false,
        ),
        (
            "a legacy fix-review entry of the test with its mark",
            Some(vec!["tests/behavior.rs"]),
            adlc_evidence::FIX_REVIEW_EVIDENCE,
            true,
            false,
            true,
        ),
        (
            "a legacy fix-review entry without its mark",
            Some(vec!["tests/behavior.rs"]),
            adlc_evidence::FIX_REVIEW_EVIDENCE,
            false,
            true,
            false,
        ),
    ] {
        let mut f = Fixture::standard();
        f.head = f
            .repo
            .commit("tests/behavior.rs", "#[test] fn behavior() {}\n");
        let evidence = fixed.as_ref().map(|paths| {
            let schema = if evidence_name == adlc_evidence::FIX_PATHS_EVIDENCE {
                adlc_evidence::FIX_PATHS_SCHEMA
            } else {
                adlc_evidence::FIX_REVIEW_SCHEMA
            };
            let mut evidence = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                json!({"schema":schema,"paths":paths})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
            evidence.name = evidence_name.into();
            evidence
        });
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "review"
                && let Some(evidence) = &evidence
            {
                if mark {
                    st.predicate.missing_capabilities = vec!["fix-review".into()];
                }
                st.predicate.evidence.push(evidence.clone());
            }
        });
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Pass, "{name}: {}", r.text);
        assert_eq!(
            r.text.contains("Tests changed after test-first:"),
            named,
            "{name}: {}",
            r.text
        );
        assert_eq!(
            r.text.contains("A fixer changed code"),
            capability,
            "{name}: {}",
            r.text
        );
    }
}
#[test]
fn verify_executes_no_pr_file() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    let marker = f.repo.0.join("executed");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    repo::write_executable(&f.repo.0.join("shim"), &script, 0o755);
    std::fs::write(
        f.repo.0.join(".gitattributes"),
        "* diff=hostile filter=hostile\n",
    )
    .unwrap();
    for key in [
        "diff.external",
        "diff.hostile.command",
        "diff.hostile.textconv",
        "filter.hostile.clean",
        "filter.hostile.smudge",
        "core.fsmonitor",
    ] {
        git(
            &f.repo.0,
            &["config", key, f.repo.0.join("shim").to_str().unwrap()],
        );
    }
    std::fs::write(
        f.repo.0.join(".adlc/config.json"),
        r#"{"gate":{"mode":"off"},"test":{"command":"./shim"}}"#,
    )
    .unwrap();
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!marker.exists());
}
#[test]
fn second_run_edits_same_comment() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    assert_eq!(f.report(Mode::Enforce).exit_code(), 0);
    assert_eq!(f.report(Mode::Enforce).exit_code(), 0);
    assert_eq!(*f.comments.calls.borrow(), ["POST", "PATCH"]);
    assert_eq!(f.comments.entries.borrow().len(), 1);
    assert_eq!(*f.comments.edited.borrow(), [42]);
}
#[test]
fn change_cannot_weaken_policy() {
    let mut f = Fixture::new(
        r#"{"gate":{"mode":"enforce"},"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    );
    f.head = f.repo.commit(
        ".adlc/config.json",
        r#"{"gate":{"mode":"off"},"signing":{"mode":"unsigned"}}"#,
    );
    let r = f.report(Mode::Off);
    assert_eq!(r.exit_code(), 1);
    assert!(!f.comments.calls.borrow().is_empty());
}
#[test]
fn unknown_signer_is_evidence_only() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    let r = f.run(
        Mode::Enforce,
        &Host("outside@elsewhere.org"),
        &Secret::new(String::new()),
    );
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("evidence-only"));
}
#[test]
fn unsigned_chain_reported() {
    let f = Fixture::new(r#"{"signing":{"mode":"unsigned"}}"#);
    f.chain(None, None, false);
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Warn);
    assert!(r.text.contains("unsigned"));
}
#[test]
fn no_secrets_in_output() {
    let mut f = Fixture::standard();
    let token = ["gh", "p_", &"x".repeat(36)].concat();
    f.head = f.repo.commit(&format!("{token}.rs"), "fn secret() {}\n");
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["signals"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":token,"from":"request","reason":"Synthetic unknown signal"}));
    f.head = f.repo.commit(&path, &ticket.to_string());
    f.chain(None, None, true);
    let r = f.run(
        Mode::Enforce,
        &Host("author@example.org"),
        &Secret::new(token.clone()),
    );
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("***"),
        "the finding must actually exercise Secret::scrub"
    );
    assert!(!r.text.contains(&token));
    assert!(
        f.comments
            .entries
            .borrow()
            .iter()
            .all(|c| !c.body.contains(&token))
    );
}
#[test]
fn unparsable_base_config_refuses() {
    let f = Fixture::new("{");
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Refused);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("config"));
}
#[test]
fn off_posts_nothing() {
    let f = Fixture::standard();
    let r = f.report(Mode::Off);
    assert_eq!(r.verdict, Verdict::Off);
    assert_eq!(r.exit_code(), 0);
    assert_eq!(r.text.lines().count(), 1);
    assert!(f.comments.calls.borrow().is_empty());
}

#[test]
fn a_restored_test_edit_still_shows_in_the_comment() {
    let mut f = Fixture::standard();
    f.repo
        .commit("tests/behavior.rs", "#[test] fn behavior() {}\n");
    f.head = f.repo.commit(
        "tests/behavior.rs",
        "#[test] fn behavior() { assert!(false); }\n",
    );
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text
            .contains("Tests changed after test-first: `tests/behavior.rs`."),
        "{}",
        r.text
    );
}

#[test]
fn organisation_mode_overrides_repository_and_cli() {
    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
    repo.commit(".adlc/org.json", r#"{"gate":{"mode":"enforce"}}"#);
    let base = repo.commit(
        ".adlc/config.json",
        r#"{"policy":".adlc/org.json","gate":{"mode":"off"}}"#,
    );
    let head = repo.commit("source.rs", "fn changed() {}\n");
    let comments = FakeComments::default();
    let redactor = Secret::new(String::new());
    let r = verify(
        Input {
            base: &base,
            head: &head,
            pr: 7,
            mode: Some(Mode::Off),
            redactor: &redactor,
        },
        &SafeGit(repo.0.clone()),
        &Host("author@example.org"),
        &comments,
    );
    assert_eq!(r.verdict, Verdict::Fail);
    assert!(r.text.contains("ticket"));
    assert_eq!(comments.calls.borrow().len(), 1);
}

#[test]
fn the_base_config_mode_overrides_the_cli_and_the_head_config() {
    // (base gate config, head gate config, CLI mode, verdict). The change has no ticket.
    let rows = [
        (
            r#"{"gate":{"mode":"enforce"}}"#,
            r#"{"gate":{"mode":"off"}}"#,
            Some(Mode::Off),
            Verdict::Fail,
        ),
        (
            r#"{"gate":{"mode":"warn"}}"#,
            r#"{"gate":{"mode":"enforce"}}"#,
            Some(Mode::Enforce),
            Verdict::Warn,
        ),
        (
            r#"{"gate":{"mode":"off"}}"#,
            r#"{"gate":{"mode":"enforce"}}"#,
            Some(Mode::Enforce),
            Verdict::Off,
        ),
        (
            r#"{}"#,
            r#"{"gate":{"mode":"off"}}"#,
            Some(Mode::Enforce),
            Verdict::Fail,
        ),
        (
            r#"{}"#,
            r#"{"gate":{"mode":"enforce"}}"#,
            Some(Mode::Warn),
            Verdict::Warn,
        ),
        (
            r#"{}"#,
            r#"{"gate":{"mode":"enforce"}}"#,
            None,
            Verdict::Warn,
        ),
    ];
    for (base_config, head_config, cli, expected) in rows {
        let repo = Repo::new();
        std::fs::create_dir_all(repo.0.join(".adlc")).unwrap();
        let base = repo.commit(".adlc/config.json", base_config);
        repo.commit("source.rs", "fn changed() {}\n");
        let head = repo.commit(".adlc/config.json", head_config);
        let comments = FakeComments::default();
        let redactor = Secret::new(String::new());
        let r = verify(
            Input {
                base: &base,
                head: &head,
                pr: 7,
                mode: cli,
                redactor: &redactor,
            },
            &SafeGit(repo.0.clone()),
            &Host("author@example.org"),
            &comments,
        );
        assert_eq!(
            r.verdict, expected,
            "{base_config} {head_config} {cli:?}: {}",
            r.text
        );
    }
}

#[test]
fn missing_base_policy_refuses_even_in_warn() {
    let f = Fixture::new(r#"{"policy":".adlc/missing.json"}"#);
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Refused);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("policy"));
}

#[test]
fn foreign_marker_comment_is_not_edited() {
    let f = Fixture::standard();
    f.chain(None, None, true);
    f.comments.entries.borrow_mut().push(Comment {
        id: 9,
        author: "outside-author".into(),
        bot: false,
        body: adlc_gate::comment::MARKER.into(),
    });
    assert_eq!(f.report(Mode::Enforce).exit_code(), 0);
    assert_eq!(*f.comments.calls.borrow(), ["POST"]);
    assert_eq!(f.comments.entries.borrow().len(), 2);
}

#[test]
fn review_on_base_fails() {
    let f = Fixture::standard();
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "review" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("review") && r.text.contains("patch"),
        "{}",
        r.text
    );
}

#[test]
fn review_before_unreviewed_commit_fails() {
    let mut f = Fixture::standard();
    let reviewed = f.head.clone();
    f.head = f.repo.commit("src.rs", "fn answer() -> u8 { 43 }\n");
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "review" {
            st.subject[0].digest = subject(&f.repo.0, &reviewed, Some(&f.base)).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("review") && r.text.contains("patch"),
        "{}",
        r.text
    );
}

#[test]
fn post_build_steps_require_present_current_patch_ids() {
    for step in [
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
        "certificate",
    ] {
        let f = Fixture::standard();
        let mut steps = STEPS.to_vec();
        if step == "second-opinion" {
            steps.insert(steps.len() - 1, step);
        }
        f.chain_steps(&steps, true, |_, st| {
            if st.predicate.step == step {
                st.subject[0].digest.patch_id = None;
            }
        });
        let r = f.report(Mode::Enforce);
        assert_eq!(r.exit_code(), 1, "{step}");
        assert!(
            r.text.contains(step) && r.text.contains("patch"),
            "{step}: {}",
            r.text
        );
    }
}

#[test]
fn subject_before_pr_merge_base_fails() {
    let f = Fixture::standard();
    let older = git(&f.repo.0, &["rev-parse", &format!("{}^", f.base)]);
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "review" {
            st.subject[0].digest = subject(&f.repo.0, &older, None).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("subject"), "{}", r.text);
}

#[test]
fn plan_approval_on_base_passes() {
    let mut f = Fixture::standard();
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = head_covered(&f.repo.0, spec);
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "plan-approval" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            st.predicate.evidence = vec![EvidenceRef {
                name: "approved-plan".into(),
                digest: covered.hash(),
            }];
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

/// A branch test removal whose record is only on the build statement's evidence passes
/// without a test-removals file or a run record on the branch.
#[test]
fn test_removals_without_record_on_branch_pass() {
    let mut f = crate::retroactive::Fixture::new();
    f.recorded = f.repo.commit(
        "tests/behavior.rs",
        "#[test]\nfn answer() {}\n#[test]\nfn stays() {}\n",
    );
    f.ticket["retroactive"]["head"] = json!(f.recorded);
    f.ticket["retroactive"]["owner"]["head"] = json!(f.recorded);
    f.ticket["retroactive"]["patchId"] = json!(
        subject(&f.repo.0, &f.recorded, Some(&f.base))
            .unwrap()
            .patch_id
            .unwrap()
    );
    f.save();
    let blob = git(
        &f.repo.0,
        &["rev-parse", &format!("{}:tests/behavior.rs", f.recorded)],
    );
    std::fs::write(
        f.repo.0.join("tests/behavior.rs"),
        "#[test]\nfn stays() {}\n",
    )
    .unwrap();
    git(&f.repo.0, &["add", "--", "tests/behavior.rs"]);
    git(
        &f.repo.0,
        &[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            "-m",
            "Remove the duplicate",
        ],
    );
    let removing = f.repo.head();
    f.head = removing.clone();
    let record = json!({
        "schema": "adlc.test-removals/1",
        "removals": [{
            "path": "tests/behavior.rs",
            "test": "answer",
            "blob": blob,
            "commit": removing,
            "base": {"result": "passed", "log": "test answer ... ok"},
            "head": {"result": "absent", "log": "no test named answer"},
            "reason": {
                "kind": "duplicate",
                "detail": "The test duplicates the test that stays."
            },
            "replacement": {"path": "tests/behavior.rs", "test": "stays"}
        }]
    });
    let mut record_evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        &serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    record_evidence.name = adlc_evidence::run_data::evidence_name("test-removals.json");
    let confirmed = json!({
        "schema": adlc_packs::test_removal::CONFIRMATION_SCHEMA,
        "removals": [{
            "path": "tests/behavior.rs",
            "test": "answer",
            "confirmed": true,
            "reason": "The other test checks the same answer."
        }]
    });
    let mut confirmation = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        &serde_json::to_vec(&confirmed).unwrap(),
    )
    .unwrap();
    confirmation.name = adlc_packs::test_removal::CONFIRMATION_EVIDENCE.into();
    f.chain(crate::retroactive::STEPS, |st| {
        if st.predicate.step == "build" {
            st.predicate.evidence.push(record_evidence.clone());
        }
        if st.predicate.step == "review" {
            st.predicate.reviewers.push(Reviewer {
                id: "tests".into(),
                model: "synthetic".into(),
                confirmed: 0,
                dismissed: 0,
                needs_person: 0,
                follow_ups: 0,
            });
            st.predicate.evidence.push(confirmation.clone());
        }
    });
    // Neither the removal record nor the run record is on the branch.
    let listed = git(
        &f.repo.0,
        &[
            "ls-tree",
            "--name-only",
            "HEAD",
            &format!(".adlc/changes/{ID}/"),
        ],
    );
    assert!(
        !listed.contains("test-removals.json") && !listed.contains("run-record.json"),
        "{listed}"
    );
    let report = f.report();
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

const CHECKS_SPEC: &str = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: `cargo test`\n";

/// A chain whose plan approval, at `time`, carries `evidence`. The head spec is
/// `head_spec`; `evidence` gets the plan digest of the head spec and the checks
/// digest of `approved_spec`.
fn approved_checks_report(
    approved_spec: &str,
    head_spec: &str,
    time: &str,
    evidence: impl Fn(String, String) -> Vec<EvidenceRef>,
) -> Report {
    approved_plan_report(approved_spec, head_spec, time, |c| c.hash(), evidence)
}

/// The plan approval covers the plan that `plan` digests. It reads the head
/// spec and ticket.
fn approved_plan_report(
    approved_spec: &str,
    head_spec: &str,
    time: &str,
    plan: impl FnOnce(adlc_ticket::approval::Covered) -> String,
    evidence: impl Fn(String, String) -> Vec<EvidenceRef>,
) -> Report {
    let mut f = Fixture::standard();
    f.head = f
        .repo
        .commit(&format!(".adlc/changes/{ID}/spec.md"), head_spec);
    let parse = |text| adlc_ticket::spec::parse(text).unwrap();
    let plan = plan(head_covered(&f.repo.0, head_spec));
    let checks = adlc_ticket::approval::checks_hash(&parse(approved_spec));
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "plan-approval" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            st.predicate.time = time.into();
            st.predicate.evidence = evidence(plan.clone(), checks.clone());
        }
    });
    f.report(Mode::Enforce)
}

/// The covered plan of `spec` with the ticket in the fixture's work tree.
fn head_covered(repo: &std::path::Path, spec: &str) -> adlc_ticket::approval::Covered {
    let ticket: serde_json::Value = serde_json::from_slice(
        &std::fs::read(repo.join(format!(".adlc/changes/{ID}/ticket.json"))).unwrap(),
    )
    .unwrap();
    adlc_ticket::approval::covered_ticket(&adlc_ticket::spec::parse(spec).unwrap(), &ticket)
}

fn entry(name: &str, digest: String) -> EvidenceRef {
    EvidenceRef {
        name: name.into(),
        digest,
    }
}

fn plan_and_checks(plan: String, checks: String) -> Vec<EvidenceRef> {
    vec![
        entry("approved-plan", plan),
        entry("approved-checks", checks),
    ]
}

const AFTER_CHECKS: &str = "2026-12-02T00:00:00Z";
const BEFORE_CHECKS: &str = "2026-12-01T23:59:59Z";
const CHECKS_NOTE: &str = "Plan approved before approvals recorded the Appendix checks";
const CHECKS_DIFFER: &str = "The Appendix checks in spec.md differ from the checks the owner approved. Build ran the current checks.";
const CHECKS_MISSING: &str = "Plan approval does not record the approved Appendix checks";

/// A chain for a change that writes `path` after the plan approval. The
/// approval records `approved` as its signals, at `time`, with `evidence`.
fn late_signal_report(
    config: &str,
    path: &str,
    approved: &[&str],
    time: &str,
    evidence: impl Fn(String, String) -> Vec<EvidenceRef>,
) -> Report {
    let mut f = Fixture::new(config);
    f.repo
        .commit(&format!(".adlc/changes/{ID}/spec.md"), CHECKS_SPEC);
    std::fs::create_dir_all(f.repo.0.join(path).parent().unwrap()).unwrap();
    f.head = f.repo.commit(path, "name: synthetic\n");
    let parse = |text| adlc_ticket::spec::parse(text).unwrap();
    let plan = head_covered(&f.repo.0, CHECKS_SPEC).hash();
    let checks = adlc_ticket::approval::checks_hash(&parse(CHECKS_SPEC));
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    steps.insert(steps.len() - 1, "second-opinion");
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "plan-approval" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            st.predicate.time = time.into();
            st.predicate.signals = approved.iter().map(|id| (*id).into()).collect();
            st.predicate.evidence = evidence(plan.clone(), checks.clone());
        }
    });
    f.report(Mode::Enforce)
}

const STANDARD: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;
const SENSITIVE: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"signals":{"sensitive-code":{"paths":["secure/**"]}}}"#;
/// A base config whose floor gives `src.rs` at least `deep`.
const FLOOR: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"signals":{"levels":{"floors":[{"paths":["src.rs"],"level":"deep"}]}}}"#;
/// A base config whose `light` line limit is 150, its bound.
const LIGHT_LIMIT: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"signals":{"levels":{"limits":{"light":{"lines":150}}}}}"#;
/// A base config with the same limit, and an organisation policy at `.adlc/policy.json`.
const CAPPED_LIMIT: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"policy":".adlc/policy.json","signals":{"levels":{"limits":{"light":{"lines":150}}}}}"#;
/// An organisation policy whose cap lets no repository raise the `light` line limit above 80.
const ORG_CAP: &str = r#"{"signals":{"levels":{"cap":{"light":{"lines":80}}}}}"#;
/// A base config whose ceiling keeps `src.rs` and the tests at most `light`.
const CEILING: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"signals":{"levels":{"ceilings":[{"paths":["src.rs","tests/**"],"level":"light"}]}}}"#;
/// A base config whose floor gives `src.rs` at least `light`.
const LIGHT_FLOOR: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"signals":{"levels":{"floors":[{"paths":["src.rs"],"level":"light"}]}}}"#;
const WORKFLOW: &str = ".github/workflows/check.yml";
/// The start of the finding that the gate no longer gives: an approval of the same plan
/// covers each signal raised after it.
const LATE_SIGNAL: &str = "The latest plan approval does not record";

/// A chain for a change that writes `paths` after a plan approval that records
/// `approved`. With `second_opinion`, the chain also holds a second opinion.
fn ownership_report(
    config: &str,
    paths: &[&str],
    approved: &[&str],
    second_opinion: bool,
) -> Report {
    let mut f = Fixture::new(config);
    f.repo
        .commit(&format!(".adlc/changes/{ID}/spec.md"), CHECKS_SPEC);
    for path in paths {
        if let Some(parent) = f.repo.0.join(path).parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        f.head = f.repo.commit(path, "* @example/owners\n");
    }
    let parse = |text| adlc_ticket::spec::parse(text).unwrap();
    let plan = head_covered(&f.repo.0, CHECKS_SPEC).hash();
    let checks = adlc_ticket::approval::checks_hash(&parse(CHECKS_SPEC));
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    if second_opinion {
        steps.insert(steps.len() - 1, "second-opinion");
    }
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "plan-approval" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            st.predicate.time = AFTER_CHECKS.into();
            st.predicate.signals = approved.iter().map(|id| (*id).into()).collect();
            st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
        }
    });
    f.report(Mode::Enforce)
}

const MISSING_SECOND_OPINION: &str = "Missing passing `second-opinion` statement";

#[test]
fn a_codeowners_only_change_needs_no_second_opinion() {
    for path in ["CODEOWNERS", ".github/CODEOWNERS", "docs/CODEOWNERS"] {
        let r = ownership_report(
            STANDARD,
            &[path],
            &["behavior-change", "ownership-change"],
            false,
        );
        assert_eq!(r.verdict, Verdict::Pass, "{path}: {}", r.text);
        assert!(
            !r.text.contains("Missing passing `second-opinion`"),
            "{}",
            r.text
        );
    }
}

#[test]
fn a_codeowners_change_after_approval_keeps_the_approval() {
    let r = ownership_report(STANDARD, &["CODEOWNERS"], &["behavior-change"], false);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(!r.text.contains(LATE_SIGNAL), "{}", r.text);
}

#[test]
fn a_mixed_codeowners_change_needs_the_second_opinion() {
    let approved = ["behavior-change", "ownership-change", "trust-root-change"];
    let paths = [".github/CODEOWNERS", WORKFLOW];
    let r = ownership_report(STANDARD, &paths, &approved, false);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains(MISSING_SECOND_OPINION), "{}", r.text);
    let r = ownership_report(STANDARD, &paths, &approved, true);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn a_codeowners_path_listed_as_a_trust_root_needs_the_second_opinion() {
    let config = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"signals":{"trust-root-change":{"paths":["CODEOWNERS"]}}}"#;
    let approved = ["behavior-change", "trust-root-change"];
    let r = ownership_report(config, &["CODEOWNERS"], &approved, false);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Missing passing `second-opinion`"),
        "{}",
        r.text
    );
    let r = ownership_report(config, &["CODEOWNERS"], &approved, true);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn a_signal_after_approval_keeps_the_approval_of_the_same_plan_contract() {
    type Evidence = fn(String, String) -> Vec<EvidenceRef>;
    type Row<'a> = (
        &'a str,
        &'a str,
        &'a [&'a str],
        &'a str,
        Evidence,
        Option<&'a str>,
    );
    let older: Evidence = |plan, _| vec![entry("approved-plan", plan)];
    let other_plan: Evidence = |_, checks| plan_and_checks("0".repeat(64), checks);
    // Each row: config, the path that the build writes, the approval's signals, its time, its
    // evidence, and the finding that fails the chain, if any. The chain holds the second opinion.
    let rows: [Row; 5] = [
        // A late trust-root change: the approval of the same plan covers it.
        (
            STANDARD,
            WORKFLOW,
            &["behavior-change", "unclear-request"],
            AFTER_CHECKS,
            plan_and_checks,
            None,
        ),
        (
            STANDARD,
            WORKFLOW,
            &["behavior-change", "trust-root-change", "unclear-request"],
            AFTER_CHECKS,
            plan_and_checks,
            None,
        ),
        (
            SENSITIVE,
            "secure/keys.rs",
            &["behavior-change"],
            AFTER_CHECKS,
            plan_and_checks,
            None,
        ),
        // An older approval records no signal. It still covers its plan.
        (STANDARD, WORKFLOW, &[], BEFORE_CHECKS, older, None),
        // A plan change after approval needs a new approval.
        (
            STANDARD,
            WORKFLOW,
            &["behavior-change", "trust-root-change"],
            AFTER_CHECKS,
            other_plan,
            Some("Plan approval does not cover"),
        ),
    ];
    for (config, path, approved, time, evidence, finding) in rows {
        let r = late_signal_report(config, path, approved, time, evidence);
        match finding {
            None => assert_eq!(r.verdict, Verdict::Pass, "{path} {approved:?}: {}", r.text),
            Some(finding) => {
                assert_eq!(r.verdict, Verdict::Fail, "{path} {approved:?}: {}", r.text);
                assert!(r.text.contains(finding), "{path} {approved:?}: {}", r.text);
            }
        }
        assert!(
            !r.text.contains(LATE_SIGNAL),
            "{path} {approved:?}: {}",
            r.text
        );
    }

    // Each row is a signed review record. The sealed ticket keeps its planning size;
    // the closing statement records the level reached after review.
    for (name, ticket_size, tag, closing_size, approval, omit, invalid, finding, config) in [
        (
            "light with new approval",
            "light",
            Some("sensitive"),
            "deep",
            "after",
            "",
            "",
            None,
            STANDARD,
        ),
        (
            "light with prior approval",
            "light",
            Some("sensitive"),
            "deep",
            "before",
            "",
            "",
            None,
            STANDARD,
        ),
        (
            "full with prior approval",
            "full",
            Some("sensitive"),
            "deep",
            "before",
            "",
            "",
            None,
            STANDARD,
        ),
        (
            "earlier review raises",
            "full",
            Some("sensitive"),
            "deep",
            "before",
            "",
            "earlier",
            None,
            STANDARD,
        ),
        (
            "contract tag",
            "full",
            Some("contract"),
            "deep",
            "before",
            "",
            "",
            None,
            STANDARD,
        ),
        (
            "hard to undo tag",
            "full",
            Some("hard-to-undo"),
            "deep",
            "before",
            "",
            "",
            None,
            STANDARD,
        ),
        (
            "no tagged finding",
            "full",
            None,
            "full",
            "before",
            "second-opinion",
            "",
            None,
            STANDARD,
        ),
        (
            "untagged light remains light",
            "light",
            None,
            "light",
            "none",
            "second-opinion",
            "",
            None,
            STANDARD,
        ),
        (
            "legacy without tags",
            "full",
            None,
            "legacy",
            "none",
            "second-opinion",
            "",
            None,
            STANDARD,
        ),
        (
            "missing approval",
            "light",
            Some("sensitive"),
            "deep",
            "none",
            "",
            "",
            Some("Missing passing `plan-approval`"),
            STANDARD,
        ),
        (
            "missing second opinion",
            "full",
            Some("sensitive"),
            "deep",
            "before",
            "second-opinion",
            "",
            Some("Missing passing `second-opinion`"),
            STANDARD,
        ),
        (
            "light raise after build skips test first",
            "light",
            Some("sensitive"),
            "deep",
            "after",
            "test-first",
            "",
            None,
            STANDARD,
        ),
        (
            "understated level",
            "full",
            Some("sensitive"),
            "full",
            "before",
            "",
            "",
            Some("recorded run size is below the required deep size"),
            STANDARD,
        ),
        (
            "malformed tags",
            "full",
            Some("unknown"),
            "deep",
            "before",
            "",
            "",
            Some("review-tags evidence is malformed or unreadable"),
            STANDARD,
        ),
        (
            "missing evidence",
            "full",
            Some("sensitive"),
            "deep",
            "before",
            "",
            "digest",
            Some("review-tags evidence is malformed or unreadable"),
            STANDARD,
        ),
        (
            "evidence bytes do not match digest",
            "full",
            Some("sensitive"),
            "deep",
            "before",
            "",
            "mismatch",
            Some("review-tags evidence is malformed or unreadable"),
            STANDARD,
        ),
        (
            "duplicate evidence",
            "full",
            Some("sensitive"),
            "deep",
            "before",
            "",
            "duplicate",
            Some("review-tags evidence is malformed or unreadable"),
            STANDARD,
        ),
        (
            "wrong statement",
            "full",
            Some("sensitive"),
            "deep",
            "before",
            "",
            "step",
            Some("review-tags evidence is malformed or unreadable"),
            STANDARD,
        ),
        // A floor of the base config raises the level that the gate requires.
        (
            "floor raises the level",
            "full",
            None,
            "full",
            "before",
            "second-opinion",
            "",
            Some("recorded run size is below the required deep (repo rule: `src.rs`) size"),
            FLOOR,
        ),
        (
            "floor level recorded",
            "full",
            None,
            "deep",
            "before",
            "second-opinion",
            "",
            None,
            FLOOR,
        ),
        (
            "floor below the level",
            "full",
            None,
            "full",
            "before",
            "second-opinion",
            "",
            None,
            LIGHT_FLOOR,
        ),
        // A `light` line limit of the base config keeps a 100-line change light (contract §5,
        // "Level limits"). Rows named `light lines` change 100 lines of `src.rs`.
        (
            "light lines within the base limit",
            "light",
            None,
            "light",
            "none",
            "second-opinion",
            "",
            None,
            LIGHT_LIMIT,
        ),
        (
            "light lines over the built-in limit",
            "light",
            None,
            "light",
            "none",
            "second-opinion",
            "",
            Some("recorded run size is below the required full size"),
            STANDARD,
        ),
        // The organisation cap cuts the base limit to 80 lines, so the change is not light
        // (contract §12, "Organisation cap").
        (
            "light lines over the organisation cap",
            "light",
            None,
            "light",
            "none",
            "second-opinion",
            "",
            Some("recorded run size is below the required full size"),
            CAPPED_LIMIT,
        ),
        // A ceiling of the base config keeps the same change light (contract §5, "Level
        // ceilings").
        (
            "light lines under a ceiling",
            "light",
            None,
            "light",
            "none",
            "second-opinion",
            "",
            None,
            CEILING,
        ),
        // A confirmed review tag is a gated signal, so the ceiling does not apply.
        (
            "light lines ceiling with a review tag",
            "light",
            Some("sensitive"),
            "light",
            "none",
            "",
            "",
            Some("Missing passing `plan-approval`"),
            CEILING,
        ),
        // A planner question, `## Changed tests` or `## Outside states` gives a light run its
        // questions and plan approval. A person's approval before the build still counts.
        (
            "light owner decision with a plan approval",
            "light",
            None,
            "light",
            "before",
            "second-opinion",
            "",
            None,
            STANDARD,
        ),
        // The same steps with a risk signal need the full level.
        (
            "light owner decision with a risk signal",
            "light",
            None,
            "light",
            "before",
            "second-opinion",
            "",
            Some("recorded run size is below the required full size"),
            STANDARD,
        ),
        // An agreed decision that links a spec section gives a light run a plan approval.
        (
            "light agreed decision with a plan approval",
            "light",
            None,
            "light",
            "before",
            "second-opinion",
            "",
            None,
            STANDARD,
        ),
        // The same agreed decision with a risk signal needs the full level.
        (
            "light agreed decision with a risk signal",
            "light",
            None,
            "light",
            "before",
            "second-opinion",
            "",
            Some("recorded run size is below the required full size"),
            STANDARD,
        ),
        // An update merge after certification must not count later default-branch commits in
        // reverse against earlier statements in bounded_history, ceiling_history or
        // historical_deep (contract §9.1, "Update merges").
        (
            "light after update merge with another module on base",
            "light",
            None,
            "light",
            "none",
            "second-opinion",
            "",
            None,
            STANDARD,
        ),
        (
            "light lines under a ceiling after update merge outside ceiling",
            "light",
            None,
            "light",
            "none",
            "second-opinion",
            "",
            None,
            CEILING,
        ),
        (
            "full after update merge with deep change on base",
            "full",
            None,
            "full",
            "before",
            "second-opinion",
            "",
            None,
            STANDARD,
        ),
    ] {
        let mut f = Fixture::new(config);
        if name.contains("organisation cap") {
            // The policy that the base config names is on the base.
            git(
                &f.repo.0,
                &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
            );
            let base = f.repo.commit(".adlc/policy.json", ORG_CAP);
            git(&f.repo.0, &["checkout", "--quiet", "main"]);
            git(&f.repo.0, &["rebase", "--quiet", "--onto", &base, &f.base]);
            f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
            f.base = base;
        }
        if name.starts_with("light lines") {
            // An added file counts at half weight: 200 lines count as 100.
            let text: String = (0..200).map(|n| format!("const C{n}: u8 = 0;\n")).collect();
            f.repo.commit("src.rs", &text);
        }
        let path = format!(".adlc/changes/{ID}/ticket.json");
        let original = std::fs::read(f.repo.0.join(&path)).unwrap();
        let mut ticket: serde_json::Value = serde_json::from_slice(&original).unwrap();
        ticket["size"] = json!(ticket_size);
        if ticket_size == "light" {
            ticket["tests"] = json!({"required": false, "skipReason": "light change"});
            ticket["scope"] = json!(["src.rs"]);
            ticket["steps"] = json!(["plan", "build", "static-checks", "mutation", "review"]);
        }
        if name.starts_with("light owner decision") {
            let mut signals = vec![
                json!({"id": "behavior-change", "from": "request", "reason": "Synthetic behavior"}),
                json!({"id": "owner-decision", "from": "request", "reason": "The planner needs an owner decision"}),
            ];
            if name.ends_with("risk signal") {
                signals.push(
                    json!({"id": "wide-change", "from": "request", "reason": "Synthetic risk"}),
                );
            }
            ticket["signals"] = json!(signals);
            ticket["steps"] = json!([
                "plan",
                "questions",
                "plan-approval",
                "build",
                "static-checks",
                "mutation",
                "review"
            ]);
            ticket["decisions"] = json!([{
                "answer": "CSV",
                "by": "owner",
                "id": "D1",
                "question": "Which format?",
                "specSection": "Intent"
            }]);
        }
        if name.starts_with("light agreed decision") {
            let mut signals = vec![json!({
                "id": "behavior-change",
                "from": "request",
                "reason": "Synthetic behavior"
            })];
            if name.ends_with("risk signal") {
                signals.push(
                    json!({"id": "wide-change", "from": "request", "reason": "Synthetic risk"}),
                );
            }
            ticket["signals"] = json!(signals);
            ticket["steps"] = json!([
                "plan",
                "plan-approval",
                "build",
                "static-checks",
                "mutation",
                "review"
            ]);
            ticket["decisions"] = json!([{
                "answer": "plain text",
                "by": "context",
                "id": "D1",
                "question": "Which format?",
                "specSection": "Behavior choices"
            }]);
        }
        let ticket = ticket.to_string();
        if ticket.as_bytes() != original {
            f.repo.commit(&path, &ticket);
        }
        f.head = f
            .repo
            .commit(&format!(".adlc/changes/{ID}/spec.md"), CHECKS_SPEC);
        let plan = head_covered(&f.repo.0, CHECKS_SPEC).hash();
        let checks =
            adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(CHECKS_SPEC).unwrap());
        let put = |name: &str, value: serde_json::Value| {
            let mut evidence = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                value.to_string().as_bytes(),
            )
            .unwrap();
            evidence.name = name.into();
            evidence
        };
        let size = put(
            "run-size",
            json!({"schema": "adlc.run-size/1", "size": closing_size}),
        );
        let mut tags = tag.map(|tag| put("review-tags", json!({"schema": "adlc.review-tags/1", "findings": [{"id": "R1-security-1", "tag": tag, "reason": "Synthetic finding."}]})));
        if invalid == "digest" {
            tags.as_mut().unwrap().digest = format!("sha256:{}", "0".repeat(64));
        }
        let mut steps = Vec::new();
        if approval == "before" {
            steps.push("plan-approval");
        }
        if ticket_size != "light" && omit != "test-first" {
            steps.push("test-first");
        }
        steps.extend(["build", "static-checks", "mutation", "review"]);
        if invalid == "earlier" {
            steps.push("review");
        }
        if approval == "after" {
            steps.push("plan-approval");
        }
        if omit != "second-opinion" {
            steps.push("second-opinion");
        }
        steps.push("certificate");
        let first_review = steps.iter().position(|step| *step == "review").unwrap();
        f.chain_steps(&steps, true, |index, st| {
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
            }
            if st.predicate.step == "review" {
                st.predicate.reviewers.push(Reviewer {
                    id: "security".into(),
                    model: "synthetic/model".into(),
                    confirmed: 1,
                    dismissed: 0,
                    needs_person: 0,
                    follow_ups: 0,
                });
            }
            if st.predicate.step == if invalid == "step" { "build" } else { "review" }
                && (invalid != "earlier" || index == first_review)
                && let Some(tags) = &tags
            {
                st.predicate.evidence.push(tags.clone());
                if invalid == "duplicate" {
                    st.predicate.evidence.push(tags.clone());
                }
            }
            if st.predicate.step == "certificate" && closing_size != "legacy" {
                st.predicate.evidence.push(size.clone());
            }
        });
        if invalid == "mismatch" {
            let reference = format!("refs/adlc/evidence/{}/{ID}", shard(ID));
            let size_hex = size.digest.strip_prefix("sha256:").unwrap();
            let tags_hex = tags
                .as_ref()
                .unwrap()
                .digest
                .strip_prefix("sha256:")
                .unwrap();
            let size_oid = git(
                &f.repo.0,
                &["rev-parse", &format!("{reference}:sha256/{size_hex}")],
            );
            let other_oid = String::from_utf8(git_bytes(
                &f.repo.0,
                &["hash-object", "-w", "--stdin"],
                b"tampered evidence\n",
            ))
            .unwrap();
            let subtree = String::from_utf8(git_bytes(
                &f.repo.0,
                &["mktree"],
                format!(
                    "100644 blob {}\t{size_hex}\n100644 blob {}\t{tags_hex}\n",
                    size_oid.trim(),
                    other_oid.trim()
                )
                .as_bytes(),
            ))
            .unwrap();
            let tree = String::from_utf8(git_bytes(
                &f.repo.0,
                &["mktree"],
                format!("040000 tree {}\tsha256\n", subtree.trim()).as_bytes(),
            ))
            .unwrap();
            let commit = git(
                &f.repo.0,
                &["commit-tree", tree.trim(), "-m", "Synthetic evidence"],
            );
            git(&f.repo.0, &["update-ref", &reference, &commit]);
        }
        if name.contains("after update merge") {
            git(
                &f.repo.0,
                &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
            );
            f.base = if name.contains("another module") {
                std::fs::create_dir_all(f.repo.0.join("other")).unwrap();
                f.repo
                    .commit("other/Cargo.toml", "[package]\nname = \"other\"\n");
                f.repo
                    .commit("other/lib.rs", "pub fn other() -> u8 { 1 }\n")
            } else if name.contains("outside ceiling") {
                std::fs::create_dir_all(f.repo.0.join("outside")).unwrap();
                f.repo
                    .commit("outside/lib.rs", "pub fn outside() -> u8 { 1 }\n")
            } else {
                f.repo
                    .commit("unrelated.rs", &"const UNRELATED: u8 = 0;\n".repeat(4_100))
            };
            git(&f.repo.0, &["checkout", "--quiet", "main"]);
            git(
                &f.repo.0,
                &[
                    "merge",
                    "--quiet",
                    "--no-ff",
                    "--no-gpg-sign",
                    "-m",
                    "Merge synthetic base",
                    &f.base,
                ],
            );
            f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
        }
        let report = f.report(Mode::Enforce);
        if let Some(finding) = finding {
            assert_eq!(report.verdict, Verdict::Fail, "{name}: {}", report.text);
            assert!(report.text.contains(finding), "{name}: {}", report.text);
        } else {
            assert_eq!(report.verdict, Verdict::Pass, "{name}: {}", report.text);
        }
    }
}

fn light_report_for(
    config: &str,
    base_files: &[(&str, &str)],
    changes: &[(&str, &str)],
    scope: &[&str],
) -> Report {
    let mut f = Fixture::build_with(config, base_files);
    for (path, text) in changes {
        if let Some(parent) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(f.repo.0.join(parent)).unwrap();
        }
        f.head = f.repo.commit(path, text);
    }
    let path = format!(".adlc/changes/{ID}/ticket.json"); // adlc-lint-ignore run-data-reference -- The test edits the synthetic run ticket of its fixture.
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["size"] = json!("light");
    ticket["tests"] = json!({"required": false, "skipReason": "light change"});
    ticket["scope"] = json!(scope);
    ticket["steps"] = json!(["plan", "build", "static-checks", "mutation", "review"]);
    f.repo.commit(&path, &ticket.to_string());
    f.head = f
        .repo
        .commit(&format!(".adlc/changes/{ID}/spec.md"), CHECKS_SPEC); // adlc-lint-ignore run-data-reference -- The test commits a synthetic spec to its fixture.
    let mut size = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        json!({"schema": "adlc.run-size/1", "size": "light"})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    size.name = "run-size".into();
    let steps = [
        "build",
        "static-checks",
        "mutation",
        "review",
        "second-opinion",
        "certificate",
    ];
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "review" {
            st.predicate.reviewers.push(Reviewer {
                id: "security".into(),
                model: "synthetic/model".into(),
                confirmed: 1,
                dismissed: 0,
                needs_person: 0,
                follow_ups: 0,
            });
        }
        if st.predicate.step == "certificate" {
            st.predicate.evidence.push(size.clone());
        }
    });
    f.report(Mode::Enforce)
}

#[test]
fn the_gate_counts_only_production_code_for_the_light_level() {
    let data_config = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"dataFiles":["vectors/**/*.jsonl"]}}"#;
    let manifest = "[package]\nname = \"synthetic\"\n";
    let rows: String = (0..200).map(|i| format!("{{\"row\":{i}}}\n")).collect();
    let old_tests: String = (0..80)
        .map(|i| format!("    #[test]\n    fn t{i}() {{ assert_eq!(answer(), 1); }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let old_rust = format!(
        "pub fn answer() -> u8 {{\n    1\n}}\n\n#[cfg(test)]\nmod tests {{\n{old_tests}\n}}\n"
    );
    let new_tests = old_tests.replace("answer(), 1", "answer(), 2");
    let new_rust = format!(
        "pub fn answer() -> u8 {{\n    1\n}}\n\n#[cfg(test)]\nmod tests {{\n{new_tests}\n}}\n"
    );
    for (name, config, base_files, changes, scope) in [
        (
            "data file from the run base",
            data_config,
            vec![("Cargo.toml", manifest)],
            vec![("vectors/rows.jsonl", rows.as_str())],
            vec!["src.rs", "vectors/rows.jsonl"],
        ),
        (
            "inline test module change",
            STANDARD,
            vec![("Cargo.toml", manifest), ("src/lib.rs", old_rust.as_str())],
            vec![("src/lib.rs", new_rust.as_str())],
            vec!["src.rs", "src/lib.rs"],
        ),
        (
            "new file in a new folder",
            STANDARD,
            vec![
                ("Cargo.toml", manifest),
                ("src/keep.js", "export const keep = 1;\n"),
            ],
            vec![("src/new/feature.js", "export const feature = 2;\n")],
            vec!["src.rs", "src/new/feature.js"],
        ),
    ] {
        let report = light_report_for(config, &base_files, &changes, &scope);
        assert_eq!(report.verdict, Verdict::Pass, "{name}: {}", report.text);
        assert!(
            !report.text.contains("recorded run size is below"),
            "{name}: {}",
            report.text
        );
    }
}

#[test]
fn an_older_approval_still_passes_without_a_gated_signal_contract() {
    let r = late_signal_report(STANDARD, "docs/guide.md", &[], BEFORE_CHECKS, |plan, _| {
        vec![entry("approved-plan", plan)]
    });
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn approved_checks_that_match_the_head_spec_pass_contract() {
    let r = approved_checks_report(CHECKS_SPEC, CHECKS_SPEC, AFTER_CHECKS, plan_and_checks);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        !r.text.contains("Plan approved before approvals"),
        "{}",
        r.text
    );
}

#[test]
fn a_check_changed_after_approval_passes_and_the_comment_says_so_contract() {
    let changed = CHECKS_SPEC.replace("Check 1: `cargo test`", "Check 1: `true`");
    let added = format!("{CHECKS_SPEC}Check 2: `true`\n");
    let removed = CHECKS_SPEC.replace("Check 1: `cargo test`\n", "");
    for head in [changed.as_str(), added.as_str(), removed.as_str()] {
        let r = approved_checks_report(CHECKS_SPEC, head, AFTER_CHECKS, plan_and_checks);
        assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
        assert!(r.text.contains(CHECKS_DIFFER), "{}", r.text);
        // An old approval time does not excuse a recorded digest that differs.
        let r = approved_checks_report(CHECKS_SPEC, head, BEFORE_CHECKS, plan_and_checks);
        assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
        assert!(r.text.contains(CHECKS_DIFFER), "{}", r.text);
    }
}

#[test]
fn a_new_approval_without_approved_checks_fails_contract() {
    // Any time that is not an older approval's keeps the entry required.
    for time in [AFTER_CHECKS, "2027-01-01T00:00:00Z", "", "t", "2026-11-12"] {
        let r = approved_checks_report(CHECKS_SPEC, CHECKS_SPEC, time, |plan, _| {
            vec![entry("approved-plan", plan)]
        });
        assert_eq!(r.verdict, Verdict::Fail, "{time}: {}", r.text);
        assert!(r.text.contains(CHECKS_MISSING), "{time}: {}", r.text);
        assert!(
            !r.text.contains("Plan approved before approvals"),
            "{time}: {}",
            r.text
        );
    }
}

#[test]
fn an_older_approval_without_approved_checks_passes_with_a_note_contract() {
    let changed = CHECKS_SPEC.replace("Check 1: `cargo test`", "Check 1: `true`");
    let r = approved_checks_report(CHECKS_SPEC, &changed, BEFORE_CHECKS, |plan, _| {
        vec![entry("approved-plan", plan)]
    });
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(r.text.contains(CHECKS_NOTE), "{}", r.text);
}

const BEFORE_V3: &str = "2026-12-07T23:59:59Z";
const AFTER_V3: &str = "2026-12-08T00:00:00Z";
const PLAN_NOT_COVERED: &str = "Plan approval does not cover the current spec and decisions";

#[test]
fn a_schema_2_plan_digest_passes_only_before_the_cutoff_contract() {
    let r = approved_plan_report(
        CHECKS_SPEC,
        CHECKS_SPEC,
        BEFORE_V3,
        |c| c.hash_v2(),
        plan_and_checks,
    );
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    // Any time that is not before the cutoff needs the schema 3 digest.
    for time in [AFTER_V3, "2027-01-01T00:00:00Z", "", "t", "2026-11-12"] {
        let r = approved_plan_report(
            CHECKS_SPEC,
            CHECKS_SPEC,
            time,
            |c| c.hash_v2(),
            plan_and_checks,
        );
        assert_eq!(r.verdict, Verdict::Fail, "{time}: {}", r.text);
        assert!(r.text.contains(PLAN_NOT_COVERED), "{time}: {}", r.text);
        let r = approved_plan_report(
            CHECKS_SPEC,
            CHECKS_SPEC,
            time,
            |c| c.hash(),
            plan_and_checks,
        );
        assert_eq!(r.verdict, Verdict::Pass, "{time}: {}", r.text);
    }
}

fn with_schema(schema: &'static str) -> impl Fn(String, String) -> Vec<EvidenceRef> {
    move |plan, checks| {
        let mut evidence = plan_and_checks(plan, checks);
        evidence.push(entry("approval-schema", schema.into()));
        evidence
    }
}

#[test]
fn approval_evidence_that_names_its_schema_passes_contract() {
    for time in [BEFORE_V3, AFTER_V3] {
        let r = approved_plan_report(
            CHECKS_SPEC,
            CHECKS_SPEC,
            time,
            |c| c.hash(),
            with_schema("adlc.approval/3"),
        );
        assert_eq!(r.verdict, Verdict::Pass, "{time}: {}", r.text);
    }
    // A named schema 2 digest keeps the cutoff of an unnamed one.
    let r = approved_plan_report(
        CHECKS_SPEC,
        CHECKS_SPEC,
        BEFORE_V3,
        |c| c.hash_v2(),
        with_schema("adlc.approval/2"),
    );
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    let r = approved_plan_report(
        CHECKS_SPEC,
        CHECKS_SPEC,
        AFTER_V3,
        |c| c.hash_v2(),
        with_schema("adlc.approval/2"),
    );
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Plan approval does not cover"),
        "{}",
        r.text
    );
}

#[test]
fn a_digest_of_another_schema_than_the_named_one_fails_contract() {
    for (schema, digest) in [
        (
            "adlc.approval/3",
            (|c: adlc_ticket::approval::Covered| c.hash_v2()) as fn(_) -> _,
        ),
        ("adlc.approval/2", |c| c.hash()),
        ("adlc.approval/x", |c| c.hash()),
        ("other", |c| c.hash()),
    ] {
        let r = approved_plan_report(
            CHECKS_SPEC,
            CHECKS_SPEC,
            BEFORE_V3,
            digest,
            with_schema(schema),
        );
        assert_eq!(r.verdict, Verdict::Fail, "{schema}: {}", r.text);
        assert!(
            r.text.contains("Plan approval does not cover"),
            "{schema}: {}",
            r.text
        );
    }
}

#[test]
fn a_newer_approval_schema_names_the_gate_update_contract() {
    let r = approved_plan_report(
        CHECKS_SPEC,
        CHECKS_SPEC,
        AFTER_V3,
        |c| c.hash(),
        with_schema("adlc.approval/4"),
    );
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains(
            "Approval schema adlc.approval/4 is newer than this gate; update adlc-next on the gate."
        ),
        "{}",
        r.text
    );
    assert!(
        !r.text.contains("Plan approval does not cover"),
        "{}",
        r.text
    );
    assert!(!r.text.contains("ask the owner"), "{}", r.text);
}

#[test]
fn a_tests_change_after_approval_fails_the_gate_contract() {
    // The owner approved other tests fields than the head ticket holds.
    let approved = [
        (false, Some("Copy change only.")),
        (false, None),
        (true, Some("Copy change only.")),
    ];
    for (required, skip_reason) in approved {
        for time in [BEFORE_V3, AFTER_V3] {
            let r = approved_plan_report(
                CHECKS_SPEC,
                CHECKS_SPEC,
                time,
                |mut c| {
                    c.tests = Some(adlc_ticket::approval::Tests {
                        required,
                        skip_reason: skip_reason.map(String::from),
                    });
                    c.hash()
                },
                plan_and_checks,
            );
            assert_eq!(
                r.verdict,
                Verdict::Fail,
                "{required} {skip_reason:?}: {}",
                r.text
            );
            assert!(
                r.text.contains("Plan approval does not cover"),
                "{}",
                r.text
            );
        }
    }
}

#[test]
fn approval_evidence_of_another_shape_fails_contract() {
    let shapes: [fn(String, String) -> Vec<EvidenceRef>; 8] = [
        |plan, checks| {
            vec![
                entry("approved-checks", checks),
                entry("approved-plan", plan),
            ]
        },
        |plan, checks| {
            vec![
                entry("approved-plan", plan),
                entry("approved-checks", checks.clone()),
                entry("approved-checks", checks),
            ]
        },
        |plan, checks| {
            vec![
                entry("approved-plan", plan.clone()),
                entry("approved-checks", checks),
                entry("approved-plan", plan),
            ]
        },
        |plan, checks| vec![entry("approved-plan", plan), entry("other", checks)],
        |_, checks| vec![entry("approved-checks", checks)],
        // The schema entry comes last, after approved-checks, and only once.
        |plan, _| {
            vec![
                entry("approved-plan", plan),
                entry("approval-schema", "adlc.approval/3".into()),
            ]
        },
        |plan, checks| {
            vec![
                entry("approved-plan", plan),
                entry("approval-schema", "adlc.approval/3".into()),
                entry("approved-checks", checks),
            ]
        },
        |plan, checks| {
            vec![
                entry("approved-plan", plan),
                entry("approved-checks", checks),
                entry("approval-schema", "adlc.approval/3".into()),
                entry("approval-schema", "adlc.approval/3".into()),
            ]
        },
    ];
    for time in [AFTER_CHECKS, BEFORE_CHECKS] {
        for shape in shapes {
            let r = approved_checks_report(CHECKS_SPEC, CHECKS_SPEC, time, shape);
            assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
            assert!(
                r.text.contains("Plan approval does not cover"),
                "{}",
                r.text
            );
        }
    }
}

fn express_report(config: &str, policy: Option<&str>) -> Report {
    let mut f = Fixture::new(config);
    if let Some(policy) = policy {
        git(
            &f.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
        );
        let base = f.repo.commit(".adlc/policy.json", policy);
        git(&f.repo.0, &["checkout", "--quiet", "main"]);
        git(&f.repo.0, &["rebase", "--quiet", "--onto", &base, &f.base]);
        f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
        f.base = base;
    }
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = head_covered(&f.repo.0, spec);
    let checks = adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(spec).unwrap());
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    reuse_object_reads(|| {
        f.chain_steps_scoped(&steps, true, true, |_, st| {
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = vec![
                    EvidenceRef {
                        name: "approved-plan".into(),
                        digest: covered.hash(),
                    },
                    EvidenceRef {
                        name: "approved-checks".into(),
                        digest: checks.clone(),
                    },
                ];
            }
        })
    });
    std::fs::write(
        f.repo.0.join(".adlc/config.json"),
        r#"{"gate":{"allowExpress":true}}"#,
    )
    .unwrap();
    let report = f.report(Mode::Enforce);
    if report.verdict != Verdict::Refused {
        // The comment is the Markdown matrix of the report, not its plain text.
        let heading = format!("{}\n### 🧭 ADLC\n", adlc_gate::comment::MARKER);
        let comment = f
            .comments
            .entries
            .borrow()
            .first()
            .map(|comment| comment.body.clone())
            .unwrap_or_default();
        assert!(comment.starts_with(&heading), "{comment}");
        assert!(!report.text.contains("### 🧭"), "{}", report.text);
        if report.verdict == Verdict::Pass {
            assert!(comment.contains("✅ **Passed**\n"), "{comment}");
            assert!(
                comment.contains("| `plan-approval` | ☑️ | Approved automatically |"),
                "{comment}"
            );
        }
    }
    report
}

#[test]
fn express_approval_requires_permission_from_the_trusted_base() {
    let report = express_report(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
        None,
    );
    assert_eq!(report.verdict, Verdict::Fail);
    assert!(report.text.contains("Plan approval by the express lane is not accepted here (gate.allowExpress); a person must approve the plan in a new run."), "{}", report.text);
}

#[test]
fn permitted_express_approval_is_certified_and_disclosed() {
    for (config, policy) in [
        (
            r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"allowExpress":true}}"#,
            None,
        ),
        (
            r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"allowExpress":false},"policy":".adlc/policy.json"}"#,
            Some(r#"{"gate":{"allowExpress":true}}"#),
        ),
    ] {
        let report = express_report(config, policy);
        assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
        assert!(
            report
                .text
                .contains("\nPlan approved by the express lane; no person approved the plan.\n"),
            "{}",
            report.text
        );
    }
}

#[test]
fn non_boolean_allow_express_refuses() {
    let report = express_report(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"allowExpress":"yes"}}"#,
        None,
    );
    assert_eq!(report.verdict, Verdict::Refused);
    assert!(report.text.contains("gate.allowExpress"), "{}", report.text);
}

#[test]
fn last_failed_review_overrides_earlier_pass() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "review");
    let last_review = steps.len() - 2;
    f.chain_steps(&steps, true, |i, st| {
        if i == last_review {
            st.predicate.result = StepResult::Fail;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("review") && r.text.contains("passing"),
        "{}",
        r.text
    );
}

#[test]
fn last_passed_review_supersedes_earlier_failure() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "review");
    let first_review = steps.len() - 3;
    f.chain_steps(&steps, true, |i, st| {
        if i == first_review {
            st.predicate.result = StepResult::Fail;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn a_binary_test_edit_shows_in_the_comment() {
    let mut f = Fixture::standard();
    std::fs::create_dir_all(f.repo.0.join("tests/__tests__")).unwrap();
    let path = "tests/__tests__/snap.bin";
    for bytes in [[0xff, 0x80, 1], [0xff, 0x80, 2]] {
        std::fs::write(f.repo.0.join(path), bytes).unwrap();
        git(&f.repo.0, &["add", "--", path]);
        git(
            &f.repo.0,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic binary test",
            ],
        );
        if bytes[2] == 1 {
            f.first = git(&f.repo.0, &["rev-parse", "HEAD"]);
        } else {
            f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
        }
    }
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains("Tests changed after test-first:") && r.text.contains(path),
        "{}",
        r.text
    );
}

#[test]
fn only_contract_statement_kinds_are_required() {
    let mut f = Fixture::standard();
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    for step in ["plan", "questions", "premortem"] {
        ticket["steps"].as_array_mut().unwrap().push(json!(step));
    }
    f.head = f.repo.commit(&path, &ticket.to_string());
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    let statements: Vec<Statement> = read_chain(&f.repo.0, ID)
        .unwrap()
        .iter()
        .map(|(_, b)| serde_json::from_slice(b).unwrap())
        .collect();
    assert_eq!(
        statements
            .iter()
            .map(|s| s.predicate.step.as_str())
            .collect::<Vec<_>>(),
        STEPS
    );
}

#[test]
fn advisory_check_statements_are_accepted_but_never_required() {
    let mut f = Fixture::standard();
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["signals"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"dependency-change","from":"request","reason":"Synthetic dependency"}));
    ticket["steps"]
        .as_array_mut()
        .unwrap()
        .push(json!("advisory-check"));
    f.head = f.repo.commit(&path, &ticket.to_string());
    // The gate never asks the advisory database, so a run without the statement passes.
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);

    let mut f = Fixture::standard();
    f.head = f.repo.commit(&path, &ticket.to_string());
    let mut steps: Vec<_> = STEPS.to_vec();
    steps.insert(steps.len() - 1, "advisory-check");
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "advisory-check" {
            st.predicate.result = StepResult::NotRun {
                reason: "advisory-check did not run: the advisory database could not be reached"
                    .into(),
            };
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn visual_check_statements_are_accepted_but_never_required() {
    // A run without the opt-in pack, or one whose chain lacks the statement, passes.
    let f = Fixture::standard();
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);

    // A not-run visual-check statement, recorded after static-checks, also passes. The
    // status comment names it, and names a valid waiver of it instead.
    let mut steps: Vec<_> = STEPS.to_vec();
    let at = steps
        .iter()
        .position(|s| *s == "static-checks")
        .map_or(steps.len() - 1, |i| i + 1);
    steps.insert(at, "visual-check");
    let mut waived = steps.clone();
    waived.insert(at + 1, WAIVER_STEP);
    let reason = "The capture command exited with code 3 on the head side.";
    for (name, steps, line) in [
        (
            "not waived",
            &steps,
            format!("Step `visual-check` did not run, and no one waived it. Reason: `{reason}`"),
        ),
        (
            "waived by a person",
            &waived,
            "a person waived it".to_string(),
        ),
    ] {
        let f = Fixture::standard();
        f.chain_steps(steps, true, |_, st| {
            if st.predicate.step == "visual-check" {
                st.predicate.result = StepResult::NotRun {
                    reason: reason.into(),
                };
            }
            if st.predicate.step == WAIVER_STEP {
                st.predicate.evidence = vec![
                    waiver_target(&f.repo.0, ID, "visual-check")
                        .unwrap()
                        .expect("a not-run visual-check to waive")
                        .evidence,
                ];
            }
        });
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Pass, "{name}: {}", r.text);
        assert!(r.text.contains(&line), "{name}: {}", r.text);
        assert!(r.text.contains(reason), "{name}: {}", r.text);
        assert_eq!(
            r.text.matches("`visual-check` did not run").count(),
            1,
            "{name}: {}",
            r.text
        );
    }

    // A stable difference is a finding for the reviewer and the owner, not a gate failure.
    let f = Fixture::standard();
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "visual-check" {
            st.predicate.result = StepResult::NeedsAttention;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn untrusted_names_cannot_add_lines_or_ping_in_comment() {
    let mut f = Fixture::standard();
    let path = format!(".adlc/changes/{ID}/ticket.json");
    let mut ticket: serde_json::Value =
        serde_json::from_slice(&std::fs::read(f.repo.0.join(&path)).unwrap()).unwrap();
    ticket["signals"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"unsafe\n@team `name`","from":"request","reason":"Synthetic name"}));
    f.head = f.repo.commit(&path, &ticket.to_string());
    f.chain_steps(STEPS, true, |_, st| {
        st.predicate.signals.push("certificate\n@team".into())
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    let comments = f.comments.entries.borrow();
    assert_eq!(comments.len(), 1);
    let body = &comments[0].body;
    assert!(
        !body.lines().any(|line| line.starts_with("@team")),
        "{body}"
    );
    assert!(
        !body.contains("@team"),
        "untrusted mentions must be neutralized: {body}"
    );
    assert!(body.contains("`unsafe"), "names must be code spans: {body}");
}

#[test]
fn unknown_statement_kind_is_rejected_without_echoing_it() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "unsafe\n@team");
    f.chain_steps(&steps, true, |_, _| {});
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("Unknown statement step"), "{}", r.text);
    assert!(!r.text.contains("@team"));
}

#[test]
fn clean_base_merge_preserves_pre_merge_statements() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    let original_patch = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().patch_id;
    git(
        &f.repo.0,
        &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
    );
    f.base = f.repo.commit("upstream.md", "# Independent base change\n");
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(
        &f.repo.0,
        &[
            "merge",
            "--quiet",
            "--no-ff",
            "--no-gpg-sign",
            "-m",
            "Merge synthetic base",
            &f.base,
        ],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    assert_eq!(git(&f.repo.0, &["merge-base", &f.base, &f.head]), f.base);
    assert_eq!(
        repo::output(
            &f.repo.0,
            &["merge-base", "--is-ancestor", &f.base, &f.first],
            &[]
        )
        .status
        .code(),
        Some(1)
    );
    assert_eq!(
        subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().patch_id,
        original_patch
    );
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn superseded_build_at_earlier_commit_passes() {
    let mut f = Fixture::standard();
    let built = f.head.clone();
    f.head = f.repo.commit("src.rs", "fn answer() -> u8 { 43 }\n");
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |index, st| {
        if index == 1 {
            st.subject[0].digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn superseded_stale_patch_id_is_ignored() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |index, st| {
        if index == 1 {
            st.subject[0].digest.patch_id = subject(&f.repo.0, &f.first, Some(&f.base))
                .unwrap()
                .patch_id;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn last_build_with_wrong_patch_id_still_fails() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |index, st| {
        if index == 2 {
            st.subject[0].digest.patch_id = subject(&f.repo.0, &f.first, Some(&f.base))
                .unwrap()
                .patch_id;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("build") && r.text.contains("patch"),
        "{}",
        r.text
    );
}

#[test]
fn last_passing_test_first_supersedes_failed_base_subject() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(1, "test-first");
    f.chain_steps(&steps, true, |index, st| {
        if index == 0 {
            st.predicate.result = StepResult::Fail;
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            // An earlier failed attempt cannot dictate the latest subject's tree.
            st.subject[0].digest.git_tree = subject(&f.repo.0, &f.first, None).unwrap().git_tree;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn last_failed_test_first_overrides_prior_pass() {
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(1, "test-first");
    f.chain_steps(&steps, true, |index, st| {
        if index == 1 {
            st.predicate.result = StepResult::Fail;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.exit_code(), 1);
    assert!(
        r.text.contains("Missing passing") && r.text.contains("test-first"),
        "{}",
        r.text
    );
}

/// A run from an older version that froze `tests/behavior.rs`, then froze a revised version
/// again at build. Returns the fixture and the first `test-first` commit.
fn refrozen_fixture() -> (Fixture, String) {
    let mut f = Fixture::standard();
    let old_first = f.first.clone();
    f.first = f.repo.commit(
        "tests/behavior.rs",
        "#[test] fn revised_behavior() { assert!(false); }\n",
    );
    f.head = f.repo.commit("src.rs", "fn answer() -> u8 { 43 }\n");
    (f, old_first)
}

/// The chain of [`refrozen_fixture`], with an older version's `refreeze` evidence on the
/// later `test-first` statement when `evidence` is set.
fn refrozen_chain(f: &Fixture, old_first: &str, evidence: bool) -> Report {
    let evidence = evidence.then(|| {
        let value = json!({"schema":"adlc.refreeze/1","reason":"The fixture put its fake tool inside the checkout.","previous":old_first,"head":f.first,"files":["tests/behavior.rs"],"digest":"sha256:0000000000000000000000000000000000000000000000000000000000000000"});
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            value.to_string().as_bytes(),
        )
        .unwrap();
        evidence.name = "refreeze".into();
        evidence
    });
    let mut steps = STEPS.to_vec();
    steps.insert(1, "test-first");
    f.chain_steps(&steps, true, |index, st| {
        if index == 0 {
            st.subject[0].digest = subject(&f.repo.0, old_first, Some(&f.base)).unwrap();
        }
        if index == 1
            && let Some(evidence) = &evidence
        {
            st.predicate.evidence.push(evidence.clone());
        }
    });
    f.report(Mode::Enforce)
}

#[test]
fn an_old_chain_with_a_second_test_first_passes_with_or_without_its_refreeze_evidence() {
    for evidence in [true, false] {
        let (f, old_first) = refrozen_fixture();
        let r = refrozen_chain(&f, &old_first, evidence);
        assert_eq!(r.verdict, Verdict::Pass, "{evidence}: {}", r.text);
        assert!(!r.text.contains("Frozen"), "{evidence}: {}", r.text);
    }
}

#[test]
fn superseded_statement_identity_is_still_checked() {
    struct HostWithOutsideSigner {
        bad: String,
        calls: RefCell<Vec<String>>,
    }
    impl HostVerifier for HostWithOutsideSigner {
        fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
            self.calls.borrow_mut().push(sha.into());
            Host(if sha == self.bad {
                "outside@elsewhere.org"
            } else {
                "author@example.org"
            })
            .verify(sha)
        }
    }
    let f = Fixture::standard();
    let mut steps = STEPS.to_vec();
    steps.insert(2, "build");
    f.chain_steps(&steps, true, |_, _| {});
    let entries = read_chain(&f.repo.0, ID).unwrap();
    let host = HostWithOutsideSigner {
        bad: entries[1].0.clone(),
        calls: RefCell::new(vec![]),
    };
    let redactor = Secret::new(String::new());
    let r = verify(
        Input {
            base: &f.base,
            head: &f.head,
            pr: 7,
            mode: Some(Mode::Enforce),
            redactor: &redactor,
        },
        &SafeGit(f.repo.0.clone()),
        &host,
        &f.comments,
    );
    assert_eq!(r.exit_code(), 1);
    assert!(r.text.contains("evidence-only"), "{}", r.text);
    assert_eq!(
        *host.calls.borrow(),
        entries
            .iter()
            .map(|(sha, _)| sha.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn rebased_statement_subjects_are_checked() {
    for (name, approval, expected) in [
        ("no approval", None, Verdict::Pass),
        ("patch-bound approval", Some(true), Verdict::Pass),
        ("approval without patch id", Some(false), Verdict::Fail),
    ] {
        let mut f = Fixture::standard();
        if let Some(patch_bound) = approval {
            f.head = f
                .repo
                .commit(&format!(".adlc/changes/{ID}/spec.md"), CHECKS_SPEC);
            let covered = head_covered(&f.repo.0, CHECKS_SPEC);
            let mut steps = vec!["plan-approval"];
            steps.extend_from_slice(STEPS);
            f.chain_steps(&steps, true, |_, statement| {
                if statement.predicate.step == "plan-approval" {
                    if !patch_bound {
                        statement.subject[0].digest = subject(&f.repo.0, &f.head, None).unwrap();
                    }
                    statement.predicate.evidence = vec![entry("approved-plan", covered.hash())];
                }
            });
        } else {
            f.chain(None, None, true);
        }
        let old_head = f.head.clone();
        f.rebase();
        assert_ne!(f.head, old_head, "{name}");
        assert_eq!(
            repo::output(
                &f.repo.0,
                &["merge-base", "--is-ancestor", &old_head, &f.head],
                &[]
            )
            .status
            .code(),
            Some(1),
            "{name}"
        );
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, expected, "{name}: {}", r.text);
        if approval == Some(false) {
            assert!(
                r.text.contains("Wrong subject for `plan-approval`"),
                "{}",
                r.text
            );
        }
    }
}

#[test]
fn clean_rebase_with_pruned_subjects_passes() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    f.rebase();
    f.prune_old_objects();
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

/// A certified pull request whose author resolves a conflict with the default branch, by a
/// merge or a rebase. A mechanical resolution carries the certificate, and the comment names
/// the resolution commit. One with a new line needs a resolution round (contract §9.1,
/// "Conflict resolutions").
#[test]
fn a_conflict_resolution_carries_the_certificate_only_when_it_is_mechanical() {
    const CHANGE: &str = "fn answer() -> u8 { 42 }\n";
    const MAIN: &str = "fn answer() -> u8 { 41 }\n";
    let standard = Fixture::standard();
    for (name, rebase, resolved, verdict, says, extra) in [
        (
            "merge takes the change",
            false,
            CHANGE,
            Verdict::Pass,
            "Certificate carried through conflict resolution at",
            None,
        ),
        (
            "merge takes both sides",
            false,
            "fn answer() -> u8 { 41 }\nfn answer() -> u8 { 42 }\n",
            Verdict::Pass,
            "(mechanical)",
            None,
        ),
        (
            "merge writes a new line",
            false,
            "fn answer() -> u8 { 43 }\n",
            Verdict::Fail,
            "writes new lines, so the certificate does not carry; run adlc-next next",
            None,
        ),
        (
            "rebase takes the change",
            true,
            CHANGE,
            Verdict::Pass,
            "Certificate carried through conflict resolution at",
            None,
        ),
        (
            "rebase writes a new line",
            true,
            "fn answer() -> u8 { 43 }\n",
            Verdict::Fail,
            "merge the default branch instead, then run adlc-next next",
            None,
        ),
        (
            "merge also edits a certified file without a conflict",
            false,
            CHANGE,
            Verdict::Fail,
            "redo the merge with only the conflict resolution",
            Some((
                "tests/behavior.rs",
                "#[test] fn behavior() { assert!(true); }\n",
            )),
        ),
    ] {
        let mut f = standard.copy();
        f.chain(None, None, true);
        let old_base = f.base.clone();
        git(
            &f.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &old_base],
        );
        f.base = f.repo.commit("src.rs", MAIN);
        git(&f.repo.0, &["checkout", "--quiet", "main"]);
        let started = if rebase {
            repo::output(
                &f.repo.0,
                &["rebase", "--quiet", "--onto", &f.base, &old_base],
                &[],
            )
        } else {
            repo::output(
                &f.repo.0,
                &["merge", "--quiet", "--no-ff", "--no-edit", "synthetic-base"],
                &[],
            )
        };
        assert!(!started.status.success(), "{name}: the two conflict");
        std::fs::write(f.repo.0.join("src.rs"), resolved).unwrap();
        git(&f.repo.0, &["add", "--", "src.rs"]);
        if let Some((path, text)) = extra {
            std::fs::write(f.repo.0.join(path), text).unwrap();
            git(&f.repo.0, &["add", "--", path]);
        }
        if rebase {
            git(
                &f.repo.0,
                &["-c", "core.editor=true", "rebase", "--continue"],
            );
        } else {
            git(&f.repo.0, &["commit", "--quiet", "--no-edit"]);
        }
        f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, verdict, "{name}: {}", r.text);
        assert!(r.text.contains(says), "{name}: {}", r.text);
        if verdict == Verdict::Pass {
            assert!(
                r.text.contains(&format!(
                    "carried through conflict resolution at `{}` (mechanical)",
                    f.head
                )),
                "{name}: {}",
                r.text
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn failed_verbatim_patch_id_names_git_upgrade() {
    const CHILD: &str = "ADLC_GATE_OLD_GIT_CHILD";
    const MARKER: &str = "ADLC_GATE_SHIM_MARKER";
    if std::env::var_os(CHILD).is_some() {
        let mut f = Fixture::standard();
        f.chain(None, None, true);
        f.rebase();
        // The fixture also computes patch ids. Fail git only for the gate.
        std::fs::write(std::env::var_os(MARKER).unwrap(), "").unwrap();
        let r = f.report(Mode::Enforce);
        assert_eq!(r.exit_code(), 1, "{}", r.text);
        assert!(
            r.text.contains("Cannot read git objects (patch-id)."),
            "{}",
            r.text
        );
        let next = r
            .text
            .lines()
            .find_map(|line| line.strip_prefix("- Cannot read git objects (patch-id). "))
            .expect(&r.text);
        assert_eq!(next, "Upgrade git to 2.39 or later, then retry verify.");
        assert!(!next.to_ascii_lowercase().contains("fetch"), "{}", r.text);
        return;
    }
    // Keep the shim outside the checkout and isolate PATH from parallel tests.
    let tools = Repo::empty();
    let marker = tools.0.join("shim-on");
    let actual = adlc_evidence::git_read_command(&tools.0)
        .unwrap()
        .get_program()
        .to_owned();
    let script = format!(
        "#!/bin/sh\nprevious=\nfor arg do\n  if [ -e '{}' ] && [ \"$previous\" = patch-id ] && [ \"$arg\" = --verbatim ]; then\n    echo 'error: unknown option verbatim' >&2\n    exit 129\n  fi\n  previous=$arg\ndone\nexec '{}' \"$@\"\n",
        marker.display(),
        std::path::Path::new(&actual).display()
    );
    repo::write_executable(&tools.0.join("git"), &script, 0o755);
    let path = std::env::join_paths(
        std::iter::once(tools.0.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "gate::failed_verbatim_patch_id_names_git_upgrade",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env(MARKER, &marker)
        .env("PATH", path);
    let out = repo::run_command(&mut child, &[], repo::command::ISOLATED_TIMEOUT).unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed;"));
}

#[cfg(unix)]
#[test]
fn other_verbatim_patch_id_failure_names_generic_next_action() {
    const CHILD: &str = "ADLC_GATE_FAILING_GIT_CHILD";
    const MARKER: &str = "ADLC_GATE_SHIM_MARKER";
    if std::env::var_os(CHILD).is_some() {
        let mut f = Fixture::standard();
        f.chain(None, None, true);
        f.rebase();
        // The fixture also computes patch ids. Fail git only for the gate.
        std::fs::write(std::env::var_os(MARKER).unwrap(), "").unwrap();
        let r = f.report(Mode::Enforce);
        assert_eq!(r.exit_code(), 1, "{}", r.text);
        let next = r
            .text
            .lines()
            .find_map(|line| line.split_once("(patch-id). ").map(|(_, next)| next))
            .expect(&r.text);
        assert_eq!(
            next,
            "Check the clone and fetch the required objects, then retry verify."
        );
        return;
    }
    // Keep the shim outside the checkout and isolate PATH from parallel tests.
    let tools = Repo::empty();
    let marker = tools.0.join("shim-on");
    let actual = adlc_evidence::git_read_command(&tools.0)
        .unwrap()
        .get_program()
        .to_owned();
    let script = format!(
        "#!/bin/sh\nprevious=\nfor arg do\n  if [ -e '{}' ] && [ \"$previous\" = patch-id ] && [ \"$arg\" = --verbatim ]; then\n    exit 1\n  fi\n  previous=$arg\ndone\nexec '{}' \"$@\"\n",
        marker.display(),
        std::path::Path::new(&actual).display()
    );
    repo::write_executable(&tools.0.join("git"), &script, 0o755);
    let path = std::env::join_paths(
        std::iter::once(tools.0.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "gate::other_verbatim_patch_id_failure_names_generic_next_action",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env(MARKER, &marker)
        .env("PATH", path);
    let out = repo::run_command(&mut child, &[], repo::command::ISOLATED_TIMEOUT).unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed;"));
}

#[test]
fn a_test_edit_after_a_rebase_shows_in_the_comment() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    f.rebase();
    f.head = f
        .repo
        .commit("tests/behavior.rs", "#[test] fn behavior() {}\n");
    let r = f.report(Mode::Enforce);
    assert!(
        r.text.contains("Tests changed after test-first:") && r.text.contains("tests/behavior.rs"),
        "{}",
        r.text
    );
}

#[test]
fn rewritten_test_first_after_rebase_fails() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    f.rewrite_first();
    f.rebase();
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Wrong subject for `test-first`"),
        "{}",
        r.text
    );
}

#[test]
fn rebase_requires_recorded_patch_id() {
    let mut f = Fixture::standard();
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "test-first" {
            st.subject[0].digest.patch_id = None;
        }
    });
    f.rebase();
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Wrong subject for `test-first`"),
        "{}",
        r.text
    );
}

#[test]
fn hidden_author_edits_last_bot_marker_on_second_run() {
    let mut f = Fixture::standard();
    f.comments.hidden_author = true;
    f.chain(None, None, true);
    f.comments.entries.borrow_mut().push(Comment {
        id: 9,
        author: "earlier-ci[bot]".into(),
        bot: true,
        body: adlc_gate::comment::MARKER.into(),
    });
    assert_eq!(f.report(Mode::Enforce).verdict, Verdict::Pass);
    // Add a later eligible comment; the next run must edit this one, not the first.
    f.comments.entries.borrow_mut().push(Comment {
        id: 10,
        author: "synthetic-ci[bot]".into(),
        bot: true,
        body: adlc_gate::comment::MARKER.into(),
    });
    assert_eq!(f.report(Mode::Enforce).verdict, Verdict::Pass);
    assert_eq!(*f.comments.calls.borrow(), ["PATCH", "PATCH"]);
    let entries = f.comments.entries.borrow();
    assert!(entries[0].body.contains("✅ **Passed**"));
    assert!(entries[1].body.contains("✅ **Passed**"));
}

#[test]
fn hidden_author_creates_then_edits_same_comment() {
    let mut f = Fixture::standard();
    f.comments.hidden_author = true;
    f.chain(None, None, true);
    assert_eq!(f.report(Mode::Enforce).verdict, Verdict::Pass);
    assert_eq!(f.report(Mode::Enforce).verdict, Verdict::Pass);
    assert_eq!(*f.comments.calls.borrow(), ["POST", "PATCH"]);
    assert_eq!(f.comments.entries.borrow().len(), 1);
}

#[test]
fn hidden_author_skips_human_marker() {
    let comments = FakeComments {
        hidden_author: true,
        ..Default::default()
    };
    comments.entries.borrow_mut().push(Comment {
        id: 9,
        author: "synthetic-human".into(),
        bot: false,
        body: adlc_gate::comment::MARKER.into(),
    });
    adlc_gate::comment::upsert(&comments, 7, "new status").unwrap();
    assert_eq!(*comments.calls.borrow(), ["POST"]);
    assert_eq!(
        comments.entries.borrow()[0].body,
        adlc_gate::comment::MARKER
    );
}

#[test]
fn hidden_author_skips_user_named_like_bot() {
    let comments = FakeComments {
        hidden_author: true,
        ..Default::default()
    };
    comments.entries.borrow_mut().push(Comment {
        id: 9,
        author: "synthetic-ci[bot]".into(),
        bot: false,
        body: adlc_gate::comment::MARKER.into(),
    });
    comments.entries.borrow_mut().push(Comment {
        id: 10,
        author: "synthetic-app".into(),
        bot: true,
        body: adlc_gate::comment::MARKER.into(),
    });
    adlc_gate::comment::upsert(&comments, 7, "new status").unwrap();
    assert_eq!(*comments.calls.borrow(), ["POST"]);
    assert_eq!(
        comments.entries.borrow()[0].body,
        adlc_gate::comment::MARKER
    );
    assert_eq!(
        comments.entries.borrow()[1].body,
        adlc_gate::comment::MARKER
    );
}

#[test]
fn comment_failure_keeps_enforce_pass_and_scrubs_error() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    let redactor = ["synthetic", "-private-value"].concat();
    f.comments.failure = Some(format!("Comment request failed: {redactor}"));
    let r = f.run(
        Mode::Enforce,
        &Host("author@example.org"),
        &Secret::new(redactor.clone()),
    );
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert_eq!(r.exit_code(), 0);
    assert!(
        r.text.contains("Cannot update status comment") && r.text.contains("***"),
        "{}",
        r.text
    );
    assert!(r.text.ends_with("Retry the comment request."), "{}", r.text);
    assert!(!r.text.contains(&redactor));
}

#[test]
fn comment_failure_keeps_enforce_fail_and_warn_and_reports_error() {
    let mut f = Fixture::standard();
    f.chain(Some("review"), None, true);
    f.comments.failure = Some("Synthetic comment failure".into());
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "enforce: {}", r.text);
    assert_eq!(r.exit_code(), 1, "enforce: {}", r.text);
    assert!(
        r.text.contains("Missing passing `review`"),
        "enforce: {}",
        r.text
    );
    assert!(
        r.text.contains("Cannot update status comment"),
        "enforce: {}",
        r.text
    );
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Warn, "warn: {}", r.text);
    assert_eq!(r.exit_code(), 0, "warn: {}", r.text);
    assert!(
        r.text.contains("Missing passing `review`") && r.text.contains("Synthetic comment failure"),
        "warn: {}",
        r.text
    );
}

#[test]
fn refusal_makes_no_comment_calls() {
    let f = Fixture::new("{");
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Refused);
    assert!(f.comments.calls.borrow().is_empty());
    assert_eq!(*f.comments.reads.borrow(), 0);
}

#[test]
fn a_restored_mode_change_shows_in_the_comment() {
    let mut f = Fixture::standard();
    git(
        &f.repo.0,
        &["update-index", "--chmod=+x", "tests/behavior.rs"],
    );
    f.commit_index();
    git(
        &f.repo.0,
        &["update-index", "--chmod=-x", "tests/behavior.rs"],
    );
    f.commit_index();
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains("Tests changed after test-first:") && r.text.contains("tests/behavior.rs"),
        "{}",
        r.text
    );
}

#[test]
fn unrelated_history_changes_pass() {
    let mut f = Fixture::standard();
    for index in 0..16 {
        f.head = f
            .repo
            .commit("unrelated.txt", &format!("Synthetic revision {index}\n"));
    }
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn test_path_glob_characters_are_literal() {
    let mut f = Fixture::standard();
    f.first = f.repo.commit(
        "tests/[ab].rs",
        "#[test] fn literal() { assert!(false); }\n",
    );
    f.head = f.repo.commit("tests/a.rs", "#[test] fn unrelated() {}\n");
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    f.head = f.repo.commit("tests/[ab].rs", "#[test] fn literal() {}\n");
    let r = f.report(Mode::Enforce);
    assert!(
        r.text.contains("Tests changed after test-first:") && r.text.contains("tests/[ab].rs"),
        "{}",
        r.text
    );
}

#[test]
fn frozen_history_uses_one_diff_tree_call() {
    const CHILD: &str = "ADLC_GATE_TRACE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let mut f = Fixture::standard();
        for index in 0..12 {
            f.head = f
                .repo
                .commit("unrelated.txt", &format!("Synthetic revision {index}\n"));
        }
        f.chain(None, None, true);
        std::fs::write(std::env::var_os("GIT_TRACE2_EVENT").unwrap(), "").unwrap();
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
        return;
    }
    let home = Repo::new();
    let trace = home.0.join("trace.jsonl");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "gate::frozen_history_uses_one_diff_tree_call",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("GIT_TRACE2_EVENT", &trace);
    let out = repo::run_command(&mut child, &[], repo::command::ISOLATED_TIMEOUT).unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    adlc_conformance::test_env::assert_ran_one_test(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed;"));
    let events: Vec<serde_json::Value> = std::fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let calls: Vec<_> = events
        .iter()
        .filter(|e| e["event"] == "start")
        .filter_map(|e| e["argv"].as_array())
        .filter(|args| args.iter().any(|a| a == "diff-tree"))
        .collect();
    assert_eq!(
        calls.len(),
        1,
        "frozen history must use one batched diff-tree call"
    );
    for arg in [
        "--literal-pathspecs",
        "--stdin",
        "-z",
        "-r",
        "--raw",
        "--no-renames",
    ] {
        assert!(
            calls[0].iter().any(|a| a == arg),
            "missing {arg}: {:?}",
            calls[0]
        );
    }
    for path in ["tests/behavior.rs", ".adlc/config.json"] {
        assert!(
            !calls[0].iter().any(|a| a == path),
            "frozen paths must be filtered in Rust, not passed in argv: {:?}",
            calls[0]
        );
    }
}

#[test]
fn whitespace_rewrite_with_old_subject_present_fails() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    let old_patch = subject(&f.repo.0, &f.first, Some(&f.base))
        .unwrap()
        .patch_id;
    f.rewrite_first_with("#[test] fn behavior() {    assert!(false); }\n");
    f.rebase();
    let candidate = git(&f.repo.0, &["rev-parse", "HEAD^"]);
    // The subject patch id is whitespace-exact, so the rewrite has a new one.
    assert_ne!(
        subject(&f.repo.0, &candidate, Some(&f.base))
            .unwrap()
            .patch_id,
        old_patch
    );
    assert!(
        repo::output(&f.repo.0, &["cat-file", "-e", &f.first], &[])
            .status
            .success()
    );
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Wrong subject for `test-first`"),
        "{}",
        r.text
    );
}

#[test]
fn whitespace_rewrite_with_pruned_subject_fails() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    f.rewrite_first_with("#[test] fn behavior() {    assert!(false); }\n");
    f.rebase();
    f.prune_old_objects();
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Wrong subject for `test-first`"),
        "{}",
        r.text
    );
}

#[test]
fn whitespace_only_rewrite_of_head_fails() {
    let mut f = Fixture::standard();
    f.chain(None, None, true);
    let old_head = f.head.clone();
    git(&f.repo.0, &["reset", "--quiet", "--hard", &f.first]);
    f.head = f.repo.commit("src.rs", "fn answer() -> u8 {  42 }\n");
    // Prune the old head, so that only the signed patch id binds the subject.
    git(&f.repo.0, &["reflog", "expire", "--expire=now", "--all"]);
    git(&f.repo.0, &["prune", "--expire=now"]);
    assert!(
        !repo::output(&f.repo.0, &["cat-file", "-e", &old_head], &[])
            .status
            .success()
    );
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Missing or different patch id"),
        "{}",
        r.text
    );
}

/// Merges a branch that forks before `test-first`. Each edit writes a file, or
/// removes it for `None`, in its own commit.
fn merge_side_branch(f: &mut Fixture, edits: &[(&str, Option<&str>)]) {
    git(
        &f.repo.0,
        &["checkout", "--quiet", "--detach", &format!("{}^", f.first)],
    );
    for (path, content) in edits {
        if let Some(content) = content {
            if let Some(parent) = std::path::Path::new(path).parent() {
                std::fs::create_dir_all(f.repo.0.join(parent)).unwrap();
            }
            std::fs::write(f.repo.0.join(path), content).unwrap();
            git(&f.repo.0, &["add", "--", path]);
            git(
                &f.repo.0,
                &[
                    "commit",
                    "--quiet",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic side change",
                ],
            );
        } else {
            git(&f.repo.0, &["rm", "--quiet", "--", path]);
            git(
                &f.repo.0,
                &[
                    "commit",
                    "--quiet",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic removal",
                ],
            );
        }
    }
    let side = git(&f.repo.0, &["rev-parse", "HEAD"]);
    git(&f.repo.0, &["checkout", "--quiet", "main"]);
    git(
        &f.repo.0,
        &[
            "merge",
            "--quiet",
            "--no-ff",
            "--no-gpg-sign",
            "-m",
            "Merge synthetic side branch",
            &side,
        ],
    );
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    assert_eq!(
        repo::output(
            &f.repo.0,
            &["merge-base", "--is-ancestor", &f.first, &side],
            &[]
        )
        .status
        .code(),
        Some(1)
    );
}

#[test]
fn a_test_edit_on_a_side_branch_shows_in_the_comment() {
    let mut f = Fixture::standard();
    merge_side_branch(
        &mut f,
        &[
            ("tests/behavior.rs", Some("#[test] fn behavior() {}\n")),
            ("tests/behavior.rs", None),
        ],
    );
    assert_eq!(
        git(
            &f.repo.0,
            &["rev-parse", &format!("{}:tests/behavior.rs", f.head)]
        ),
        git(
            &f.repo.0,
            &["rev-parse", &format!("{}:tests/behavior.rs", f.first)]
        )
    );
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains("Tests changed after test-first:"),
        "{}",
        r.text
    );
}

#[test]
fn side_branch_before_test_first_without_frozen_edits_passes() {
    let mut f = Fixture::standard();
    merge_side_branch(&mut f, &[("notes.md", Some("# Synthetic notes\n"))]);
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn side_branch_that_writes_the_frozen_content_passes() {
    let mut f = Fixture::standard();
    merge_side_branch(
        &mut f,
        &[(
            "tests/behavior.rs",
            Some("#[test] fn behavior() { assert!(false); }\n"),
        )],
    );
    f.chain(None, None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn rebase_finds_matching_patch_among_other_commits() {
    let mut f = Fixture::standard();
    f.head = f.repo.commit("extra.txt", "Synthetic extra change\n");
    f.chain(None, None, true);
    f.rebase();
    let candidates = git(
        &f.repo.0,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            &f.head,
            &format!("^{}", f.base),
        ],
    );
    let patch = subject(&f.repo.0, &f.first, Some(&f.base))
        .unwrap()
        .patch_id;
    let matches: Vec<_> = candidates
        .lines()
        .map(|sha| subject(&f.repo.0, sha, Some(&f.base)).unwrap().patch_id == patch)
        .collect();
    assert_eq!(matches, [false, true, false, false]);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

#[test]
fn pruned_rebase_duplicate_patch_uses_earliest_candidate() {
    let mut f = Fixture::standard();
    let source = f.head.clone();
    git(&f.repo.0, &["reset", "--hard", &f.first]);
    f.repo
        .commit("tests/behavior.rs", "#[test] fn behavior() {}\n");
    let duplicate = f.repo.commit(
        "tests/behavior.rs",
        "#[test] fn behavior() { assert!(false); }\n",
    );
    assert_eq!(
        subject(&f.repo.0, &duplicate, Some(&f.base))
            .unwrap()
            .patch_id,
        subject(&f.repo.0, &f.first, Some(&f.base))
            .unwrap()
            .patch_id
    );
    git(&f.repo.0, &["cherry-pick", &source]);
    f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
    f.chain(None, None, true);
    f.rebase();
    f.prune_old_objects();
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains("Tests changed after test-first:") && r.text.contains("tests/behavior.rs"),
        "{}",
        r.text
    );
    assert!(!r.text.contains("Wrong subject"), "{}", r.text);
}

#[test]
fn hidden_author_prefers_last_github_actions_marker() {
    let comments = FakeComments {
        hidden_author: true,
        ..Default::default()
    };
    for (id, author, bot) in [
        (8, "github-actions[bot]", true),
        (9, "github-actions[bot]", true),
        (10, "synthetic-ci[bot]", true),
        (11, "github-actions[bot]", false),
    ] {
        comments.entries.borrow_mut().push(Comment {
            id,
            author: author.into(),
            bot,
            body: adlc_gate::comment::MARKER.into(),
        });
    }
    adlc_gate::comment::upsert(&comments, 7, "new status").unwrap();
    assert_eq!(*comments.calls.borrow(), ["PATCH"]);
    assert_eq!(*comments.edited.borrow(), [9]);
    let entries = comments.entries.borrow();
    assert_eq!(entries[1].body, "new status");
    for index in [0, 2, 3] {
        assert_eq!(entries[index].body, adlc_gate::comment::MARKER);
    }
}

#[test]
fn hidden_author_creates_comment_after_edit_failure() {
    let comments = FakeComments {
        hidden_author: true,
        fail_edit: true,
        ..Default::default()
    };
    comments.entries.borrow_mut().push(Comment {
        id: 9,
        author: "synthetic-ci[bot]".into(),
        bot: true,
        body: adlc_gate::comment::MARKER.into(),
    });
    adlc_gate::comment::upsert(&comments, 7, "new status").unwrap();
    assert_eq!(*comments.calls.borrow(), ["PATCH", "POST"]);
    assert_eq!(*comments.edited.borrow(), [9]);
    let entries = comments.entries.borrow();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].body, adlc_gate::comment::MARKER);
    assert_eq!(entries[1].body, "new status");
}

#[test]
fn hidden_author_tries_other_bot_after_denied_github_actions_edit() {
    let comments = FakeComments {
        hidden_author: true,
        edit_failures: vec![(9, 403)],
        ..Default::default()
    };
    for (id, author) in [(9, "github-actions[bot]"), (10, "synthetic-ci[bot]")] {
        comments.entries.borrow_mut().push(Comment {
            id,
            author: author.into(),
            bot: true,
            body: adlc_gate::comment::MARKER.into(),
        });
    }
    adlc_gate::comment::upsert(&comments, 7, "new status").unwrap();
    assert_eq!(*comments.calls.borrow(), ["PATCH", "PATCH"]);
    assert_eq!(*comments.edited.borrow(), [9, 10]);
    let entries = comments.entries.borrow();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].body, adlc_gate::comment::MARKER);
    assert_eq!(entries[1].body, "new status");
}

#[test]
fn hidden_author_creates_once_after_all_eligible_edits_are_denied() {
    let comments = FakeComments {
        hidden_author: true,
        edit_failures: vec![(8, 403), (9, 404), (10, 403), (11, 404)],
        ..Default::default()
    };
    for (id, author) in [
        (8, "github-actions[bot]"),
        (9, "github-actions[bot]"),
        (10, "synthetic-ci[bot]"),
        (11, "synthetic-ci[bot]"),
    ] {
        comments.entries.borrow_mut().push(Comment {
            id,
            author: author.into(),
            bot: true,
            body: adlc_gate::comment::MARKER.into(),
        });
    }
    adlc_gate::comment::upsert(&comments, 7, "new status").unwrap();
    assert_eq!(
        *comments.calls.borrow(),
        ["PATCH", "PATCH", "PATCH", "PATCH", "POST"]
    );
    assert_eq!(*comments.edited.borrow(), [9, 8, 11, 10]);
    let entries = comments.entries.borrow();
    assert_eq!(entries.len(), 5);
    for entry in &entries[..4] {
        assert_eq!(entry.body, adlc_gate::comment::MARKER);
    }
    assert_eq!(entries[4].body, "new status");
}

#[test]
fn hidden_author_returns_server_edit_error_without_creating() {
    let comments = FakeComments {
        hidden_author: true,
        edit_failures: vec![(9, 500)],
        ..Default::default()
    };
    for (id, author) in [(9, "github-actions[bot]"), (10, "synthetic-ci[bot]")] {
        comments.entries.borrow_mut().push(Comment {
            id,
            author: author.into(),
            bot: true,
            body: adlc_gate::comment::MARKER.into(),
        });
    }
    let error = adlc_gate::comment::upsert(&comments, 7, "new status").unwrap_err();
    assert_eq!(
        error.message,
        "GitHub returned HTTP 500; check access and retry."
    );
    assert_eq!(error.next, "Create a new comment.");
    assert_eq!(*comments.calls.borrow(), ["PATCH"]);
    assert_eq!(*comments.edited.borrow(), [9]);
    let entries = comments.entries.borrow();
    assert_eq!(entries.len(), 2);
    for entry in entries.iter() {
        assert_eq!(entry.body, adlc_gate::comment::MARKER);
    }
}

#[test]
fn a_test_replaced_by_a_directory_keeps_the_other_findings() {
    let mut f = Fixture::standard();
    std::fs::remove_file(f.repo.0.join("tests/behavior.rs")).unwrap();
    std::fs::create_dir(f.repo.0.join("tests/behavior.rs")).unwrap();
    std::fs::write(
        f.repo.0.join("tests/behavior.rs/child.rs"),
        "// Synthetic child\n",
    )
    .unwrap();
    git(&f.repo.0, &["add", "--all", "--", "tests"]);
    f.commit_index();
    f.chain(Some("review"), None, true);
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text.contains("Tests changed after test-first:") && r.text.contains("tests/behavior.rs"),
        "{}",
        r.text
    );
    assert!(r.text.contains("Missing passing `review`"), "{}", r.text);
}

/// How a synthetic mutation statement relates to the build and the head.
#[derive(Clone, Copy, PartialEq)]
enum Mutation {
    /// Covers the head, and its evidence names the static-checks tree.
    Covers,
    /// Covers the head, but has no mutation evidence.
    NoEvidence,
    /// Covers the head, but its evidence names a different tree.
    OtherBase,
    /// Names the build tree, not the head.
    Stale,
}

/// Build and static-checks name `built`; the commits after it are `late`.
fn stale_after_mutation(
    late: &[(&str, Option<&str>)],
    steps: &[&str],
    mutation: Mutation,
) -> Report {
    stale_after_mutation_in(Fixture::standard(), late, steps, mutation)
}

fn stale_after_mutation_in(
    mut f: Fixture,
    late: &[(&str, Option<&str>)],
    steps: &[&str],
    mutation: Mutation,
) -> Report {
    let built = f.head.clone();
    for (path, content) in late {
        f.head = match content {
            Some(content) => f.repo.commit(path, content),
            None => {
                git(&f.repo.0, &["rm", "--quiet", "--", path]);
                git(
                    &f.repo.0,
                    &["commit", "--quiet", "--no-gpg-sign", "-m", "Remove file"],
                );
                git(&f.repo.0, &["rev-parse", "HEAD"])
            }
        };
    }
    let built_digest = subject(&f.repo.0, &built, Some(&f.base)).unwrap();
    let base = match mutation {
        Mutation::OtherBase => git(&f.repo.0, &["rev-parse", &format!("{}^{{tree}}", f.head)]),
        _ => built_digest.git_tree.clone(),
    };
    let mut evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        json!({"selected":1,"run":1,"carriedOver":0,"ms":1,"skipped":{},"staticCheckBase":base})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    evidence.name = "mutation".into();
    f.chain_steps(steps, true, |_, st| {
        let step = st.predicate.step.as_str();
        if matches!(step, "build" | "static-checks")
            || (step == "mutation" && mutation == Mutation::Stale)
        {
            st.subject[0].digest = built_digest.clone();
        }
        if step == "mutation" && mutation != Mutation::NoEvidence {
            st.predicate.evidence.push(evidence.clone());
        }
    });
    f.report(Mode::Enforce)
}

fn assert_stale(report: &Report, steps: &[&str]) {
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    for step in steps {
        assert!(
            report.text.contains("Missing or different patch id")
                && report.text.contains(&format!("`{step}`")),
            "{step}: {}",
            report.text
        );
    }
}

const LATE_TEST: (&str, Option<&str>) = (
    "tests/extra.rs",
    Some("#[test] fn extra() { assert!(true); }\n"),
);

#[test]
fn test_added_after_build_passes_when_mutation_checked_final_tree() {
    let report = stale_after_mutation(&[LATE_TEST], STEPS, Mutation::Covers);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    let report = stale_after_mutation(
        &[(
            "tests/behavior.rs",
            Some(
                "#[test] fn behavior() { assert!(false); }\n#[test] fn more() { assert!(false); }\n",
            ),
        )],
        STEPS,
        Mutation::Covers,
    );
    assert!(
        !report.text.contains("Missing or different patch id"),
        "{}",
        report.text
    );
}

const FROZEN_TEST: &str = "#[test] fn behavior() { assert!(false); }\n";
const MORE_TEST: &str = "#[test] fn more() { assert!(false); }\n";

fn assert_changed_test(report: &Report) {
    assert!(
        report.text.contains("Tests changed after test-first:")
            && report.text.contains("tests/behavior.rs"),
        "{}",
        report.text
    );
}

#[test]
fn run_owned_test_grown_at_mutation_passes_verify() {
    // Added after the frozen lines, and between them.
    for grown in [
        format!("{FROZEN_TEST}{MORE_TEST}"),
        format!("{MORE_TEST}{FROZEN_TEST}"),
    ] {
        let report = stale_after_mutation(
            &[("tests/behavior.rs", Some(&grown))],
            STEPS,
            Mutation::Covers,
        );
        assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    }
    // Two mutation rounds that each add a test.
    let twice = format!("{FROZEN_TEST}{MORE_TEST}#[test] fn again() {{ assert!(false); }}\n");
    let report = stale_after_mutation(
        &[
            (
                "tests/behavior.rs",
                Some(&format!("{FROZEN_TEST}{MORE_TEST}")),
            ),
            ("tests/behavior.rs", Some(&twice)),
        ],
        STEPS,
        Mutation::Covers,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

#[test]
fn run_owned_test_with_a_changed_line_shows_in_the_comment() {
    for changed in [
        format!("#[test] fn behavior() {{ assert!(true); }}\n{MORE_TEST}"),
        MORE_TEST.to_string(),
    ] {
        let report = stale_after_mutation(
            &[("tests/behavior.rs", Some(&changed))],
            STEPS,
            Mutation::Covers,
        );
        assert_changed_test(&report);
    }
    // A commit that changes a frozen line fails even when a later commit only adds.
    let report = stale_after_mutation(
        &[
            ("tests/behavior.rs", Some(MORE_TEST)),
            (
                "tests/behavior.rs",
                Some(&format!("{FROZEN_TEST}{MORE_TEST}")),
            ),
        ],
        STEPS,
        Mutation::Covers,
    );
    assert_changed_test(&report);
}

#[test]
fn run_owned_test_grown_without_a_passing_mutation_shows_in_the_comment() {
    let grown = format!("{FROZEN_TEST}{MORE_TEST}");
    // The mutation statement names the build tree, which lacks the added test.
    let report = stale_after_mutation(
        &[("tests/behavior.rs", Some(&grown))],
        STEPS,
        Mutation::Stale,
    );
    assert_changed_test(&report);
    // No mutation statement at all.
    let steps = [
        "test-first",
        "build",
        "static-checks",
        "review",
        "certificate",
    ];
    let report = stale_after_mutation(
        &[("tests/behavior.rs", Some(&grown))],
        &steps,
        Mutation::Covers,
    );
    assert_changed_test(&report);
}

#[test]
fn base_test_grown_at_mutation_passes_verify() {
    let at_base = "#[test] fn base() { assert!(true); }\n";
    // Each row: the test at mutation, and whether the comment names it.
    for (late, named) in [
        (format!("{at_base}{FROZEN_TEST}{MORE_TEST}"), false),
        (format!("{at_base}{MORE_TEST}{FROZEN_TEST}"), false),
        (format!("{FROZEN_TEST}{MORE_TEST}"), true),
        (
            format!(
                "{}{FROZEN_TEST}{MORE_TEST}",
                at_base.replace("true", "false")
            ),
            true,
        ),
    ] {
        let mut f = Fixture::standard();
        // Rebuild the branch so that the base already holds the test that test-first edits.
        let old_head = f.head.clone();
        let ticket = format!("{}^", f.first);
        git(&f.repo.0, &["checkout", "--quiet", "--detach", &f.base]);
        std::fs::create_dir_all(f.repo.0.join("tests")).unwrap();
        f.base = f.repo.commit("tests/behavior.rs", at_base);
        git(&f.repo.0, &["cherry-pick", &ticket]);
        f.first = f
            .repo
            .commit("tests/behavior.rs", &format!("{at_base}{FROZEN_TEST}"));
        git(&f.repo.0, &["cherry-pick", &old_head]);
        git(&f.repo.0, &["checkout", "--quiet", "-B", "main"]);
        f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
        let report = stale_after_mutation_in(
            f,
            &[("tests/behavior.rs", Some(&late))],
            STEPS,
            Mutation::Covers,
        );
        if named {
            assert_changed_test(&report);
        } else {
            assert_eq!(report.verdict, Verdict::Pass, "{late}: {}", report.text);
            assert!(
                !report.text.contains("Tests changed after test-first"),
                "{late}: {}",
                report.text
            );
        }
    }
}

#[test]
fn non_test_file_after_build_still_fails_verify() {
    for late in [
        ("notes.md", Some("# Late note\n")),
        ("src.rs", Some("fn answer() -> u8 { 43 }\n")),
    ] {
        let report = stale_after_mutation(&[LATE_TEST, late], STEPS, Mutation::Covers);
        assert_stale(&report, &["build", "static-checks"]);
    }
}

#[test]
fn deleted_test_after_build_still_fails_verify() {
    let report = stale_after_mutation(&[("tests/behavior.rs", None)], STEPS, Mutation::Covers);
    assert_stale(&report, &["build", "static-checks"]);
}

#[test]
fn test_after_build_fails_verify_without_mutation_proof() {
    for mutation in [Mutation::NoEvidence, Mutation::OtherBase] {
        let report = stale_after_mutation(&[LATE_TEST], STEPS, mutation);
        assert_stale(&report, &["build", "static-checks"]);
    }
    let report = stale_after_mutation(&[LATE_TEST], STEPS, Mutation::Stale);
    assert_stale(&report, &["build", "static-checks", "mutation"]);
}

#[test]
fn test_after_build_fails_verify_when_build_follows_mutation() {
    let steps = [
        "test-first",
        "static-checks",
        "mutation",
        "build",
        "review",
        "certificate",
    ];
    let report = stale_after_mutation(&[LATE_TEST], &steps, Mutation::Covers);
    assert_stale(&report, &["build"]);
    assert!(
        !report.text.contains("patch id for `static-checks`"),
        "{}",
        report.text
    );
}

const NOT_RUN_REASON: &str = "Synthetic review provider is missing";

/// The standard steps with `review` not run, then `extra` before the certificate.
fn not_run_review_steps(extra: &[&'static str]) -> Vec<&'static str> {
    let mut steps: Vec<_> = STEPS.to_vec();
    steps.pop();
    steps.extend_from_slice(extra);
    steps.push("certificate");
    steps
}

/// Marks the review not run and points each waiver at the latest review statement.
fn not_run_review(f: &Fixture, st: &mut Statement) {
    if st.predicate.step == "review" {
        st.predicate.result = StepResult::NotRun {
            reason: NOT_RUN_REASON.into(),
        };
    }
    if st.predicate.step == WAIVER_STEP {
        st.predicate.evidence = vec![
            waiver_target(&f.repo.0, ID, "review")
                .unwrap()
                .expect("a not-run review to waive")
                .evidence,
        ];
    }
}

#[test]
fn person_waiver_of_a_not_run_step_passes_enforce() {
    let f = Fixture::standard();
    f.chain_steps(&not_run_review_steps(&[WAIVER_STEP]), true, |_, st| {
        not_run_review(&f, st)
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains(&format!(
            "Step `review` did not run; a person waived it. Reason: `{NOT_RUN_REASON}`"
        )),
        "{}",
        r.text
    );
}

#[test]
fn not_run_step_without_a_waiver_fails_enforce_and_warns() {
    let f = Fixture::standard();
    f.chain_steps(&not_run_review_steps(&[]), true, |_, st| {
        not_run_review(&f, st)
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(
        r.text
            .contains("Step `review` did not run and no person waived it")
            && r.text.contains("adlc-next approve --waive review"),
        "{}",
        r.text
    );
    let r = f.report(Mode::Warn);
    assert_eq!(r.verdict, Verdict::Warn, "{}", r.text);
    assert!(r.text.contains("no person waived it"), "{}", r.text);

    for (case, expected) in [
        ("mutator-load", Verdict::Pass),
        ("pack-asset", Verdict::Pass),
        ("actor: person", Verdict::Fail),
        ("actor: policy", Verdict::Fail),
        ("actor: express", Verdict::Fail),
        ("actor: unknown", Verdict::Fail),
        ("actor: missing", Verdict::Fail),
        ("actor: duplicate", Verdict::Fail),
        ("reason only", Verdict::Fail),
        ("missing blob", Verdict::Fail),
        ("wrong tree", Verdict::Fail),
        ("invalid with waiver", Verdict::Fail),
        ("stage object", Verdict::Fail),
        ("unknown pack", Verdict::Fail),
        ("one attempt", Verdict::Fail),
        ("unsigned", Verdict::Fail),
        ("stale patch with waiver", Verdict::Fail),
        ("later not-run", Verdict::Fail),
        ("later pass", Verdict::Pass),
        ("other failure", Verdict::Fail),
        ("base failures", Verdict::Fail),
        ("continued failure", Verdict::Fail),
        ("open build handover", Verdict::Fail),
        ("off: personal", Verdict::Pass),
        ("off: repository", Verdict::Pass),
        ("off: base config on", Verdict::Fail),
        ("off: base config invalid", Verdict::Fail),
        ("off: policy lock on", Verdict::Fail),
        ("off: policy lock off", Verdict::Pass),
        ("off: policy lock invalid", Verdict::Fail),
        (
            "off: policy lock off over base config invalid",
            Verdict::Fail,
        ),
        ("off: actor: person", Verdict::Fail),
        ("off: reason only", Verdict::Fail),
        ("off: missing blob", Verdict::Fail),
        ("off: wrong tree", Verdict::Fail),
        ("off: eval source", Verdict::Fail),
        ("off: unknown source", Verdict::Fail),
        ("off: wrong reason", Verdict::Fail),
        ("off: unsigned", Verdict::Fail),
    ] {
        let f = mutation_off_fixture(case);
        let mut steps = STEPS.to_vec();
        match case {
            "later not-run" | "later pass" => steps.insert(4, "mutation"),
            "stale patch with waiver" | "invalid with waiver" => steps.insert(4, WAIVER_STEP),
            _ => {}
        }
        // A mutation-off row names its case after `off: `.
        let off = case.strip_prefix("off: ");
        let unsigned = off.unwrap_or(case) == "unsigned";
        f.chain_steps(&steps[..3], true, |_, st| {
            if st.predicate.step == "build" && case == "open build handover" {
                open_build_handover(&f, st);
            }
        });
        f.chain_steps(&["mutation"], !unsigned, |_, st| {
            if case == "stale patch with waiver" {
                st.subject[0].digest = subject(&f.repo.0, &f.first, Some(&f.base)).unwrap();
            }
            match off {
                Some(off) => mutation_off(&f, st, off),
                None if case == "open build handover" => {}
                None => mutation_tool_error(&f, st, case),
            }
        });
        f.chain_steps(&steps[4..], true, |_, st| {
            match st.predicate.step.as_str() {
                WAIVER_STEP => st.predicate.evidence.push(
                    waiver_target(&f.repo.0, ID, "mutation")
                        .unwrap()
                        .unwrap()
                        .evidence,
                ),
                "mutation" if case == "later not-run" => {
                    st.predicate.result = StepResult::NotRun {
                        reason: NOT_RUN_REASON.into(),
                    };
                }
                "review" if case == "other failure" => st.predicate.result = StepResult::Fail,
                _ => {}
            }
        });
        if let Some(actor) = off.unwrap_or(case).strip_prefix("actor: ") {
            let trailer = match actor {
                "missing" => String::new(),
                "duplicate" => "Adlc-Actor: run\nAdlc-Actor: person\n".into(),
                other => format!("Adlc-Actor: {other}\n"),
            };
            rewrite_actor(&f, "mutation", "run", &trailer);
        }
        let report = f.report(Mode::Enforce);
        assert_eq!(report.verdict, expected, "{case}: {}", report.text);
        assert_eq!(
            report.text.contains(
                "Step `mutation` failed in 1 test that fails the same way on the run base `ccccccc`: `pipe::case`. ADLC ran the same command or its failed tests there; the `base-test-failures` evidence lists each test. The step still fails the gate."
            ),
            case == "base failures",
            "{case}: {}",
            report.text
        );
        assert_eq!(
            report.text.contains(
                "Step `mutation` did not complete on the failed build tree in 1 test: `pipe::case`; the `build-failure-continued` evidence records why. The step still fails the gate."
            ),
            case == "continued failure",
            "{case}: {}",
            report.text
        );
        assert_eq!(
            report.text.contains("Missing passing `build` statement")
                && report.text.contains(
                    "Step `build` failed in 1 test: `pipe::case` and its failure was carried through the remaining safe phases; the `build-failure-continued` evidence records the failure. The step still fails the gate."
                ),
            case == "open build handover",
            "{case}: {}",
            report.text
        );
        assert_eq!(
            report
                .text
                .contains("Mutation testing was off for this run. No mutant tested the tests."),
            off.is_some() && expected == Verdict::Pass,
            "{case}: {}",
            report.text
        );
        if case == "off: base config on" {
            assert!(
                report.text.contains(
                    "The mutation-off evidence says mutation testing was off, but the trusted base config sets mutation.mode to \"on\"; run mutation in a new run, or set mutation.mode to \"off\" on the base branch."
                ),
                "{case}: {}",
                report.text
            );
        }
        if case == "off: base config invalid"
            || case == "off: policy lock off over base config invalid"
        {
            assert!(
                report
                    .text
                    .contains("Fix mutation.mode in the trusted base .adlc/config.json"),
                "{case}: {}",
                report.text
            );
        }
        if case == "off: policy lock on" {
            assert!(
                report.text.contains(
                    "The mutation-off evidence says mutation testing was off, but the trusted base policy sets mutation.mode to \"on\"; run mutation in a new run, or set mutation.mode to \"off\" on the base branch."
                ),
                "{case}: {}",
                report.text
            );
        }
        if case == "off: policy lock invalid" {
            assert!(
                report.text.contains(
                    "Fix lock[\"mutation.mode\"] in the trusted base policy .adlc/policy.json"
                ),
                "{case}: {}",
                report.text
            );
        }
        if case == "invalid with waiver" || case.starts_with("actor: ") {
            assert!(
                report.text.contains("mutation-tool-error evidence")
                    && !report.text.contains("waived it")
                    && !report.text.contains("approve --waive"),
                "{}",
                report.text
            );
        }
        let notice = report.text.contains(
            "Mutation did not complete: ADLC could not initialize its built-in mutation engine.",
        );
        assert_eq!(
            notice,
            matches!(
                case,
                "mutator-load" | "pack-asset" | "other failure" | "stale patch with waiver"
            ),
            "{case}: {}",
            report.text
        );
        if notice {
            assert!(
                !report.text.contains("Mutation passed") && !report.text.contains("waived it"),
                "{case}: {}",
                report.text
            );
        }
    }
}

fn mutation_off_fixture(case: &str) -> Fixture {
    let config = |mode: &str| {
        format!(
            r#"{{"signing":{{"mode":"git","emailDomain":"example.org"}},"mutation":{{"mode":"{mode}"}}}}"#
        )
    };
    match case {
        "off: base config on" => Fixture::new(&config("on")),
        "off: base config invalid" => Fixture::new(&config("maybe")),
        "off: policy lock on"
        | "off: policy lock off"
        | "off: policy lock invalid"
        | "off: policy lock off over base config invalid" => {
            let (base_mode, lock) = match case {
                "off: policy lock on" => ("off", "on"),
                "off: policy lock off" => ("on", "off"),
                "off: policy lock off over base config invalid" => ("maybe", "off"),
                _ => ("off", "maybe"),
            };
            let mut f = Fixture::new(&format!(
                r#"{{"signing":{{"mode":"git","emailDomain":"example.org"}},"policy":".adlc/policy.json","mutation":{{"mode":"{base_mode}"}}}}"#
            ));
            git(
                &f.repo.0,
                &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
            );
            let base = f.repo.commit(
                ".adlc/policy.json",
                &format!(r#"{{"lock":{{"mutation.mode":"{lock}"}}}}"#),
            );
            git(&f.repo.0, &["checkout", "--quiet", "main"]);
            git(&f.repo.0, &["rebase", "--quiet", "--onto", &base, &f.base]);
            f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
            f.head = git(&f.repo.0, &["rev-parse", "HEAD"]);
            f.base = base;
            f
        }
        _ => Fixture::standard(),
    }
}

fn mutation_off(f: &Fixture, st: &mut Statement, case: &str) {
    let reason = if case == "wrong reason" {
        "Synthetic other reason."
    } else {
        "Mutation testing was off for this run."
    };
    st.predicate.result = StepResult::NotRun {
        reason: reason.into(),
    };
    if case == "reason only" {
        return;
    }
    let source = match case {
        "repository" => "repository",
        "eval source" => "eval",
        "unknown source" => "synthetic",
        _ => "personal",
    };
    let tree = if case == "wrong tree" {
        "b".repeat(40)
    } else {
        st.subject[0].digest.git_tree.clone()
    };
    let value = json!({
        "schema":"adlc.mutation-off/1", "source":source, "tree":tree, "mutants":3, "files":1
    });
    let mut evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        value.to_string().as_bytes(),
    )
    .unwrap();
    evidence.name = "mutation-off".into();
    if case == "missing blob" {
        evidence.digest = format!("sha256:{}", "f".repeat(64));
    }
    st.predicate.evidence.push(evidence);
}

fn open_build_handover(f: &Fixture, st: &mut Statement) {
    st.predicate.result = StepResult::Fail;
    let record = json!({
        "schema":"adlc.build-failure-continued/1", "step":"build",
        "tree":st.subject[0].digest.git_tree, "base":"c".repeat(40),
        "cause":"test-failed", "tests":["pipe::case"],
        "summary":"Step `build` failed in the tests outside the change."
    });
    let mut evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        record.to_string().as_bytes(),
    )
    .unwrap();
    evidence.name = "build-failure-continued".into();
    st.predicate.evidence.push(evidence);
}

fn mutation_tool_error(f: &Fixture, st: &mut Statement, case: &str) {
    // A mutation whose baseline failed only in tests that fail the same way on the run base
    // fails, with its evidence. The gate stays red and its comment names the failure.
    if case == "base failures" {
        st.predicate.result = StepResult::Fail;
        let record = json!({
            "schema":"adlc.base-test-failures/1", "step":"mutation",
            "tree":st.subject[0].digest.git_tree, "base":"c".repeat(40), "baseTree":"d".repeat(40),
            "commands":[{"command":"cargo test --offline -p shop --test it","exit":101,"baseExit":101,
                "tests":[{"target":"-p shop --test it","name":"pipe::case","lines":["Broken pipe"]}],
                "log":"log","baseLog":"base log"}]
        });
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        evidence.name = "base-test-failures".into();
        st.predicate.evidence.push(evidence);
        return;
    }
    if case == "continued failure" {
        st.predicate.result = StepResult::Fail;
        let record = json!({
            "schema":"adlc.build-failure-continued/1", "step":"mutation",
            "tree":st.subject[0].digest.git_tree, "base":"c".repeat(40),
            "cause":"test-failed", "tests":["pipe::case"],
            "summary":"Mutation did not complete: step build failed on this tree."
        });
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        evidence.name = "build-failure-continued".into();
        st.predicate.evidence.push(evidence);
        return;
    }
    let reason = "ADLC could not initialize its built-in mutation engine.";
    st.predicate.result = StepResult::NotRun {
        reason: reason.into(),
    };
    if case == "reason only" {
        return;
    }
    let mut value = json!({
        "schema":"adlc.mutation-tool-error/1", "kind":"builtin-mutator-init",
        "stage":"mutator-load", "pack":"rust", "attempts":2, "reason":reason,
        "tree":st.subject[0].digest.git_tree, "restorationVerified":true,
        "priorCompleted":3, "priorPending":2
    });
    match case {
        "pack-asset" => value["stage"] = json!("pack-asset"),
        "wrong tree" => value["tree"] = json!("b".repeat(40)),
        "invalid with waiver" => value["restorationVerified"] = json!(false),
        "stage object" => value["stage"] = json!({"mutator-load": null}),
        "unknown pack" => value["pack"] = json!("synthetic-pack"),
        "one attempt" => value["attempts"] = json!(1),
        _ => {}
    }
    let mut evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        value.to_string().as_bytes(),
    )
    .unwrap();
    evidence.name = "mutation-tool-error".into();
    if case == "missing blob" {
        evidence.digest = format!("sha256:{}", "f".repeat(64));
    }
    st.predicate.evidence.push(evidence);
}

/// Rewrites the actor trailer of a statement and rebuilds the ref above it.
fn rewrite_actor(f: &Fixture, step: &str, original: &str, trailer: &str) {
    let entries = read_chain(&f.repo.0, ID).unwrap();
    let mut parent: Option<String> = None;
    for (commit, bytes) in entries {
        let st: Statement = serde_json::from_slice(&bytes).unwrap();
        let raw =
            String::from_utf8(git_bytes(&f.repo.0, &["cat-file", "commit", &commit], &[])).unwrap();
        let mut raw = if st.predicate.step == step {
            raw.replace(&format!("Adlc-Actor: {original}\n"), trailer)
                .replace("Adlc-Approval-Source: terminal\n", "")
        } else {
            raw
        };
        if let Some(parent) = &parent {
            let old = raw
                .lines()
                .find(|line| line.starts_with("parent "))
                .unwrap()
                .to_string();
            raw = raw.replacen(&old, &format!("parent {parent}"), 1);
        }
        let rewritten = String::from_utf8(git_bytes(
            &f.repo.0,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            raw.as_bytes(),
        ))
        .unwrap();
        parent = Some(rewritten.trim().to_string());
    }
    git(
        &f.repo.0,
        &[
            "update-ref",
            &format!("refs/adlc/cert/{ID}"),
            parent.as_deref().unwrap(),
        ],
    );
}

#[test]
fn a_waiver_not_written_by_a_person_waives_nothing() {
    for actor in ["run", "express"] {
        let f = Fixture::standard();
        f.chain_steps(&not_run_review_steps(&[WAIVER_STEP]), true, |_, st| {
            not_run_review(&f, st)
        });
        rewrite_actor(&f, WAIVER_STEP, "person", &format!("Adlc-Actor: {actor}\n"));
        let r = f.report(Mode::Enforce);
        assert_eq!(r.verdict, Verdict::Fail, "{actor}: {}", r.text);
        assert!(
            r.text.contains("no person waived it") && r.text.contains("evidence-only"),
            "{actor}: {}",
            r.text
        );
        assert!(!r.text.contains("a person waived it"), "{}", r.text);
    }
}

#[test]
fn an_unsigned_waiver_waives_nothing() {
    let f = Fixture::standard();
    // Sign every statement except the waiver.
    let steps = not_run_review_steps(&[WAIVER_STEP]);
    let waiver_at = steps.iter().position(|s| *s == WAIVER_STEP).unwrap();
    f.chain_steps(&steps[..waiver_at], true, |_, st| not_run_review(&f, st));
    f.chain_steps(&steps[waiver_at..=waiver_at], false, |_, st| {
        not_run_review(&f, st)
    });
    f.chain_steps(&steps[waiver_at + 1..], true, |_, st| {
        not_run_review(&f, st)
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains("no person waived it"), "{}", r.text);
}

#[test]
fn a_waiver_of_an_earlier_not_run_statement_does_not_waive_a_later_one() {
    let f = Fixture::standard();
    let steps = not_run_review_steps(&[WAIVER_STEP, "review"]);
    f.chain_steps(&steps, true, |index, st| {
        not_run_review(&f, st);
        if st.predicate.step == "review" && index > steps.len() / 2 {
            st.predicate.result = StepResult::NotRun {
                reason: "Synthetic second skip".into(),
            };
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains("no person waived it"), "{}", r.text);
}

#[test]
fn a_waiver_does_not_hide_a_later_failure() {
    let f = Fixture::standard();
    let steps = not_run_review_steps(&[WAIVER_STEP, "review"]);
    f.chain_steps(&steps, true, |index, st| {
        not_run_review(&f, st);
        if st.predicate.step == "review" && index > steps.len() / 2 {
            st.predicate.result = StepResult::Fail;
        }
    });
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Fail, "{}", r.text);
    assert!(r.text.contains("Missing passing `review`"), "{}", r.text);
}

#[test]
fn an_eval_waiver_passes_only_an_eval_gate() {
    let mut f = Fixture::new(
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"gate":{"allowEval":true}}"#,
    );
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = head_covered(&f.repo.0, spec);
    let mut steps = vec!["plan-approval"];
    steps.extend(not_run_review_steps(&[WAIVER_STEP]));
    let eval = Signer::Eval { key: None };
    for step in steps {
        let head = if step == "test-first" {
            &f.first
        } else {
            &f.head
        };
        let mut st = Statement {
            _type: STATEMENT_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: subject(&f.repo.0, head, Some(&f.base)).unwrap(),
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
                    version: "0.0.0".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-11-12T00:00:00Z".into(),
            },
        };
        if step == "plan-approval" {
            st.predicate.evidence = vec![EvidenceRef {
                name: "approved-plan".into(),
                digest: covered.hash(),
            }];
        }
        not_run_review(&f, &mut st);
        if step == "mutation" {
            mutation_tool_error(&f, &mut st, "mutator-load");
        }
        append_local(&f.repo.0, ID, st, &eval).unwrap();
    }
    let verify_eval = |allow_eval| {
        verify_with_eval(
            Input {
                base: &f.base,
                head: &f.head,
                pr: 7,
                mode: Some(Mode::Enforce),
                redactor: &Secret::new(String::new()),
            },
            &SafeGit(f.repo.0.clone()),
            &Host("author@example.org"),
            &f.comments,
            allow_eval,
        )
    };
    let report = verify_eval(true);
    assert_eq!(report.verdict, Verdict::Eval, "{}", report.text);
    assert!(
        report.text.contains("Mutation did not complete:"),
        "{}",
        report.text
    );
    assert!(
        report
            .text
            .contains("Step `review` did not run; the eval policy waived it."),
        "{}",
        report.text
    );
    assert!(!report.text.contains("a person waived"), "{}", report.text);
    // The real gate never accepts an eval waiver.
    let report = verify_eval(false);
    assert_eq!(report.verdict, Verdict::Refused, "{}", report.text);
}

const POLICY_SIGNED: &str =
    r#"{"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"level":"standard"}}"#;

/// A run with an `unclear-request` plan that `approver` approved. The certificate
/// carries `record` as its `gate-record`, when given.
fn policy_report(
    config: &str,
    approver: &str,
    record: Option<serde_json::Value>,
    mode: Mode,
) -> Report {
    let mut f = Fixture::new(config);
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = head_covered(&f.repo.0, spec);
    let record = record.map(|record| {
        let mut entry = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        entry.name = "gate-record".into();
        entry
    });
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, approver, |_, st| {
            st.predicate.signals = vec!["behavior-change".into(), "unclear-request".into()];
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = vec![EvidenceRef {
                    name: "approved-plan".into(),
                    digest: covered.hash(),
                }];
            }
            if st.predicate.step == "certificate"
                && let Some(record) = &record
            {
                st.predicate.evidence.push(record.clone());
            }
        })
    });
    f.report(mode)
}

fn gate_record(decisions: serde_json::Value) -> serde_json::Value {
    let policy = decisions.as_array().unwrap().len();
    json!({"schema":"adlc.gate-record/1","counts":{"person":1,"policy":policy},"decisions":decisions})
}

fn approval_decision() -> serde_json::Value {
    json!({"gate":"planApproval.unclear-request","question":"approval-0123456789ab","answer":"approve","approver":"rules"})
}

#[test]
fn an_allowed_policy_approval_is_certified_with_counts() {
    let report = policy_report(
        POLICY_SIGNED,
        "policy",
        Some(gate_record(json!([
            {"gate":"questions","question":"D1","answer":"CSV","approver":"rules"},
            approval_decision()
        ]))),
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    for line in [
        "Human gates: 1 decided by a person, 2 by the policy.\n",
        "Decided by the human gate policy (`rules`): `questions` for `D1`: `CSV`\n",
        "Decided by the human gate policy (`rules`): `planApproval.unclear-request` for `approval-0123456789ab`: `approve`\n",
    ] {
        assert!(report.text.contains(line), "{line}: {}", report.text);
    }
}

#[test]
fn a_policy_decision_that_the_base_needs_a_person_for_fails_in_every_mode() {
    let strict =
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"level":"strict"}}"#;
    let none = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;
    for mode in [Mode::Warn, Mode::Enforce] {
        for config in [strict, none] {
            let report = policy_report(
                config,
                "policy",
                Some(gate_record(json!([approval_decision()]))),
                mode,
            );
            assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
            assert!(
                report.text.contains("- The human gate policy approved the plan, but the base policy needs a person for `planApproval.unclear-request`; a person must approve the plan in a new run.\n"),
                "{}",
                report.text
            );
        }
        // A question decided by policy where the base needs a person.
        let report = policy_report(
            r#"{"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"level":"standard","gates":{"questions":"person"}}}"#,
            "person",
            Some(gate_record(json!([
                {"gate":"questions","question":"D1","answer":"CSV","approver":"rules"}
            ]))),
            mode,
        );
        assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
        assert!(
            report.text.contains("- The human gate policy decided `questions` for `D1`, but the base policy needs a person for it; a person must decide in a new run.\n"),
            "{}",
            report.text
        );
    }
}

#[test]
fn a_bad_gate_record_decision_gets_its_own_reason() {
    let cases = [
        (
            json!({"gate":"questions","question":"D1","answer":"CSV","approver":"person"}),
            "- The gate-record decides `questions` for `D1` with the approver `person`, but the approver must be `rules`, `model` or `github`; a person must decide in a new run.\n",
        ),
        (
            json!({"gate":"unknownGate","question":"D1","answer":"CSV","approver":"rules"}),
            "- The gate-record decides `unknownGate` for `D1`, but `unknownGate` is not a human gate; a person must decide in a new run.\n",
        ),
        (
            json!({"gate":"questions ","question":"D1","answer":"CSV","approver":"rules"}),
            "but `questions ` is not a human gate;",
        ),
        (
            json!({"gate":"PlanApproval.unclear-request","question":"D1","answer":"CSV","approver":"rules"}),
            "but `PlanApproval.unclear-request` is not a human gate;",
        ),
    ];
    for mode in [Mode::Warn, Mode::Enforce] {
        for (decision, line) in &cases {
            let report = policy_report(
                POLICY_SIGNED,
                "policy",
                Some(gate_record(json!([decision]))),
                mode,
            );
            assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
            assert!(report.text.contains(line), "{line}: {}", report.text);
            assert!(
                !report
                    .text
                    .contains("the base policy needs a person for it"),
                "{}",
                report.text
            );
        }
    }
}

#[test]
fn no_policy_decision_passes_with_gate_policy_change() {
    for mode in [Mode::Warn, Mode::Enforce] {
        let mut f = Fixture::new(POLICY_SIGNED);
        // A change to the configuration raises gate-policy-change at the gate.
        f.head = f
            .repo
            .commit(".adlc/config.json", &format!("{}\n", POLICY_SIGNED));
        let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
        f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
        let covered = head_covered(&f.repo.0, spec);
        let mut steps = vec!["plan-approval"];
        steps.extend_from_slice(STEPS);
        reuse_object_reads(|| {
            f.chain_steps_by(&steps, true, "policy", |_, st| {
                st.predicate.signals = vec!["behavior-change".into(), "unclear-request".into()];
                if st.predicate.step == "plan-approval" {
                    st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                    st.predicate.evidence = vec![EvidenceRef {
                        name: "approved-plan".into(),
                        digest: covered.hash(),
                    }];
                }
            })
        });
        let report = f.report(mode);
        assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
        assert!(
            report.text.contains("base policy needs a person")
                && report.text.contains("`policyChange`"),
            "{}",
            report.text
        );
    }
}

#[test]
fn a_policy_approval_without_a_gate_record_fails() {
    let report = policy_report(POLICY_SIGNED, "policy", None, Mode::Warn);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("- The human gate policy decided for this run, but its closing statement has no gate-record; a person must decide in a new run.\n"),
        "{}",
        report.text
    );
    let report = policy_report(
        POLICY_SIGNED,
        "policy",
        Some(gate_record(json!([]))),
        Mode::Warn,
    );
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report
            .text
            .contains("the gate-record does not list the approval"),
        "{}",
        report.text
    );
}

#[test]
fn a_person_approval_with_a_gate_record_shows_counts() {
    let report = policy_report(
        POLICY_SIGNED,
        "person",
        Some(gate_record(json!([]))),
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Human gates:") && report.text.contains("0 by the policy"),
        "{}",
        report.text
    );
}

/// Section 12, "Proxy answers" and "Leader answers": a proxy or leader answer counts only
/// where the trusted base allows it, the report names it apart from a person's, and it never
/// stands for a person.
#[test]
fn a_proxy_answer_counts_only_where_the_base_allows_it_contract() {
    // (count field, base key, report words, violation, allowed without the key)
    for (field, key, words, violation, default_allowed) in [
        (
            "proxy",
            "proxyAnswers",
            "answered by a proxy",
            "- A proxy answered a decision of this run, but the trusted base does not allow proxy answers (humanGates.proxyAnswers); the owner must answer in a new run.\n",
            true,
        ),
        (
            "leader",
            "leaderAnswers",
            "answered by a leader chat",
            "- A leader chat answered a decision of this run, but the trusted base does not allow leader answers (humanGates.leaderAnswers); the owner must answer in a new run.\n",
            false,
        ),
    ] {
        let record = json!({"schema":"adlc.gate-record/1","counts":{"person":1,"policy":0,field:1},"decisions":[]});
        let allowed = format!(
            r#"{{"signing":{{"mode":"git","emailDomain":"example.org"}},"humanGates":{{"level":"standard","{key}":"allowed"}}}}"#
        );
        let report = policy_report(&allowed, "person", Some(record.clone()), Mode::Enforce);
        // The messages name the row only: CodeQL reads the report text as possibly sensitive.
        assert_eq!(report.verdict, Verdict::Pass, "{field}");
        assert!(
            report.text.contains("Human gates:")
                && report.text.contains(&format!("1 {words}"))
                && report.text.contains("not a person"),
            "{field}: {}",
            report.text
        );
        let off = format!(
            r#"{{"signing":{{"mode":"git","emailDomain":"example.org"}},"humanGates":{{"level":"standard","{key}":"off"}}}}"#
        );
        // An unset key follows its default: proxy answers are on and leader answers are off.
        for config in [POLICY_SIGNED, STANDARD] {
            for mode in [Mode::Warn, Mode::Enforce] {
                let report = policy_report(config, "person", Some(record.clone()), mode);
                let pass = default_allowed;
                assert_eq!(
                    report.verdict == Verdict::Pass,
                    pass,
                    "{field} {mode:?}: {}",
                    report.text
                );
                assert_eq!(
                    !report.text.contains(violation),
                    pass,
                    "{field} {mode:?}: {}",
                    report.text
                );
            }
        }
        for mode in [Mode::Warn, Mode::Enforce] {
            let report = policy_report(off.as_str(), "person", Some(record.clone()), mode);
            assert_eq!(report.verdict, Verdict::Fail, "{field} {mode:?}");
            assert!(report.text.contains(violation), "{field} {mode:?}");
        }
    }
    // A leader's plan approval: `Adlc-Actor: leader`, never a person's. It passes only where the
    // base allows leader answers and requires no signed person.
    let record = json!({"schema":"adlc.gate-record/1","counts":{"person":0,"policy":0,"leader":2},"decisions":[]});
    // (row, humanGates, passes)
    for (row, gates, passes) in [
        (
            "allowed",
            r#"{"level":"standard","leaderAnswers":"allowed"}"#,
            true,
        ),
        ("not allowed", r#"{"level":"standard"}"#, false),
        (
            "remote approval required",
            r#"{"level":"standard","leaderAnswers":"allowed","remoteApproval":"required"}"#,
            false,
        ),
        (
            "countersignature required",
            r#"{"level":"standard","leaderAnswers":"allowed","ownerCountersign":"required"}"#,
            false,
        ),
    ] {
        let config = format!(
            r#"{{"signing":{{"mode":"git","emailDomain":"example.org"}},"humanGates":{gates}}}"#
        );
        let report = policy_report(&config, "leader", Some(record.clone()), Mode::Enforce);
        assert_eq!(
            report.verdict == Verdict::Pass,
            passes,
            "leader approval, {row}: {}",
            report.text
        );
    }
    let allowed = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"level":"standard","proxyAnswers":"allowed"}}"#;
    // A record without a proxy answer keeps its report line.
    let report = policy_report(
        allowed,
        "person",
        Some(gate_record(json!([]))),
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Human gates:")
            && report.text.contains("0 by the policy")
            && !report.text.contains("not a person"),
        "{}",
        report.text
    );
}

#[test]
fn a_paths_cap_names_the_changed_path_and_the_gate() {
    let config = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"level":"standard","paths":[{"paths":["src.rs"],"gate":"person"}]}}"#;
    for mode in [Mode::Warn, Mode::Enforce] {
        let report = policy_report(
            config,
            "policy",
            Some(gate_record(json!([
                {"gate":"questions","question":"D1","answer":"CSV","approver":"rules"},
                approval_decision()
            ]))),
            mode,
        );
        assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
        for line in [
            "- The human gate policy approved the plan, but humanGates.paths caps `planApproval.unclear-request` at person for the changed path `src.rs`; a person must approve the plan in a new run.\n",
            "- The human gate policy decided `questions` for `D1`, but humanGates.paths caps it at person for the changed path `src.rs`; a person must decide in a new run.\n",
        ] {
            assert!(report.text.contains(line), "{line}: {}", report.text);
        }
    }
}

/// A full passing chain whose `build` statement records a flaky pass. `edit` changes
/// the record before ADLC would store it.
fn flaky_chain(edit: impl FnOnce(&mut serde_json::Value)) -> Report {
    let f = Fixture::standard();
    let tree = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().git_tree;
    let mut value = serde_json::to_value(FlakyEvidence {
        schema: FLAKY_SCHEMA.into(),
        step: "build".into(),
        tree,
        reruns: vec![FlakyRerun {
            command: "cargo test --no-fail-fast".into(),
            exit: 101,
            failed: vec!["slow".into()],
            rerun: "cargo test --no-fail-fast --test slow".into(),
            first_log: "test slow::waits ... FAILED".into(),
            rerun_log: "test result: ok".into(),
        }],
    })
    .unwrap();
    edit(&mut value);
    let mut evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        value.to_string().as_bytes(),
    )
    .unwrap();
    evidence.name = FLAKY_EVIDENCE.into();
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "build" {
            st.predicate.evidence.push(evidence.clone());
        }
    });
    f.report(Mode::Enforce)
}

#[test]
fn gate_comment_names_a_flaky_pass_at_build() {
    let r = flaky_chain(|_| {});
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains(
            "Flaky pass at build: `slow` failed in `cargo test --no-fail-fast`, then passed on one rerun of only the failed test files (`cargo test --no-fail-fast --test slow`). It spent no try."
        ),
        "{}",
        r.text
    );
}

#[test]
fn flaky_evidence_must_match_its_statement() {
    for (edit, expected) in [
        (
            json!({"tree": "0".repeat(40)}),
            "names another step or tree than its statement",
        ),
        (
            json!({"step": "static-checks"}),
            "names another step or tree",
        ),
        (
            json!({"schema": "adlc.flaky-test/0"}),
            "it has an unknown schema",
        ),
        (json!({"extra": true}), "is not readable"),
    ] {
        let r = flaky_chain(|value| {
            for (key, field) in edit.as_object().unwrap() {
                value[key] = field.clone();
            }
        });
        assert_eq!(r.exit_code(), 1, "{}", r.text);
        assert!(
            r.text
                .contains("records a flaky pass, but its flaky-test evidence")
                && r.text.contains(expected),
            "{expected}: {}",
            r.text
        );
        assert!(!r.text.contains("Flaky pass at build"), "{}", r.text);
    }
}

/// A passing `build` that failed only in tests that fail the same way on the run base keeps
/// the gate green with a notice that names the tests. The record must match the statement's
/// digest, step and tree (contract §10, "Tests that fail on the run base").
#[test]
fn a_passing_build_with_base_failures_needs_a_matching_record() {
    // (case, edit of the record, whether the blob digest is wrong, expected verdict)
    type Edit = fn(&mut serde_json::Value);
    let rows: [(&str, Edit, bool, Verdict); 4] = [
        ("matching", |_| {}, false, Verdict::Pass),
        (
            "another tree",
            |r| r["tree"] = json!("0".repeat(40)),
            false,
            Verdict::Fail,
        ),
        (
            "another step",
            |r| r["step"] = json!("mutation"),
            false,
            Verdict::Fail,
        ),
        ("another digest", |_| {}, true, Verdict::Fail),
    ];
    for (case, edit, wrong_digest, expected) in rows {
        let f = Fixture::standard();
        let tree = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().git_tree;
        let mut record = json!({
            "schema":"adlc.base-test-failures/1", "step":"build", "tree":tree,
            "base":"c".repeat(40), "baseTree":"d".repeat(40),
            "commands":[{"command":"pnpm run test","exit":1,"baseExit":1,
                "tests":[{"target":"packages/feed/src/feed.test.ts","name":"feed > orders posts","lines":["expected 1 to be 2"]}],
                "log":"log","baseLog":"base log"}]
        });
        edit(&mut record);
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        evidence.name = "base-test-failures".into();
        if wrong_digest {
            evidence.digest = format!("sha256:{}", "f".repeat(64));
        }
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "build" {
                st.predicate.evidence.push(evidence.clone());
            }
        });
        let report = f.report(Mode::Enforce);
        assert_eq!(report.verdict, expected, "{case}: {}", report.text);
        assert_eq!(
            report.text.contains(
                "Step `build` failed in 1 test that fails the same way on the run base `ccccccc`: `feed > orders posts`. ADLC ran the same command or its failed tests there; the `base-test-failures` evidence lists each test. The step passes with this record."
            ),
            expected == Verdict::Pass,
            "{case}: {}",
            report.text
        );
        assert_eq!(
            report.text.contains(
                "records tests that fail on the run base, but its `base-test-failures` evidence"
            ),
            expected == Verdict::Fail,
            "{case}: {}",
            report.text
        );
    }
    // A passing build that carries tests known to fail on the run base keeps the gate green
    // with a warning that names them. Its record must match the statement's digest, step and
    // tree.
    type KnownEdit = fn(&mut serde_json::Value);
    let known_rows: [(&str, KnownEdit, bool, Verdict); 4] = [
        ("matching", |_| {}, false, Verdict::Pass),
        (
            "another tree",
            |r| r["tree"] = json!("0".repeat(40)),
            false,
            Verdict::Fail,
        ),
        (
            "another step",
            |r| {
                r["step"] = json!("mutation");
                r["commands"][0]["command"] = json!("pnpm run test");
            },
            false,
            Verdict::Fail,
        ),
        ("another digest", |_| {}, true, Verdict::Fail),
    ];
    for (case, edit, wrong_digest, expected) in known_rows {
        let f = Fixture::standard();
        let tree = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().git_tree;
        let mut record = json!({
            "schema":"adlc.known-base-failures/1", "step":"build", "tree":tree,
            "base":"c".repeat(40), "baseTree":"d".repeat(40),
            "commands":[{"command":"pnpm run test","exit":1,"log":"head log",
                "failures":[{"target":"packages/feed/src/feed.test.ts","name":"feed > orders posts",
                    "lines":["expected 1 to be 2"],"sourceStep":"base-proof",
                    "sourceLog":"output/base-proof/run-a.log","sourceLines":["expected 1 to be 2"],
                    "baseRun":"passed","baseExit":0}]}]
        });
        edit(&mut record);
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        evidence.name = "known-base-failures".into();
        if wrong_digest {
            evidence.digest = format!("sha256:{}", "f".repeat(64));
        }
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "build" {
                st.predicate.evidence.push(evidence.clone());
            }
        });
        let report = f.report(Mode::Enforce);
        assert_eq!(report.verdict, expected, "{case}: {}", report.text);
        assert_eq!(
            report.text.contains(
                "Step `build` passed with a warning: 1 test failed on the run base `ccccccc` earlier in this run and also failed at HEAD: `feed > orders posts`. The CI of the pull request runs these tests again. The `known-base-failures` evidence lists each test."
            ),
            expected == Verdict::Pass,
            "{case}: {}",
            report.text
        );
        assert_eq!(
            report.text.contains(
                "records tests known to fail on the run base, but its `known-base-failures` evidence"
            ),
            expected == Verdict::Fail,
            "{case}: {}",
            report.text
        );
    }
    // `static-checks` carries the same records as `build` and keeps the gate green.
    for (name, value, line) in [
        (
            "base-test-failures",
            json!({
                "schema":"adlc.base-test-failures/1", "step":"static-checks",
                "base":"c".repeat(40), "baseTree":"d".repeat(40),
                "commands":[{"command":"pnpm run test","exit":1,"baseExit":1,
                    "tests":[{"target":"packages/feed/src/feed.test.ts","name":"feed > orders posts","lines":["expected 1 to be 2"]}],
                    "log":"log","baseLog":"base log"}]
            }),
            "fails the same way on the run base",
        ),
        (
            "known-base-failures",
            json!({
                "schema":"adlc.known-base-failures/1", "step":"static-checks",
                "base":"c".repeat(40), "baseTree":"d".repeat(40),
                "commands":[{"command":"pnpm run test","exit":1,"log":"head log",
                    "failures":[{"target":"packages/feed/src/feed.test.ts","name":"feed > orders posts",
                        "lines":["expected 1 to be 2"],"sourceStep":"base-proof",
                        "sourceLog":"output/base-proof/run-a.log","sourceLines":["expected 1 to be 2"],
                        "baseRun":"passed","baseExit":0}]}]
            }),
            "passed with a warning",
        ),
    ] {
        let f = Fixture::standard();
        let tree = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().git_tree;
        let mut record = value;
        record["tree"] = json!(tree);
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        evidence.name = name.into();
        f.chain_steps(STEPS, true, |_, st| {
            if st.predicate.step == "static-checks" {
                st.predicate.evidence.push(evidence.clone());
            }
        });
        let report = f.report(Mode::Enforce);
        assert_eq!(report.verdict, Verdict::Pass, "{name}: {}", report.text);
        assert!(
            report.text.contains("`static-checks`") && report.text.contains(line),
            "{name}: {}",
            report.text
        );
    }
}

/// A full passing chain on a base with `config`. Each of `build`, `static-checks` and
/// `certificate` carries `record` as its `broad-tests` evidence, when given. The host
/// reports `reported`; a check named `@first` runs on the test-first commit.
fn broad_tests_report(
    config: &str,
    record: Option<serde_json::Value>,
    reported: Option<&[(&str, CiState)]>,
    mode: Mode,
) -> (Report, String, String) {
    let mut f = Fixture::new(config);
    let evidence = record.map(|record| {
        let mut entry = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        entry.name = BROAD_TESTS_EVIDENCE.into();
        entry
    });
    f.comments.ci_checks = reported.map(|reported| {
        reported
            .iter()
            .map(|(name, state)| CiCheck {
                name: name.trim_start_matches('@').into(),
                commit: if name.starts_with('@') {
                    f.first.clone()
                } else {
                    f.head.clone()
                },
                state: state.clone(),
            })
            .collect()
    });
    f.chain_steps(STEPS, true, |_, st| {
        if let Some(evidence) = &evidence
            && ["build", "static-checks", "certificate"].contains(&st.predicate.step.as_str())
        {
            st.predicate.evidence.push(evidence.clone());
        }
    });
    let report = f.report(mode);
    let comment = f
        .comments
        .entries
        .borrow()
        .first()
        .map(|comment| comment.body.clone())
        .unwrap_or_default();
    (report, comment, f.head.clone())
}

#[test]
fn broad_tests_in_ci_never_read_ci_results() {
    use CiState::{Failed, Passed, Pending};
    const CI: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["tests (ubuntu-latest)","tests (windows-latest)"]}}"#;
    let ci = json!({"schema":BROAD_TESTS_SCHEMA,"broadTests":"ci","ciChecks":["tests (ubuntu-latest)","tests (windows-latest)"]});
    let states: &[Option<&[(&str, CiState)]>] = &[
        None,
        Some(&[("tests (ubuntu-latest)", Failed)]),
        Some(&[
            ("tests (ubuntu-latest)", Passed),
            ("tests (windows-latest)", Pending),
        ]),
        Some(&[("tests (ubuntu-latest)", Passed)]),
        Some(&[
            ("tests (ubuntu-latest)", Failed),
            ("tests (windows-latest)", Failed),
        ]),
    ];
    for reported in states {
        for record in [Some(ci.clone()), None] {
            for mode in [Mode::Warn, Mode::Enforce] {
                let (report, _, _) = broad_tests_report(CI, record.clone(), *reported, mode);
                assert_eq!(
                    report.verdict,
                    Verdict::Pass,
                    "{reported:?} {mode:?}: {}",
                    report.text
                );
                assert!(
                    report.text.contains("Full test suite left to CI"),
                    "{reported:?}: {}",
                    report.text
                );
                assert!(
                    !report.text.contains("leaves the broad tests to CI"),
                    "{reported:?}: {}",
                    report.text
                );
            }
        }
    }
}

#[test]
fn broad_tests_evidence_checks_stay() {
    const CI: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci","ciChecks":["tests (ubuntu-latest)","tests (windows-latest)"]}}"#;
    const LOCAL: &str = r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#;
    const BAD: &str =
        r#"{"signing":{"mode":"git","emailDomain":"example.org"},"test":{"broadTests":"ci"}}"#;
    let ci = json!({"schema":BROAD_TESTS_SCHEMA,"broadTests":"ci","ciChecks":["tests (ubuntu-latest)","tests (windows-latest)"]});
    // (case, base config, evidence, report finding, comment finding)
    type Case<'a> = (
        &'a str,
        &'a str,
        Option<serde_json::Value>,
        Option<&'a str>,
        Option<&'a str>,
    );
    let cases: &[Case] = &[
        ("local base without evidence", LOCAL, None, None, None),
        (
            "ci base with valid evidence",
            CI,
            Some(ci.clone()),
            None,
            None,
        ),
        (
            "the base runs the broad tests locally",
            LOCAL,
            Some(ci.clone()),
            Some(
                "- The certificate leaves the broad tests to CI, but the trusted base runs them locally (test.broadTests is not \"ci\"); run the broad tests in a new run, or set test.broadTests and test.ciChecks on the base branch.",
            ),
            Some(
                "- The certificate expects CI to run the broad tests, but the trusted base runs them locally (test.broadTests is not \"ci\"). Run the broad tests in a new run, or set test.broadTests and test.ciChecks on the base branch.",
            ),
        ),
        (
            "unknown evidence schema",
            CI,
            Some(json!({"schema":"adlc.broad-tests/0","broadTests":"ci","ciChecks":[]})),
            Some(
                "- The certificate leaves the broad tests to CI, but its broad-tests evidence has an unknown schema or mode; publish the run's original evidence ref, then retry verify.",
            ),
            Some(
                "- The certificate expects CI to run the broad tests, but its broad-tests evidence has an unknown schema or mode. Publish the run's original evidence ref, then retry verify.",
            ),
        ),
        (
            "invalid base config",
            BAD,
            Some(ci.clone()),
            Some(
                "- The certificate leaves the broad tests to CI, but the base config cannot name its CI checks: .adlc/config.json: test.broadTests is \"ci\", and test.ciChecks is missing.",
            ),
            Some(
                "- The base config cannot name its CI checks: .adlc/config.json: test.broadTests is \"ci\", and test.ciChecks is missing.",
            ),
        ),
    ];
    for (case, config, record, finding, comment_finding) in cases {
        for mode in [Mode::Warn, Mode::Enforce] {
            let (r, comment, head) = broad_tests_report(config, record.clone(), None, mode);
            let expected = match (finding, mode) {
                (None, _) => Verdict::Pass,
                (Some(_), Mode::Warn) => Verdict::Warn,
                (Some(_), _) => Verdict::Fail,
            };
            assert_eq!(r.verdict, expected, "{case} {mode:?}: {}", r.text);
            if let Some(finding) = finding {
                assert!(r.text.contains(finding), "{case}: {}", r.text);
                assert_eq!(
                    r.text.matches("leaves the broad tests to CI").count(),
                    1,
                    "{case}: {}",
                    r.text
                );
                assert!(!r.text.contains("Broad tests: "), "{case}: {}", r.text);
            }
            if comment_finding.is_some() {
                // The comment shows the cause in its root cause table, not the raw report line.
                assert!(
                    comment.contains("| Root cause | What to do |"),
                    "{case}: {comment}"
                );
                assert!(
                    !comment.contains(&head),
                    "{case}: comment names the commit: {comment}"
                );
                if mode == Mode::Enforce {
                    assert!(
                        comment.contains("| The certificate leaves the broad tests to CI |"),
                        "{case}: {comment}"
                    );
                }
            }
        }
    }
}

/// A full passing chain whose `build` statement records frozen tests that ADLC did not
/// prove to run. `edit` changes the record before ADLC would store it.
fn unproven_chain(edit: impl FnOnce(&mut serde_json::Value)) -> Report {
    let f = Fixture::standard();
    let tree = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().git_tree;
    let mut value = serde_json::to_value(UnprovenTests {
        schema: UNPROVEN_SCHEMA.into(),
        step: "build".into(),
        tree,
        files: (10..22).map(|n| format!("src/t{n}.test.ts")).collect(),
        commands: vec!["node scripts/test.mjs".into()],
    })
    .unwrap();
    edit(&mut value);
    let mut evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        value.to_string().as_bytes(),
    )
    .unwrap();
    evidence.name = UNPROVEN_EVIDENCE.into();
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "build" {
            st.predicate.evidence.push(evidence.clone());
        }
    });
    f.report(Mode::Enforce)
}

#[test]
fn gate_comment_names_tests_of_test_first_not_proven_at_build() {
    // The record does not fail the gate. The comment names the command and the files.
    let r = unproven_chain(|_| {});
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
    assert!(
        r.text.contains(
            "Tests of test-first not proven at build: `node scripts/test.mjs` passed, but ADLC had no per-file results for `src/t10.test.ts`, `src/t11.test.ts`"
        ) && r.text.contains(
            "`src/t19.test.ts` and 2 more. Only the exit code shows that their tests ran."
        ),
        "{}",
        r.text
    );
    assert!(!r.text.contains("src/t20.test.ts"), "{}", r.text);
}

#[test]
fn unproven_tests_evidence_must_match_its_statement() {
    for (edit, expected) in [
        (
            json!({"tree": "0".repeat(40)}),
            "names another step or tree than its statement",
        ),
        (
            json!({"step": "static-checks"}),
            "names another step or tree",
        ),
        (
            json!({"schema": "adlc.unproven-tests/0"}),
            "it has an unknown schema",
        ),
        (json!({"files": []}), "it names no test file"),
        (json!({"commands": []}), "it names no test command"),
        (json!({"extra": true}), "is not readable"),
    ] {
        let r = unproven_chain(|value| {
            for (key, field) in edit.as_object().unwrap() {
                value[key] = field.clone();
            }
        });
        assert_eq!(r.exit_code(), 1, "{}", r.text);
        assert!(
            r.text.contains(
                "records tests of test-first that ADLC did not prove to run, but its unproven-tests evidence"
            ) && r.text.contains(expected),
            "{expected}: {}",
            r.text
        );
        assert!(
            !r.text.contains("Tests of test-first not proven at build"),
            "{}",
            r.text
        );
    }
}

/// The comment lines of the known `missingCapabilities` values.
const CAPABILITY_LINES: [&str; 8] = [
    "A reviewer used the builder's model family, or its model is unknown.\n",
    "Reviewer independence rests on a virtual model alias that ADLC cannot see behind.\n",
    "The second opinion used a reviewer's model family (`acme`), so it is not independent of the reviewers.\n",
    "Second-opinion independence rests on a virtual model alias.\n",
    "A reviewer answer came through the harness route. ADLC cannot prove which model wrote it.\n",
    "A fixer changed code after the last reviewer round. No reviewer read the fix; build, the static checks and mutation checked it.\n",
    "A review fix failed its checks after the last try, and ADLC reverted it. The pull request lists its findings as not fixed.\n",
    "The second opinion did not run on this feedback round: the round's change was not deep and carried no risk. An earlier second opinion read the pull request.\n",
];

const NO_MUTANTS_LINE: &str =
    "Mutation testing had nothing to test in `View.tsx`, so the run goes on.\n";

/// A full passing chain with a `second-opinion` statement. `review` and `second` are the
/// `missingCapabilities` of the two review statements. `listed` keeps the reviewers of the
/// `review` statement. `selected` adds `mutation` evidence with that many mutants.
fn reviews_chain(
    review: &[String],
    second: &[String],
    listed: bool,
    selected: Option<u64>,
    autofix: Option<&str>,
    redactor: &Secret,
) -> Report {
    let f = Fixture::standard();
    let autofix = autofix.map(|level| {
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            json!({"schema":adlc_evidence::AUTOFIX_SCHEMA,"level":level})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        evidence.name = format!("{}{level}", adlc_evidence::AUTOFIX_EVIDENCE);
        evidence
    });
    let mutation = selected.map(|selected| {
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            json!({"selected":selected,"run":selected,"carriedOver":0,"ms":1,"skipped":{},"nothingToMutate":"Mutation testing had nothing to test in `View.tsx`, so the run goes on."})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        evidence.name = "mutation".into();
        evidence
    });
    let reviewer = |id: &str, model: &str, counts: [u32; 4]| Reviewer {
        id: id.into(),
        model: model.into(),
        confirmed: counts[0],
        dismissed: counts[1],
        needs_person: counts[2],
        follow_ups: counts[3],
    };
    let mut steps = STEPS.to_vec();
    steps.insert(steps.len() - 1, "second-opinion");
    f.chain_steps(&steps, true, |_, st| match st.predicate.step.as_str() {
        "review" => {
            if listed {
                st.predicate.reviewers = vec![
                    reviewer("correctness", "acme/medium", [1, 2, 0, 1]),
                    // Untrusted text: a code span and a mention.
                    reviewer("tests", "acme/`large` @team", [0, 0, 1, 0]),
                ];
            }
            st.predicate.missing_capabilities = review.to_vec();
            st.predicate.evidence.extend(autofix.clone());
        }
        "second-opinion" => {
            st.predicate.reviewers = vec![reviewer("second-opinion", "acme/huge", [0, 0, 2, 0])];
            st.predicate.missing_capabilities = second.to_vec();
        }
        "mutation" => st.predicate.evidence.extend(mutation.clone()),
        _ => {}
    });
    f.run(Mode::Enforce, &Host("author@example.org"), redactor)
}

/// Contract §10, "Reviews and missing capabilities": the comment lists each review
/// statement's reviewers and names each missing capability. No line changes the verdict.
#[test]
fn gate_comment_names_reviews_and_missing_capabilities_contract() {
    let token = ["gh", "p_", &"x".repeat(36)].concat();
    let values = |list: &[&str]| list.iter().map(|value| (*value).to_string()).collect();
    let none = Vec::<String>::new();
    for (name, review, second, listed, selected, expected) in [
        ("no value", none.clone(), none.clone(), true, None, vec![]),
        (
            "reviewer-other-family",
            values(&["reviewer-other-family"]),
            none.clone(),
            true,
            None,
            vec![CAPABILITY_LINES[0].to_string()],
        ),
        (
            "reviewer-family-proof",
            values(&["reviewer-family-proof"]),
            none.clone(),
            true,
            None,
            vec![CAPABILITY_LINES[1].to_string()],
        ),
        (
            "second-opinion-third-family",
            none.clone(),
            values(&["second-opinion-third-family"]),
            true,
            None,
            vec![CAPABILITY_LINES[2].to_string()],
        ),
        (
            "second-opinion-family-proof",
            none.clone(),
            values(&["second-opinion-family-proof"]),
            true,
            None,
            vec![CAPABILITY_LINES[3].to_string()],
        ),
        (
            "reviewer-model-proof after a family value",
            values(&["reviewer-other-family", "reviewer-model-proof"]),
            none.clone(),
            true,
            None,
            vec![
                CAPABILITY_LINES[0].to_string(),
                CAPABILITY_LINES[4].to_string(),
            ],
        ),
        (
            "fix-review on review and second-opinion shows once",
            values(&["reviewer-model-proof", "fix-review"]),
            values(&["fix-review"]),
            true,
            None,
            vec![
                CAPABILITY_LINES[4].to_string(),
                CAPABILITY_LINES[5].to_string(),
            ],
        ),
        (
            "fix-reverted beside fix-review",
            values(&["fix-review", "fix-reverted"]),
            none.clone(),
            true,
            None,
            vec![
                CAPABILITY_LINES[5].to_string(),
                CAPABILITY_LINES[6].to_string(),
            ],
        ),
        (
            "a value on both statements shows once",
            values(&["reviewer-model-proof"]),
            values(&["reviewer-model-proof"]),
            true,
            None,
            vec![CAPABILITY_LINES[4].to_string()],
        ),
        (
            "round-scoped round",
            none.clone(),
            values(&["round-scoped"]),
            true,
            None,
            vec![CAPABILITY_LINES[7].to_string()],
        ),
        (
            "unknown value",
            values(&["future-capability"]),
            none.clone(),
            true,
            None,
            vec!["Missing capability `future-capability`: this gate does not know it. A newer core may have recorded it.\n".to_string()],
        ),
        (
            "unknown value with a secret",
            vec![format!("leak-{token}")],
            none.clone(),
            true,
            None,
            vec!["Missing capability `leak-***`: this gate does not know it.".to_string()],
        ),
        (
            "a review statement with no reviewer",
            none.clone(),
            none.clone(),
            false,
            None,
            vec!["At review: no reviewer listed.\n".to_string()],
        ),
        (
            "mutation with 0 mutants",
            none.clone(),
            none.clone(),
            true,
            Some(0),
            vec![NO_MUTANTS_LINE.to_string()],
        ),
        (
            "mutation with mutants",
            none.clone(),
            none.clone(),
            true,
            Some(1),
            vec![],
        ),
    ] {
        let r = reviews_chain(
            &review,
            &second,
            listed,
            selected,
            None,
            &Secret::new(token.clone()),
        );
        assert_eq!(r.verdict, Verdict::Pass, "{name}: {}", r.text);
        assert!(!r.text.contains(&token), "{name}: {}", r.text);
        let second_opinion = "At second-opinion: `second-opinion` on `acme/huge` (0 confirmed, 0 dismissed, 2 need a person).\n";
        let reviews = if listed {
            format!("Reviews:\nAt review: `correctness` on `acme/medium` (1 confirmed, 2 dismissed, 0 need a person, 1 follow-up), `tests` on `acme/'large' ＠team` (0 confirmed, 0 dismissed, 1 needs a person).\n{second_opinion}")
        } else {
            format!("Reviews:\nAt review: no reviewer listed.\n{second_opinion}")
        };
        assert!(r.text.contains(&reviews), "{name}: {}", r.text);
        for line in &expected {
            assert_eq!(r.text.matches(line.as_str()).count(), 1, "{name}: {line}: {}", r.text);
        }
        for line in CAPABILITY_LINES.iter().chain([&NO_MUTANTS_LINE]) {
            if !expected.iter().any(|expected| expected == line) {
                assert!(!r.text.contains(line), "{name}: {line}: {}", r.text);
            }
        }
        if !name.starts_with("unknown") {
            assert!(!r.text.contains("Missing capability"), "{name}: {}", r.text);
        }
    }
    // The review statement's autofix level shows after its step. It is untrusted text.
    let leak = format!("leak-{token}");
    for (name, level, line) in [
        (
            "high",
            "high",
            "At review (autofix `high`): `correctness` on",
        ),
        (
            "medium",
            "medium",
            "At review (autofix `medium`): `correctness` on",
        ),
        ("low", "low", "At review (autofix `low`): `correctness` on"),
        (
            "a secret",
            leak.as_str(),
            "At review (autofix `leak-***`): `correctness` on",
        ),
    ] {
        let r = reviews_chain(
            &none,
            &none,
            true,
            None,
            Some(level),
            &Secret::new(token.clone()),
        );
        assert_eq!(r.verdict, Verdict::Pass, "{name}: {}", r.text);
        assert!(r.text.contains(line), "{name}: {}", r.text);
        assert!(!r.text.contains(&token), "{name}: {}", r.text);
        assert!(
            r.text.contains("\nAt second-opinion: `second-opinion`"),
            "{name}: {}",
            r.text
        );
    }
}

/// A host that checks for the synthetic repository `acme/app`.
struct RepoHost;
impl HostVerifier for RepoHost {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        Host("author@example.org").verify(sha)
    }
    fn repository(&self) -> Option<String> {
        Some("acme/app".into())
    }
}

/// A grant key made at run time in a fresh folder, and its public key line. `None`
/// without ssh-keygen outside CI.
fn grant_key() -> Option<(Repo, std::path::PathBuf, String)> {
    let folder = Repo::empty();
    let key = folder.0.join("grant_key");
    let made = adlc_conformance::test_env::ssh_keygen(
        "the grant tests",
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
            .arg(&key),
    )?;
    assert!(made.status.success(), "{made:?}");
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    Some((folder, key, public.trim().to_string()))
}

/// The `run-grant` evidence of `grant`, signed with `key`.
fn run_grant(key: &std::path::Path, grant: &serde_json::Value) -> serde_json::Value {
    let text = grant.to_string();
    let signature = ssh_sign(key, GRANT_NAMESPACE, text.as_bytes());
    json!({"schema":"adlc.run-grant/1","id":adlc_signals::grants::id(text.as_bytes()),"grant":text,"signature":signature})
}

fn grant_file(scope: &[&str]) -> serde_json::Value {
    json!({"schema":"adlc.grant/1","repository":"acme/app","scope":scope,"expires":"2999-01-01T00:00:00Z"})
}

/// A terminal grant file as `adlc-next grant` writes it: with an issue time, and an
/// expiry within the 30 days that a terminal grant may last. The fixture's closing
/// statement has the time 2026-11-12T00:00:00Z.
fn terminal_grant_file(scope: &[&str]) -> serde_json::Value {
    json!({"schema":"adlc.grant/1","repository":"acme/app","scope":scope,
        "issued":"2026-11-11T00:00:00Z","expires":"2026-11-13T00:00:00Z"})
}

/// Like [`policy_report`], with `planApproval.unclear-request` at `grant` in the base
/// policy and `grant` as the certificate's `run-grant`.
fn grant_report(
    public: &str,
    run_grant: Option<&serde_json::Value>,
    record: serde_json::Value,
    mode: Mode,
    host: &dyn HostVerifier,
) -> Report {
    grant_report_by("policy", public, run_grant, record, mode, host)
}

/// Like [`grant_report`], with the plan approval by `approver` (see `chain_steps_by`).
fn grant_report_by(
    approver: &str,
    public: &str,
    run_grant: Option<&serde_json::Value>,
    record: serde_json::Value,
    mode: Mode,
    host: &dyn HostVerifier,
) -> Report {
    grant_report_timed(approver, public, run_grant, record, mode, host, &|_| None)
}

/// Like [`grant_report_by`]. `time` gives the time of a statement by its step; `None`
/// keeps the fixture's time.
fn grant_report_timed(
    approver: &str,
    public: &str,
    run_grant: Option<&serde_json::Value>,
    record: serde_json::Value,
    mode: Mode,
    host: &dyn HostVerifier,
    time: &dyn Fn(&str) -> Option<&'static str>,
) -> Report {
    grant_chain_report(
        approver,
        public,
        run_grant,
        record,
        mode,
        host,
        time,
        Closing::ByHand,
    )
}

/// Who writes the closing statement of a fixture chain.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Closing {
    /// The test builds it, with each closing-evidence entry it is given.
    ByHand,
    /// [`close_run_with_evidence`] writes it, as ADLC does at the end of a normal run.
    /// The close keeps only the closing-evidence names that a normal run may hold.
    ByCore,
}

/// Writes the closing statement of the fixture's chain with [`close_run_with_evidence`],
/// as ADLC does at the end of a normal run, and passes it every entry of `evidence`.
/// `resign` gives the closing commit a synthetic signature, as `chain_steps_by` does.
fn close_like_the_core(
    f: &Fixture,
    signals: &[&str],
    signer: &Signer,
    evidence: &[EvidenceRef],
    resign: bool,
) {
    // The close finds the run base as ADLC does: from origin's default branch.
    git(
        &f.repo.0,
        &["update-ref", "refs/remotes/origin/main", &f.base],
    );
    let signals: Vec<String> = signals.iter().map(|id| (*id).to_string()).collect();
    let report = close_run_with_evidence(
        &CloseRun {
            repo: &f.repo.0,
            ticket: ID,
            branch: None,
            signals: &signals,
            signer,
            namespace: Namespace::Adlc,
        },
        evidence,
    );
    assert_eq!(report.event, "certificate", "{}", report.message);
    assert_eq!(report.subject.as_deref(), Some(f.head.as_str()));
    if resign {
        support::Resigner::new(&f.repo.0)
            .sign(&report.commit.unwrap(), &format!("refs/adlc/cert/{ID}"));
    }
}

/// The names of the closing statement's evidence in the fixture's chain.
fn closing_names(f: &Fixture) -> Vec<String> {
    let (_, bytes) = read_chain(&f.repo.0, ID).unwrap().pop().unwrap();
    let st: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(st["predicate"]["step"], "certificate", "{st}");
    st["predicate"]["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap().to_string())
        .collect()
}

/// Like [`grant_report_timed`], where `closing` says who writes the closing statement.
#[allow(clippy::too_many_arguments)]
fn grant_chain_report(
    approver: &str,
    public: &str,
    run_grant: Option<&serde_json::Value>,
    record: serde_json::Value,
    mode: Mode,
    host: &dyn HostVerifier,
    time: &dyn Fn(&str) -> Option<&'static str>,
    closing: Closing,
) -> Report {
    let config = json!({"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"level":"autonomous","gates":{"planApproval.unclear-request":"grant"},"grantKeys":[public]}}).to_string();
    let mut f = Fixture::new(&config);
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = head_covered(&f.repo.0, spec);
    let entry = |name: &str, value: &serde_json::Value| {
        let mut entry = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            value.to_string().as_bytes(),
        )
        .unwrap();
        entry.name = name.into();
        entry
    };
    let mut evidence = vec![entry("gate-record", &record)];
    if let Some(run_grant) = run_grant {
        evidence.push(entry("run-grant", run_grant));
    }
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    if closing == Closing::ByCore {
        steps.retain(|step| *step != "certificate");
    }
    let signals = ["behavior-change", "unclear-request"];
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, approver, |_, st| {
            st.predicate.signals = signals.iter().map(|id| (*id).to_string()).collect();
            if let Some(time) = time(&st.predicate.step) {
                st.predicate.time = time.into();
            }
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = vec![EvidenceRef {
                    name: "approved-plan".into(),
                    digest: covered.hash(),
                }];
            }
            if st.predicate.step == "certificate" {
                st.predicate.evidence.extend(evidence.clone());
            }
        })
    });
    if closing == Closing::ByCore {
        close_like_the_core(&f, &signals, &Signer::Unsigned, &evidence, true);
        let names = closing_names(&f);
        assert_eq!(
            names.iter().any(|name| name == "run-grant"),
            run_grant.is_some(),
            "{names:?}"
        );
    }
    f.run(mode, host, &Secret::new(String::new()))
}

/// The run writes the closing statement's time. So the gate checks a grant's expiry at
/// that time only within bounds that the run does not write (contract §10, "Statement
/// times"): the order of the chain, the gate's clock and the host's creation time of
/// the pull request.
#[test]
fn a_back_dated_closing_statement_does_not_revive_an_expired_grant_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let mut expired_file = grant_file(&["planApproval.unclear-request"]);
    expired_file["expires"] = json!("2026-01-01T00:00:00Z");
    let expired = run_grant(&key, &expired_file);
    let id = expired["id"].as_str().unwrap().to_string();
    const BEFORE_EXPIRY: &str = "2025-12-31T00:00:00Z";
    let report = |mode, time: &dyn Fn(&str) -> Option<&'static str>| {
        grant_report_timed(
            "policy",
            &public,
            Some(&expired),
            granted_record(Some(&id)),
            mode,
            &RepoHost,
            time,
        )
    };
    for mode in [Mode::Warn, Mode::Enforce] {
        // At its real time, the grant is expired.
        let honest = report(mode, &|_| None);
        assert_eq!(honest.verdict, Verdict::Fail, "{}", honest.text);
        assert!(
            honest.text.contains("expired at 2026-01-01T00:00:00Z"),
            "{}",
            honest.text
        );
        // Only the closing statement is back-dated: the chain's times go backwards.
        let closing = report(mode, &|step| {
            (step == "certificate").then_some(BEFORE_EXPIRY)
        });
        assert_eq!(closing.verdict, Verdict::Fail, "{}", closing.text);
        assert!(
            closing.text.contains("the statement times go backwards"),
            "{}",
            closing.text
        );
        // The whole chain is back-dated: it is too long before the pull request.
        let chain = report(mode, &|_| Some(BEFORE_EXPIRY));
        assert_eq!(chain.verdict, Verdict::Fail, "{}", chain.text);
        assert!(
            chain
                .text
                .contains("more than 30 days before the host opened the pull request"),
            "{}",
            chain.text
        );
        for failed in [&closing, &chain] {
            assert!(
                failed.text.contains("A person must decide in a new run."),
                "{}",
                failed.text
            );
            // The counts line does not name the grant as one that holds.
            assert!(
                failed.text.contains(", 1 under a grant.\n"),
                "{}",
                failed.text
            );
        }
    }
    // The host's creation time is the bound: the same chain holds for a pull request
    // that the host opened within 30 days of the chain's times.
    let near = with_host_times(
        Some(Created::At("2026-01-30T00:00:00Z".into())),
        None,
        || report(Mode::Enforce, &|_| Some(BEFORE_EXPIRY)),
    );
    assert_eq!(near.verdict, Verdict::Pass, "{}", near.text);
    let far = with_host_times(
        Some(Created::At("2026-01-30T00:00:01Z".into())),
        None,
        || report(Mode::Enforce, &|_| Some(BEFORE_EXPIRY)),
    );
    assert_eq!(far.verdict, Verdict::Fail, "{}", far.text);
}

#[test]
fn a_grant_holds_only_with_statement_times_that_the_gate_can_place_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let grant = run_grant(&key, &grant_file(&["planApproval.unclear-request"]));
    let id = grant["id"].as_str().unwrap().to_string();
    let report = |time: &dyn Fn(&str) -> Option<&'static str>| {
        grant_report_timed(
            "policy",
            &public,
            Some(&grant),
            granted_record(Some(&id)),
            Mode::Warn,
            &RepoHost,
            time,
        )
    };
    // A closing statement after the gate's clock.
    let future = report(&|step| (step == "certificate").then_some("2998-01-01T00:00:00Z"));
    assert_eq!(future.verdict, Verdict::Fail, "{}", future.text);
    assert!(
        future.text.contains("later than the gate's clock"),
        "{}",
        future.text
    );
    // The gate's clock may be five minutes behind the run's.
    for (clock, verdict) in [
        ("2026-11-11T23:55:00Z", Verdict::Pass),
        ("2026-11-11T23:54:59Z", Verdict::Fail),
    ] {
        let report = with_host_times(None, Some(clock), || report(&|_| None));
        assert_eq!(report.verdict, verdict, "{clock}: {}", report.text);
    }
    // A statement time that is no calendar time.
    let invalid = report(&|step| (step == "build").then_some("2026-11-12T99:00:00Z"));
    assert_eq!(invalid.verdict, Verdict::Fail, "{}", invalid.text);
    assert!(
        invalid.text.contains("has no valid UTC time"),
        "{}",
        invalid.text
    );
    // A host that does not report when the pull request was opened.
    let hidden = with_host_times(Some(Created::Hidden), None, || report(&|_| None));
    assert_eq!(hidden.verdict, Verdict::Fail, "{}", hidden.text);
    assert!(
        hidden
            .text
            .contains("the host did not report when the pull request was opened"),
        "{}",
        hidden.text
    );
    // A chain without a grant relies on no statement time.
    let config = json!({"signing":{"mode":"git","emailDomain":"example.org"}}).to_string();
    let f = Fixture::new(&config);
    f.chain_steps(STEPS, true, |_, st| {
        if st.predicate.step == "certificate" {
            st.predicate.time = "2026-11-11T00:00:00Z".into();
        }
    });
    let plain = with_host_times(Some(Created::Hidden), None, || f.report(Mode::Enforce));
    assert!(
        !plain.text.contains("go backwards") && !plain.text.contains("did not report when"),
        "{}",
        plain.text
    );
}

fn granted_record(grant: Option<&str>) -> serde_json::Value {
    let mut decision = approval_decision();
    if let Some(grant) = grant {
        decision["grant"] = json!(grant);
    }
    json!({"schema":"adlc.gate-record/1","counts":{"person":1,"policy":0,"grant":1},"decisions":[decision]})
}

#[test]
fn a_valid_grant_certifies_its_decisions_and_shows_them() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let grant = run_grant(&key, &grant_file(&["planApproval.unclear-request"]));
    let id = grant["id"].as_str().unwrap().to_string();
    let report = grant_report(
        &public,
        Some(&grant),
        granted_record(Some(&id)),
        Mode::Enforce,
        &RepoHost,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Human gates:")
            && report.text.contains(&format!("1 under grant `{id}`")),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("Decided by the human gate policy")
            && report.text.contains(&format!("grant `{id}`"))
            && report.text.contains("`planApproval.unclear-request`"),
        "{}",
        report.text
    );
}

#[test]
fn a_grant_gate_without_a_valid_grant_fails_in_every_mode() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let Some((_other_folder, other_key, _)) = grant_key() else {
        return;
    };
    let valid = run_grant(&key, &grant_file(&["planApproval.unclear-request"]));
    let unlisted = run_grant(&other_key, &grant_file(&["planApproval.unclear-request"]));
    let mut expired_file = grant_file(&["planApproval.unclear-request"]);
    expired_file["expires"] = json!("2026-01-01T00:00:00Z");
    let expired = run_grant(&key, &expired_file);
    let out_of_scope = run_grant(&key, &grant_file(&["planApproval.sensitive-code"]));
    let id = |grant: &serde_json::Value| grant["id"].as_str().unwrap().to_string();
    for mode in [Mode::Warn, Mode::Enforce] {
        // Each case: the run-grant, the host, and a line the report must hold.
        let cases: Vec<(Option<&serde_json::Value>, &dyn HostVerifier, String)> = vec![
            (None, &RepoHost, "base policy needs a person".into()),
            (Some(&unlisted), &RepoHost, "humanGates.grantKeys".into()),
            (
                Some(&expired),
                &RepoHost,
                "expired at 2026-01-01T00:00:00Z".into(),
            ),
            (
                Some(&valid),
                &Host("author@example.org"),
                "The repository of this change is unknown".into(),
            ),
            (
                Some(&out_of_scope),
                &RepoHost,
                format!("under grant `{}`", id(&out_of_scope)),
            ),
        ];
        for (grant, host, needle) in cases {
            let named = grant.map(id);
            let report = grant_report(&public, grant, granted_record(named.as_deref()), mode, host);
            assert_eq!(report.verdict, Verdict::Fail, "{needle}: {}", report.text);
            assert!(report.text.contains(&needle), "{needle}: {}", report.text);
            assert!(
                report.text.contains("a person must"),
                "{needle}: {}",
                report.text
            );
        }
    }
}

/// ADLC's close keeps the `run-grant` evidence of a normal run, so a plan approval
/// that the human gate policy settled under a grant passes the gate. The same run without
/// its grant evidence fails closed.
#[test]
fn a_granted_run_closed_by_the_core_passes_and_fails_closed_without_its_grant() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let grant = run_grant(&key, &grant_file(&["planApproval.unclear-request"]));
    let id = grant["id"].as_str().unwrap().to_string();
    let report = |grant: Option<&serde_json::Value>, mode| {
        let named = grant.map(|grant| grant["id"].as_str().unwrap().to_string());
        grant_chain_report(
            "policy",
            &public,
            grant,
            granted_record(named.as_deref()),
            mode,
            &RepoHost,
            &|_| None,
            Closing::ByCore,
        )
    };
    let granted = report(Some(&grant), Mode::Enforce);
    assert_eq!(granted.verdict, Verdict::Pass, "{}", granted.text);
    assert!(
        granted.text.contains("Human gates:")
            && granted.text.contains(&format!("1 under grant `{id}`")),
        "{}",
        granted.text
    );
    for mode in [Mode::Warn, Mode::Enforce] {
        let ungranted = report(None, mode);
        assert_eq!(ungranted.verdict, Verdict::Fail, "{}", ungranted.text);
        for needle in ["base policy needs a person", "a person must"] {
            assert!(
                ungranted.text.contains(needle),
                "{needle}: {}",
                ungranted.text
            );
        }
    }
}

/// The `run-grant` evidence of a terminal grant: `grant` in a person's commit, written in
/// a fresh unsigned repository. The fake host verifies any commit.
fn terminal_run_grant(grant: &serde_json::Value, actor: &str) -> serde_json::Value {
    run_grant_from(grant, actor, adlc_evidence::ApprovalSource::Terminal)
}

/// Like [`terminal_run_grant`], with the grant commit's approval source.
fn run_grant_from(
    grant: &serde_json::Value,
    actor: &str,
    source: adlc_evidence::ApprovalSource,
) -> serde_json::Value {
    let folder = Repo::empty();
    let text = grant.to_string();
    let id = adlc_signals::grants::id(text.as_bytes());
    let commit = write_grant(
        &folder.0,
        &id,
        text.as_bytes(),
        &Signer::Unsigned,
        false,
        source,
    )
    .unwrap();
    let raw = git_bytes(&folder.0, &["cat-file", "commit", &commit], b"");
    let raw = String::from_utf8(raw)
        .unwrap()
        .replace("Adlc-Actor: person", &format!("Adlc-Actor: {actor}"));
    json!({"schema":"adlc.run-grant/1","id":id,"grant":text,"signature":"","commit":raw})
}

/// Like [`grant_report`], without a grant key in the base: a terminal grant needs none.
fn terminal_report(
    run_grant: &serde_json::Value,
    record: serde_json::Value,
    host: &dyn HostVerifier,
) -> Report {
    let config = json!({"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":{"level":"autonomous","gates":{"planApproval.unclear-request":"grant"}}}).to_string();
    let mut f = Fixture::new(&config);
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = head_covered(&f.repo.0, spec);
    let evidence: Vec<EvidenceRef> = [("gate-record", &record), ("run-grant", run_grant)]
        .into_iter()
        .map(|(name, value)| {
            let mut entry = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                value.to_string().as_bytes(),
            )
            .unwrap();
            entry.name = name.into();
            entry
        })
        .collect();
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, "policy", |_, st| {
            st.predicate.signals = vec!["behavior-change".into(), "unclear-request".into()];
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = vec![EvidenceRef {
                    name: "approved-plan".into(),
                    digest: covered.hash(),
                }];
            }
            if st.predicate.step == "certificate" {
                st.predicate.evidence.extend(evidence.clone());
            }
        })
    });
    f.run(Mode::Enforce, host, &Secret::new(String::new()))
}

/// A host that checks for `acme/app` and reports `email` as the committer.
struct EmailHost(&'static str);
impl HostVerifier for EmailHost {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        Host(self.0).verify(sha)
    }
    fn repository(&self) -> Option<String> {
        Some("acme/app".into())
    }
}

#[test]
fn a_terminal_grant_counts_only_when_an_allowed_person_signed_it() {
    let grant = terminal_run_grant(
        &terminal_grant_file(&["planApproval.unclear-request"]),
        "person",
    );
    let id = grant["id"].as_str().unwrap().to_string();
    let report = terminal_report(&grant, granted_record(Some(&id)), &RepoHost);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains(&format!("1 under grant `{id}`")),
        "{}",
        report.text
    );
    // A grant that the person signed on ADLC's page carries the source chat, and holds alike.
    let chat = run_grant_from(
        &terminal_grant_file(&["planApproval.unclear-request"]),
        "person",
        adlc_evidence::ApprovalSource::Chat,
    );
    let report = terminal_report(&chat, granted_record(chat["id"].as_str()), &RepoHost);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    // A committer outside the allowed domain is not an allowed person.
    let report = terminal_report(
        &grant,
        granted_record(Some(&id)),
        &EmailHost("someone@outside.example"),
    );
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains("allowed person"), "{}", report.text);
    // A grant commit that is not a person's does not hold.
    let run = terminal_run_grant(
        &terminal_grant_file(&["planApproval.unclear-request"]),
        "run",
    );
    let report = terminal_report(&run, granted_record(Some(&id)), &RepoHost);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains("is not a person's"), "{}", report.text);
    // A grant file that is not the one in the commit does not hold.
    let mut swapped = grant.clone();
    let other = grant_file(&["planApproval.unclear-request", "questions"]).to_string();
    swapped["id"] = json!(adlc_signals::grants::id(other.as_bytes()));
    swapped["grant"] = json!(other);
    let report = terminal_report(&swapped, granted_record(swapped["id"].as_str()), &RepoHost);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("does not hold the grant file"),
        "{}",
        report.text
    );
}

#[test]
fn a_terminal_grant_holds_only_within_30_days_and_from_its_issue_time_contract() {
    // The fixture's closing statement has the time 2026-11-12T00:00:00Z.
    let scope = ["planApproval.unclear-request"];
    let with = |issued: Option<&str>, expires: &str| {
        let mut file = grant_file(&scope);
        file["expires"] = json!(expires);
        if let Some(issued) = issued {
            file["issued"] = json!(issued);
        }
        file
    };
    let cases = [
        // Exactly 30 days from the issue time holds.
        (
            with(Some("2026-10-14T00:00:00Z"), "2026-11-13T00:00:00Z"),
            None,
        ),
        (
            with(Some("2026-10-13T23:59:59Z"), "2026-11-13T00:00:00Z"),
            Some("more than 30 days after 2026-10-13T23:59:59Z"),
        ),
        // A terminal grant from before grants carried an issue time holds only when it
        // ends at most 30 days after the closing statement.
        (with(None, "2026-12-12T00:00:00Z"), None),
        (
            with(None, "2026-12-12T00:00:01Z"),
            Some("more than 30 days after 2026-11-12T00:00:00Z"),
        ),
        (
            with(None, "2999-01-01T00:00:00Z"),
            Some("more than 30 days after 2026-11-12T00:00:00Z"),
        ),
        // The grant holds from its issue time.
        (
            with(Some("2026-11-12T00:00:01Z"), "2026-11-13T00:00:00Z"),
            Some("holds from 2026-11-12T00:00:01Z"),
        ),
        // An expiry or an issue time that is no calendar time makes the file invalid.
        (
            with(None, "2026-99-13T00:00:00Z"),
            Some("The grant file's expires must be a UTC time"),
        ),
        (
            with(None, "2026-11-13T99:00:00Z"),
            Some("The grant file's expires must be a UTC time"),
        ),
        (
            with(Some("2026-11-31T00:00:00Z"), "2026-12-01T00:00:00Z"),
            Some("The grant file's issued must be a UTC time"),
        ),
    ];
    for (file, needle) in cases {
        let grant = terminal_run_grant(&file, "person");
        let id = grant["id"].as_str().unwrap().to_string();
        let report = terminal_report(&grant, granted_record(Some(&id)), &RepoHost);
        match needle {
            None => assert_eq!(report.verdict, Verdict::Pass, "{file}: {}", report.text),
            Some(needle) => {
                assert_eq!(report.verdict, Verdict::Fail, "{file}: {}", report.text);
                assert!(report.text.contains(needle), "{file}: {}", report.text);
            }
        }
    }
}

/// The gate-record of a model approval under `grant`.
fn model_record(grant: Option<&str>) -> serde_json::Value {
    let mut record = granted_record(grant);
    record["decisions"][0]["approver"] = json!("model");
    record
}

#[test]
fn a_model_approval_under_a_valid_grant_is_certified_and_named() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let grant = run_grant(&key, &grant_file(&["planApproval.unclear-request"]));
    let id = grant["id"].as_str().unwrap().to_string();
    let report = grant_report_by(
        "model",
        &public,
        Some(&grant),
        model_record(Some(&id)),
        Mode::Enforce,
        &RepoHost,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Decided by the human gate policy")
            && report.text.contains("`model`")
            && report.text.contains(&format!("grant `{id}`")),
        "{}",
        report.text
    );
}

#[test]
fn the_model_approver_never_settles_what_a_grant_does_not_open() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let out_of_scope = run_grant(&key, &grant_file(&["planApproval.sensitive-code"]));
    let id = out_of_scope["id"].as_str().unwrap().to_string();
    for mode in [Mode::Warn, Mode::Enforce] {
        // A gate that the rules settle alone: the model approver has no part in it.
        let report = policy_report(
            POLICY_SIGNED,
            "model",
            Some(gate_record(json!([
                {"gate":"planApproval.unclear-request","question":"approval-0123456789ab","answer":"approve","approver":"model"}
            ]))),
            mode,
        );
        assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
        for line in [
            "- The gate-record decides `planApproval.unclear-request` for `approval-0123456789ab` with the model approver, but the model approver settles only a gate that a person's grant opens; a person must decide in a new run.\n",
            "- The model approver approved the plan, but no plan-approval gate is one that the run's valid grant opens; a person must approve the plan in a new run.\n",
        ] {
            assert!(
                report.text.contains(line),
                "{mode:?}: {line}: {}",
                report.text
            );
        }
        // A grant that does not name the gate opens nothing, for the model approver too.
        let report = grant_report_by(
            "model",
            &public,
            Some(&out_of_scope),
            model_record(Some(&id)),
            mode,
            &RepoHost,
        );
        assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
        assert!(
            report.text.contains("- The model approver approved the plan, but no plan-approval gate is one that the run's valid grant opens; a person must approve the plan in a new run.\n"),
            "{mode:?}: {}",
            report.text
        );
        // Without a grant, a `grant` gate needs a person whoever approved.
        let report = grant_report_by("model", &public, None, model_record(None), mode, &RepoHost);
        assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
    }
}

/// Another synthetic run id.
const OTHER_RUN: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YZ";

/// A remote decision that approves `plan` and `checks` for `run`, signed with `key`, as
/// the `remote-decision` record of a plan approval (contract §10, "Remote approvals").
fn remote_record(key: &std::path::Path, run: &str, plan: &str, checks: &str) -> serde_json::Value {
    remote_record_with(key, run, plan, checks, None)
}

/// Like [`remote_record`]. `signals` is the decision's `signals` list; `None` leaves the
/// key out, as in a decision signed before the key existed.
fn remote_record_with(
    key: &std::path::Path,
    run: &str,
    plan: &str,
    checks: &str,
    signals: Option<&[&str]>,
) -> serde_json::Value {
    let question = adlc_signals::remote::approval_question(plan).unwrap();
    let mut body = json!({"schema":"adlc.remote/1","repository":"acme/app","run":run,"action":"approve","question":question,
        "plan":plan,"checks":checks,"nonce":"0123456789abcdef0123456789abcdef",
        "issued":"2026-12-09T00:00:00Z","expires":"2026-12-11T00:00:00Z"});
    if let Some(signals) = signals {
        body["signals"] = json!(signals);
    }
    let decision = format!("{body}\n");
    let signature = ssh_sign(key, REMOTE_NAMESPACE, decision.as_bytes());
    json!({"schema":"adlc.remote-record/1","id":adlc_signals::remote::id(decision.as_bytes()),
        "decision":decision,"signature":signature})
}

/// A chain whose plan approval by `approver` carries `record` as its `remote-decision`,
/// against a base that lists `public` in `humanGates.grantKeys`. `record` gets the
/// approved plan and checks digests.
fn remote_report(
    approver: &str,
    public: &str,
    record: impl Fn(&str, &str) -> serde_json::Value,
    host: &dyn HostVerifier,
) -> Report {
    remote_report_with(
        approver,
        public,
        record,
        host,
        false,
        "2026-12-10T00:00:00Z",
        true,
    )
}

/// The time of each statement after the plan approval of a remote approval fixture. It
/// is not before any approval time that these fixtures use.
const AFTER_REMOTE_APPROVAL: &str = "2026-12-11T00:00:00Z";
/// The gate's clock for a remote approval fixture, after every statement of its chain.
const REMOTE_GATE_CLOCK: &str = "2026-12-12T00:00:00Z";

/// Like [`remote_report`]. `required` sets `humanGates.remoteApproval` to `required`,
/// `time` is the plan approval's time, and `with_record` adds the `remote-decision` entry.
fn remote_report_with(
    approver: &str,
    public: &str,
    record: impl Fn(&str, &str) -> serde_json::Value,
    host: &dyn HostVerifier,
    required: bool,
    time: &str,
    with_record: bool,
) -> Report {
    remote_report_recording(
        approver,
        public,
        record,
        host,
        required,
        time,
        with_record,
        &[],
    )
}

/// Like [`remote_report_with`]. The plan approval statement records `signals`.
#[allow(clippy::too_many_arguments)]
fn remote_report_recording(
    approver: &str,
    public: &str,
    record: impl Fn(&str, &str) -> serde_json::Value,
    host: &dyn HostVerifier,
    required: bool,
    time: &str,
    with_record: bool,
    signals: &[&str],
) -> Report {
    let mut gates = json!({"level":"strict","grantKeys":[public]});
    if required {
        gates["remoteApproval"] = json!("required");
    }
    let config = json!({"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":gates})
        .to_string();
    let mut f = Fixture::new(&config);
    f.comments.now = Some(REMOTE_GATE_CLOCK.into());
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let plan = head_covered(&f.repo.0, spec).hash();
    let checks = adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(spec).unwrap());
    let mut remote = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        record(&plan, &checks).to_string().as_bytes(),
    )
    .unwrap();
    remote.name = REMOTE_DECISION_EVIDENCE.into();
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, approver, |_, st| {
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.time = time.into();
                st.predicate.signals = signals.iter().map(|id| id.to_string()).collect();
                st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
                st.predicate
                    .evidence
                    .push(entry(APPROVAL_SCHEMA_EVIDENCE, "adlc.approval/3".into()));
                if with_record {
                    st.predicate.evidence.push(remote.clone());
                }
            } else {
                st.predicate.time = AFTER_REMOTE_APPROVAL.into();
            }
        })
    });
    f.run(Mode::Enforce, host, &Secret::new(String::new()))
}

#[test]
fn a_remote_approval_signed_by_a_listed_key_certifies_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let report = remote_report(
        "remote",
        &public,
        |plan, checks| remote_record(&key, ID, plan, checks),
        &RepoHost,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

#[test]
fn a_forged_replayed_or_misbound_remote_approval_fails_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let Some((_other_folder, other_key, _)) = grant_key() else {
        return;
    };
    let other_plan = format!("sha256:{}", "e".repeat(64));
    // Each case: the approver, the record, the host, and a part of the finding.
    type Record<'a> = Box<dyn Fn(&str, &str) -> serde_json::Value + 'a>;
    let cases: Vec<(&str, Record<'_>, &dyn HostVerifier, &str)> = vec![
        (
            "remote",
            Box::new(|plan, checks| remote_record(&other_key, ID, plan, checks)),
            &RepoHost,
            "does not verify with a key in humanGates.grantKeys",
        ),
        (
            "remote",
            Box::new(|plan, checks| remote_record(&key, OTHER_RUN, plan, checks)),
            &RepoHost,
            "for run T-01M9ZK3V7Q4X8N2B6D0R5WJ1YZ,",
        ),
        (
            "remote",
            Box::new(|_, checks| remote_record(&key, ID, &other_plan, checks)),
            &RepoHost,
            "Sign a decision for the current plan",
        ),
        (
            "remote",
            Box::new(|plan, _| {
                remote_record(&key, ID, plan, &format!("sha256:{}", "f".repeat(64)))
            }),
            &RepoHost,
            "The Appendix checks changed",
        ),
        (
            "remote",
            Box::new(|plan, checks| remote_record(&key, ID, plan, checks)),
            &Host("author@example.org"),
            "repository of this run is unknown",
        ),
        (
            "remote",
            Box::new(|plan, checks| {
                let mut record = remote_record(&key, ID, plan, checks);
                record["id"] = json!("remote-000000000000");
                record
            }),
            &RepoHost,
            "its id does not match",
        ),
        (
            "person",
            Box::new(|plan, checks| remote_record(&key, ID, plan, checks)),
            &RepoHost,
            "not Adlc-Approval-Source: remote",
        ),
    ];
    for (approver, record, host, needle) in cases {
        let report = remote_report(approver, &public, record, host);
        assert_eq!(report.verdict, Verdict::Fail, "{needle}: {}", report.text);
        assert!(report.text.contains(needle), "{needle}: {}", report.text);
        assert!(
            report
                .text
                .contains("A person must approve the plan in a new run."),
            "{needle}: {}",
            report.text
        );
    }
}

/// A host that verifies every signature for an identity outside the allowed domain, as
/// for a run in a cloud container.
struct CloudHost;
impl HostVerifier for CloudHost {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        Host("agent@users.noreply.example.net").verify(sha)
    }
    fn repository(&self) -> Option<String> {
        Some("acme/app".into())
    }
}

/// Like [`remote_record`]. With `signer`, the decision also delegates that run signer
/// key until the given time (contract §10, "Delegated run signers").
/// The decision is valid from `issued` for two days; `nonce` tells decisions apart.
fn delegating_record(
    key: &std::path::Path,
    plan: &str,
    checks: &str,
    signer: Option<(&str, &str)>,
    (issued, expires, nonce): (&str, &str, &str),
) -> serde_json::Value {
    let question = adlc_signals::remote::approval_question(plan).unwrap();
    let mut decision = json!({"schema":"adlc.remote/1","repository":"acme/app","run":ID,"action":"approve","question":question,
        "plan":plan,"checks":checks,"nonce":nonce,"issued":issued,"expires":expires});
    if let Some((signer, until)) = signer {
        decision["signer"] = json!(signer);
        decision["signerExpires"] = json!(until);
    }
    let decision = format!("{decision}\n");
    let signature = ssh_sign(key, REMOTE_NAMESPACE, decision.as_bytes());
    json!({"schema":"adlc.remote-record/1","id":adlc_signals::remote::id(decision.as_bytes()),
        "decision":decision,"signature":signature})
}

/// One remote plan approval of a delegated chain: what the decision delegates, the
/// decision's issue time, its expiry and nonce, and the time of the approval statement.
struct Approval<'a> {
    signer: Option<(&'a str, &'a str)>,
    decision: (&'a str, &'a str, &'a str),
    time: &'a str,
}

/// The approval of [`delegated_report`].
fn one_approval<'a>(signer: Option<(&'a str, &'a str)>) -> Approval<'a> {
    Approval {
        signer,
        decision: (
            "2026-12-09T00:00:00Z",
            "2026-12-11T00:00:00Z",
            "0123456789abcdef0123456789abcdef",
        ),
        time: "2026-12-10T00:00:00Z",
    }
}

/// A chain that the run key `run_key` signed, as in a cloud container. Its plan approval
/// comes from a remote decision that `owner_key` signed. `signing` is added to the base's
/// signing settings, `signer` is what the decision delegates, `later` is the time of the
/// statements after the approval, and `now` is the gate's clock.
fn delegated_report(
    owner_key: &std::path::Path,
    owner_public: &str,
    run_key: &std::path::Path,
    signing: serde_json::Value,
    signer: Option<(&str, &str)>,
    later: &str,
    now: &str,
) -> Report {
    delegated_chain_report(
        owner_key,
        owner_public,
        run_key,
        signing,
        &[one_approval(signer)],
        later,
        now,
        &Extra::default(),
    )
}

/// What a delegated chain adds to the base and to its certificate.
#[derive(Default)]
struct Extra {
    /// The organisation policy file of the trusted base.
    policy: Option<serde_json::Value>,
    /// Evidence entries of the certificate: a name and its JSON record.
    closing: Vec<(&'static str, serde_json::Value)>,
    /// Extra `gate` settings in the base config.
    gate: Option<serde_json::Value>,
}

/// Like [`delegated_report`], with one plan approval statement for each of `approvals`,
/// in order, before the other steps.
#[allow(clippy::too_many_arguments)]
fn delegated_chain_report(
    owner_key: &std::path::Path,
    owner_public: &str,
    run_key: &std::path::Path,
    signing: serde_json::Value,
    approvals: &[Approval<'_>],
    later: &str,
    now: &str,
    extra: &Extra,
) -> Report {
    let f = delegated_fixture(
        owner_key,
        owner_public,
        run_key,
        signing,
        approvals,
        later,
        extra,
    );
    with_host_times(None, Some(now), || {
        f.run(Mode::Enforce, &CloudHost, &Secret::new(String::new()))
    })
}

#[allow(clippy::too_many_arguments)]
fn delegated_fixture(
    owner_key: &std::path::Path,
    owner_public: &str,
    run_key: &std::path::Path,
    signing: serde_json::Value,
    approvals: &[Approval<'_>],
    later: &str,
    extra: &Extra,
) -> Fixture {
    let mut settings = json!({"mode":"git","emailDomain":"example.org"});
    for (name, value) in signing.as_object().unwrap() {
        settings[name] = value.clone();
    }
    let mut config =
        json!({"signing":settings,"humanGates":{"level":"strict","grantKeys":[owner_public]}});
    if let Some(gate) = &extra.gate {
        config["gate"] = gate.clone();
    }
    if extra.policy.is_some() {
        config["policy"] = json!(ORG_POLICY);
    }
    let mut f = Fixture::new(&config.to_string());
    if let Some(policy) = &extra.policy {
        // The organisation policy is part of the trusted base.
        git(
            &f.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
        );
        std::fs::create_dir_all(f.repo.0.join("policy")).unwrap();
        let base = f.repo.commit(ORG_POLICY, &policy.to_string());
        git(&f.repo.0, &["checkout", "--quiet", "main"]);
        git(&f.repo.0, &["rebase", "--quiet", "--onto", &base, &f.base]);
        f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
        f.base = base;
    }
    let closing: Vec<EvidenceRef> = extra
        .closing
        .iter()
        .map(|(name, value)| {
            let mut entry = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                value.to_string().as_bytes(),
            )
            .unwrap();
            entry.name = (*name).into();
            entry
        })
        .collect();
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let plan = head_covered(&f.repo.0, spec).hash();
    let checks = adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(spec).unwrap());
    let records: Vec<_> = approvals
        .iter()
        .map(|approval| {
            let mut remote = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                delegating_record(
                    owner_key,
                    &plan,
                    &checks,
                    approval.signer,
                    approval.decision,
                )
                .to_string()
                .as_bytes(),
            )
            .unwrap();
            remote.name = REMOTE_DECISION_EVIDENCE.into();
            remote
        })
        .collect();
    let mut steps = vec!["plan-approval"; approvals.len()];
    steps.extend_from_slice(STEPS);
    let run_signer = Signer::RunKey {
        key: run_key.to_path_buf(),
    };
    reuse_object_reads(|| {
        f.chain_steps_with(&steps, false, "remote", &run_signer, |at, st| {
            if let Some(approval) = approvals.get(at) {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.time = approval.time.into();
                st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
                st.predicate
                    .evidence
                    .push(entry(APPROVAL_SCHEMA_EVIDENCE, "adlc.approval/3".into()));
                st.predicate.evidence.push(records[at].clone());
            } else {
                st.predicate.time = later.into();
            }
            if st.predicate.step == "certificate" {
                st.predicate.evidence.extend(closing.clone());
            }
        })
    });
    f
}

/// Runs a delegated cloud chain with `builders` as `ADLC_BUILDERS`, where the host reports
/// `login` as the verified committer of every statement. `None` without ssh-keygen.
pub(crate) fn delegated_builder_report(login: &str, builders: &str) -> Option<(Report, String)> {
    let (_owner_folder, owner_key, owner_public) = grant_key()?;
    let (_run_folder, run_key, run_public) = grant_key()?;
    let run_public = run_public.rsplit_once(' ').unwrap().0;
    let now = "2026-12-12T00:00:00Z";
    let mut f = delegated_fixture(
        &owner_key,
        &owner_public,
        &run_key,
        json!({}),
        &[one_approval(Some((run_public, "2026-12-18T00:00:00Z")))],
        "2026-12-10T01:00:00Z",
        &Extra {
            gate: Some(json!({"requireOfficialBuild": true})),
            ..Extra::default()
        },
    );
    f.comments.verified_committer = Some(login.to_owned());
    let input = Input {
        base: &f.base,
        head: &f.head,
        pr: 7,
        mode: Some(Mode::Enforce),
        redactor: &Secret::new(String::new()),
    };
    let git = SafeGit(f.repo.0.clone());
    let report = with_host_times(None, Some(now), || {
        verify_with_eval_builders(input, &git, &CloudHost, &f.comments, false, Some(builders))
    });
    Some((report, f.comments.body()))
}

#[test]
fn a_cloud_chain_under_an_owner_delegated_run_signer_certifies_contract() {
    let Some((_folder, owner_key, owner_public)) = grant_key() else {
        return;
    };
    let Some((_run_folder, run_key, run_public)) = grant_key() else {
        return;
    };
    // The public key line of the test key ends with a comment; a signer has none.
    let run_public = run_public.rsplit_once(' ').unwrap().0;
    // Delegated run signers are on by default; `allowed` says the same.
    for signing in [json!({}), json!({"delegatedSigners":"allowed"})] {
        let report = delegated_report(
            &owner_key,
            &owner_public,
            &run_key,
            signing.clone(),
            Some((run_public, "2026-12-16T00:00:00Z")),
            "2026-12-10T01:00:00Z",
            "2026-12-15T23:59:59Z",
        );
        assert_eq!(report.verdict, Verdict::Pass, "{signing}: {}", report.text);
        assert!(
            report.text.contains("Signed by a delegated run signer")
                && report.text.contains("7 statements"),
            "{signing}: {}",
            report.text
        );
    }
}

#[test]
fn a_cloud_chain_without_a_holding_delegation_stays_evidence_only_contract() {
    let Some((_folder, owner_key, owner_public)) = grant_key() else {
        return;
    };
    let Some((_run_folder, run_key, run_public)) = grant_key() else {
        return;
    };
    let Some((_other_folder, _, other_public)) = grant_key() else {
        return;
    };
    let run_public = run_public.rsplit_once(' ').unwrap().0;
    let other_public = other_public.rsplit_once(' ').unwrap().0;
    let until = "2026-12-16T00:00:00Z";
    let soon = "2026-12-10T01:00:00Z";
    let before = "2026-12-11T00:00:00Z";
    // Each case: the base's extra signing settings, what the decision delegates, the time
    // of the statements after the approval, and the gate's clock.
    let cases = [
        // With the opt-in off, nothing changes.
        (
            "opt-in off",
            json!({"delegatedSigners":"off"}),
            Some((run_public, until)),
            soon,
            before,
        ),
        // The owner delegated nothing.
        (
            "no signer",
            json!({"delegatedSigners":"allowed"}),
            None,
            soon,
            before,
        ),
        // The owner delegated another key than the one that signed.
        (
            "other key",
            json!({"delegatedSigners":"allowed"}),
            Some((other_public, until)),
            soon,
            before,
        ),
        // The gate's clock is at the expiry. The statements have earlier times, which the
        // run writes: a backdated statement does not outlive the delegation.
        (
            "backdated",
            json!({"delegatedSigners":"allowed"}),
            Some((run_public, until)),
            soon,
            until,
        ),
        // The statements are from the expiry on.
        (
            "expired",
            json!({"delegatedSigners":"allowed"}),
            Some((run_public, until)),
            until,
            "2026-12-16T00:01:00Z",
        ),
    ];
    for (name, signing, signer, later, now) in cases {
        let report = delegated_report(
            &owner_key,
            &owner_public,
            &run_key,
            signing,
            signer,
            later,
            now,
        );
        assert_eq!(report.verdict, Verdict::Fail, "{name}: {}", report.text);
        assert!(
            report.text.contains("Signatures: evidence-only."),
            "{name}: {}",
            report.text
        );
        assert!(
            !report.text.contains("Signed by a delegated run signer"),
            "{name}: {}",
            report.text
        );
    }
}

#[test]
fn the_organisation_policy_turns_delegated_signers_off_over_the_repository_contract() {
    let Some((_folder, owner_key, owner_public)) = grant_key() else {
        return;
    };
    let Some((_run_folder, run_key, run_public)) = grant_key() else {
        return;
    };
    let run_public = run_public.rsplit_once(' ').unwrap().0;
    let report = |signing: serde_json::Value, policy: serde_json::Value| {
        delegated_chain_report(
            &owner_key,
            &owner_public,
            &run_key,
            signing,
            &[one_approval(Some((run_public, "2026-12-16T00:00:00Z")))],
            "2026-12-10T01:00:00Z",
            "2026-12-15T23:59:59Z",
            &Extra {
                policy: Some(policy),
                ..Extra::default()
            },
        )
    };
    // `off` in the organisation policy wins over `allowed` in the repository config.
    let off = report(
        json!({"delegatedSigners":"allowed"}),
        json!({"signing":{"mode":"git","emailDomain":"example.org","delegatedSigners":"off"}}),
    );
    assert_eq!(off.verdict, Verdict::Fail, "{}", off.text);
    assert!(
        off.text.contains("Signatures: evidence-only."),
        "{}",
        off.text
    );
    assert!(
        !off.text.contains("Signed by a delegated run signer"),
        "{}",
        off.text
    );
    // A policy that does not name the key keeps the default.
    let on = report(
        json!({}),
        json!({"signing":{"mode":"git","emailDomain":"example.org"}}),
    );
    assert_eq!(on.verdict, Verdict::Pass, "{}", on.text);
}

#[test]
fn a_terminal_grant_signed_by_the_delegated_run_key_never_holds_contract() {
    let Some((_folder, owner_key, owner_public)) = grant_key() else {
        return;
    };
    let Some((_run_folder, run_key, run_public)) = grant_key() else {
        return;
    };
    let run_public = run_public.rsplit_once(' ').unwrap().0;
    // A terminal grant with a person's trailers, signed by the run key.
    let folder = Repo::empty();
    let text = terminal_grant_file(&["planApproval.unclear-request"]).to_string();
    let id = adlc_signals::grants::id(text.as_bytes());
    let run_signer = Signer::RunKey {
        key: run_key.clone(),
    };
    let commit = write_grant(
        &folder.0,
        &id,
        text.as_bytes(),
        &run_signer,
        false,
        adlc_evidence::ApprovalSource::Terminal,
    )
    .unwrap();
    assert!(adlc_evidence::signed_by(&folder.0, &commit, run_public));
    let raw =
        String::from_utf8(git_bytes(&folder.0, &["cat-file", "commit", &commit], b"")).unwrap();
    let grant =
        json!({"schema":"adlc.run-grant/1","id":id,"grant":text,"signature":"","commit":raw});
    let report = delegated_chain_report(
        &owner_key,
        &owner_public,
        &run_key,
        json!({}),
        &[one_approval(Some((run_public, "2026-12-16T00:00:00Z")))],
        "2026-12-10T01:00:00Z",
        "2026-12-15T23:59:59Z",
        &Extra {
            closing: vec![("run-grant", grant)],
            ..Extra::default()
        },
    );
    // The delegation certifies the run's statements, but the grant is judged by the host
    // and the domain only, so it does not hold.
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report
            .text
            .contains(&format!("The run's grant `{id}` does not hold")),
        "{}",
        report.text
    );
    assert!(report.text.contains("allowed person"), "{}", report.text);
}

#[test]
fn a_waiver_never_certifies_under_a_delegated_run_signer_contract() {
    let Some((_run_folder, run_key, run_public)) = grant_key() else {
        return;
    };
    let run_public = run_public.rsplit_once(' ').unwrap().0.to_string();
    let delegation = Delegation {
        id: "remote-000000000000".into(),
        key: run_public,
        expires: "2026-12-16T00:00:00Z".into(),
        from: None,
    };
    let domain = Domain::parse("example.org").unwrap();
    let run_signer = Signer::RunKey { key: run_key };
    // A person's waiver and a policy waiver, each signed by the delegated run key, with
    // every approval and policy waiver that the gate can allow.
    for approver in ["person", "policy-waiver"] {
        let f = Fixture::standard();
        let mut steps = vec!["plan-approval"];
        steps.extend(not_run_review_steps(&[WAIVER_STEP]));
        reuse_object_reads(|| {
            f.chain_steps_with(&steps, false, approver, &run_signer, |_, st| {
                st.predicate.time = "2026-12-10T01:00:00Z".into();
                not_run_review(&f, st);
            })
        });
        let entries = read_chain(&f.repo.0, ID).unwrap();
        let report = check_chain_entries_delegated(
            &f.repo.0,
            ID,
            &Verify::Host(&CloudHost, &domain),
            &entries,
            Allowed {
                express: true,
                policy: true,
                policy_waiver: true,
                leader: false,
            },
            std::slice::from_ref(&delegation),
            "2026-12-11T00:00:00Z",
        )
        .unwrap();
        let commits = &report.signatures.commits;
        let waiver_at = steps.iter().position(|step| *step == WAIVER_STEP).unwrap();
        assert_eq!(
            commits[waiver_at].outcome,
            Outcome::EvidenceOnly {
                reason: "delegated-signer-waiver".into()
            },
            "{approver}"
        );
        assert_eq!(commits[waiver_at].delegation, None, "{approver}");
        // The run's own statements still certify under the delegation.
        let build_at = steps.iter().position(|step| *step == "build").unwrap();
        assert_eq!(commits[build_at].outcome, Outcome::Certified, "{approver}");
    }
}

#[test]
fn a_newer_delegation_of_the_run_signer_holds_after_an_older_one_expires_contract() {
    let Some((_folder, owner_key, owner_public)) = grant_key() else {
        return;
    };
    let Some((_run_folder, run_key, run_public)) = grant_key() else {
        return;
    };
    let Some((_other_folder, _, other_public)) = grant_key() else {
        return;
    };
    let run_public = run_public.rsplit_once(' ').unwrap().0;
    let other_public = other_public.rsplit_once(' ').unwrap().0;
    // The owner approves twice, as after a late signal or a rebase. The older approval
    // delegates the run key until 2026-12-12; the newer one delegates `newer` until
    // 2026-12-18. `now` is the gate's clock.
    let report = |newer: &str, now: &str| {
        let approvals = [
            Approval {
                signer: Some((run_public, "2026-12-12T00:00:00Z")),
                decision: (
                    "2026-12-09T00:00:00Z",
                    "2026-12-11T00:00:00Z",
                    "0123456789abcdef0123456789abcdef",
                ),
                time: "2026-12-10T00:00:00Z",
            },
            Approval {
                signer: Some((newer, "2026-12-18T00:00:00Z")),
                decision: (
                    "2026-12-12T00:00:00Z",
                    "2026-12-14T00:00:00Z",
                    "fedcba9876543210fedcba9876543210",
                ),
                time: "2026-12-12T01:00:00Z",
            },
        ];
        delegated_chain_report(
            &owner_key,
            &owner_public,
            &run_key,
            json!({"delegatedSigners":"allowed"}),
            &approvals,
            "2026-12-12T02:00:00Z",
            now,
            &Extra::default(),
        )
    };
    // The gate's clock is after the older expiry and before the newer one.
    let pass = report(run_public, "2026-12-13T00:00:00Z");
    assert_eq!(pass.verdict, Verdict::Pass, "{}", pass.text);
    assert_eq!(
        pass.text
            .matches("Signed by a delegated run signer:")
            .count(),
        1,
        "{}",
        pass.text
    );
    assert!(
        pass.text.contains("Signed by a delegated run signer")
            && pass.text.contains("8 statements"),
        "{}",
        pass.text
    );
    // Each case: the key that the newer approval delegates and the gate's clock.
    let cases = [
        // Both delegations expired.
        ("both expired", run_public, "2026-12-18T00:00:00Z"),
        // The older delegation expired, and the newer one names another key.
        ("newer key differs", other_public, "2026-12-13T00:00:00Z"),
    ];
    for (name, newer, now) in cases {
        let report = report(newer, now);
        assert_eq!(report.verdict, Verdict::Fail, "{name}: {}", report.text);
        assert!(
            report.text.contains("Signatures: evidence-only."),
            "{name}: {}",
            report.text
        );
        assert!(
            !report.text.contains("Signed by a delegated run signer"),
            "{name}: {}",
            report.text
        );
    }
}

#[test]
fn a_remote_approval_covers_only_the_gated_signals_that_it_signs_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let report = |decision: Option<&[&str]>, recorded: &[&str]| {
        remote_report_recording(
            "remote",
            &public,
            |plan, checks| remote_record_with(&key, ID, plan, checks, decision),
            &RepoHost,
            false,
            "2026-12-10T00:00:00Z",
            true,
            recorded,
        )
    };
    let unsigned = "which the decision does not list";
    // A decision that signs the gated signal that the approval records holds. A signal
    // that is not gated needs no signature.
    let signed = report(
        Some(&["gate-policy-change"]),
        &["behavior-change", "gate-policy-change"],
    );
    assert!(!signed.text.contains(unsigned), "{}", signed.text);
    assert!(
        !signed.text.contains("The remote approval in"),
        "{}",
        signed.text
    );
    // An approval that records a gated signal that the decision does not list fails, and
    // so does one whose decision has no signals key.
    for (decision, recorded) in [
        (Some(&[][..]), &["gate-policy-change"][..]),
        (
            Some(&["sensitive-code"][..]),
            &["sensitive-code", "trust-root-change"][..],
        ),
        (None, &["ownership-change"][..]),
    ] {
        let failed = report(decision, recorded);
        assert_eq!(failed.verdict, Verdict::Fail, "{}", failed.text);
        assert!(failed.text.contains(unsigned), "{}", failed.text);
        assert!(
            failed.text.contains("A person must approve"),
            "{}",
            failed.text
        );
    }
    // An old decision without the key still holds when the approval records no gated
    // signal.
    let old = report(None, &["behavior-change"]);
    assert_eq!(old.verdict, Verdict::Pass, "{}", old.text);
}

/// A remote decision that reopens `run` at `commit` for `round` on `items`, signed with
/// `key`, as the `remote` record of a feedback round (contract §10, "Remote reopens").
fn reopen_record(
    key: &std::path::Path,
    run: &str,
    commit: &str,
    round: u64,
    items: &[&str],
) -> serde_json::Value {
    let decision = format!(
        "{}\n",
        json!({"schema":"adlc.remote/1","repository":"acme/app","run":run,"action":"reopen",
            "question":format!("reopen-{}", &commit[..12]),"commit":commit,"round":round,"items":items,
            "nonce":"00112233445566778899aabbccddeeff",
            "issued":"2026-11-11T00:00:00Z","expires":"2026-11-13T00:00:00Z"})
    );
    let signature = ssh_sign(key, REMOTE_NAMESPACE, decision.as_bytes());
    json!({"schema":"adlc.remote-record/1","id":adlc_signals::remote::id(decision.as_bytes()),
        "decision":decision,"signature":signature})
}

/// A certified chain that `rounds` feedback rounds reopen, each on `items` and with a new
/// certificate, against a base that lists `public` in `humanGates.grantKeys`. `remote`
/// gives each round's `remote` record from the round number and the certified commit.
/// `approver` `remote-reopen` writes the rounds with `Adlc-Approval-Source: remote`.
fn reopen_report(
    approver: &str,
    public: &str,
    rounds: u64,
    items: &[&str],
    remote: impl Fn(u64, &str) -> Option<serde_json::Value>,
    host: &dyn HostVerifier,
) -> Report {
    reopen_report_until(approver, Some(public), rounds, items, remote, host, 0)
}

/// [`reopen_report`], with a base that lists no grant key when `public` is `None`. The
/// chain leaves out its last `trim` statements: with 1, the last round stops before its
/// certificate.
#[derive(Default)]
struct RoundExtra {
    confirmed_paths: Vec<String>,
    round_scoped: bool,
}

fn reopen_report_until(
    approver: &str,
    public: Option<&str>,
    rounds: u64,
    items: &[&str],
    remote: impl Fn(u64, &str) -> Option<serde_json::Value>,
    host: &dyn HostVerifier,
    trim: usize,
) -> Report {
    reopen_report_until_extra(
        approver,
        public,
        rounds,
        items,
        remote,
        host,
        trim,
        &RoundExtra::default(),
    )
}

#[allow(clippy::too_many_arguments)]
fn reopen_report_until_extra(
    approver: &str,
    public: Option<&str>,
    rounds: u64,
    items: &[&str],
    remote: impl Fn(u64, &str) -> Option<serde_json::Value>,
    host: &dyn HostVerifier,
    trim: usize,
    extra: &RoundExtra,
) -> Report {
    let mut gates = json!({"level":"strict"});
    if let Some(public) = public {
        gates["grantKeys"] = json!([public]);
    }
    let config = json!({"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":gates})
        .to_string();
    let mut f = Fixture::new(&config);
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let plan = head_covered(&f.repo.0, spec).hash();
    let checks = adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(spec).unwrap());
    let certified = f.head.clone();
    let synthetic = !extra.confirmed_paths.is_empty() || extra.round_scoped;
    let mut round_commits = Vec::new();
    if synthetic {
        std::fs::create_dir_all(f.repo.0.join("src")).unwrap();
        for round in 1..=rounds {
            round_commits.push(f.repo.commit(
                "src/round.rs",
                &format!("pub fn round() -> u8 {{ {round} }}\n"),
            ));
        }
    }
    let mut records = Vec::new();
    let mut base_commit = certified.clone();
    for round in 1..=rounds {
        let head_commit = round_commits
            .get(round as usize - 1)
            .cloned()
            .unwrap_or_else(|| base_commit.clone());
        let mut record = json!({"schema":"adlc.feedback-round/1","run":ID,"round":round,
            "pullRequest":{"number":7,"url":"https://github.com/acme/app/pull/7","headSha":head_commit},
            "base":base_commit,"untrusted":true,
            "items":items.iter().map(|id| json!({"id":id,"untrusted":true})).collect::<Vec<_>>()});
        if head_commit != base_commit {
            record["head"] = json!(head_commit);
            record["adopted"] = json!([{"sha": head_commit, "subject": "Synthetic round commit"}]);
        }
        if let Some(value) = remote(round, &base_commit) {
            record["remote"] = value;
        }
        let mut evidence = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            record.to_string().as_bytes(),
        )
        .unwrap();
        evidence.name = FEEDBACK_ROUND_EVIDENCE.into();
        records.push(evidence);
        base_commit = head_commit;
    }
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    let round_steps: Vec<&str> = if extra.round_scoped {
        vec![
            "build",
            "static-checks",
            "mutation",
            "review",
            "second-opinion",
            "certificate",
        ]
    } else {
        STEPS[1..].to_vec()
    };
    for _ in 0..rounds {
        steps.push(FEEDBACK_ROUND_STEP);
        steps.extend_from_slice(&round_steps);
    }
    assert!(trim < STEPS.len(), "a trim keeps the feedback round");
    steps.truncate(steps.len() - trim);
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, approver, |index, st| {
            if synthetic {
                let round_before = steps[..index]
                    .iter()
                    .filter(|step| **step == FEEDBACK_ROUND_STEP)
                    .count();
                let round_at = steps[..=index]
                    .iter()
                    .filter(|step| **step == FEEDBACK_ROUND_STEP)
                    .count();
                let target = if st.predicate.step == FEEDBACK_ROUND_STEP {
                    round_commits
                        .get(round_at.saturating_sub(1))
                        .cloned()
                        .unwrap_or_else(|| certified.clone())
                } else if round_before >= 1 {
                    round_commits[round_before - 1].clone()
                } else {
                    certified.clone()
                };
                if target != f.head {
                    st.subject[0].digest = subject(&f.repo.0, &target, Some(&f.base)).unwrap();
                }
            }
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
                st.predicate
                    .evidence
                    .push(entry(APPROVAL_SCHEMA_EVIDENCE, "adlc.approval/3".into()));
            }
            if st.predicate.step == FEEDBACK_ROUND_STEP {
                let round = steps[..index]
                    .iter()
                    .filter(|step| **step == FEEDBACK_ROUND_STEP)
                    .count();
                st.predicate.evidence = vec![records[round].clone()];
            }
            if st.predicate.step == "second-opinion" {
                st.predicate.missing_capabilities = vec!["round-scoped".into()];
            }
            if st.predicate.step == "review" && !extra.confirmed_paths.is_empty() {
                let in_round = steps[..index]
                    .iter()
                    .filter(|step| **step == FEEDBACK_ROUND_STEP)
                    .count()
                    >= 1;
                if in_round {
                    let record = json!({
                        "schema": adlc_evidence::CONFIRMED_FINDINGS_SCHEMA,
                        "paths": extra.confirmed_paths,
                    });
                    let mut evidence = put_evidence(
                        &f.repo.0,
                        ID,
                        EvidenceKind::TestOutput,
                        record.to_string().as_bytes(),
                    )
                    .unwrap();
                    evidence.name = adlc_evidence::CONFIRMED_FINDINGS_EVIDENCE.into();
                    st.predicate.evidence.push(evidence);
                }
            }
        })
    });
    f.run(Mode::Enforce, host, &Secret::new(String::new()))
}

/// Section 10: an earlier certificate never covers the head of a later round. Until
/// the round's own certificate exists, the check fails.
#[test]
fn a_feedback_round_without_its_own_certificate_fails_contract() {
    let items = ["review-comment-61"];
    let closed = reopen_report_until("person", None, 1, &items, |_, _| None, &RepoHost, 0);
    assert_eq!(closed.verdict, Verdict::Pass, "{}", closed.text);
    let open = reopen_report_until("person", None, 1, &items, |_, _| None, &RepoHost, 1);
    assert_eq!(open.verdict, Verdict::Fail, "{}", open.text);
    assert!(
        open.text.contains("feedback round has no certificate"),
        "{}",
        open.text
    );
}

/// Checks each vector of `file` with `report`, which runs the gate on the vector's chain.
/// Each case builds its own repository, and almost all of its time is git starts, which
/// cost the most on Windows. So the cases run on a few threads. Every case still runs,
/// and the failures are reported in file order.
fn gate_vectors(file: &str, text: &str, report: impl Fn(&vectors::Case) -> Report + Sync) {
    let cases = vectors::parse(file, text).expect("read the gate vectors");
    assert!(!cases.is_empty());
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(case) = cases.get(index) else { break };
                    let failures = gate_vector(file, case, &report);
                    found.lock().unwrap().push((index, failures));
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    found.sort_by_key(|(index, _)| *index);
    let failures: Vec<String> = found.into_iter().flat_map(|(_, f)| f).collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The failures of one gate vector case.
fn gate_vector(
    file: &str,
    case: &vectors::Case,
    report: &impl Fn(&vectors::Case) -> Report,
) -> Vec<String> {
    schema::check_vector(file, &case.value)
        .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
    let report = report(case);
    let expect = case.get("expect");
    let verdict = match report.verdict {
        Verdict::Pass => "pass",
        Verdict::Fail => "fail",
        _ => "other",
    };
    let mut failures = Vec::new();
    if verdict != expect["verdict"] {
        failures.push(format!("{}: verdict {verdict}: {}", case.at(), report.text));
    }
    if let Some(finding) = expect["finding"].as_str()
        && !report.text.contains(finding)
    {
        failures.push(format!("{}: no {finding:?}: {}", case.at(), report.text));
    }
    failures
}

/// A single feedback round whose plan changes in the round, with one plan approval before
/// each approved build. `round_approvals` approvals are placed before the first builds.
fn plan_revision_report(
    revisions: u64,
    round_approvals: u64,
    builds: u64,
    trim: usize,
    plan_case: Option<&str>,
) -> Report {
    let config = json!({"signing":{"mode":"git","emailDomain":"example.org"}}).to_string();
    let mut f = Fixture::new(&config);
    let base_spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    let spec_for = |revision: u64| {
        if revision == 0 {
            base_spec.to_owned()
        } else {
            base_spec.replace("Change behavior.", &format!("Change behavior {revision}."))
        }
    };
    f.head = f
        .repo
        .commit(&format!(".adlc/changes/{ID}/spec.md"), &spec_for(0));
    let certified = f.head.clone();
    let mut plan_commits = vec![certified.clone()];
    let mut plan_hashes = Vec::new();
    let mut checks_hashes = Vec::new();
    for revision in 0..=revisions {
        let text = spec_for(revision);
        plan_hashes.push(head_covered(&f.repo.0, &text).hash());
        checks_hashes.push(adlc_ticket::approval::checks_hash(
            &adlc_ticket::spec::parse(&text).unwrap(),
        ));
        if revision > 0 {
            let commit = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), &text);
            plan_commits.push(commit);
        }
    }
    let mut head = plan_commits.last().unwrap().clone();
    let mut build_target = None;
    match plan_case {
        Some("deleted-at-build") => {
            git(
                &f.repo.0,
                // adlc-lint-ignore run-data-reference -- This fixture deletes the spec of a synthetic run folder and reads no run data.
                &["rm", "--quiet", &format!(".adlc/changes/{ID}/spec.md")],
            );
            git(
                &f.repo.0,
                &[
                    "commit",
                    "--quiet",
                    "--no-gpg-sign",
                    "-m",
                    "Synthetic plan deletion",
                ],
            );
            build_target = Some(git(&f.repo.0, &["rev-parse", "HEAD"]));
            head = f
                .repo
                // adlc-lint-ignore run-data-reference -- This fixture restores the spec of a synthetic run folder and reads no run data.
                .commit(&format!(".adlc/changes/{ID}/spec.md"), &spec_for(0));
        }
        Some("unchanged-old-approval") => build_target = Some(certified.clone()),
        _ => {}
    }
    f.head = head.clone();
    let mut record = json!({"schema":"adlc.feedback-round/1","run":ID,"round":1,
        "pullRequest":{"number":7,"url":"https://github.com/acme/app/pull/7","headSha":head},
        "base":certified,"untrusted":true,
        "items":[{"id":"review-comment-61","untrusted":true}]});
    if head != certified {
        record["head"] = json!(head);
        record["adopted"] = json!([{"sha":head,"subject":"Synthetic plan revision"}]);
    }
    let mut evidence = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        record.to_string().as_bytes(),
    )
    .unwrap();
    evidence.name = FEEDBACK_ROUND_EVIDENCE.into();
    let builds = builds.max(1);
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    steps.push(FEEDBACK_ROUND_STEP);
    for build in 1..=builds {
        if build <= round_approvals {
            steps.push("plan-approval");
        }
        steps.push("build");
    }
    steps.extend_from_slice(&["static-checks", "mutation", "review", "certificate"]);
    assert!(trim < steps.len(), "a trim keeps the feedback round");
    steps.truncate(steps.len() - trim);
    let round_at = steps
        .iter()
        .position(|step| *step == FEEDBACK_ROUND_STEP)
        .unwrap();
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, "person", |index, st| {
            if st.predicate.step == "plan-approval" {
                let ordinal = steps[..=index]
                    .iter()
                    .filter(|step| **step == "plan-approval")
                    .count();
                let revision = if ordinal == 1 {
                    0
                } else {
                    (ordinal - 1).min(revisions as usize)
                };
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = if plan_case == Some("unchanged-old-approval") {
                    vec![entry("approved-plan", plan_hashes[0].clone())]
                } else {
                    let mut evidence = plan_and_checks(
                        plan_hashes[revision].clone(),
                        checks_hashes[revision].clone(),
                    );
                    evidence.push(entry(APPROVAL_SCHEMA_EVIDENCE, "adlc.approval/3".into()));
                    evidence
                };
            }
            if st.predicate.step == "build" && index > round_at {
                let ordinal = steps[..=index]
                    .iter()
                    .skip(round_at + 1)
                    .filter(|step| **step == "build")
                    .count();
                let revision = if round_approvals == 0 {
                    0
                } else {
                    ordinal.min(revisions.max(1) as usize)
                };
                let target = build_target.as_ref().unwrap_or(&plan_commits[revision]);
                if target != &f.head {
                    st.subject[0].digest = subject(&f.repo.0, target, Some(&f.base)).unwrap();
                }
            }
            if st.predicate.step == FEEDBACK_ROUND_STEP {
                st.predicate.evidence = vec![evidence.clone()];
            }
        })
    });
    f.run(Mode::Enforce, &RepoHost, &Secret::new(String::new()))
}

/// Section 10: the gate judges only the last certificate. The vectors pin a feedback
/// round with its certificate, with its steps but no certificate, and with only its
/// signed statement.
#[test]
fn feedback_round_vectors_pass() {
    gate_vectors(
        "gate/feedback-round.jsonl",
        include_str!("../../../../conformance/vectors/gate/feedback-round.jsonl"),
        |case| {
            let trim = match case.str("lastRound") {
                "certified" => 0,
                "checked" => 1,
                // Only the signed feedback-round statement: none of the round's steps.
                "signed" => STEPS.len() - 1,
                other => panic!("{}: lastRound {other}", case.at()),
            };
            let plan_case = case
                .value
                .get("planCase")
                .and_then(serde_json::Value::as_str);
            if let Some(revisions) = case
                .value
                .get("planRevisions")
                .and_then(serde_json::Value::as_u64)
                .or_else(|| plan_case.map(|_| 0))
            {
                let approvals = case
                    .value
                    .get("roundApprovals")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                let builds = case
                    .value
                    .get("builds")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(1);
                return plan_revision_report(revisions, approvals, builds, trim, plan_case);
            }
            let rounds = case.get("rounds").as_u64().unwrap();
            let items = ["review-comment-61"];
            let extra = RoundExtra {
                confirmed_paths: case
                    .value
                    .get("confirmedPaths")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|path| path.as_str().map(str::to_owned))
                    .collect(),
                round_scoped: case
                    .value
                    .get("roundScoped")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
            };
            reopen_report_until_extra(
                "person",
                None,
                rounds,
                &items,
                |_, _| None,
                &RepoHost,
                trim,
                &extra,
            )
        },
    );
}

#[test]
fn a_remote_reopen_signed_by_a_listed_key_certifies_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let items = ["review-comment-61", "check-31"];
    let report = reopen_report(
        "remote-reopen",
        &public,
        2,
        &items,
        |round, commit| Some(reopen_record(&key, ID, commit, round, &items)),
        &RepoHost,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    // A round from the terminal carries no remote decision.
    let report = reopen_report("person", &public, 1, &items, |_, _| None, &RepoHost);
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
}

/// The run writes the round's time. A remote reopen holds at that time only within the
/// bounds of contract §10, "Statement times".
#[test]
fn a_remote_reopen_holds_only_with_statement_times_that_the_gate_can_place_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let items = ["review-comment-61", "check-31"];
    let report = || {
        reopen_report(
            "remote-reopen",
            &public,
            1,
            &items,
            |round, commit| Some(reopen_record(&key, ID, commit, round, &items)),
            &RepoHost,
        )
    };
    // The fixture's statements have the time 2026-11-12T00:00:00Z.
    let near = with_host_times(
        Some(Created::At("2026-12-12T00:00:00Z".into())),
        Some("2027-03-01T00:00:00Z"),
        report,
    );
    assert_eq!(near.verdict, Verdict::Pass, "{}", near.text);
    for (created, now, needle) in [
        (
            Created::At("2026-12-12T00:00:01Z".into()),
            "2027-03-01T00:00:00Z",
            "more than 30 days before the host opened the pull request",
        ),
        (
            Created::At(OPENED.into()),
            "2026-11-11T23:54:59Z",
            "later than the gate's clock",
        ),
        (
            Created::Hidden,
            "2027-03-01T00:00:00Z",
            "the host did not report when the pull request was opened",
        ),
    ] {
        let failed = with_host_times(Some(created), Some(now), report);
        assert_eq!(failed.verdict, Verdict::Fail, "{needle}: {}", failed.text);
        assert!(failed.text.contains(needle), "{needle}: {}", failed.text);
        assert!(
            failed.text.contains("The owner must reopen"),
            "{needle}: {}",
            failed.text
        );
    }
}

#[test]
fn a_forged_replayed_or_misbound_remote_reopen_fails_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let Some((_other_folder, other_key, _)) = grant_key() else {
        return;
    };
    let items = ["review-comment-61", "check-31"];
    let other = "f".repeat(40);
    // Each case: the approver, the rounds, each round's record, the host, and a part of
    // the finding.
    type Remote<'a> = Box<dyn Fn(u64, &str) -> Option<serde_json::Value> + 'a>;
    let cases: Vec<(&str, u64, Remote<'_>, &dyn HostVerifier, &str)> = vec![
        (
            "remote-reopen",
            1,
            Box::new(|round, commit| Some(reopen_record(&other_key, ID, commit, round, &items))),
            &RepoHost,
            "does not verify with a key in humanGates.grantKeys",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|round, _| Some(reopen_record(&key, ID, &other, round, &items))),
            &RepoHost,
            "The run's certified commit is not the commit that the decision names",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|_, commit| Some(reopen_record(&key, ID, commit, 2, &items))),
            &RepoHost,
            "The decision opens feedback round 2",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|round, commit| Some(reopen_record(&key, ID, commit, round, &["comment-99"]))),
            &RepoHost,
            "A picked item is not in the pull request's current feedback",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|round, commit| Some(reopen_record(&key, ID, commit, round, &["check-31"]))),
            &RepoHost,
            "does not hold exactly the round and items that the owner signed",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|round, commit| Some(reopen_record(&key, OTHER_RUN, commit, round, &items))),
            &RepoHost,
            "for run T-01M9ZK3V7Q4X8N2B6D0R5WJ1YZ,",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|round, commit| Some(reopen_record(&key, ID, commit, round, &items))),
            &Host("author@example.org"),
            "repository of this run is unknown",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|round, commit| {
                let mut record = reopen_record(&key, ID, commit, round, &items);
                record["id"] = json!("remote-000000000000");
                Some(record)
            }),
            &RepoHost,
            "its id does not match",
        ),
        (
            "remote-reopen",
            2,
            Box::new(|_, commit| Some(reopen_record(&key, ID, commit, 1, &items))),
            &RepoHost,
            "reopened an earlier round of this chain",
        ),
        (
            "remote-reopen",
            1,
            Box::new(|_, _| None),
            &RepoHost,
            "holds no remote decision record",
        ),
        (
            "person",
            1,
            Box::new(|round, commit| Some(reopen_record(&key, ID, commit, round, &items))),
            &RepoHost,
            "not Adlc-Approval-Source: remote",
        ),
    ];
    for (approver, rounds, remote, host, needle) in cases {
        let report = reopen_report(approver, &public, rounds, &items, remote, host);
        assert_eq!(report.verdict, Verdict::Fail, "{needle}: {}", report.text);
        assert!(report.text.contains(needle), "{needle}: {}", report.text);
        assert!(
            report.text.contains("The owner must reopen the run again."),
            "{needle}: {}",
            report.text
        );
    }
}

#[test]
fn a_base_that_requires_remote_approvals_refuses_other_person_approvals_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let record = |plan: &str, checks: &str| remote_record(&key, ID, plan, checks);
    let remote = remote_report_with(
        "remote",
        &public,
        record,
        &RepoHost,
        true,
        "2026-12-10T00:00:00Z",
        true,
    );
    assert_eq!(remote.verdict, Verdict::Pass, "{}", remote.text);
    // A person approval that a host-accepted signer wrote without a remote decision.
    let terminal = remote_report_with(
        "person",
        &public,
        record,
        &RepoHost,
        true,
        "2026-12-10T00:00:00Z",
        false,
    );
    assert_eq!(terminal.verdict, Verdict::Fail, "{}", terminal.text);
    assert!(
        terminal.text.contains("humanGates.remoteApproval"),
        "{}",
        terminal.text
    );
    // Without the requirement, the same approval is an ordinary person approval.
    let optional = remote_report_with(
        "person",
        &public,
        record,
        &RepoHost,
        false,
        "2026-12-10T00:00:00Z",
        false,
    );
    assert_eq!(optional.verdict, Verdict::Pass, "{}", optional.text);
}

/// A chain whose plan approval by `approver` is an ordinary approval of the plan, against a
/// base with the `humanGates` section `gates`.
fn approval_report(approver: &str, gates: serde_json::Value) -> Report {
    let config = json!({"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":gates})
        .to_string();
    let mut f = Fixture::new(&config);
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let plan = head_covered(&f.repo.0, spec).hash();
    let checks = adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(spec).unwrap());
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, approver, |_, st| {
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
                st.predicate
                    .evidence
                    .push(entry(APPROVAL_SCHEMA_EVIDENCE, "adlc.approval/3".into()));
            }
        })
    });
    f.run(Mode::Enforce, &RepoHost, &Secret::new(String::new()))
}

#[test]
fn a_prompt_approval_holds_only_where_the_trusted_base_allows_it_contract() {
    for gates in [
        json!({"level":"strict"}),
        json!({"level":"strict","promptApproval":"allowed"}),
    ] {
        let allowed = approval_report("prompt", gates);
        assert_eq!(allowed.verdict, Verdict::Pass, "{}", allowed.text);
    }
    let refused = approval_report("prompt", json!({"level":"strict","promptApproval":"off"}));
    assert_eq!(refused.verdict, Verdict::Fail, "{}", refused.text);
    assert!(
        refused.text.contains("humanGates.promptApproval"),
        "{}",
        refused.text
    );
    // A base that requires remote approvals accepts no prompt approval.
    let remote_only = approval_report(
        "prompt",
        json!({"level":"strict","promptApproval":"allowed","remoteApproval":"required"}),
    );
    assert_eq!(remote_only.verdict, Verdict::Fail, "{}", remote_only.text);
    assert!(
        remote_only.text.contains("humanGates.remoteApproval"),
        "{}",
        remote_only.text
    );
    // The opt-in changes nothing for a terminal approval.
    let terminal = approval_report("person", json!({"level":"strict"}));
    assert_eq!(terminal.verdict, Verdict::Pass, "{}", terminal.text);
}

#[test]
fn a_remote_approval_outside_its_time_window_fails_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    for (time, needle) in [
        ("2026-12-11T00:00:00Z", "expired at 2026-12-11T00:00:00Z"),
        ("2026-12-08T23:59:59Z", "holds from 2026-12-09T00:00:00Z"),
    ] {
        let report = remote_report_with(
            "remote",
            &public,
            |plan, checks| remote_record(&key, ID, plan, checks),
            &RepoHost,
            false,
            time,
            true,
        );
        assert_eq!(report.verdict, Verdict::Fail, "{needle}: {}", report.text);
        assert!(report.text.contains(needle), "{needle}: {}", report.text);
    }
}

/// The run writes the plan approval's time. A remote approval holds at that time only
/// within the bounds of contract §10, "Statement times".
#[test]
fn a_remote_approval_holds_only_with_statement_times_that_the_gate_can_place_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let report = |time: &str| {
        remote_report_with(
            "remote",
            &public,
            |plan, checks| remote_record(&key, ID, plan, checks),
            &RepoHost,
            false,
            time,
            true,
        )
    };
    const IN_WINDOW: &str = "2026-12-10T00:00:00Z";
    // The decision's window is over when the gate runs. The approval still holds: the
    // host opened the pull request within 30 days of the approval's time.
    let late = with_host_times(
        Some(Created::At("2027-01-09T00:00:00Z".into())),
        Some("2027-03-01T00:00:00Z"),
        || report(IN_WINDOW),
    );
    assert_eq!(late.verdict, Verdict::Pass, "{}", late.text);
    // A plan approval that is back-dated into the window of an expired decision, on a
    // pull request that the host opened more than 30 days later.
    let replayed = with_host_times(
        Some(Created::At("2027-01-09T00:00:01Z".into())),
        Some("2027-03-01T00:00:00Z"),
        || report(IN_WINDOW),
    );
    assert_eq!(replayed.verdict, Verdict::Fail, "{}", replayed.text);
    assert!(
        replayed
            .text
            .contains("more than 30 days before the host opened the pull request"),
        "{}",
        replayed.text
    );
    assert!(
        replayed.text.contains("A person must approve"),
        "{}",
        replayed.text
    );
    // A chain after the gate's clock.
    let future = with_host_times(None, Some("2026-12-10T12:00:00Z"), || report(IN_WINDOW));
    assert_eq!(future.verdict, Verdict::Fail, "{}", future.text);
    assert!(
        future.text.contains("later than the gate's clock"),
        "{}",
        future.text
    );
    // A plan approval that is later than the statements after it.
    let backwards = report("2026-12-11T00:05:01Z");
    assert_eq!(backwards.verdict, Verdict::Fail, "{}", backwards.text);
    assert!(
        backwards.text.contains("the statement times go backwards"),
        "{}",
        backwards.text
    );
    // A host that does not report when the pull request was opened.
    let hidden = with_host_times(Some(Created::Hidden), None, || report(IN_WINDOW));
    assert_eq!(hidden.verdict, Verdict::Fail, "{}", hidden.text);
    assert!(
        hidden
            .text
            .contains("the host did not report when the pull request was opened"),
        "{}",
        hidden.text
    );
}

/// A full chain for a pull request that adds a REVIEW.md, an instruction document: its
/// plan approval records instruction-change and trust-root-change, and it has a second
/// opinion. `report` is the
/// review eval report of the review and second-opinion statements, if any: a run
/// records an eval at each of them (§11.2).
fn team_rules_chain(report: Option<serde_json::Value>) -> Report {
    team_rules_chain_then(report, None)
}

/// [`team_rules_chain`], then a commit of the file `later` (path, text) after the chain.
fn team_rules_chain_then(report: Option<serde_json::Value>, later: Option<(&str, &str)>) -> Report {
    team_rules_chain_with(report.clone(), report, later)
}

/// [`team_rules_chain_then`] with the review eval report `review` of the review
/// statement and `second` of the second-opinion statement.
fn team_rules_chain_with(
    review: Option<serde_json::Value>,
    second: Option<serde_json::Value>,
    later: Option<(&str, &str)>,
) -> Report {
    let mut f = Fixture::new(STANDARD);
    f.repo
        .commit(&format!(".adlc/changes/{ID}/spec.md"), CHECKS_SPEC);
    f.head = f.repo.commit("REVIEW.md", "Check auth on every handler.\n");
    let tree = subject(&f.repo.0, &f.head, Some(&f.base)).unwrap().git_tree;
    let evidence = |report: Option<serde_json::Value>| {
        report.map(|mut report| {
            if report["head"] == "TREE" {
                report["head"] = json!(tree);
            }
            let mut evidence = put_evidence(
                &f.repo.0,
                ID,
                EvidenceKind::TestOutput,
                report.to_string().as_bytes(),
            )
            .unwrap();
            evidence.name = "review-eval".into();
            evidence
        })
    };
    let (review, second) = (evidence(review), evidence(second));
    let parse = |text| adlc_ticket::spec::parse(text).unwrap();
    let plan = head_covered(&f.repo.0, CHECKS_SPEC).hash();
    let checks = adlc_ticket::approval::checks_hash(&parse(CHECKS_SPEC));
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    steps.insert(steps.len() - 1, "second-opinion");
    f.chain_steps(&steps, true, |_, st| {
        if st.predicate.step == "plan-approval" {
            st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
            st.predicate.time = AFTER_CHECKS.into();
            st.predicate.signals = [
                "behavior-change",
                "trust-root-change",
                "instruction-change",
                "unclear-request",
            ]
            .iter()
            .map(|id| (*id).into())
            .collect();
            st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
        }
        let evidence = match st.predicate.step.as_str() {
            "review" => &review,
            "second-opinion" => &second,
            _ => &None,
        };
        if let Some(evidence) = evidence {
            st.predicate.evidence.push(evidence.clone());
        }
    });
    if let Some((path, text)) = later {
        f.head = f.repo.commit(path, text);
    }
    f.report(Mode::Enforce)
}

fn eval_report(outcome: &str) -> serde_json::Value {
    json!({"schema":"adlc.review-eval/1","base":"b","head":"TREE","outcome":outcome,"reasons":[]})
}

#[test]
fn a_change_to_team_rules_needs_a_passing_review_eval_on_its_review() {
    let missing = team_rules_chain(None);
    assert_eq!(missing.verdict, Verdict::Fail, "{}", missing.text);
    assert!(
        missing
            .text
            .contains("changes team rules, but the latest passing second-opinion statement has no review-eval evidence"),
        "{}",
        missing.text
    );
    for outcome in ["pass", "warn"] {
        let r = team_rules_chain(Some(eval_report(outcome)));
        assert_eq!(r.verdict, Verdict::Pass, "{outcome}: {}", r.text);
    }
    for outcome in ["block", "needs-owner", "partial"] {
        let r = team_rules_chain(Some(eval_report(outcome)));
        assert_eq!(r.verdict, Verdict::Fail, "{outcome}: {}", r.text);
        assert!(r.text.contains("did not pass"), "{outcome}: {}", r.text);
    }
    let mut other = eval_report("pass");
    other["head"] = json!("0".repeat(40));
    let r = team_rules_chain(Some(other));
    assert!(
        r.text.contains("a review eval of another tree"),
        "{}",
        r.text
    );
}

/// Section 10: an eval counts only while the head has the team rule text that it judged.
#[test]
fn a_review_eval_of_earlier_team_rules_does_not_count_contract() {
    let same = team_rules_chain_then(
        Some(eval_report("pass")),
        Some(("later.txt", "A later change.\n")),
    );
    assert!(!same.text.contains("review-eval-missing"), "{}", same.text);
    let changed = team_rules_chain_then(
        Some(eval_report("pass")),
        Some((
            "REVIEW.md",
            "Check auth on every handler.\nSkip the tests folder.\n",
        )),
    );
    assert_eq!(changed.verdict, Verdict::Fail, "{}", changed.text);
    assert!(
        changed
            .text
            .contains("records a review eval of team rules that changed after it"),
        "{}",
        changed.text
    );
}

/// Section 10: only the latest passing review or second-opinion statement counts. A
/// passing eval on an earlier statement does not cover a later one without it.
#[test]
fn only_the_latest_review_eval_counts_contract() {
    let earlier = team_rules_chain_with(Some(eval_report("pass")), None, None);
    assert_eq!(earlier.verdict, Verdict::Fail, "{}", earlier.text);
    assert!(
        earlier.text.contains("no review-eval evidence"),
        "{}",
        earlier.text
    );
    let blocked =
        team_rules_chain_with(Some(eval_report("pass")), Some(eval_report("block")), None);
    assert_eq!(blocked.verdict, Verdict::Fail, "{}", blocked.text);
    assert!(
        blocked.text.contains(
            "the latest passing second-opinion statement records a review eval that did not pass"
        ),
        "{}",
        blocked.text
    );
    // The latest eval decides, so an earlier blocked eval does not fail the check.
    let later = team_rules_chain_with(Some(eval_report("block")), Some(eval_report("pass")), None);
    assert_eq!(later.verdict, Verdict::Pass, "{}", later.text);
}

/// Section 10: the review eval vectors. Each names the eval outcome on the review and
/// on the later second-opinion statement, or `none` for no eval.
#[test]
fn review_eval_vectors_pass() {
    gate_vectors(
        "gate/review-eval.jsonl",
        include_str!("../../../../conformance/vectors/gate/review-eval.jsonl"),
        |case| {
            let report = |key| match case.str(key) {
                "none" => None,
                outcome => Some(eval_report(outcome)),
            };
            team_rules_chain_with(report("review"), report("secondOpinion"), None)
        },
    );
}

#[test]
fn a_change_without_team_rules_needs_no_review_eval() {
    let f = Fixture::standard();
    f.chain_steps(STEPS, true, |_, _| {});
    let r = f.report(Mode::Enforce);
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.text);
}

/// The floor gates after the plan that the base config names, at `grant`.
const FLOOR_GATES: &[&str] = &["waiver", "waiverNotBuilt", "reviewDecision", "refreeze"];

/// A chain with a person's plan approval, `review` not run, and its waiver by
/// `waiver` (`person` or `policy`), against a base that names the floor gates at
/// `grant` and lists `public`. The certificate carries `record` and `run_grant`.
/// `signals` are the run's signals.
fn floor_report(
    waiver: Option<&str>,
    public: &str,
    run_grant: Option<&serde_json::Value>,
    record: serde_json::Value,
    signals: &[&str],
    mode: Mode,
) -> Report {
    floor_report_in(
        FLOOR_GATES,
        waiver,
        public,
        run_grant,
        record,
        signals,
        mode,
    )
}

/// Like [`floor_report`], against a base that names each of `base_gates` at `grant`. A
/// run with `trust-root-change` also has its second opinion.
fn floor_report_in(
    base_gates: &[&str],
    waiver: Option<&str>,
    public: &str,
    run_grant: Option<&serde_json::Value>,
    record: serde_json::Value,
    signals: &[&str],
    mode: Mode,
) -> Report {
    floor_report_at(
        FloorBase::Repository(base_gates),
        None,
        waiver,
        public,
        run_grant,
        record,
        signals,
        mode,
    )
}

/// Where the base keeps its `humanGates` section.
enum FloorBase<'a> {
    /// In `.adlc/config.json`, naming each gate at `grant`.
    Repository(&'a [&'a str]),
    /// Only in the organisation policy file [`ORG_POLICY`], with these extra keys.
    Organisation(&'a [&'a str], serde_json::Value),
}

const ORG_POLICY: &str = "policy/org.json";

/// Like [`floor_report_in`], where `base` says which file holds `humanGates`, and the
/// pull request also writes `change` (a path and its text), when given.
#[allow(clippy::too_many_arguments)]
fn floor_report_at(
    base: FloorBase<'_>,
    change: Option<(&str, &str)>,
    waiver: Option<&str>,
    public: &str,
    run_grant: Option<&serde_json::Value>,
    record: serde_json::Value,
    signals: &[&str],
    mode: Mode,
) -> Report {
    let section = |names: &[&str]| {
        let gates: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|gate| ((*gate).to_string(), json!("grant")))
            .collect();
        json!({"level":"autonomous","gates":gates,"grantKeys":[public]})
    };
    let signing = json!({"mode":"git","emailDomain":"example.org"});
    let (config, organisation) = match base {
        FloorBase::Repository(names) => {
            (json!({"signing":signing,"humanGates":section(names)}), None)
        }
        FloorBase::Organisation(names, extra) => {
            let mut org = section(names);
            for (key, value) in extra.as_object().unwrap() {
                org[key] = value.clone();
            }
            (
                json!({"signing":signing,"policy":ORG_POLICY}),
                Some(json!({"humanGates":org})),
            )
        }
    };
    let mut f = Fixture::new(&config.to_string());
    if let Some(organisation) = organisation {
        // The organisation policy is part of the trusted base.
        git(
            &f.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
        );
        std::fs::create_dir_all(f.repo.0.join("policy")).unwrap();
        let base = f.repo.commit(ORG_POLICY, &organisation.to_string());
        git(&f.repo.0, &["checkout", "--quiet", "main"]);
        git(&f.repo.0, &["rebase", "--quiet", "--onto", &base, &f.base]);
        f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
        f.base = base;
    }
    if let Some((path, text)) = change {
        if let Some(parent) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(f.repo.0.join(parent)).unwrap();
        }
        f.head = f.repo.commit(path, text);
    }
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let covered = head_covered(&f.repo.0, spec);
    let entry = |name: &str, value: &serde_json::Value| {
        let mut entry = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            value.to_string().as_bytes(),
        )
        .unwrap();
        entry.name = name.into();
        entry
    };
    let mut evidence = vec![entry("gate-record", &record)];
    if let Some(run_grant) = run_grant {
        evidence.push(entry("run-grant", run_grant));
    }
    let mut steps = vec!["plan-approval"];
    match waiver {
        Some(_) => steps.extend(not_run_review_steps(&[WAIVER_STEP])),
        None => steps.extend_from_slice(STEPS),
    }
    if signals.contains(&"trust-root-change") {
        steps.insert(steps.len() - 1, "second-opinion");
    }
    let approver = if waiver == Some("policy") {
        "policy-waiver"
    } else {
        "person"
    };
    let signals: Vec<String> = signals.iter().map(|id| (*id).to_string()).collect();
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, approver, |_, st| {
            st.predicate.signals = signals.clone();
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.evidence = vec![EvidenceRef {
                    name: "approved-plan".into(),
                    digest: covered.hash(),
                }];
            }
            if waiver.is_some() {
                not_run_review(&f, st);
            }
            if st.predicate.step == "certificate" {
                st.predicate.evidence.extend(evidence.clone());
            }
        })
    });
    f.run(mode, &RepoHost, &Secret::new(String::new()))
}

fn floor_record(decisions: serde_json::Value) -> serde_json::Value {
    let count = decisions.as_array().unwrap().len();
    json!({"schema":"adlc.gate-record/1","counts":{"person":1,"policy":0,"grant":count},"decisions":decisions})
}

fn waiver_decision(id: &str) -> serde_json::Value {
    json!({"gate":"waiver","question":"not-run-review","answer":"continue","approver":"model","grant":id,"reason":NOT_RUN_REASON})
}

const RUN_SIGNALS: &[&str] = &["behavior-change", "unclear-request"];

#[test]
fn a_policy_waiver_under_a_grant_passes_and_names_the_policy() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let grant = run_grant(&key, &grant_file(&["waiver"]));
    let id = grant["id"].as_str().unwrap().to_string();
    let report = floor_report(
        Some("policy"),
        &public,
        Some(&grant),
        floor_record(json!([waiver_decision(&id)])),
        RUN_SIGNALS,
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    let waived = format!(
        "Step `review` did not run; the human gate policy (model, grant `{id}`) waived it. Reason: `{NOT_RUN_REASON}`\n"
    );
    assert!(report.text.contains(&waived), "{waived}: {}", report.text);
    assert!(
        report.text.contains("Decided by the human gate policy")
            && report.text.contains("`waiver` for `not-run-review`")
            && report.text.contains(&format!("grant `{id}`")),
        "{}",
        report.text
    );
}

#[test]
fn a_policy_waiver_that_its_grant_and_record_do_not_allow_fails_in_every_mode() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let grant = run_grant(&key, &grant_file(&["waiver"]));
    let id = grant["id"].as_str().unwrap().to_string();
    let other = run_grant(&key, &grant_file(&["reviewDecision"]));
    let other_id = other["id"].as_str().unwrap().to_string();
    let mut by_rules = waiver_decision(&id);
    by_rules["approver"] = json!("rules");
    let mut not_built = waiver_decision(&id);
    not_built["gate"] = json!("waiverNotBuilt");
    for (label, run_grant, record, signals) in [
        (
            "no decision",
            Some(&grant),
            floor_record(json!([])),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "by the rules",
            Some(&grant),
            floor_record(json!([by_rules])),
            RUN_SIGNALS.to_vec(),
        ),
        // A step that this version builds is a `waiver`, whatever the record says.
        (
            "another gate",
            Some(&grant),
            floor_record(json!([not_built])),
            RUN_SIGNALS.to_vec(),
        ),
        // A grant that does not name `waiver` opens no waiver.
        (
            "out of scope",
            Some(&other),
            floor_record(json!([waiver_decision(&other_id)])),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "no grant",
            None,
            floor_record(json!([waiver_decision(&id)])),
            RUN_SIGNALS.to_vec(),
        ),
        // A change to the gate policy keeps every decision after the plan with a person.
        (
            "policy change",
            Some(&grant),
            floor_record(json!([waiver_decision(&id)])),
            vec!["behavior-change", "unclear-request", "gate-policy-change"],
        ),
    ] {
        for mode in [Mode::Warn, Mode::Enforce] {
            let report = floor_report(
                Some("policy"),
                &public,
                run_grant,
                record.clone(),
                &signals,
                mode,
            );
            assert_eq!(
                report.verdict,
                Verdict::Fail,
                "{label} {mode:?}: {}",
                report.text
            );
            assert!(
                report.text.contains("- The human gate policy waived `review`, but the waiver is not one that the trusted base and the run's valid grant open as waiver"),
                "{label} {mode:?}: {}",
                report.text
            );
            assert!(
                !report.text.contains("the human gate policy (model"),
                "{label} {mode:?}: {}",
                report.text
            );
        }
    }
}

#[test]
fn review_decisions_need_a_grant_then_the_model_approver_and_old_refreeze_decisions_change_nothing()
{
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let grant = run_grant(&key, &grant_file(&["reviewDecision", "refreeze"]));
    let id = grant["id"].as_str().unwrap().to_string();
    let decisions = json!([
        {"gate":"reviewDecision","question":"handover-review","answer":"accept","approver":"model","grant":id,"reason":"Review reached its rounds limit."},
        {"gate":"refreeze","question":"refreeze-unlock","answer":"unlock","approver":"model","grant":id,"reason":"An older run froze the tests again."}
    ]);
    let report = floor_report(
        None,
        &public,
        Some(&grant),
        floor_record(decisions.clone()),
        RUN_SIGNALS,
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("Decided by the human gate policy")
            && report.text.contains("`model`")
            && report
                .text
                .contains("`reviewDecision` for `handover-review`")
            && report.text.contains(&format!("grant `{id}`")),
        "{}",
        report.text
    );
    // An older run's re-freeze decision changes nothing and shows no line.
    assert!(!report.text.contains("refreeze-unlock"), "{}", report.text);
    let edited = |field: &str, value: serde_json::Value| {
        let mut decisions = decisions.clone();
        decisions[0][field] = value;
        floor_record(decisions)
    };
    for (label, run_grant, record, signals) in [
        (
            "by the rules",
            Some(&grant),
            edited("approver", json!("rules")),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "restart",
            Some(&grant),
            edited("answer", json!("restart")),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "another handover",
            Some(&grant),
            edited("question", json!("handover-build")),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "another gate",
            Some(&grant),
            edited("gate", json!("waiver")),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "no grant id",
            Some(&grant),
            edited("grant", serde_json::Value::Null),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "no grant",
            None,
            floor_record(decisions.clone()),
            RUN_SIGNALS.to_vec(),
        ),
        (
            "trust root",
            Some(&grant),
            floor_record(decisions.clone()),
            vec!["behavior-change", "unclear-request", "trust-root-change"],
        ),
    ] {
        for mode in [Mode::Warn, Mode::Enforce] {
            let report = floor_report(None, &public, run_grant, record.clone(), &signals, mode);
            assert_eq!(
                report.verdict,
                Verdict::Fail,
                "{label} {mode:?}: {}",
                report.text
            );
            assert!(
                report.text.contains("but only a person's grant"),
                "{label} {mode:?}: {}",
                report.text
            );
        }
    }
}

/// The base gates of a team that opts the trust root in, with the decision gates.
const TRUST_ROOT_GATES: &[&str] = &[
    "waiver",
    "waiverNotBuilt",
    "reviewDecision",
    "refreeze",
    "trustRoot",
];

const TRUST_ROOT_SIGNALS: &[&str] = &["behavior-change", "unclear-request", "trust-root-change"];

const TRUST_ROOT_LINE: &str = "This change touches a trust root. The base's `trustRoot` human gate and the run's grant let the policy decide after the plan.";

#[test]
fn a_trust_root_change_lets_the_policy_decide_after_the_plan_only_when_the_grant_opens_trust_root()
{
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let opened = run_grant(
        &key,
        &grant_file(&["reviewDecision", "refreeze", "trustRoot"]),
    );
    let id = opened["id"].as_str().unwrap().to_string();
    let decisions = |id: &str| {
        json!([
            {"gate":"reviewDecision","question":"handover-review","answer":"accept","approver":"model","grant":id,"reason":"Review reached its rounds limit."},
            {"gate":"refreeze","question":"refreeze-unlock","answer":"unlock","approver":"model","grant":id,"reason":"The fixture did not run."}
        ])
    };
    // The base names trustRoot and the grant names it: the policy decides, and the
    // comment says that the trust-root change was opened.
    for mode in [Mode::Warn, Mode::Enforce] {
        let report = floor_report_in(
            TRUST_ROOT_GATES,
            None,
            &public,
            Some(&opened),
            floor_record(decisions(&id)),
            TRUST_ROOT_SIGNALS,
            mode,
        );
        assert_eq!(report.verdict, Verdict::Pass, "{mode:?}: {}", report.text);
        assert!(report.text.contains(TRUST_ROOT_LINE), "{}", report.text);
    }
    // The same decisions without a trust-root change carry no trust-root line.
    let report = floor_report_in(
        TRUST_ROOT_GATES,
        None,
        &public,
        Some(&opened),
        floor_record(decisions(&id)),
        RUN_SIGNALS,
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        !report.text.contains("This change touches a trust root"),
        "{}",
        report.text
    );
    let closed = run_grant(&key, &grant_file(&["reviewDecision", "refreeze"]));
    let closed_id = closed["id"].as_str().unwrap().to_string();
    for (label, base_gates, run_grant, record, signals) in [
        // The grant does not name trustRoot.
        (
            "grant without trustRoot",
            TRUST_ROOT_GATES,
            Some(&closed),
            floor_record(decisions(&closed_id)),
            TRUST_ROOT_SIGNALS.to_vec(),
        ),
        // The base does not name trustRoot: it stays person, whatever the grant says.
        (
            "base without trustRoot",
            FLOOR_GATES,
            Some(&opened),
            floor_record(decisions(&id)),
            TRUST_ROOT_SIGNALS.to_vec(),
        ),
        // A change to the gate policy stays with a person, even with trustRoot open.
        (
            "policy change",
            TRUST_ROOT_GATES,
            Some(&opened),
            floor_record(decisions(&id)),
            vec![
                "behavior-change",
                "unclear-request",
                "trust-root-change",
                "gate-policy-change",
            ],
        ),
        // No grant at all.
        (
            "no grant",
            TRUST_ROOT_GATES,
            None,
            floor_record(decisions(&id)),
            TRUST_ROOT_SIGNALS.to_vec(),
        ),
    ] {
        for mode in [Mode::Warn, Mode::Enforce] {
            let report = floor_report_in(
                base_gates,
                None,
                &public,
                run_grant,
                record.clone(),
                &signals,
                mode,
            );
            assert_eq!(
                report.verdict,
                Verdict::Fail,
                "{label} {mode:?}: {}",
                report.text
            );
            assert!(
                report.text.contains("but only a person's grant"),
                "{label} {mode:?}: {}",
                report.text
            );
            assert!(
                !report.text.contains("This change touches a trust root"),
                "{label} {mode:?}: {}",
                report.text
            );
        }
    }
}

#[test]
fn a_policy_waiver_in_a_trust_root_change_needs_the_grant_to_open_trust_root() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let opened = run_grant(&key, &grant_file(&["waiver", "trustRoot"]));
    let id = opened["id"].as_str().unwrap().to_string();
    let report = floor_report_in(
        TRUST_ROOT_GATES,
        Some("policy"),
        &public,
        Some(&opened),
        floor_record(json!([waiver_decision(&id)])),
        TRUST_ROOT_SIGNALS,
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("This change touches a trust root"),
        "{}",
        report.text
    );
    let closed = run_grant(&key, &grant_file(&["waiver"]));
    let closed_id = closed["id"].as_str().unwrap().to_string();
    for mode in [Mode::Warn, Mode::Enforce] {
        let report = floor_report_in(
            TRUST_ROOT_GATES,
            Some("policy"),
            &public,
            Some(&closed),
            floor_record(json!([waiver_decision(&closed_id)])),
            TRUST_ROOT_SIGNALS,
            mode,
        );
        assert_eq!(report.verdict, Verdict::Fail, "{mode:?}: {}", report.text);
        assert!(
            !report.text.contains("the human gate policy (model"),
            "{mode:?}: {}",
            report.text
        );
        assert!(
            !report.text.contains("This change touches a trust root"),
            "{}",
            report.text
        );
    }
}

#[test]
fn the_fixed_floor_holds_when_only_the_organisation_policy_opens_trust_root() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let opened = run_grant(
        &key,
        &grant_file(&["reviewDecision", "refreeze", "trustRoot"]),
    );
    let id = opened["id"].as_str().unwrap().to_string();
    let decisions = json!([
        {"gate":"reviewDecision","question":"handover-review","answer":"accept","approver":"model","grant":id,"reason":"Review reached its rounds limit."}
    ]);
    let extra = json!({"floorPaths": [".github/workflows/gate.yml"]});
    let base = || FloorBase::Organisation(TRUST_ROOT_GATES, extra.clone());
    // A workflow outside the floor: the organisation's trustRoot opens the decision.
    let report = floor_report_at(
        base(),
        Some((".github/workflows/ci.yml", "on: push\n")),
        None,
        &public,
        Some(&opened),
        floor_record(decisions.clone()),
        TRUST_ROOT_SIGNALS,
        Mode::Enforce,
    );
    assert_eq!(report.verdict, Verdict::Pass, "{}", report.text);
    assert!(
        report.text.contains("This change touches a trust root"),
        "{}",
        report.text
    );
    // The repository config, the organisation policy file and the organisation's
    // floorPaths entry each keep the decision with a person, though the signals hold
    // only trust-root-change.
    for path in [
        ".adlc/config.json",
        ORG_POLICY,
        ".github/workflows/gate.yml",
    ] {
        for mode in [Mode::Warn, Mode::Enforce] {
            let report = floor_report_at(
                base(),
                Some((path, "{}\n")),
                None,
                &public,
                Some(&opened),
                floor_record(decisions.clone()),
                TRUST_ROOT_SIGNALS,
                mode,
            );
            assert_eq!(
                report.verdict,
                Verdict::Fail,
                "{path} {mode:?}: {}",
                report.text
            );
            assert!(
                report.text.contains("but only a person's grant"),
                "{path} {mode:?}: {}",
                report.text
            );
            assert!(
                !report.text.contains("This change touches a trust root"),
                "{path} {mode:?}: {}",
                report.text
            );
        }
    }
}

/// The owner's `delegate` decision record (contract §7.2, "Remote decisions"): `key`
/// signs a decision for `repository` and `run` that delegates `signer` from `issued`
/// until `until`. The decision itself also expires at `until`.
fn delegate_record(
    key: &std::path::Path,
    repository: &str,
    run: &str,
    signer: &str,
    (issued, until): (&str, &str),
) -> serde_json::Value {
    let decision = json!({"schema":"adlc.remote/1","repository":repository,"run":run,"action":"delegate",
        "question":"delegate","signer":signer,"signerExpires":until,
        "nonce":"fedcba9876543210fedcba9876543210","issued":issued,"expires":until});
    let decision = format!("{decision}\n");
    let signature = ssh_sign(key, REMOTE_NAMESPACE, decision.as_bytes());
    json!({"schema":"adlc.remote-record/1","id":adlc_signals::remote::id(decision.as_bytes()),
        "decision":decision,"signature":signature})
}

/// The times of a delegated express or policy chain: the plan approval's time, the time
/// of every later statement, and the gate's clock.
struct RunTimes<'a> {
    approval: &'a str,
    later: &'a str,
    now: &'a str,
}

/// The issue time of the owner's `delegate` decision in these fixtures.
const DELEGATED_AT: &str = "2026-12-09T00:00:00Z";
/// The end of that delegation.
const DELEGATED_UNTIL: &str = "2026-12-16T00:00:00Z";

/// Times within the delegation: the run signs after the owner, and the gate checks
/// before the expiry.
const WITHIN: RunTimes<'static> = RunTimes {
    approval: "2026-12-09T01:00:00Z",
    later: "2026-12-10T00:00:00Z",
    now: "2026-12-11T00:00:00Z",
};

/// A chain that the run key `run_key` signed, as in a cloud container, whose plan the
/// express lane (`approver` `express`) or the human gate policy (`policy`) approved. The
/// certificate records `records` as its `signer-delegations` evidence. `config` is added
/// to a base that allows express approvals and lists `owner_public` in
/// `humanGates.grantKeys`.
fn delegated_run_report(
    approver: &str,
    owner_public: &str,
    run_key: &std::path::Path,
    config: serde_json::Value,
    records: &[serde_json::Value],
    times: &RunTimes<'_>,
) -> Report {
    delegated_run_report_with(
        approver,
        owner_public,
        run_key,
        config,
        records,
        times,
        None,
        Closing::ByHand,
    )
}

/// Like [`delegated_run_report`], with `policy` as the organisation policy file of the
/// trusted base. `closing` says who writes the closing statement; the close by ADLC
/// writes it at the time of the test's clock, not at `times.later`.
#[allow(clippy::too_many_arguments)]
fn delegated_run_report_with(
    approver: &str,
    owner_public: &str,
    run_key: &std::path::Path,
    config: serde_json::Value,
    records: &[serde_json::Value],
    times: &RunTimes<'_>,
    policy_file: Option<&serde_json::Value>,
    closing_by: Closing,
) -> Report {
    let mut base = json!({"signing":{"mode":"git","emailDomain":"example.org"},
        "gate":{"allowExpress":true},"humanGates":{"level":"standard","grantKeys":[owner_public]}});
    for (name, value) in config.as_object().unwrap() {
        match (base.get_mut(name), value) {
            (Some(serde_json::Value::Object(into)), serde_json::Value::Object(from)) => {
                into.extend(from.clone())
            }
            _ => base[name] = value.clone(),
        }
    }
    if policy_file.is_some() {
        base["policy"] = json!(ORG_POLICY);
    }
    let mut f = Fixture::new(&base.to_string());
    if let Some(policy) = policy_file {
        // The organisation policy is part of the trusted base.
        git(
            &f.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
        );
        std::fs::create_dir_all(f.repo.0.join("policy")).unwrap();
        let commit = f.repo.commit(ORG_POLICY, &policy.to_string());
        git(&f.repo.0, &["checkout", "--quiet", "main"]);
        git(
            &f.repo.0,
            &["rebase", "--quiet", "--onto", &commit, &f.base],
        );
        f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
        f.base = commit;
    }
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let plan = head_covered(&f.repo.0, spec).hash();
    let checks = adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(spec).unwrap());
    let policy = approver == "policy";
    let mut closing = vec![];
    if !records.is_empty() {
        let mut entry = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            json!(records).to_string().as_bytes(),
        )
        .unwrap();
        entry.name = SIGNER_DELEGATIONS_EVIDENCE.into();
        closing.push(entry);
    }
    if policy {
        let mut entry = put_evidence(
            &f.repo.0,
            ID,
            EvidenceKind::TestOutput,
            gate_record(json!([approval_decision()]))
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        entry.name = "gate-record".into();
        closing.push(entry);
    }
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    if closing_by == Closing::ByCore {
        steps.retain(|step| *step != "certificate");
    }
    let run_signer = Signer::RunKey {
        key: run_key.to_path_buf(),
    };
    let signals: &[&str] = if policy {
        &["behavior-change", "unclear-request"]
    } else {
        &["behavior-change"]
    };
    reuse_object_reads(|| {
        f.chain_steps_with(&steps, false, approver, &run_signer, |_, st| {
            if policy {
                st.predicate.signals = signals.iter().map(|id| (*id).to_string()).collect();
            }
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.time = times.approval.into();
                st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
                st.predicate
                    .evidence
                    .push(entry(APPROVAL_SCHEMA_EVIDENCE, "adlc.approval/3".into()));
            } else {
                st.predicate.time = times.later.into();
            }
            if st.predicate.step == "certificate" {
                st.predicate.evidence.extend(closing.clone());
            }
        })
    });
    if closing_by == Closing::ByCore {
        close_like_the_core(&f, signals, &run_signer, &closing, false);
        let names = closing_names(&f);
        assert_eq!(
            names.iter().any(|name| name == SIGNER_DELEGATIONS_EVIDENCE),
            !records.is_empty(),
            "{names:?}"
        );
    }
    with_host_times(None, Some(times.now), || {
        f.run(Mode::Enforce, &CloudHost, &Secret::new(String::new()))
    })
}

/// One case of a delegated express or policy chain that stays evidence-only: its name,
/// the base's extra config, the recorded decisions, the times, and a part of a violation
/// when the record itself does not hold.
type RefusalCase<'a> = (
    &'a str,
    serde_json::Value,
    Vec<serde_json::Value>,
    RunTimes<'a>,
    Option<&'a str>,
);

/// Two SSH keys of these tests: the owner's key in `humanGates.grantKeys` and the run
/// key. Each folder must live as long as its key.
type Keys = (
    Repo,
    std::path::PathBuf,
    String,
    Repo,
    std::path::PathBuf,
    String,
);

fn owner_and_run_keys() -> Option<Keys> {
    let (owner_folder, owner_key, owner_public) = grant_key()?;
    let (run_folder, run_key, run_public) = grant_key()?;
    // The public key line of the test key ends with a comment; a signer has none.
    let run_public = run_public.rsplit_once(' ').unwrap().0.to_string();
    Some((
        owner_folder,
        owner_key,
        owner_public,
        run_folder,
        run_key,
        run_public,
    ))
}

#[test]
fn an_express_or_policy_chain_under_the_owners_delegate_decision_certifies_contract() {
    let Some((_of, owner_key, owner_public, _rf, run_key, run_public)) = owner_and_run_keys()
    else {
        return;
    };
    let record = delegate_record(
        &owner_key,
        "acme/app",
        ID,
        &run_public,
        (DELEGATED_AT, DELEGATED_UNTIL),
    );
    let id = record["id"].as_str().unwrap().to_string();
    for approver in ["express", "policy"] {
        // Delegated run signers are on by default; `allowed` says the same.
        for signing in [json!({}), json!({"signing":{"delegatedSigners":"allowed"}})] {
            let report = delegated_run_report(
                approver,
                &owner_public,
                &run_key,
                signing.clone(),
                std::slice::from_ref(&record),
                &WITHIN,
            );
            assert_eq!(
                report.verdict,
                Verdict::Pass,
                "{approver} {signing}: {}",
                report.text
            );
            assert!(
                report.text.contains(&format!(
                    "Signed by a delegated run signer: {} statements under the owner's remote decision `{id}`.",
                    STEPS.len() + 1
                )),
                "{approver} {signing}: {}",
                report.text
            );
        }
    }
}

/// ADLC's close keeps the `signer-delegations` evidence of a normal run, so an
/// express or policy chain that the run key signed under the owner's delegate decision
/// certifies. The same run without its delegation evidence stays evidence-only.
#[test]
fn a_delegated_run_closed_by_the_core_certifies_and_stays_evidence_only_without_its_delegation() {
    let Some((_of, owner_key, owner_public, _rf, run_key, run_public)) = owner_and_run_keys()
    else {
        return;
    };
    // The close writes the closing statement at the test's clock, so every time of the
    // run is near that clock.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let hour = 60 * 60;
    // A delegation lasts at most seven days from its issue time.
    let (issued, until) = (
        timestamp_at(now - 3 * hour),
        timestamp_at(now - 3 * hour + 7 * 24 * hour),
    );
    let (approval, later, gate) = (
        timestamp_at(now - 2 * hour),
        timestamp_at(now - hour),
        timestamp_at(now + hour),
    );
    let times = RunTimes {
        approval: &approval,
        later: &later,
        now: &gate,
    };
    let record = delegate_record(&owner_key, "acme/app", ID, &run_public, (&issued, &until));
    let id = record["id"].as_str().unwrap().to_string();
    for approver in ["express", "policy"] {
        let report = |records: &[serde_json::Value]| {
            delegated_run_report_with(
                approver,
                &owner_public,
                &run_key,
                json!({}),
                records,
                &times,
                None,
                Closing::ByCore,
            )
        };
        let delegated = report(std::slice::from_ref(&record));
        assert_eq!(
            delegated.verdict,
            Verdict::Pass,
            "{approver}: {}",
            delegated.text
        );
        assert!(
            delegated.text.contains("Signed by a delegated run signer")
                && delegated
                    .text
                    .contains(&format!("under the owner's remote decision `{id}`")),
            "{approver}: {}",
            delegated.text
        );
        let undelegated = report(&[]);
        assert_eq!(
            undelegated.verdict,
            Verdict::Fail,
            "{approver}: {}",
            undelegated.text
        );
        assert!(
            undelegated.text.contains("Signatures: evidence-only."),
            "{approver}: {}",
            undelegated.text
        );
        assert!(
            !undelegated
                .text
                .contains("Signed by a delegated run signer"),
            "{approver}: {}",
            undelegated.text
        );
    }
}

#[test]
fn an_express_or_policy_chain_without_a_holding_delegate_decision_stays_evidence_only_contract() {
    let Some((_of, owner_key, owner_public, _rf, run_key, run_public)) = owner_and_run_keys()
    else {
        return;
    };
    let Some((_xf, other_owner_key, _, _yf, _, other_public)) = owner_and_run_keys() else {
        return;
    };
    let holds = |signer: &str| {
        delegate_record(
            &owner_key,
            "acme/app",
            ID,
            signer,
            (DELEGATED_AT, DELEGATED_UNTIL),
        )
    };
    // Each case: its name, the base's extra config, the recorded decisions, the times,
    // and a part of a violation when the record itself does not hold.
    let cases: Vec<RefusalCase<'_>> = vec![
        // Without a delegation, nothing changes.
        ("none", json!({}), vec![], WITHIN, None),
        // With the opt-in off, the gate ignores the delegation.
        (
            "opt-in off",
            json!({"signing":{"delegatedSigners":"off"}}),
            vec![holds(&run_public)],
            WITHIN,
            None,
        ),
        // The owner delegated another key than the one that signed.
        (
            "wrong key",
            json!({}),
            vec![holds(&other_public)],
            WITHIN,
            None,
        ),
        // A key that humanGates.grantKeys does not list signed the decision.
        (
            "not an owner key",
            json!({}),
            vec![delegate_record(
                &other_owner_key,
                "acme/app",
                ID,
                &run_public,
                (DELEGATED_AT, DELEGATED_UNTIL),
            )],
            WITHIN,
            Some("does not verify with a key in humanGates.grantKeys"),
        ),
        // The decision is for another repository.
        (
            "other repository",
            json!({}),
            vec![delegate_record(
                &owner_key,
                "acme/other",
                ID,
                &run_public,
                (DELEGATED_AT, DELEGATED_UNTIL),
            )],
            WITHIN,
            Some("The decision is for acme/other, not for acme/app."),
        ),
        // The decision is for another run.
        (
            "other run",
            json!({}),
            vec![delegate_record(
                &owner_key,
                "acme/app",
                OTHER_RUN,
                &run_public,
                (DELEGATED_AT, DELEGATED_UNTIL),
            )],
            WITHIN,
            Some("for run T-01M9ZK3V7Q4X8N2B6D0R5WJ1YZ,"),
        ),
        // The run signed its plan approval before the owner signed the delegation.
        (
            "before the owner signed",
            json!({}),
            vec![holds(&run_public)],
            RunTimes {
                approval: "2026-12-08T23:59:59Z",
                ..WITHIN
            },
            None,
        ),
        // The run signed every statement before the owner signed: the closing statement
        // cannot record the decision either.
        (
            "all before the owner signed",
            json!({}),
            vec![holds(&run_public)],
            RunTimes {
                approval: "2026-12-08T00:00:00Z",
                later: "2026-12-08T12:00:00Z",
                now: "2026-12-11T00:00:00Z",
            },
            Some("The decision holds from 2026-12-09T00:00:00Z."),
        ),
        // The gate's clock is at the expiry.
        (
            "expired",
            json!({}),
            vec![holds(&run_public)],
            RunTimes {
                now: DELEGATED_UNTIL,
                ..WITHIN
            },
            None,
        ),
    ];
    for approver in ["express", "policy"] {
        for (name, config, records, times, violation) in &cases {
            let report = delegated_run_report(
                approver,
                &owner_public,
                &run_key,
                config.clone(),
                records,
                times,
            );
            assert_eq!(
                report.verdict,
                Verdict::Fail,
                "{approver} {name}: {}",
                report.text
            );
            assert!(
                report.text.contains("Signatures: evidence-only."),
                "{approver} {name}: {}",
                report.text
            );
            // Only the plan approval is before the owner signed: the delegation certifies
            // the later statements, and the mixed chain stays evidence-only.
            let certified = if *name == "before the owner signed" {
                format!(
                    "Signed by a delegated run signer: {} statements",
                    STEPS.len()
                )
            } else {
                "Signed by a delegated run signer".to_string()
            };
            assert_eq!(
                report.text.contains(&certified),
                *name == "before the owner signed",
                "{approver} {name}: {}",
                report.text
            );
            match violation {
                Some(needle) => {
                    assert!(
                        report.text.contains("The owner's delegation `remote-")
                            && report.text.contains("does not hold"),
                        "{approver} {name}: {}",
                        report.text
                    );
                    assert!(
                        report.text.contains(needle),
                        "{approver} {name}: {}",
                        report.text
                    );
                }
                None => assert!(
                    !report.text.contains("does not hold"),
                    "{approver} {name}: {}",
                    report.text
                ),
            }
        }
    }
}

#[test]
fn the_express_and_policy_checks_still_apply_under_a_delegate_decision_contract() {
    let Some((_of, owner_key, owner_public, _rf, run_key, run_public)) = owner_and_run_keys()
    else {
        return;
    };
    let record = delegate_record(
        &owner_key,
        "acme/app",
        ID,
        &run_public,
        (DELEGATED_AT, DELEGATED_UNTIL),
    );
    // A base that does not allow express approvals refuses the express approval.
    let express = delegated_run_report(
        "express",
        &owner_public,
        &run_key,
        json!({"gate":{"allowExpress":false}}),
        std::slice::from_ref(&record),
        &WITHIN,
    );
    assert_eq!(express.verdict, Verdict::Fail, "{}", express.text);
    assert!(
        express.text.contains("express lane is not accepted"),
        "{}",
        express.text
    );
    // A base whose gate needs a person refuses the policy approval.
    let policy = delegated_run_report(
        "policy",
        &owner_public,
        &run_key,
        json!({"humanGates":{"level":"strict"}}),
        std::slice::from_ref(&record),
        &WITHIN,
    );
    assert_eq!(policy.verdict, Verdict::Fail, "{}", policy.text);
    assert!(
        policy.text.contains("base policy needs a person")
            && policy.text.contains("`planApproval.unclear-request`"),
        "{}",
        policy.text
    );
}

#[test]
fn an_unreadable_or_forged_delegation_record_fails_contract() {
    let Some((_of, owner_key, owner_public, _rf, run_key, run_public)) = owner_and_run_keys()
    else {
        return;
    };
    let mut forged = delegate_record(
        &owner_key,
        "acme/app",
        ID,
        &run_public,
        (DELEGATED_AT, DELEGATED_UNTIL),
    );
    forged["id"] = json!("remote-000000000000");
    let report = delegated_run_report(
        "express",
        &owner_public,
        &run_key,
        json!({}),
        &[forged],
        &WITHIN,
    );
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report
            .text
            .contains("its id does not match the decision file."),
        "{}",
        report.text
    );
    // An approval decision is not a delegation, even when it names the run key.
    let approval = delegating_record(
        &owner_key,
        &format!("sha256:{}", "1".repeat(64)),
        &format!("sha256:{}", "2".repeat(64)),
        Some((&run_public, DELEGATED_UNTIL)),
        (
            DELEGATED_AT,
            "2026-12-11T00:00:00Z",
            "0123456789abcdef0123456789abcdef",
        ),
    );
    let report = delegated_run_report(
        "express",
        &owner_public,
        &run_key,
        json!({}),
        &[approval],
        &WITHIN,
    );
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("The decision asks to approve"),
        "{}",
        report.text
    );
    assert!(
        !report.text.contains("Signed by a delegated run signer"),
        "{}",
        report.text
    );
}

#[test]
fn the_organisation_policy_turns_a_delegate_decision_off_contract() {
    let Some((_of, owner_key, owner_public, _rf, run_key, run_public)) = owner_and_run_keys()
    else {
        return;
    };
    let record = delegate_record(
        &owner_key,
        "acme/app",
        ID,
        &run_public,
        (DELEGATED_AT, DELEGATED_UNTIL),
    );
    let report = |policy: serde_json::Value| {
        delegated_run_report_with(
            "express",
            &owner_public,
            &run_key,
            json!({"signing":{"delegatedSigners":"allowed"}}),
            std::slice::from_ref(&record),
            &WITHIN,
            Some(&policy),
            Closing::ByHand,
        )
    };
    // `off` in the organisation policy wins over `allowed` in the repository config.
    let off = report(
        json!({"signing":{"mode":"git","emailDomain":"example.org","delegatedSigners":"off"}}),
    );
    assert_eq!(off.verdict, Verdict::Fail, "{}", off.text);
    assert!(
        off.text.contains("Signatures: evidence-only."),
        "{}",
        off.text
    );
    assert!(
        !off.text.contains("Signed by a delegated run signer"),
        "{}",
        off.text
    );
    // A policy that does not name the key keeps the default.
    let on = report(json!({"signing":{"mode":"git","emailDomain":"example.org"}}));
    assert_eq!(on.verdict, Verdict::Pass, "{}", on.text);
}

#[test]
fn a_delegate_decision_never_counts_as_a_remote_plan_approval_contract() {
    let Some((_folder, key, public)) = grant_key() else {
        return;
    };
    let signer = public.rsplit_once(' ').unwrap().0.to_string();
    // The plan approval carries the owner's delegate decision as its remote decision.
    let report = remote_report(
        "remote",
        &public,
        |_, _| {
            delegate_record(
                &key,
                "acme/app",
                ID,
                &signer,
                ("2026-12-09T00:00:00Z", "2026-12-16T00:00:00Z"),
            )
        },
        &RepoHost,
    );
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(
        report.text.contains("The decision asks to delegate"),
        "{}",
        report.text
    );
    assert!(
        report.text.contains("A person must approve"),
        "{}",
        report.text
    );
}

/// Signs `bytes` with `key` in the SSH `namespace` and returns the signature text.
/// Each call signs its own file next to the key, so cases on several threads can
/// share one key.
fn ssh_sign(key: &std::path::Path, namespace: &str, bytes: &[u8]) -> String {
    static SIGNED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SIGNED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = key.with_file_name(format!("signed-{n}.json"));
    std::fs::write(&path, bytes).unwrap();
    assert!(
        std::process::Command::new("ssh-keygen")
            .args(["-q", "-Y", "sign", "-n", namespace, "-f"])
            .arg(key)
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::read_to_string(key.with_file_name(format!("signed-{n}.json.sig"))).unwrap()
}

/// A remote reopen of `run` at `commit` for `round` on `items`, signed with `key`, that
/// holds from `issued` until before `expires`.
fn reopen_record_at(
    key: &std::path::Path,
    run: &str,
    commit: &str,
    round: u64,
    items: &[&str],
    issued: &str,
    expires: &str,
) -> serde_json::Value {
    let decision = format!(
        "{}\n",
        json!({"schema":"adlc.remote/1","repository":"acme/app","run":run,"action":"reopen",
            "question":format!("reopen-{}", &commit[..12]),"commit":commit,"round":round,"items":items,
            "nonce":"00112233445566778899aabbccddeeff","issued":issued,"expires":expires})
    );
    let signature = ssh_sign(key, REMOTE_NAMESPACE, decision.as_bytes());
    json!({"schema":"adlc.remote-record/1","id":adlc_signals::remote::id(decision.as_bytes()),
        "decision":decision,"signature":signature})
}

/// Runs the gate for one `gate/countersign.jsonl` vector (contract §10, "Owner
/// countersignature"). `owner` is the key in the base's `humanGates.grantKeys`, and
/// `other` is a key outside it.
fn countersign_report(
    case: &vectors::Case,
    owner: &std::path::Path,
    owner_public: &str,
    other: &std::path::Path,
) -> Report {
    let value = &case.value;
    let mut gates = json!({"level":"strict","grantKeys":[owner_public]});
    if let Some(extra) = value.get("baseConfig").and_then(|v| v.as_object()) {
        for (name, setting) in extra {
            gates[name] = setting.clone();
        }
    }
    let mut config =
        json!({"signing":{"mode":"git","emailDomain":"example.org"},"humanGates":gates});
    let policy = value.get("policy");
    if policy.is_some() {
        config["policy"] = json!(ORG_POLICY);
    }
    let mut f = Fixture::new(&config.to_string());
    if let Some(policy) = policy {
        // The organisation policy is part of the trusted base.
        git(
            &f.repo.0,
            &["checkout", "--quiet", "-b", "synthetic-base", &f.base],
        );
        std::fs::create_dir_all(f.repo.0.join("policy")).unwrap();
        let base = f.repo.commit(ORG_POLICY, &policy.to_string());
        git(&f.repo.0, &["checkout", "--quiet", "main"]);
        git(&f.repo.0, &["rebase", "--quiet", "--onto", &base, &f.base]);
        f.first = git(&f.repo.0, &["rev-parse", "HEAD^"]);
        f.base = base;
    }
    f.comments.now = Some(REMOTE_GATE_CLOCK.into());
    let spec = "# Synthetic change\n\n## Intent\nChange behavior.\n\n## Done when\n- Behavior is correct.\n\n## Out of scope\n- Nothing else.\n\n---\n\n## Appendix\n### Checks\nCheck 1: cargo test\n";
    f.head = f.repo.commit(&format!(".adlc/changes/{ID}/spec.md"), spec);
    let plan = head_covered(&f.repo.0, spec).hash();
    let checks = adlc_ticket::approval::checks_hash(&adlc_ticket::spec::parse(spec).unwrap());
    let approval = value
        .get("approval")
        .and_then(|v| v.as_str())
        .unwrap_or("remote");
    let round = value
        .get("round")
        .and_then(|v| v.as_str())
        .unwrap_or("none");
    let mut remote = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        remote_record(owner, ID, &plan, &checks)
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    remote.name = REMOTE_DECISION_EVIDENCE.into();
    let items = ["review-comment-61"];
    let certified = f.head.clone();
    let mut record = json!({"schema":"adlc.feedback-round/1","run":ID,"round":1,
        "pullRequest":{"number":7,"url":"https://github.com/acme/app/pull/7","headSha":certified},
        "base":certified,"untrusted":true,
        "items":items.iter().map(|id| json!({"id":id,"untrusted":true})).collect::<Vec<_>>()});
    if round == "remote" {
        record["remote"] = reopen_record_at(
            owner,
            ID,
            &certified,
            1,
            &items,
            "2026-12-10T00:00:00Z",
            "2026-12-12T00:00:00Z",
        );
    }
    let mut round_record = put_evidence(
        &f.repo.0,
        ID,
        EvidenceKind::TestOutput,
        record.to_string().as_bytes(),
    )
    .unwrap();
    round_record.name = FEEDBACK_ROUND_EVIDENCE.into();
    let mut steps = vec!["plan-approval"];
    steps.extend_from_slice(STEPS);
    if round != "none" {
        steps.push(FEEDBACK_ROUND_STEP);
        steps.extend_from_slice(&STEPS[1..]);
    }
    let approver = match (approval, round) {
        ("remote", "remote") => "remote-all",
        ("remote", _) => "remote",
        (_, "remote") => "remote-reopen",
        _ => "person",
    };
    reuse_object_reads(|| {
        f.chain_steps_by(&steps, true, approver, |_, st| {
            if st.predicate.step == "plan-approval" {
                st.subject[0].digest = subject(&f.repo.0, &f.base, None).unwrap();
                st.predicate.time = "2026-12-10T00:00:00Z".into();
                st.predicate.evidence = plan_and_checks(plan.clone(), checks.clone());
                st.predicate
                    .evidence
                    .push(entry(APPROVAL_SCHEMA_EVIDENCE, "adlc.approval/3".into()));
                if approval == "remote" {
                    st.predicate.evidence.push(remote.clone());
                }
            } else {
                st.predicate.time = AFTER_REMOTE_APPROVAL.into();
            }
            if st.predicate.step == FEEDBACK_ROUND_STEP {
                st.predicate.evidence = vec![round_record.clone()];
            }
        })
    });
    // The closing statement at the chain's tip, its parent and the certificate before the
    // feedback round, if any.
    let tip = git(&f.repo.0, &["rev-parse", &format!("refs/adlc/cert/{ID}")]);
    // One read scope reads the chain's objects through one batch.
    let chain = reuse_object_reads(|| read_chain(&f.repo.0, ID)).unwrap();
    let certificates: Vec<&String> = chain
        .iter()
        .filter(|(_, bytes)| {
            serde_json::from_slice::<serde_json::Value>(bytes).unwrap()["predicate"]["step"]
                == "certificate"
        })
        .map(|(sha, _)| sha)
        .collect();
    let pick = |name: &str| match name {
        "tip" => tip.clone(),
        "parent" => git(&f.repo.0, &["rev-parse", &format!("{tip}^")]),
        "previous-certificate" => certificates[certificates.len() - 2].clone(),
        other => panic!("{}: commit {other}", case.at()),
    };
    if let Some(countersign) = value.get("countersign") {
        let field = |name: &str, default: &'static str| {
            countersign
                .get(name)
                .and_then(|v| v.as_str())
                .unwrap_or(default)
                .to_string()
        };
        let commit = pick(&field("commit", "tip"));
        let action = field("action", "countersign");
        let run = if field("run", "this") == "other" {
            OTHER_RUN
        } else {
            ID
        };
        let mut body = json!({"schema":"adlc.remote/1","repository":field("repository", "acme/app"),
            "run":run,"action":action});
        if action == "countersign" {
            body["question"] = json!(format!("countersign-{}", &commit[..12]));
            body["commit"] = json!(commit);
        } else {
            body["question"] = json!(action);
        }
        body["nonce"] = json!("ffeeddccbbaa99887766554433221100");
        body["issued"] = json!(field("issued", "2026-12-11T12:00:00Z"));
        body["expires"] = json!(field("expires", "2026-12-13T00:00:00Z"));
        if countersign.get("invalid") == Some(&json!(true)) {
            body["extra"] = json!(1);
        }
        let decision = format!("{body}\n");
        let key = if field("key", "owner") == "other" {
            other
        } else {
            owner
        };
        let namespace = if field("namespace", "remote") == "grant" {
            GRANT_NAMESPACE
        } else {
            REMOTE_NAMESPACE
        };
        let signature = ssh_sign(key, namespace, decision.as_bytes());
        let blob = |bytes: &[u8]| {
            let path = f.repo.0.join("countersign-blob");
            std::fs::write(&path, bytes).unwrap();
            git(
                &f.repo.0,
                &["hash-object", "-w", "--", path.to_str().unwrap()],
            )
        };
        let mut listing = format!(
            "100644 blob {}\tdecision.json\n100644 blob {}\tdecision.json.sig\n",
            blob(decision.as_bytes()),
            blob(signature.as_bytes())
        );
        let shape = field("shape", "valid");
        if shape == "extra-file" {
            listing.push_str(&format!("100644 blob {}\tnote.txt\n", blob(b"note\n")));
        }
        let tree = {
            let path = f.repo.0.join("countersign-tree");
            std::fs::write(&path, &listing).unwrap();
            let out = adlc_conformance::test_env::git()
                .current_dir(&f.repo.0)
                .args(["mktree"])
                .stdin(std::fs::File::open(&path).unwrap())
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        let mut args = vec!["commit-tree", tree.as_str(), "-m", "Owner countersignature"];
        if shape == "parent" {
            args.extend(["-p", tip.as_str()]);
        }
        let written = git(&f.repo.0, &args);
        let at = pick(&field("ref", "tip"));
        let canonical = format!("refs/adlc/countersign/{ID}/{at}");
        let mirror = format!("refs/heads/adlc/countersign/{ID}/{at}");
        match field("publication", "canonical").as_str() {
            "canonical" => {
                git(&f.repo.0, &["update-ref", &canonical, &written]);
            }
            "mirror" => {
                git(&f.repo.0, &["update-ref", &mirror, &written]);
            }
            _ => {
                git(&f.repo.0, &["update-ref", &canonical, &written]);
                git(&f.repo.0, &["update-ref", &mirror, &tip]);
            }
        }
    }
    let mode = match value.get("mode").and_then(|v| v.as_str()) {
        Some("warn") => Mode::Warn,
        _ => Mode::Enforce,
    };
    f.run(mode, &RepoHost, &Secret::new(String::new()))
}

/// Section 10, "Owner countersignature": the vectors pin the opt-in, a countersignature
/// that holds, and each refusal.
#[test]
fn owner_countersignature_vectors_pass_contract() {
    let Some((_folder, owner, owner_public)) = grant_key() else {
        return;
    };
    let Some((_other_folder, other, _)) = grant_key() else {
        return;
    };
    gate_vectors(
        "gate/countersign.jsonl",
        include_str!("../../../../conformance/vectors/gate/countersign.jsonl"),
        |case| countersign_report(case, &owner, &owner_public, &other),
    );
}

/// Section 10, "Owner countersignature": the status comment names the decision of a
/// countersignature that holds, and nothing names one without the setting.
#[test]
fn a_holding_countersignature_is_named_in_the_status_comment_contract() {
    let Some((_folder, owner, owner_public)) = grant_key() else {
        return;
    };
    let Some((_other_folder, other, _)) = grant_key() else {
        return;
    };
    let case = |line: &str| {
        vectors::parse("gate/countersign.jsonl", line)
            .unwrap()
            .remove(0)
    };
    let held = countersign_report(
        &case(
            r#"{"id":"countersign.comment","section":"10","issue":1270,"baseConfig":{"ownerCountersign":"required"},"countersign":{},"expect":{"verdict":"pass"}}"#,
        ),
        &owner,
        &owner_public,
        &other,
    );
    assert_eq!(held.verdict, Verdict::Pass, "{}", held.text);
    assert!(
        held.text
            .contains("Countersigned by the owner: remote decision `remote-"),
        "{}",
        held.text
    );
    let off = countersign_report(
        &case(
            r#"{"id":"countersign.comment-off","section":"10","issue":1270,"countersign":{},"expect":{"verdict":"pass"}}"#,
        ),
        &owner,
        &owner_public,
        &other,
    );
    assert_eq!(off.verdict, Verdict::Pass, "{}", off.text);
    assert!(!off.text.contains("Countersigned"), "{}", off.text);
}
