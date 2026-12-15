use crate::support;

use adlc_packs::changes;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const NAME: &str = "base_attribute_reads_do_not_run_config_defined_hooks";

/// Plant a config-defined `post-index-change` hook that creates `marker`.
fn plant(top: &Path, file: Option<&Path>, name: &str, marker: &Path) {
    let command = format!(": > '{}'", marker.display());
    for (key, value) in [
        ("command", command.as_str()),
        ("event", "post-index-change"),
    ] {
        let key = format!("hook.{name}.{key}");
        let mut args = vec!["config"];
        if let Some(file) = file {
            args.extend(["--file", file.to_str().unwrap()]);
        }
        args.extend([key.as_str(), value]);
        support::git(top, &args);
    }
}

/// Write a temporary index with plain git, as the base-attribute read does.
/// Each planted hook must run here, or this test proves nothing. Returns false
/// when git ran none of them: that git has no config-defined hooks.
fn hooks_run(top: &Path, base: &str, markers: &[&PathBuf]) -> bool {
    let index = top.join(".git/probe-index");
    let out = adlc_conformance::test_env::git()
        .current_dir(top)
        .env("GIT_INDEX_FILE", &index)
        .args(["read-tree", base])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::remove_file(index).unwrap();
    if markers.iter().all(|marker| !marker.exists()) {
        return false;
    }
    let version = support::git(top, &["--version"]);
    for marker in markers {
        assert!(
            marker.exists(),
            "{version} did not run the config-defined hook that should create {}. \
             This test needs a git that runs `hook.<name>.command` hooks; install a newer git.",
            marker.display()
        );
        std::fs::remove_file(marker).unwrap();
    }
    true
}

#[test]
fn base_attribute_reads_do_not_run_config_defined_hooks() {
    // The global config file must apply to every git in the scenario, so run
    // it in a child process with its own environment.
    let Some(global) = std::env::var_os("ADLC_CONFIG_HOOK_GLOBAL") else {
        let root = support::scratch("config-hooks-parent");
        let global = root.join("global-config");
        std::fs::write(&global, "").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("config_hooks::{NAME}").as_str(),
                "--nocapture",
            ])
            .env("ADLC_CONFIG_HOOK_GLOBAL", &global)
            .env("GIT_CONFIG_GLOBAL", &global)
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .output()
            .unwrap();
        adlc_conformance::test_env::relay_skips(&output.stderr);
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
            "the child ran no test"
        );
        return;
    };
    let global = PathBuf::from(global);
    let top = support::scratch("config-hooks");
    support::git(&top, &["config", "core.autocrlf", "false"]);
    // A base .gitattributes makes the readers build a temporary base index.
    std::fs::write(top.join(".gitattributes"), "*.txt text\n").unwrap();
    std::fs::write(top.join("value.txt"), "one\ntwo\nthree\n").unwrap();
    support::commit(&top);
    let base = support::git(&top, &["rev-parse", "HEAD"]);
    std::fs::write(top.join("value.txt"), "one\nedited\nthree\n").unwrap();

    let local = top.join(".git/local-hook-ran");
    let global_marker = top.join(".git/global-hook-ran");
    plant(&top, None, "local-tripwire", &local);
    plant(&top, Some(&global), "global-tripwire", &global_marker);
    if !hooks_run(&top, &base, &[&local, &global_marker]) {
        adlc_conformance::test_env::skip_for_missing_git_feature(
            NAME,
            "run `hook.<name>.command` hooks",
        );
        return;
    }

    assert_eq!(changes::changed_files(&top, &base).unwrap(), ["value.txt"]);
    assert_eq!(
        changes::changed_lines(&top, &base, "value.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2]
    );
    let diff = adlc_signals::read_diff(&top, Some(&base)).unwrap();
    assert_eq!(
        diff.files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["value.txt"]
    );
    for marker in [&local, &global_marker] {
        assert!(!marker.exists(), "{} exists: a hook ran", marker.display());
    }
}
