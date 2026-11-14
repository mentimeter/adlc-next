#![cfg(unix)]

#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod repo;

use adlc_evidence::*;
use adlc_gate::*;
use repo::{Repo, git, git_bytes};
use serde_json::json;
use std::process::Command;

const ID: &str = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
const STEPS: &[&str] = &[
    "test-first",
    "build",
    "static-checks",
    "mutation",
    "review",
    "certificate",
];

struct Host;
impl HostVerifier for Host {
    fn verify(&self, sha: &str) -> Result<HostVerification, Error> {
        Ok(HostVerification {
            sha: sha.into(),
            verified: true,
            reason: "valid".into(),
            committer_email: "author@example.org".into(),
        })
    }
}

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
        panic!("no existing comment")
    }
}

#[test]
fn old_git_names_upgrade_instead_of_fetch() {
    if std::env::var_os("ADLC_OLD_GIT_TEST").is_none() {
        let top = std::env::current_dir().unwrap();
        let real_git = git_read_command(&top).unwrap().get_program().to_owned();
        assert!(std::path::Path::new(&real_git).is_absolute());
        // This sibling of the temporary checkout is outside every repository.
        let scratch = Repo::new();
        let bin = scratch.0.with_extension("old-git-bin");
        std::fs::create_dir(&bin).unwrap();
        let bin = bin.canonicalize().unwrap();
        let quoted_git = real_git.to_str().unwrap().replace('\'', "'\\''");
        repo::write_executable(
            &bin.join("git"),
            &format!(
                "#!/bin/sh\n\
                 patch_id=no\n\
                 verbatim=no\n\
                 for arg do\n\
                   case \"$arg\" in\n\
                     patch-id) patch_id=yes ;;\n\
                     --verbatim) verbatim=yes ;;\n\
                   esac\n\
                 done\n\
                 if [ \"$patch_id\" = yes ] && [ \"$verbatim\" = yes ]; then\n\
                   echo \"error: unknown option 'verbatim'\" >&2\n\
                   exit 129\n\
                 fi\n\
                 exec '{quoted_git}' \"$@\"\n"
            ),
            0o755,
        );
        let path = std::env::join_paths(
            std::iter::once(bin.clone()).chain(
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                    .filter(|path| path.is_absolute()),
            ),
        )
        .unwrap();
        let output = repo::run_command(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "old_git_names_upgrade_instead_of_fetch",
                    "--nocapture",
                ])
                .env("ADLC_OLD_GIT_TEST", "1")
                .env("PATH", path),
            &[],
            repo::command::ISOLATED_TIMEOUT,
        );
        std::fs::remove_dir_all(&bin).unwrap();
        let output = output.unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let repo = Repo::new();
    std::fs::create_dir_all(repo.0.join(".adlc/changes").join(ID)).unwrap();
    std::fs::create_dir(repo.0.join("tests")).unwrap();
    let base = repo.commit(
        ".adlc/config.json",
        r#"{"signing":{"mode":"git","emailDomain":"example.org"}}"#,
    );
    let ticket = json!({
        "schema": "adlc.ticket/1", "id": ID, "title": "Synthetic change",
        "request": {"text": "Change behavior", "source": {"kind": "test", "ref": null}},
        "scope": [], "signals": [
            {"id": "behavior-change", "from": "request", "reason": "Synthetic behavior"}
        ],
        "steps": STEPS, "size": "standard", "decisions": [],
        "tests": {"required": true, "skipReason": null},
        "links": {"issue": null, "stack": {"parent": null}}
    });
    repo.commit(
        &format!(".adlc/changes/{ID}/ticket.json"),
        &ticket.to_string(),
    );
    let first = repo.commit("tests/behavior.rs", "#[test] fn behavior() {}\n");
    let old_head = repo.commit("src.rs", "fn answer() -> u8 { 42 }\n");
    for step in STEPS {
        let statement = Statement {
            _type: STATEMENT_TYPE.into(),
            subject: vec![Subject {
                name: "change".into(),
                digest: subject(
                    &repo.0,
                    if *step == "test-first" {
                        &first
                    } else {
                        &old_head
                    },
                    Some(&base),
                )
                .unwrap(),
            }],
            predicate_type: PREDICATE_TYPE.into(),
            predicate: Predicate {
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
                },
                previous: None,
                time: "2026-11-12T00:00:00Z".into(),
            },
        };
        let commit = append(&repo.0, ID, statement, &Signer::Unsigned).unwrap();
        // The synthetic host checks the signature, without a local signing tool.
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

    let secret = Secret::new(String::new());
    let check = |base: &str, head: &str| {
        verify(
            Input {
                base,
                head,
                pr: 7,
                mode: Some(Mode::Enforce),
                secret: &secret,
            },
            &SafeGit(repo.0.clone()),
            &Host,
            &NoComments,
        )
    };
    let original = check(&base, &old_head);
    assert_eq!(original.verdict, Verdict::Pass, "{}", original.text);
    git(
        &repo.0,
        &["checkout", "--quiet", "-b", "synthetic-base", &base],
    );
    let new_base = repo.commit("upstream.md", "# Independent base change\n");
    git(&repo.0, &["checkout", "--quiet", "main"]);
    git(&repo.0, &["rebase", "--quiet", "--onto", &new_base, &base]);
    let head = git(&repo.0, &["rev-parse", "HEAD"]);
    assert_ne!(head, old_head);
    git(&repo.0, &["cat-file", "-e", &old_head]);
    assert_eq!(
        repo::output(
            &repo.0,
            &["merge-base", "--is-ancestor", &old_head, &head],
            &[],
        )
        .status
        .code(),
        Some(1)
    );

    let report = check(&new_base, &head);
    assert_eq!(report.verdict, Verdict::Fail, "{}", report.text);
    assert!(report.text.contains("(patch-id)"), "{}", report.text);
    let text = report.text.to_ascii_lowercase();
    assert!(
        text.contains("upgrade git to 2.39 or later, then retry verify"),
        "{}",
        report.text
    );
    assert!(!text.contains("fetch"), "{}", report.text);
}
