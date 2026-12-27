use crate::support;

#[cfg(unix)]
use adlc_core::{approve, git};
use adlc_core::{engine::Engine, steps};
use serde_json::{Value, json};
#[cfg(unix)]
use std::path::Path;
use std::{fs, path::PathBuf};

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

    #[cfg(unix)]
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
        let subject = if path.starts_with(".adlc/changes/") {
            "chore(plan): synthetic fixture"
        } else {
            "Synthetic fixture"
        };
        self.git(&["commit", "-m", subject, "--", path]);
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

    #[cfg(unix)]
    fn approve_plan(&self, mut packet: Value) {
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

/// ADLC never asks the owner about test scopes and never commits `test.scopes`.
#[test]
fn plan_asks_no_test_scopes_question() {
    for (case, test, with_workspace) in [
        ("pnpm-workspace", json!({"command": "pnpm test"}), true),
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
        let run = MonorepoRun::new(test, with_workspace, true);
        let config = fs::read_to_string(run.top.join(CONFIG)).unwrap();
        let head = run.git(&["rev-parse", "HEAD"]);
        let packet = run.done();
        assert_ne!(packet["step"], "plan", "{case}: {packet}");
        assert!(packet["questions"].is_null(), "{case}: {packet}");
        assert_eq!(
            run.git(&["log", "--format=%s", &format!("{head}..HEAD"), "--", CONFIG]),
            "",
            "{case}"
        );
        assert_eq!(
            fs::read_to_string(run.top.join(CONFIG)).unwrap(),
            config,
            "{case}"
        );
    }
}

/// A change inside one workspace package runs that package's derived scope at
/// `test-first` and `build`, never the other package or the full `test.command`.
#[cfg(unix)]
#[test]
fn pnpm_monorepo_runs_only_the_changed_package_tests() {
    let bin_scratch = adlc_conformance::fixture::Scratch::temp("test-scopes-bin");
    install_fake_pnpm(&bin_scratch.path);

    let run = MonorepoRun::new(json!({"command": "pnpm test"}), true, true);
    let packet = run.done();
    run.approve_plan(packet);
    fs::write(
        run.top.join("apps/web/src/widget.test.js"),
        "// Synthetic web test\n",
    )
    .unwrap();
    run.commit("apps/web/src/widget.test.js");
    let after_test_first = run.done_with_bin(&bin_scratch.path);
    assert_eq!(after_test_first["step"], "build", "{after_test_first}");
    assert!(run.top.join(".git/web-ran").exists());
    assert!(
        !run.top.join(".git/admin-ran").exists(),
        "apps/admin tests ran"
    );
    assert!(!run.top.join(".git/full-ran").exists(), "test.command ran");

    fs::write(run.top.join("apps/web/src/ok.txt"), "ok\n").unwrap();
    run.commit("apps/web/src/ok.txt");
    let after_build = run.done_with_bin(&bin_scratch.path);
    assert_eq!(after_build["step"], "static-checks", "{after_build}");
    assert_eq!(
        fs::read_to_string(run.top.join(".git/web-ran")).unwrap(),
        "web\nweb\n"
    );
    assert!(
        !run.top.join(".git/admin-ran").exists(),
        "apps/admin tests ran at build"
    );
    assert!(
        !run.top.join(".git/full-ran").exists(),
        "test.command ran at build"
    );
}
