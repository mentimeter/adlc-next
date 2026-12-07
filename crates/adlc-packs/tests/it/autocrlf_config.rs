use crate::evidence_repo;
use crate::support;

use adlc_packs::changes;
use std::{path::Path, process::Command};

fn edited_checkout(top: &Path) -> String {
    support::git(top, &["config", "core.autocrlf", "false"]);
    let original = (1..=12).map(|n| format!("line {n}\n")).collect::<String>();
    std::fs::write(top.join("value.txt"), &original).unwrap();
    support::commit(top);
    let base = support::git(top, &["rev-parse", "HEAD"]);
    let edited = original
        .replace("line 2\n", "edited 2\n")
        .replace("line 9\n", "edited 9\n")
        .replace('\n', "\r\n");
    std::fs::write(top.join("value.txt"), edited).unwrap();
    base
}

fn assert_edited_lines(top: &Path, base: &str) {
    assert_eq!(
        changes::changed_lines(top, base, "value.txt")
            .unwrap()
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        [2, 9]
    );
}

#[test]
fn autocrlf_boolean_spellings_mark_only_edited_lines() {
    let top = support::scratch("autocrlf-booleans");
    let base = edited_checkout(&top);
    for value in ["yes", "on", "1", "TRUE", "YeS", "ON"] {
        support::git(&top, &["config", "core.autocrlf", value]);
        assert_edited_lines(&top, &base);
    }
}

#[test]
fn global_autocrlf_marks_only_edited_lines_without_running_programs() {
    const NAME: &str = "global_autocrlf_marks_only_edited_lines_without_running_programs";
    if std::env::var("ADLC_AUTOCRLF_SCENARIO").as_deref() != Ok(NAME) {
        let root = support::scratch("autocrlf-global");
        let config = root.join(".git/global-config");
        std::fs::write(&config, "").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                format!("autocrlf_config::{NAME}").as_str(),
                "--nocapture",
            ])
            .env("ADLC_AUTOCRLF_SCENARIO", NAME)
            .env("GIT_CONFIG_GLOBAL", config)
            .env(adlc_conformance::test_env::GIT_CONFIG_FROM_PARENT, "1")
            .output()
            .unwrap();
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
    }
    let top = support::scratch("autocrlf-global-child");
    let base = edited_checkout(&top);
    support::git(&top, &["config", "--unset", "core.autocrlf"]);
    let attributes = top.join(".git/global-attributes");
    std::fs::write(&attributes, "value.txt filter=tripwire diff=tripwire\n").unwrap();
    let hooks = top.join(".git/tripwire-hooks");
    std::fs::create_dir(&hooks).unwrap();
    for hook in ["post-checkout", "post-index-change"] {
        let path = hooks.join(hook);
        evidence_repo::write_executable(&path, "#!/bin/sh\necho ran > .git/program-ran\n", 0o755);
    }
    for (key, value) in [
        ("core.autocrlf", "true"),
        ("core.attributesFile", attributes.to_str().unwrap()),
        ("core.hooksPath", hooks.to_str().unwrap()),
        ("filter.tripwire.clean", "echo ran > .git/program-ran; cat"),
        ("filter.tripwire.required", "true"),
        ("diff.tripwire.textconv", "echo ran > .git/program-ran; cat"),
        ("diff.external", "echo ran > .git/program-ran"),
        ("core.fsmonitor", "echo ran > .git/program-ran"),
    ] {
        support::git(&top, &["config", "--global", key, value]);
    }
    let lines = changes::changed_lines(&top, &base, "value.txt");
    assert!(!top.join(".git/program-ran").exists());
    assert_eq!(
        lines.unwrap().unwrap().into_iter().collect::<Vec<_>>(),
        [2, 9]
    );
}
