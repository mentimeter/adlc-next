//! Setup-only commits ahead of the base are not existing work (#324).
mod support;
use adlc_conformance::core::Serve;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const SETUP_ONLY: &str = "There is nothing to check: the commits ahead change only setup files.";
const BASE_CONFIG: &str = "{\"signing\":{\"mode\":\"unsigned\"}}\n";
#[cfg(unix)]
const CONFIG_WITH_TEST: &str = r#"{"signing":{"mode":"unsigned"},"test":{"command":"true"}}"#;
const BASE_IGNORE: &str = "target/\n";

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}

struct Fixture {
    repo: PathBuf,
    serve: Option<Serve>,
    base: String,
}

impl Fixture {
    fn new(label: &str) -> Self {
        Self::with_base_config(label, BASE_CONFIG)
    }
    fn with_test_command(label: &str) -> Self {
        Self::with_base_config(
            label,
            r#"{"signing":{"mode":"unsigned"},"test":{"command":"git --version"}}"#,
        )
    }
    fn with_base_config(label: &str, config: &str) -> Self {
        let repo = support::scratch_repo(label);
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(repo.join(".adlc/config.json"), config).unwrap();
        std::fs::write(repo.join(".gitignore"), BASE_IGNORE).unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "Base"]);
        let base = git(&repo, &["rev-parse", "HEAD"]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", &base]);
        git(
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&repo, &["checkout", "-b", "topic"]);
        Self {
            repo,
            serve: None,
            base,
        }
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fn commit(&self, message: &str) -> String {
        git(&self.repo, &["add", "-A"]);
        git(&self.repo, &["commit", "-m", message]);
        git(&self.repo, &["rev-parse", "HEAD"])
    }
    fn init_setup(&self) -> String {
        self.write(
            ".adlc/config.json",
            "{\"signing\":{\"mode\":\"unsigned\"},\"test\":{\"command\":\"true\"}}\n",
        );
        self.write(
            ".gitignore",
            &format!("{BASE_IGNORE}!/.adlc/changes/\n!/.adlc/changes/**\n"),
        );
        self.commit("Set up the tool")
    }
    fn ask(&mut self, op: &str, extra: Value) -> Value {
        let serve = self.serve.get_or_insert_with(|| {
            Serve::start_with_env(Path::new(support::BIN), &self.repo, &[]).unwrap()
        });
        let mut request = extra;
        request["op"] = json!(op);
        request["session"] = json!("synthetic");
        request["id"] = json!("1");
        serve
            .ask(&request.to_string(), Duration::from_secs(30))
            .unwrap()
    }
    fn dir(&self, run: &str) -> PathBuf {
        self.repo.join(".git/adlc-next/runs").join(run)
    }
    fn state(&self, run: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.dir(run).join("state.json")).unwrap()).unwrap()
    }
    fn run_base(&self, run: &str) -> String {
        std::fs::read_to_string(self.dir(run).join("base"))
            .unwrap()
            .trim()
            .into()
    }
    fn assert_setup_only(&mut self) {
        let reply = self.ask("start", json!({}));
        assert_eq!(reply["refusal"]["code"], "no-existing-work", "{reply}");
        assert_eq!(reply["refusal"]["message"], SETUP_ONLY, "{reply}");
    }
    fn assert_existing_work(&mut self) -> Value {
        let reply = self.ask("start", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        let run = reply["run"].as_str().unwrap();
        let state = self.state(run);
        assert_eq!(state["existingWork"]["base"], self.base, "{state}");
        state
    }
}

#[test]
fn init_config_and_ignore_lines_are_setup() {
    let mut f = Fixture::new("setup-init");
    f.init_setup();
    f.assert_setup_only();
}

#[test]
fn moved_repair_lines_in_the_ignore_file_are_setup() {
    let mut f = Fixture::new("setup-moved-lines");
    f.write(
        ".gitignore",
        &format!("!/.adlc/changes/\n{BASE_IGNORE}!/.adlc/changes/**\n"),
    );
    f.commit("Add one repair line");
    f.write(
        ".gitignore",
        &format!("{BASE_IGNORE}!/.adlc/changes/\n!/.adlc/changes/**\n"),
    );
    f.commit("Move repair lines to the end");
    f.assert_setup_only();
}

#[test]
fn start_with_request_after_setup_commit_is_a_normal_run() {
    let mut f = Fixture::new("setup-request");
    let setup = f.init_setup();
    let reply = f.ask("start", json!({"request":"Change the documentation"}));
    assert_eq!(reply["ok"], true, "{reply}");
    let run = reply["run"].as_str().unwrap().to_owned();
    assert!(f.state(&run)["existingWork"].is_null(), "{reply}");
    // A normal run measures from its starting HEAD, so the setup commit is not its change.
    assert_eq!(f.run_base(&run), setup);
}

