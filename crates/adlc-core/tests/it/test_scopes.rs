use crate::support;

use adlc_core::{approve, engine::Engine, git, steps};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

const CONFIG: &str = ".adlc/config.json";
const SESSION: &str = "test-scopes-fixture";

struct MonorepoRun {
    top: PathBuf,
    engine: Engine,
    id: String,
    _scratch: adlc_conformance::fixture::Scratch,
}

impl MonorepoRun {
    fn new(test: Value, with_workspace: bool, with_workflow: bool) -> Self {
        let scratch = support::scratch_repo("test-scopes");
        let top = scratch.path.clone();
        fs::create_dir(top.join(".adlc")).unwrap();
        let config = json!({
            "signing": {"mode": "unsigned"},
            "test": test,
            "unrelated": {"keep": true}
        });
        fs::write(top.join(CONFIG), config.to_string()).unwrap();
        fs::write(
            top.join("package.json"),
            r#"{"private":true,"scripts":{"test":"echo full"}}"#,
        )
        .unwrap();
        if with_workspace {
            fs::write(top.join("pnpm-workspace.yaml"), "packages:\n  - 'apps/*'\n").unwrap();
            for (dir, name) in [("apps/web", "@repo/web"), ("apps/admin", "@repo/admin")] {
                fs::create_dir_all(top.join(dir).join("src")).unwrap();
                fs::write(
                    top.join(dir).join("package.json"),
                    json!({"name": name, "scripts": {"test": "node test.mjs"}}).to_string(),
                )
                .unwrap();
                fs::write(top.join(dir).join("src/index.js"), "export const v = 1;\n").unwrap();
            }
        }
        if with_workflow {
            fs::create_dir_all(top.join(".github/workflows")).unwrap();
            fs::write(
                top.join(".github/workflows/ci.yml"),
                "on: pull_request\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: pnpm test\n",
            )
            .unwrap();
        }
        let engine = Engine::new(top.clone(), steps::builtin());
        let mut run = Self {
            top,
            engine,
            id: String::new(),
            _scratch: scratch,
        };
        run.commit(".");
        let start = run.ask(
            "start",
            json!({"request": "Export rows as readable text", "capabilities": {"approvalPrompt": true}}),
        );
        run.id = start["run"]
            .as_str()
            .unwrap_or_else(|| panic!("{start}"))
            .into();
        support::planning::write_plan(&run.top, &run.id);
        let spec = run.top.join(format!(
            ".adlc/changes/{}/spec.md",
            adlc_evidence::run_folder::name(&run.id, None)
        ));
        fs::write(
            &spec,
            support::planning::SPEC.replace("cargo test", "git --version"),
        )
        .unwrap();
        run.commit(&format!(
            ".adlc/changes/{}",
            adlc_evidence::run_folder::name(&run.id, None)
        ));
        run
    }

    fn ask(&self, op: &str, mut args: Value) -> Value {
        args["session"] = json!(SESSION);
        args["op"] = json!(op);
        support::handle(&self.engine, &args)
    }

    fn forwarded_next(&self) -> Value {
        support::serve(&self.engine, &json!({"session": SESSION, "op": "next"}))
    }

    fn git(&self, args: &[&str]) -> String {
        let out = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(&self.top)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim_end().into()
    }

    fn commit(&self, path: &str) {
        self.git(&["add", "--", path]);
        self.git(&["commit", "-m", "Synthetic fixture", "--", path]);
    }

    fn done(&self) -> Value {
        let reply = self.ask("done", json!({}));
        if support::planning::commit_after_refusal(&self.top, &reply) {
            return self.ask("done", json!({}));
        }
        reply
    }

    #[cfg(unix)]
    fn done_with_bin(&self, bin: &Path) -> Value {
        let mut paths = vec![bin.to_path_buf()];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        let joined = std::env::join_paths(paths).expect("join PATH");
        let output = adlc_conformance::core::isolated_command(env!("CARGO_BIN_EXE_adlc-next"))
            .args(["--session", SESSION, "done"])
            .current_dir(&self.top)
            .env("PATH", joined)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        serde_json::from_str(&stdout).unwrap_or_else(|error| {
            panic!(
                "invalid json ({error}): stdout={stdout} stderr={}",
                String::from_utf8_lossy(&output.stderr)
            )
        })
    }

    fn answer(&self, question: &str, text: &str) -> Value {
        self.ask("answer", json!({"question": question, "text": text}))
    }

