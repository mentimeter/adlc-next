//! Isolated processes for the run-document ignore regression tests only.
#![allow(dead_code)]
use crate::support::BIN;
use adlc_conformance::core::Serve;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// A repository folder. When this value made the folder, the folder is removed
/// when the value drops.
pub struct Repo(
    pub PathBuf,
    // Held only so the folder is removed on drop.
    #[allow(dead_code)] Option<adlc_conformance::fixture::Scratch>,
);

impl Repo {
    pub fn new(label: &str) -> Self {
        let scratch = adlc_conformance::target_scratch!(label);
        let repo = Self(scratch.path.clone(), Some(scratch));
        for args in [
            &["init", "--quiet", "--initial-branch=master"][..],
            &["config", "user.name", "Fixture"],
            &["config", "user.email", "fixture@example.test"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.autocrlf", "false"],
        ] {
            repo.git(args);
        }
        std::fs::create_dir(repo.0.join(".adlc")).unwrap();
        std::fs::write(
            repo.0.join(".adlc/config.json"),
            r#"{"signing":{"mode":"unsigned"},"testFirst":{"mode":"on"}}"#,
        )
        .unwrap();
        std::fs::write(repo.0.join(".gitignore"), ".adlc/*\n").unwrap();
        repo.git(&["add", ".gitignore"]);
        repo.git(&["add", "-f", ".adlc/config.json"]);
        repo.git(&["commit", "--no-gpg-sign", "-m", "base"]);
        repo
    }

    /// A folder that something else made and removes.
    #[allow(dead_code)]
    pub fn existing(path: PathBuf) -> Self {
        Self(path, None)
    }

    /// An empty folder outside every checkout, with no repository in it.
    #[allow(dead_code)]
    pub fn outside(label: &str) -> Self {
        let scratch = adlc_conformance::fixture::outside_git_scratch(label);
        Self(scratch.path.clone(), Some(scratch))
    }

    pub fn command(&self, program: &str) -> Command {
        let mut command = adlc_conformance::core::isolated_command(program);
        command
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("USERPROFILE", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("home-config"))
            .env("GIT_CONFIG_GLOBAL", self.0.join("absent-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE");
        command
    }

    pub fn git(&self, args: &[&str]) -> String {
        let output = self.command("git").args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    pub fn init(&self) {
        let output = self.command(BIN).arg("init").output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    pub fn serve(&self, table: &str) -> Serve {
        Serve::start_with_env(
            Path::new(BIN),
            &self.0,
            &[
                ("ADLC_NEXT_STEP_TABLE", table),
                ("HOME", self.0.to_str().unwrap()),
                (
                    "XDG_CONFIG_HOME",
                    self.0.join("home-config").to_str().unwrap(),
                ),
                (
                    "GIT_CONFIG_GLOBAL",
                    self.0.join("absent-global").to_str().unwrap(),
                ),
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_COUNT", "0"),
            ],
        )
        .unwrap()
    }
}

pub fn ask(serve: &mut Serve, op: &str) -> Value {
    serve
        .ask(
            &serde_json::json!({
                "id": op,
                "session": "ignore-regression",
                "op": op,
                "request": "Keep line breaks"
            })
            .to_string(),
            Duration::from_secs(30),
        )
        .unwrap()
}
