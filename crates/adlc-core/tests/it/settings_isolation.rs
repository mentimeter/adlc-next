//! An engine reads only the personal settings file that its caller gives it. A test's engine
//! gets none unless the test chooses one, so the settings of the person who runs the tests
//! never change a result.
use crate::support;

use adlc_conformance::fixture::Scratch;
use adlc_core::engine::Engine;
use serde_json::json;
use std::path::{Path, PathBuf};

/// A setting with a value of the wrong type. Every version of the core refuses it.
const INVALID: &str = r#"{"pullRequest":{"hold":"not-a-boolean"}}"#;
/// A valid non-default setting. An isolated test must still see the default, not this value.
const NON_DEFAULT: &str = r#"{"pullRequest":{"hold":true}}"#;

/// A test that reads settings through an in-process engine, but does not test settings.
const ENGINE_TEST: &str =
    "owner_wait_vectors::planner_questions_wait_for_the_owner_without_a_dispatch";
/// A test that reads settings directly outside an engine.
const DIRECT_TEST: &str = "settings_isolation::direct_settings_load_uses_defaults";

const HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// Where `ADLC_NEXT_SETTINGS` points for the child test process.
enum Named {
    Unset,
    Invalid,
    NonDefault,
}

#[test]
fn direct_settings_load_uses_defaults() {
    let settings = adlc_core::settings::Settings::load().unwrap();
    assert!(!settings.pull_request_hold);
    assert_eq!(
        settings.worktree_mode,
        adlc_core::settings::WorktreeMode::Reuse
    );
}

#[test]
fn personal_settings_of_the_test_process_do_not_reach_an_engine_test() {
    // A row: the target test, the person's home settings file, and what `ADLC_NEXT_SETTINGS` names.
    let rows: [(&str, &str, Option<&str>, Named); 8] = [
        ("engine: no personal file", ENGINE_TEST, None, Named::Unset),
        (
            "engine: an invalid home file",
            ENGINE_TEST,
            Some(INVALID),
            Named::Unset,
        ),
        (
            "engine: an invalid named file",
            ENGINE_TEST,
            None,
            Named::Invalid,
        ),
        (
            "engine: both invalid",
            ENGINE_TEST,
            Some(INVALID),
            Named::Invalid,
        ),
        (
            "direct: an invalid home file",
            DIRECT_TEST,
            Some(INVALID),
            Named::Unset,
        ),
        (
            "direct: a non-default home file",
            DIRECT_TEST,
            Some(NON_DEFAULT),
            Named::Unset,
        ),
        (
            "direct: an invalid named file",
            DIRECT_TEST,
            None,
            Named::Invalid,
        ),
        (
            "direct: a non-default named file",
            DIRECT_TEST,
            Some(NON_DEFAULT),
            Named::NonDefault,
        ),
    ];
    for (name, target, home_file, named) in rows {
        let home = Scratch::temp("settings-isolation-home");
        let settings = home.join(".config/adlc/settings.json");
        if let Some(text) = home_file {
            std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
            std::fs::write(&settings, text).unwrap();
        }
        let other = home.join("other-settings.json");
        let other_text = match named {
            Named::NonDefault => NON_DEFAULT,
            Named::Unset | Named::Invalid => INVALID,
        };
        std::fs::write(&other, other_text).unwrap();
        // The child is this test binary, running one isolated test. Its process environment
        // has the synthetic home; the toolchain is not needed, and fixture Git is isolated.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([target, "--exact", "--test-threads=1"])
            .env(HOME, &home.path)
            .env_remove("ADLC_NEXT_SETTINGS");
        if !matches!(named, Named::Unset) {
            child.env("ADLC_NEXT_SETTINGS", &other);
        }
        let output = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{name}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&settings).ok().as_deref(),
            home_file,
            "{name}: the home file changed"
        );
        assert_eq!(
            std::fs::read_to_string(&other).unwrap(),
            other_text,
            "{name}"
        );
    }
}

/// The planner brief of the first packet of a new run.
fn planner_brief(repo: &Path, settings: Option<PathBuf>) -> String {
    let engine =
        Engine::new(repo.to_path_buf(), adlc_core::planning::table()).with_settings(settings);
    let started = support::handle(
        &engine,
        &json!({"op":"start","session":"isolation","request":"Synthetic change"}),
    );
    assert_eq!(started["dispatch"]["role"], "planner", "{started}");
    started["dispatch"].to_string()
}

#[test]
fn an_engine_reads_the_settings_file_that_its_caller_chooses() {
    const EVERY_CHOICE: &str = "Ask about each choice the spec makes.";
    // A row: the file that the caller gives the engine, and whether the brief asks about
    // every choice. A file that does not exist leaves every setting at its default.
    let rows: [(&str, Option<&str>, bool); 3] = [
        ("no file", None, false),
        ("a missing file", Some("missing"), false),
        (
            "a chosen file",
            Some(r#"{"questions":{"level":"every-choice"}}"#),
            true,
        ),
    ];
    for (name, file, every) in rows {
        let repo = support::scratch_repo("settings-chosen");
        let folder = Scratch::under(repo.parent().unwrap(), "settings-chosen-file");
        let path: Option<PathBuf> = file.map(|text| {
            let path = folder.join("settings.json");
            if text != "missing" {
                std::fs::write(&path, text).unwrap();
            }
            path
        });
        let brief = planner_brief(&repo, path);
        assert_eq!(brief.contains(EVERY_CHOICE), every, "{name}: {brief}");
    }
}