    fn run_dir(&self) -> PathBuf {
        let repo = git::discover(&self.top).unwrap();
        adlc_core::state::run_dir(&repo.common_dir, &self.id)
    }

    fn approve_plan(&self) {
        let mut packet = self.done();
        if packet["step"] == "questions" {
            packet = self.done();
        }
        assert_eq!(packet["step"], "plan-approval", "{packet}");
        let approval = self.forwarded_next();
        let repo = git::discover(&self.top).unwrap();
        approve::chat(
            &repo,
            &json!({
                "session": SESSION,
                "input": approval["approvalPrompt"]["args"],
                "answers": [["Approve"]],
                "nonces": [approval["forward"]],
            }),
        );
        let next = self.done();
        assert_eq!(next["step"], "test-first", "{next}");
    }
}

#[cfg(unix)]
fn install_fake_pnpm(bin: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(bin).unwrap();
    let script = bin.join("pnpm");
    fs::write(
        &script,
        "#!/bin/sh\n\
         set -eu\n\
         case \"$*\" in\n\
           *\"@repo/admin\"*)\n\
             printf 'admin\\n' >> .git/admin-ran\n\
             exit 0\n\
             ;;\n\
           *\"@repo/web\"*)\n\
             printf 'web\\n' >> .git/web-ran\n\
             test -f apps/web/src/ok.txt\n\
             exit $?\n\
             ;;\n\
           *)\n\
             printf 'full\\n' >> .git/full-ran\n\
             printf 'admin\\n' >> .git/admin-ran\n\
             test -f apps/web/src/ok.txt\n\
             exit $?\n\
             ;;\n\
         esac\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script, perms).unwrap();
}

#[cfg(unix)]
#[test]
fn pnpm_monorepo_test_scopes_question_and_all_three_choices_run_only_web_tests() {
    let bin_scratch = adlc_conformance::fixture::Scratch::temp("test-scopes-bin");
    install_fake_pnpm(&bin_scratch.path);

    for (case, choice, commits_config, writes_approved, writes_proposed) in [
        ("add-in-pr", "Add in this PR", true, true, false),
        (
            "run-only",
            "Use for this run (separate PR later)",
            false,
            true,
            true,
        ),
        ("skip", "Skip", false, false, false),
    ] {
        let run = MonorepoRun::new(json!({"command": "pnpm test"}), true, true);
        let original_config = fs::read_to_string(run.top.join(CONFIG)).unwrap();

        let asked = run.done();
        assert_eq!(asked["step"], "plan", "{case}: {asked}");
        let head_before = run.git(&["rev-parse", "HEAD"]);
        let question = &asked["questions"][0];
        assert_eq!(question["id"], "test-scopes", "{case}: {asked}");
        assert_eq!(question["recommended"], "Add in this PR", "{case}: {asked}");
        assert_eq!(
            question["options"],
            json!([
                "Add in this PR",
                "Use for this run (separate PR later)",
                "Skip"
            ]),
            "{case}: {asked}"
        );
        let text = question["text"].as_str().unwrap();
        assert!(text.contains("apps/web/**"), "{case}: {text}");
        assert!(text.contains("apps/admin/**"), "{case}: {text}");
        assert!(text.contains("test.broadTests"), "{case}: {text}");

        // Invalid answers refuse not-an-answer and leave the question open.
        let invalid = run.answer("test-scopes", "yes please");
        assert_eq!(
            invalid["refusal"]["code"], "not-an-answer",
            "{case}: {invalid}"
        );
        assert_eq!(
            run.ask("next", json!({}))["questions"][0]["id"],
            "test-scopes",
            "{case}"
        );

        let reply = run.answer("test-scopes", choice);
        assert_eq!(reply["ok"], true, "{case}: {reply}");
        assert!(reply["questions"].is_null(), "{case}: {reply}");

        let dir = run.run_dir();
        let approved_path = dir.join(adlc_packs::config::APPROVED_SCOPES_FILE);
        let proposed_path = dir.join("proposed-scopes.json");
        assert_eq!(approved_path.exists(), writes_approved, "{case}");
        assert_eq!(proposed_path.exists(), writes_proposed, "{case}");

        if commits_config {
            assert_ne!(run.git(&["rev-parse", "HEAD"]), head_before, "{case}");
            assert_eq!(
                run.git(&["log", "-1", "--format=%s"]),
                "chore(adlc): add test.scopes",
                "{case}"
            );
            let updated_bytes = fs::read(run.top.join(CONFIG)).unwrap();
            let updated: Value = serde_json::from_slice(&updated_bytes).unwrap();
            assert_eq!(updated["unrelated"]["keep"], true, "{case}: {updated}");
            let scopes = updated["test"]["scopes"].as_array().unwrap();
            assert_eq!(scopes.len(), 2, "{case}: {updated}");
            let approved = adlc_packs::config::read_approved_scopes(&dir)
                .unwrap()
                .unwrap();
            assert_eq!(
                approved.config_sha256.as_deref(),
                Some(adlc_evidence::lower_hex(&Sha256::digest(&updated_bytes)).as_str()),
                "{case}"
            );
        } else {
            assert_eq!(run.git(&["rev-parse", "HEAD"]), head_before, "{case}");
            assert_eq!(
                fs::read_to_string(run.top.join(CONFIG)).unwrap(),
                original_config,
                "{case}"
            );
            if writes_approved {
                let approved = adlc_packs::config::read_approved_scopes(&dir)
                    .unwrap()
                    .unwrap();
                assert!(approved.config_sha256.is_none(), "{case}");
                assert_eq!(approved.scopes.len(), 2, "{case}");
                assert!(
                    reply["notice"]
                        .as_str()
                        .is_some_and(|n| n.contains("separate PR")),
                    "{case}: {reply}"
                );
            }
        }

        // Advance through plan-approval into test-first and build on apps/web/** only.
        run.approve_plan();
        fs::write(
            run.top.join("apps/web/src/widget.test.js"),
            "// Synthetic web test\n",
        )
        .unwrap();
        run.commit("apps/web/src/widget.test.js");
        let after_test_first = run.done_with_bin(&bin_scratch.path);
        assert_eq!(
            after_test_first["step"], "build",
            "{case}: {after_test_first}"
        );
        assert!(run.top.join(".git/web-ran").exists(), "{case}");
        assert!(
            !run.top.join(".git/admin-ran").exists(),
            "{case}: apps/admin tests must never run"
        );
        assert!(
            !run.top.join(".git/full-ran").exists(),
            "{case}: full test.command must not run for apps/web/**"
        );

        fs::write(run.top.join("apps/web/src/ok.txt"), "ok\n").unwrap();
        run.commit("apps/web/src/ok.txt");
        let after_build = run.done_with_bin(&bin_scratch.path);
        assert_eq!(
            after_build["step"], "static-checks",
            "{case}: {after_build}"
        );
        assert_eq!(
            fs::read_to_string(run.top.join(".git/web-ran")).unwrap(),
            "web\nweb\n",
            "{case}"
        );
        assert!(
            !run.top.join(".git/admin-ran").exists(),
            "{case}: apps/admin tests must never run at build"
        );
        assert!(
            !run.top.join(".git/full-ran").exists(),
            "{case}: full test.command must not run at build"
        );
    }
}

#[test]
fn test_scopes_question_skips_single_package_affected_and_configured_repos() {
    for (case, test, with_workspace) in [
        ("single-package", json!({"command": "pnpm test"}), false),
        (
            "affected-command",
            json!({"command": "turbo run test --affected"}),
            true,
        ),
        (
            "already-scoped",
            json!({
                "command": "pnpm test",
                "scopes": [{"paths": ["apps/web/**"], "command": "pnpm --filter @repo/web test"}]
            }),
            true,
        ),
    ] {
        let run = MonorepoRun::new(test, with_workspace, false);
        let packet = run.done();
        assert_ne!(
            packet["questions"][0]["id"], "test-scopes",
            "{case}: {packet}"
        );
        assert_ne!(packet["step"], "plan", "{case}: {packet}");
    }

    // Dirty .adlc/config.json refuses Add in this PR and keeps the question open.
    let run = MonorepoRun::new(json!({"command": "pnpm test"}), true, false);
    let asked = run.done();
    assert_eq!(asked["questions"][0]["id"], "test-scopes");
    assert!(
        !asked["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("test.broadTests"),
        "without workflows, broadTests note is omitted"
    );
    fs::write(
        run.top.join(CONFIG),
        r#"{"signing":{"mode":"unsigned"},"test":{"command":"pnpm test"},"dirty":true}"#,
    )
    .unwrap();
    let dirty = run.answer("test-scopes", "Add in this PR");
    assert_eq!(dirty["refusal"]["code"], "uncommitted-changes", "{dirty}");
    assert_eq!(
        run.ask("next", json!({}))["questions"][0]["id"],
        "test-scopes"
    );
}
