//! The client CI learn job (contract §7.1, "The learn job in CI"): the workflow that
//! `init --learn-ci` writes, its safety check, the doctor line and the learn statement.

use adlc_conformance::vectors;
use adlc_core::learn::ci;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_adlc-next");

#[test]
fn ci_vectors_pass() {
    let cases = vectors::load("learn/ci.jsonl").unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let v = &case.value;
        let got = ci::check(v["workflow"].as_str().unwrap());
        match v["expect"].as_str().unwrap() {
            "pass" => assert_eq!(got, Ok(()), "{}", case.at()),
            _ => assert_eq!(
                got.err().map(ci::Problem::code),
                v["reason"].as_str(),
                "{}",
                case.at()
            ),
        }
    }
}

#[test]
fn the_shipped_workflow_holds_the_rules_of_the_contract() {
    let text = ci::current_workflow();
    assert_eq!(ci::check(&text), Ok(()));
    for needed in [
        "workflow_dispatch:",
        "cron:",
        "adlc-next learn report",
        "adlc-next learn propose --open-pr --statement",
        "adlc-next learn propose --retire --open-pr --statement",
        "persist-credentials: false",
        &format!("ADLC_NEXT_VERSION: '{}'", adlc_core::version()),
    ] {
        assert!(text.contains(needed), "{needed}");
    }
    assert!(!text.contains("pull_request"));
    assert!(!text.contains("secrets."));
    // Retiring runs after proposing, and an open learn pull request ends each step quietly.
    let propose = text.find("learn propose --open-pr").unwrap();
    let retire = text.find("learn propose --retire --open-pr").unwrap();
    assert!(propose < retire);
    assert_eq!(text.matches("= learn-pr-open ]").count(), 2);
    assert!(text.contains("learn-retire-statement.json"));
}

#[test]
fn only_the_signing_job_holds_the_oidc_token() {
    let text = ci::current_workflow();
    let (learn, sign) = text.split_once("\n  sign:\n").unwrap();
    // The job that runs adlc-next and writes the pull request has no signing scope.
    assert!(!learn.contains("id-token"));
    assert!(!learn.contains("attestations:"));
    assert!(learn.contains("statements: ${{ steps.statements.outputs.found }}"));
    // The signing job runs after a successful learn job, with only the two signing scopes,
    // no checkout and no script, and signs both statement files.
    for needed in [
        "needs: learn",
        "if: needs.learn.outputs.statements == 'true'",
        "      id-token: write\n",
        "      attestations: write\n",
        "actions/download-artifact@9000827ccba6bdab643e8b6fd33ac0654aef8333",
        "actions/attest-build-provenance@4d101475d8b20a2381f78447822ac1eab6504dd8",
        "subject-path: learn/*-statement.json",
    ] {
        assert!(sign.contains(needed), "{needed}");
    }
    assert!(!sign.contains("run:"));
    assert!(!sign.contains("checkout"));
    assert!(!sign.contains("secrets."));
    // Both statement names match the signed pattern.
    for name in ["learn-statement.json", "learn-retire-statement.json"] {
        assert!(name.ends_with("-statement.json"));
        assert!(
            learn.contains(&format!("${{{{ runner.temp }}}}/{name}")),
            "{name}"
        );
    }
}

struct Repo(adlc_conformance::fixture::Scratch);

impl Repo {
    fn new() -> Self {
        #[cfg(unix)]
        let dir = adlc_conformance::fixture::Scratch::temp("learn-ci");
        #[cfg(not(unix))]
        let dir = adlc_conformance::target_scratch!("learn-ci");
        let repo = Self(dir);
        assert!(repo.run("git", &["init", "--quiet"]).status.success());
        assert!(
            repo.run("git", &["config", "user.email", "fixture@example.test"])
                .status
                .success()
        );
        repo
    }