#[test]
fn next_without_run_on_a_setup_only_branch_does_not_offer_existing_work() {
    let mut f = Fixture::new("setup-next");
    f.init_setup();
    let reply = f.ask("next", json!({}));
    assert_eq!(reply["refusal"]["code"], "no-run", "{reply}");
    assert_ne!(
        reply["refusal"]["next"], "Call start with no request.",
        "{reply}"
    );
}

#[test]
fn an_added_config_key_init_does_not_write_is_not_setup() {
    let mut f = Fixture::with_test_command("setup-review-key");
    f.write(
        ".adlc/config.json",
        "{\"signing\":{\"mode\":\"unsigned\"},\"test\":{\"command\":\"git --version\"},\"review\":{\"reviewers\":{\"spec-diff\":{\"files\":5}}}}\n",
    );
    f.commit("Change review settings");
    f.assert_existing_work();
}

#[test]
fn a_changed_config_value_is_not_setup() {
    let mut f = Fixture::with_test_command("setup-changed-value");
    f.write(
        ".adlc/config.json",
        "{\"signing\":{\"mode\":\"unsigned\",\"emailDomain\":\"example.test\"},\"test\":{\"command\":\"git --version\"}}\n",
    );
    f.commit("Change signing");
    f.assert_existing_work();
}

#[cfg(unix)]
#[test]
fn an_executable_config_with_a_new_test_key_is_not_setup() {
    use std::os::unix::fs::PermissionsExt;

    let mut f = Fixture::new("setup-executable-config");
    f.write(".adlc/config.json", CONFIG_WITH_TEST);
    std::fs::set_permissions(
        f.repo.join(".adlc/config.json"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    git(&f.repo, &["add", "--chmod=+x", "--", ".adlc/config.json"]);
    git(
        &f.repo,
        &[
            "commit",
            "-m",
            "Add a test command and make the config executable",
        ],
    );
    f.assert_existing_work();
}

#[cfg(unix)]
#[test]
fn a_symlinked_config_is_not_setup() {
    let mut f = Fixture::new("setup-symlink");
    f.write(
        ".adlc/real.json",
        "{\"signing\":{\"mode\":\"unsigned\"},\"test\":{\"command\":\"true\"}}\n",
    );
    std::fs::remove_file(f.repo.join(".adlc/config.json")).unwrap();
    std::os::unix::fs::symlink("real.json", f.repo.join(".adlc/config.json")).unwrap();
    f.commit("Link the config");
    let reply = f.ask("start", json!({}));
    assert_ne!(reply["refusal"]["message"], SETUP_ONLY, "{reply}");
}

#[cfg(unix)]
#[test]
fn a_config_symlink_to_an_unchanged_file_is_not_setup() {
    let mut f = Fixture::new("setup-config-symlink-only");
    // Git stores the link destination as its blob. Make it valid setup JSON too,
    // so the check cannot reject the change just because the blob is not JSON.
    f.write(&format!(".adlc/{CONFIG_WITH_TEST}"), CONFIG_WITH_TEST);
    f.base = f.commit("Add the config link destination to the base");
    git(
        &f.repo,
        &["update-ref", "refs/remotes/origin/main", &f.base],
    );
    std::fs::remove_file(f.repo.join(".adlc/config.json")).unwrap();
    std::os::unix::fs::symlink(CONFIG_WITH_TEST, f.repo.join(".adlc/config.json")).unwrap();
    f.commit("Replace the config with a link");
    f.assert_existing_work();
}

#[test]
fn another_ignore_line_is_not_setup() {
    let mut f = Fixture::with_test_command("setup-other-line");
    f.write(
        ".gitignore",
        &format!("{BASE_IGNORE}!/.adlc/changes/\n!/.adlc/changes/**\nsrc/\n"),
    );
    f.commit("Ignore sources");
    f.assert_existing_work();
}

#[test]
fn a_mixed_commit_stays_existing_work() {
    let mut f = Fixture::with_test_command("setup-mixed");
    f.write(
        ".gitignore",
        &format!("{BASE_IGNORE}!/.adlc/changes/\n!/.adlc/changes/**\n"),
    );
    f.write("src/lib.rs", "pub fn answer() -> u32 { 42 }\n");
    f.commit("Set up and change code");
    let state = f.assert_existing_work();
    assert_eq!(state["existingWork"]["commitCount"], 1, "{state}");
}

#[test]
fn setup_then_code_commits_stay_existing_work() {
    let mut f = Fixture::new("setup-then-code");
    let setup = f.init_setup();
    f.write("README.md", "Synthetic existing change\n");
    f.commit("Change the readme");
    let state = f.assert_existing_work();
    let work = &state["existingWork"];
    assert_eq!(work["commitCount"], 2, "{state}");
    assert_eq!(work["commits"][0]["sha"], setup, "{state}");
}