    fn command(&self, program: &str) -> Command {
        let mut c = adlc_conformance::core::isolated_command(program);
        c.current_dir(&self.0)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            // Doctor wants this binary first on PATH; init and doctor still need git.
            .env(
                "PATH",
                std::env::join_paths(
                    std::iter::once(Path::new(BIN).parent().unwrap().to_path_buf()).chain(
                        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
                    ),
                )
                .unwrap(),
            )
            .env("GIT_CONFIG_GLOBAL", self.0.join("absent-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CEILING_DIRECTORIES", self.0.parent().unwrap())
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        c
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        let mut c = if program == "git" {
            let mut c = adlc_conformance::test_env::git();
            c.current_dir(&self.0)
                .env("GIT_CONFIG_GLOBAL", self.0.join("absent-global"))
                .env("GIT_CONFIG_NOSYSTEM", "1");
            c
        } else {
            self.command(program)
        };
        c.args(args).output().unwrap()
    }

    fn text(&self, args: &[&str]) -> (i32, String) {
        let o = self.run(BIN, args);
        (
            o.status.code().unwrap(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    }

    fn workflow(&self) -> std::path::PathBuf {
        self.0.join(ci::WORKFLOW_PATH)
    }

    fn doctor_line(&self) -> String {
        let (_, text) = self.text(&["doctor"]);
        text.lines()
            .find(|line| line.starts_with("learn-ci: "))
            .unwrap_or_else(|| panic!("{text}"))
            .to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn plain_init_writes_no_workflow() {
    let repo = Repo::new();
    let (code, text) = repo.text(&["init"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("learn-ci"), "{text}");
    assert!(!repo.workflow().exists());
}

#[test]
fn init_learn_ci_adds_the_workflow_once_and_never_overwrites_it() {
    let repo = Repo::new();
    let (code, text) = repo.text(&["init", "--learn-ci"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains(&format!("learn-ci: added ({})", ci::WORKFLOW_PATH)),
        "{text}"
    );
    assert!(text.contains(ci::WORKFLOW_PATH) && text.contains("commit them"));
    assert_eq!(
        fs::read_to_string(repo.workflow()).unwrap(),
        ci::current_workflow()
    );
    // Init never stages.
    let status = repo.run("git", &["status", "--porcelain"]);
    assert!(String::from_utf8_lossy(&status.stdout).contains("?? .github/"));

    fs::write(repo.workflow(), "name: edited by a person\n").unwrap();
    let (code, text) = repo.text(&["init", "--learn-ci"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains(&format!("learn-ci: kept ({})", ci::WORKFLOW_PATH)),
        "{text}"
    );
    assert_eq!(
        fs::read_to_string(repo.workflow()).unwrap(),
        "name: edited by a person\n"
    );
}

#[test]
fn init_refuses_a_symlinked_workflow_folder_and_other_arguments() {
    let repo = Repo::new();
    let (code, _) = repo.text(&["init", "--learn-ci", "extra"]);
    assert_eq!(code, 2);
    let (code, _) = repo.text(&["init", "--learn"]);
    assert_eq!(code, 2);
    #[cfg(unix)]
    {
        let elsewhere = repo.0.join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(repo.0.join(".github")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, repo.0.join(".github/workflows")).unwrap();
        let (code, text) = repo.text(&["init", "--learn-ci"]);
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("init-config"), "{text}");
        assert!(fs::read_dir(&elsewhere).unwrap().next().is_none());
    }
}

#[test]
fn init_learn_ci_unsigned_writes_the_marked_workflow_without_the_signing_job() {
    let repo = Repo::new();
    let (code, _) = repo.text(&["init", "--unsigned"]);
    assert_eq!(code, 2);
    let (code, _) = repo.text(&["init", "--learn-ci", "--unsigned", "--unsigned"]);
    assert_eq!(code, 2);
    assert!(!repo.workflow().exists());
    let (code, text) = repo.text(&["init", "--learn-ci", "--unsigned"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("not signed"), "{text}");
    let written = fs::read_to_string(repo.workflow()).unwrap();
    assert_eq!(written, ci::current_workflow_for(ci::Signing::Unsigned));
    assert!(written.contains(ci::UNSIGNED_MARK));
    assert!(!written.contains("id-token"));
    assert_eq!(ci::check(&written), Ok(()));
    assert_eq!(
        repo.doctor_line(),
        format!(
            "learn-ci: present ({}, unsigned by choice)",
            ci::WORKFLOW_PATH
        )
    );
}

#[test]
fn doctor_says_whether_the_learn_job_is_present_and_safe() {
    let repo = Repo::new();
    assert!(repo.doctor_line().starts_with("learn-ci: absent"));
    assert!(repo.doctor_line().contains("adlc-next init --learn-ci"));
    let (code, _) = repo.text(&["init", "--learn-ci"]);
    assert_eq!(code, 0);
    assert_eq!(
        repo.doctor_line(),
        format!("learn-ci: present ({})", ci::WORKFLOW_PATH)
    );
    let unsafe_text =
        ci::current_workflow().replace("  workflow_dispatch:", "  pull_request_target:");
    fs::write(repo.workflow(), unsafe_text).unwrap();
    let line = repo.doctor_line();
    assert!(line.starts_with("learn-ci: warning:"), "{line}");
    assert!(line.contains("(trigger)"), "{line}");
    // A workflow without the signing job, as an older init wrote it, gets a warning.
    let (unsigned, _) = ci::current_workflow()
        .split_once("\n  # Signs the learn statements.")
        .map(|(head, tail)| (head.to_string(), tail.to_string()))
        .unwrap();
    fs::write(repo.workflow(), unsigned).unwrap();
    let line = repo.doctor_line();
    assert!(line.starts_with("learn-ci: warning:"), "{line}");
    assert!(line.contains("(unsigned)"), "{line}");
    assert!(line.contains("adlc-next init --learn-ci"), "{line}");
}
