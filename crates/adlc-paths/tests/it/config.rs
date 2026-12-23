//! `.adlc/config.json`: the harness-owned patterns.

use adlc_conformance::fixture::Scratch;
use adlc_paths::config::{
    HARNESS_OWNED_KEY, harness_owned, harness_owned_folders, load_harness_owned,
};
use std::fs;
use std::path::{Path, PathBuf};

const FILE: &str = ".adlc/config.json";

/// A fresh, uniquely named folder for one test, under the build's temporary folder.
/// It never reuses an existing path. On Unix, dropping it removes it on a best-effort
/// basis, also when the test fails, after checks that the folder was not replaced; those
/// checks are path-based, so a race is still possible. On other platforms, and with
/// `ADLC_KEEP_SCRATCH=1`, the folder is kept.
fn scratch(name: &str) -> Scratch {
    adlc_conformance::target_scratch!(name)
}

/// A synthetic folder with one file, at the exact base the old `scratch` helper used.
/// `Scratch` makes the folder with a unique name and removes it on drop, and the file is
/// made with `create_new`, so the test refuses a collision.
fn sentinel() -> (Scratch, String, PathBuf) {
    // The sentinel under this base is a Scratch and is removed on drop.
    // scratch: allow, this test needs the fixed base the old helper used.
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join("adlc-paths-config");
    let folder = Scratch::new(&base, "sentinel").unwrap();
    let name = folder
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("a UTF-8 folder name")
        .to_owned();
    let file = folder.path.join("sentinel.txt");
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .expect("refusing a sentinel file that already exists");
    (folder, name, file)
}

fn write_config(root: &Path, text: &str) {
    fs::create_dir_all(root.join(".adlc")).unwrap();
    fs::write(root.join(".adlc").join("config.json"), text).unwrap();
}

#[test]
fn the_scratch_helper_leaves_a_folder_it_did_not_make_alone() {
    let (_sentinel, name, file) = sentinel();
    let _folder = scratch(&name);
    assert!(
        file.exists(),
        "the helper deleted a folder at the fixed path it did not make"
    );
}

#[test]
fn the_key_is_harness_owned() {
    assert_eq!(HARNESS_OWNED_KEY, "harnessOwned");
}

#[test]
fn a_missing_file_or_key_is_an_empty_list() {
    assert_eq!(harness_owned(None).unwrap(), Vec::<String>::new());
    assert_eq!(harness_owned(Some("{}")).unwrap(), Vec::<String>::new());
    assert_eq!(
        harness_owned(Some(r#"{"other": 1}"#)).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        harness_owned(Some(r#"{"harnessOwned": []}"#)).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_good_list_is_returned_in_order() {
    let text = r#"{"other": true, "harnessOwned": [".harness/scratch/**", "tmp/*.json"]}"#;
    assert_eq!(
        harness_owned(Some(text)).unwrap(),
        [".harness/scratch/**", "tmp/*.json"]
    );
}

#[test]
fn every_bad_value_names_the_file_and_the_fix() {
    let bad = [
        ("not json", "not json {"),
        ("empty text", ""),
        ("array at the top", "[]"),
        ("string value", r#"{"harnessOwned": ".harness/**"}"#),
        ("null value", r#"{"harnessOwned": null}"#),
        ("object value", r#"{"harnessOwned": {}}"#),
        ("number in list", r#"{"harnessOwned": [1]}"#),
        ("empty pattern", r#"{"harnessOwned": [""]}"#),
        ("absolute pattern", r#"{"harnessOwned": ["/tmp/**"]}"#),
        ("dot slash pattern", r#"{"harnessOwned": ["./a/**"]}"#),
        ("dot dot segment", r#"{"harnessOwned": ["a/../b/**"]}"#),
        ("leading dot dot", r#"{"harnessOwned": ["../a"]}"#),
        ("only dot dot", r#"{"harnessOwned": [".."]}"#),
        ("one bad among good", r#"{"harnessOwned": ["a/**", ""]}"#),
    ];
    for (what, text) in bad {
        let error = harness_owned(Some(text)).expect_err(what);
        assert!(error.message.contains(FILE), "{what}: {error}");
        assert!(error.to_string().contains(FILE), "{what}: {error}");
    }
}

#[test]
fn a_dotted_name_is_not_a_dot_dot_segment() {
    assert_eq!(
        harness_owned(Some(
            r#"{"harnessOwned": ["a..b/**", "..hidden", ".hidden/**"]}"#
        ))
        .unwrap(),
        ["a..b/**", "..hidden", ".hidden/**"]
    );
}

#[test]
fn load_reads_the_file_under_the_root() {
    let root = scratch("load-good");
    write_config(&root.path, r#"{"harnessOwned": [".harness/**"]}"#);
    assert_eq!(load_harness_owned(&root.path).unwrap(), [".harness/**"]);
}

#[test]
fn load_of_a_missing_file_is_an_empty_list() {
    let root = scratch("load-missing");
    assert_eq!(
        load_harness_owned(&root.path).unwrap(),
        Vec::<String>::new()
    );
    fs::create_dir_all(root.path.join(".adlc")).unwrap();
    assert_eq!(
        load_harness_owned(&root.path).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn load_of_a_bad_file_names_the_file() {
    let root = scratch("load-bad");
    write_config(&root.path, "{ nope");
    let error = load_harness_owned(&root.path).unwrap_err();
    assert!(error.message.contains(FILE), "{error}");

    let root = scratch("load-bad-value");
    write_config(&root.path, r#"{"harnessOwned": [""]}"#);
    let error = load_harness_owned(&root.path).unwrap_err();
    assert!(error.message.contains(FILE), "{error}");
}

#[test]
fn load_of_an_unreadable_file_names_the_file() {
    // A folder where the file should be cannot be read as text.
    let root = scratch("load-unreadable");
    fs::create_dir_all(root.path.join(".adlc").join("config.json")).unwrap();
    let error = load_harness_owned(&root.path).unwrap_err();
    assert!(error.message.contains(FILE), "{error}");
}

/// With `ADLC_KEEP_SCRATCH=1` the folders stay on purpose, so the drop tests do not apply.
#[cfg(unix)]
fn keeping_scratch() -> bool {
    std::env::var_os("ADLC_KEEP_SCRATCH").as_deref() == Some(std::ffi::OsStr::new("1"))
}

#[cfg(unix)]
#[test]
fn the_scratch_helper_folder_is_new_and_removed_when_the_test_ends() {
    if keeping_scratch() {
        return;
    }
    let first = scratch("drop-success");
    let second = scratch("drop-success");
    assert_ne!(first.path, second.path);
    assert!(first.path.is_dir() && second.path.is_dir());
    let (first_path, second_path) = (first.path.clone(), second.path.clone());
    drop(first);
    assert!(!first_path.exists());
    assert!(second_path.exists());
    drop(second);
    assert!(!second_path.exists());
}

#[cfg(unix)]
#[test]
fn the_scratch_helper_folder_is_removed_when_the_test_fails() {
    if keeping_scratch() {
        return;
    }
    let held = std::sync::Mutex::new(None);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let folder = scratch("drop-failure");
        *held.lock().unwrap() = Some(folder.path.clone());
        panic!("a failing test");
    }));
    assert!(outcome.is_err());
    let path = held.lock().unwrap().take().unwrap();
    assert!(!path.exists());
}

#[test]
fn feedback_rounds_default_to_ten_and_take_one_to_twenty() {
    use adlc_paths::config::{FEEDBACK_ROUNDS_DEFAULT, pull_request_feedback_rounds};
    use serde_json::json;
    assert_eq!(FEEDBACK_ROUNDS_DEFAULT, 10);
    assert_eq!(pull_request_feedback_rounds(&json!({})), Ok(10));
    assert_eq!(
        pull_request_feedback_rounds(&serde_json::Value::Null),
        Ok(10)
    );
    for rounds in [1, 3, 20] {
        let config = json!({"pullRequest":{"feedbackRounds":rounds,"skipTokens":["[hold]"]}});
        assert_eq!(pull_request_feedback_rounds(&config), Ok(rounds as u8));
    }
    for bad in [json!(0), json!(21), json!("5"), json!(2.5), json!(null)] {
        let error = pull_request_feedback_rounds(&json!({"pullRequest":{"feedbackRounds":bad}}))
            .unwrap_err();
        assert!(
            error.message.contains("pullRequest.feedbackRounds"),
            "{}",
            error.message
        );
    }
    // The skip tokens reader accepts the key, and still refuses others.
    let both = json!({"pullRequest":{"feedbackRounds":2,"skipTokens":["[hold]"]}});
    assert_eq!(
        adlc_paths::config::pull_request_skip_tokens(&both).unwrap(),
        ["[hold]"]
    );
    let unknown = json!({"pullRequest":{"rounds":2}});
    assert!(pull_request_feedback_rounds(&unknown).is_err());
}

#[test]
fn round_limits_default_to_two_per_cause_and_eight_per_run() {
    use adlc_paths::config::{RoundLimits, round_limits};
    use serde_json::json;
    let limits = |per_cause, per_run| {
        Ok(RoundLimits {
            per_cause,
            per_run,
            max_cost_usd: None,
        })
    };
    for (name, config, expected) in [
        ("absent", json!({}), limits(2, 8)),
        ("empty", json!({"rounds":{}}), limits(2, 8)),
        (
            "both",
            json!({"rounds":{"perCause":1,"perRun":50}}),
            limits(1, 50),
        ),
        ("one", json!({"rounds":{"perRun":3}}), limits(2, 3)),
        (
            "cost",
            json!({"rounds":{"maxCostUsd":12.5}}),
            Ok(RoundLimits {
                max_cost_usd: Some(12.5),
                ..RoundLimits::default()
            }),
        ),
    ] {
        assert_eq!(round_limits(&config), expected, "{name}");
    }
    for (bad, key) in [
        (json!({"rounds":{"perCause":0}}), "rounds.perCause"),
        (json!({"rounds":{"perRun":51}}), "rounds.perRun"),
        (json!({"rounds":{"perRun":"8"}}), "rounds.perRun"),
        (json!({"rounds":{"perStep":2}}), "rounds.perStep"),
        (json!({"rounds":3}), "rounds"),
        (json!({"rounds":{"maxCostUsd":0}}), "rounds.maxCostUsd"),
        (json!({"rounds":{"maxCostUsd":"5"}}), "rounds.maxCostUsd"),
    ] {
        let error = round_limits(&bad).unwrap_err();
        assert!(error.message.contains(key), "{}", error.message);
    }
}

#[test]
fn early_draft_takes_a_boolean_and_defaults_to_true() {
    use adlc_paths::config::{pull_request_early_draft, pull_request_skip_tokens};
    use serde_json::json;
    for (name, config, expected) in [
        ("absent", json!({}), Ok(true)),
        ("no key", json!({"pullRequest":{}}), Ok(true)),
        ("true", json!({"pullRequest":{"earlyDraft":true}}), Ok(true)),
        (
            "false",
            json!({"pullRequest":{"earlyDraft":false,"skipTokens":["[hold]"]}}),
            Ok(false),
        ),
        (
            "text",
            json!({"pullRequest":{"earlyDraft":"false"}}),
            Err(()),
        ),
        ("number", json!({"pullRequest":{"earlyDraft":0}}), Err(())),
        ("null", json!({"pullRequest":{"earlyDraft":null}}), Err(())),
    ] {
        let found = pull_request_early_draft(&config);
        match expected {
            Ok(value) => assert_eq!(found, Ok(value), "{name}"),
            Err(()) => assert!(
                found
                    .unwrap_err()
                    .message
                    .contains("pullRequest.earlyDraft"),
                "{name}"
            ),
        }
        // The skip tokens reader checks the same key.
        assert_eq!(
            pull_request_skip_tokens(&config).is_ok(),
            expected.is_ok(),
            "{name}"
        );
    }
    let unknown = pull_request_skip_tokens(&json!({"pullRequest":{"early":true}})).unwrap_err();
    assert!(
        unknown.message.contains("earlyDraft"),
        "{}",
        unknown.message
    );
}

#[test]
fn title_pattern_title_rule_and_commit_pattern_take_one_line_of_at_most_200_characters() {
    use adlc_paths::config::{
        commit_subject_pattern, pull_request_title_pattern, pull_request_title_rule,
    };
    use serde_json::{Value, json};
    type Reader = fn(&Value) -> Result<Option<String>, adlc_paths::config::ConfigError>;
    let readers: [(&str, &str, Reader); 3] = [
        ("pullRequest", "titlePattern", pull_request_title_pattern),
        ("pullRequest", "titleRule", pull_request_title_rule),
        ("commit", "subjectPattern", commit_subject_pattern),
    ];
    let longest = "a".repeat(200);
    for (section, key, read) in readers {
        for (name, value, expected) in [
            ("absent", None, Ok(None)),
            (
                "pattern",
                Some(json!("^(feat|fix): ")),
                Ok(Some("^(feat|fix): ")),
            ),
            ("longest", Some(json!(longest)), Ok(Some(longest.as_str()))),
            ("too long", Some(json!("a".repeat(201))), Err(())),
            ("blank", Some(json!("  ")), Err(())),
            ("two lines", Some(json!("a\nb")), Err(())),
            ("not text", Some(json!(["a"])), Err(())),
        ] {
            let mut config = json!({"pullRequest":{"skipTokens":["[hold]"]}});
            if let Some(value) = value {
                config[section][key] = value;
            }
            let found = read(&config);
            match expected {
                Ok(pattern) => assert_eq!(found, Ok(pattern.map(str::to_owned)), "{key} {name}"),
                Err(()) => assert!(
                    found
                        .unwrap_err()
                        .message
                        .contains(&format!("{section}.{key}")),
                    "{key} {name}"
                ),
            }
            // The skip tokens reader accepts the pull request keys in every case.
            assert!(
                adlc_paths::config::pull_request_skip_tokens(&config).is_ok(),
                "{key} {name}"
            );
        }
    }
    let unknown = json!({"commit":{"subjectRule":"x"}});
    assert!(commit_subject_pattern(&unknown).is_err());
    assert!(commit_subject_pattern(&json!({"commit":"x"})).is_err());
}

#[test]
fn pull_request_artifacts_takes_a_level() {
    use adlc_paths::config::{ArtifactsLevel, pull_request_artifacts};
    use serde_json::json;
    for (name, config, expected) in [
        ("absent", json!({}), Ok(None)),
        ("no key", json!({"pullRequest":{}}), Ok(None)),
        (
            "off",
            json!({"pullRequest":{"artifacts":"off"}}),
            Ok(Some(ArtifactsLevel::Off)),
        ),
        (
            "complex",
            json!({"pullRequest":{"artifacts":"complex"}}),
            Ok(Some(ArtifactsLevel::Complex)),
        ),
        (
            "most",
            json!({"pullRequest":{"artifacts":"most"}}),
            Ok(Some(ArtifactsLevel::Most)),
        ),
        (
            "every",
            json!({"pullRequest":{"artifacts":"every"}}),
            Ok(Some(ArtifactsLevel::Every)),
        ),
        (
            "boolean",
            json!({"pullRequest":{"artifacts":true}}),
            Err(()),
        ),
        (
            "other word",
            json!({"pullRequest":{"artifacts":"all"}}),
            Err(()),
        ),
        (
            "upper case",
            json!({"pullRequest":{"artifacts":"Every"}}),
            Err(()),
        ),
        ("null", json!({"pullRequest":{"artifacts":null}}), Err(())),
    ] {
        let found = pull_request_artifacts(&config);
        match expected {
            Ok(value) => assert_eq!(found, Ok(value), "{name}"),
            Err(()) => assert!(
                found.unwrap_err().message.contains("pullRequest.artifacts"),
                "{name}"
            ),
        }
    }
    // The levels are ordered, and each one shows its meter.
    let meters: Vec<_> = ArtifactsLevel::ALL.iter().map(|l| l.meter()).collect();
    assert_eq!(meters, ["○○○", "●○○", "●●○", "●●●"]);
    assert!(ArtifactsLevel::ALL.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn plan_review_diagram_takes_a_level() {
    use adlc_paths::config::{ArtifactsLevel, PlanReview};
    use serde_json::json;
    for (name, config, expected) in [
        ("absent", json!({}), Ok(None)),
        ("no key", json!({"planReview":{"team":true}}), Ok(None)),
        (
            "off",
            json!({"planReview":{"diagram":"off"}}),
            Ok(Some(ArtifactsLevel::Off)),
        ),
        (
            "complex",
            json!({"planReview":{"diagram":"complex"}}),
            Ok(Some(ArtifactsLevel::Complex)),
        ),
        (
            "most",
            json!({"planReview":{"diagram":"most"}}),
            Ok(Some(ArtifactsLevel::Most)),
        ),
        (
            "every",
            json!({"planReview":{"diagram":"every","team":false}}),
            Ok(Some(ArtifactsLevel::Every)),
        ),
        ("boolean", json!({"planReview":{"diagram":true}}), Err(())),
        (
            "other word",
            json!({"planReview":{"diagram":"all"}}),
            Err(()),
        ),
        (
            "upper case",
            json!({"planReview":{"diagram":"Most"}}),
            Err(()),
        ),
        ("null", json!({"planReview":{"diagram":null}}), Err(())),
    ] {
        let found = PlanReview::from_config(&config).map(|review| review.diagram);
        match expected {
            Ok(level) => assert_eq!(found.ok(), Some(level), "{name}"),
            Err(()) => assert!(found.is_err(), "{name}"),
        }
    }
}

#[test]
fn screenshots_comment_takes_one_line_without_a_backtick() {
    use adlc_paths::config::screenshots_comment;
    use serde_json::json;
    let longest = "a".repeat(200);
    for (name, config, expected) in [
        ("absent", json!({}), Ok(None)),
        ("no comment", json!({"screenshots":{}}), Ok(None)),
        (
            "comment",
            json!({"screenshots":{"comment":" [agent screenshots] "}}),
            Ok(Some("[agent screenshots]")),
        ),
        (
            "longest",
            json!({"screenshots":{"comment":longest}}),
            Ok(Some(longest.as_str())),
        ),
        (
            "too long",
            json!({"screenshots":{"comment":"a".repeat(201)}}),
            Err("screenshots.comment"),
        ),
        (
            "blank",
            json!({"screenshots":{"comment":"  "}}),
            Err("screenshots.comment"),
        ),
        (
            "two lines",
            json!({"screenshots":{"comment":"take\nshots"}}),
            Err("screenshots.comment"),
        ),
        (
            "backtick",
            json!({"screenshots":{"comment":"take `shots`"}}),
            Err("screenshots.comment"),
        ),
        (
            "not text",
            json!({"screenshots":{"comment":true}}),
            Err("screenshots.comment"),
        ),
        (
            "not an object",
            json!({"screenshots":"shots"}),
            Err("set screenshots to an object"),
        ),
        (
            "unknown key",
            json!({"screenshots":{"comment":"shots","label":"x"}}),
            Err("unknown key screenshots.label"),
        ),
    ] {
        let found = screenshots_comment(&config);
        match expected {
            Ok(comment) => assert_eq!(found, Ok(comment.map(str::to_owned)), "{name}"),
            Err(wanted) => {
                let message = found.unwrap_err().message;
                assert!(
                    message.starts_with(FILE) && message.contains(wanted),
                    "{name}: {message}"
                );
            }
        }
    }
}

/// A named pipe at the config path is refused at once; a read would wait for a writer.
#[cfg(unix)]
#[test]
fn a_named_pipe_config_is_refused_without_waiting() {
    let root = scratch("named-pipe");
    fs::create_dir_all(root.path.join(".adlc")).unwrap();
    let pipe = root.path.join(FILE);
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("mkfifo is needed for this check");
    assert!(made.success());
    let started = std::time::Instant::now();
    let error = load_harness_owned(&root.path).unwrap_err();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert!(error.message.contains("not a regular file"), "{error:?}");
    let read = adlc_paths::config::read_regular(&pipe).unwrap_err();
    assert_eq!(read.kind(), std::io::ErrorKind::InvalidInput);
}

/// A folder at the config path is refused, and a missing file stays `NotFound`.
#[test]
fn only_a_regular_config_file_is_read() {
    let root = scratch("regular-only");
    fs::create_dir_all(root.path.join(FILE)).unwrap();
    assert!(load_harness_owned(&root.path).is_err());
    let missing = adlc_paths::config::read_regular(&root.path.join("none.json")).unwrap_err();
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn a_harness_owned_folder_starts_with_a_plain_folder_name() {
    for pattern in [
        "**",
        "*",
        "**/*",
        "**/**",
        "*/notes/**",
        "**/notes/**",
        "?rc/**",
        "[s]rc/**",
        "{src,tests}/**",
        "!x/**",
        ".git/**",
        ".git",
        ".GIT/hooks/**",
        ".adlc/**",
        ".Adlc/changes/**",
    ] {
        let text = format!(r#"{{"{HARNESS_OWNED_KEY}": [".harness/scratch/**", "{pattern}"]}}"#);
        let error = harness_owned_folders(Some(&text)).expect_err(pattern);
        assert!(error.message.contains(FILE), "{pattern}: {error}");
        assert!(error.message.contains(pattern), "{pattern}: {error}");
    }
    assert_eq!(
        harness_owned_folders(Some(
            r#"{"harnessOwned": [".harness/scratch/**", "scratch/**", "notes", ".harness/*.md"]}"#
        ))
        .unwrap(),
        [
            ".harness/scratch/**",
            "scratch/**",
            "notes",
            ".harness/*.md"
        ]
    );
    // The generic glob check that packs and lint rules share keeps its rules.
    assert_eq!(
        harness_owned(Some(r#"{"harnessOwned": ["**/*.rs"]}"#)).unwrap(),
        ["**/*.rs"]
    );
}

#[test]
fn load_refuses_a_pattern_that_matches_everything() {
    let root = scratch("load-match-all");
    write_config(&root.path, r#"{"harnessOwned": ["**"]}"#);
    let error = load_harness_owned(&root.path).unwrap_err();
    assert!(error.message.contains("wildcard"), "{error}");
}

#[test]
fn links_allowed_hosts_takes_distinct_host_names() {
    use adlc_paths::config::links_allowed_hosts;
    use serde_json::json;
    let many: Vec<String> = (0..51).map(|i| format!("h{i}.example")).collect();
    // 253 characters, the longest DNS name.
    let longest = format!("{}example", "a.".repeat(123));
    for (name, config, expected) in [
        ("absent", json!({}), Ok(vec![])),
        ("no hosts", json!({"links":{}}), Ok(vec![])),
        (
            "hosts in lower case",
            json!({"links":{"allowedHosts":["Docs.Example.com","figma.com"]}}),
            Ok(vec!["docs.example.com", "figma.com"]),
        ),
        (
            "repeat",
            json!({"links":{"allowedHosts":["figma.com","FIGMA.com"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "too many",
            json!({"links":{"allowedHosts":many}}),
            Err("links.allowedHosts"),
        ),
        (
            "scheme",
            json!({"links":{"allowedHosts":["https://figma.com"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "port",
            json!({"links":{"allowedHosts":["figma.com:443"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "empty label",
            json!({"links":{"allowedHosts":[".figma.com"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "wildcard",
            json!({"links":{"allowedHosts":["*.figma.com"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "path",
            json!({"links":{"allowedHosts":["figma.com/x"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "leading hyphen",
            json!({"links":{"allowedHosts":["-a.example"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "trailing hyphen",
            json!({"links":{"allowedHosts":["a-.example"]}}),
            Err("links.allowedHosts"),
        ),
        (
            "long label",
            json!({"links":{"allowedHosts":[format!("{}.example", "a".repeat(64))]}}),
            Err("links.allowedHosts"),
        ),
        (
            "long name",
            json!({"links":{"allowedHosts":[format!("{}example", "a.".repeat(124))]}}),
            Err("links.allowedHosts"),
        ),
        (
            "longest name",
            json!({"links":{"allowedHosts":[longest.as_str()]}}),
            Ok(vec![longest.as_str()]),
        ),
        (
            "not text",
            json!({"links":{"allowedHosts":[7]}}),
            Err("links.allowedHosts"),
        ),
        (
            "not a list",
            json!({"links":{"allowedHosts":"figma.com"}}),
            Err("links.allowedHosts"),
        ),
        (
            "not an object",
            json!({"links":["figma.com"]}),
            Err("set links to an object"),
        ),
        (
            "unknown key",
            json!({"links":{"allowedHosts":[],"hosts":[]}}),
            Err("unknown key links.hosts"),
        ),
        (
            "beside public hosts",
            json!({"links":{"allowedHosts":["figma.com"],"publicHosts":["github.com"]}}),
            Ok(vec!["figma.com"]),
        ),
    ] {
        let found = links_allowed_hosts(&config);
        match expected {
            Ok(hosts) => assert_eq!(
                found,
                Ok(hosts.iter().map(|h| h.to_string()).collect()),
                "{name}"
            ),
            Err(wanted) => {
                let message = found.unwrap_err().message;
                assert!(
                    message.starts_with(FILE) && message.contains(wanted),
                    "{name}: {message}"
                );
            }
        }
    }
}

#[test]
fn links_public_hosts_is_absent_until_a_repository_opts_in() {
    use adlc_paths::config::links_public_hosts;
    use serde_json::json;
    for (name, config, expected) in [
        ("absent", json!({}), Ok(None)),
        (
            "only allowed hosts",
            json!({"links":{"allowedHosts":["figma.com"]}}),
            Ok(None),
        ),
        (
            "empty list",
            json!({"links":{"publicHosts":[]}}),
            Ok(Some(vec![])),
        ),
        (
            "hosts in lower case",
            json!({"links":{"publicHosts":["GitHub.com","docs.rs"]}}),
            Ok(Some(vec!["github.com", "docs.rs"])),
        ),
        (
            "scheme",
            json!({"links":{"publicHosts":["https://github.com"]}}),
            Err("links.publicHosts"),
        ),
        (
            "unknown key",
            json!({"links":{"publicHosts":[],"hosts":[]}}),
            Err("unknown key links.hosts"),
        ),
    ] {
        let found = links_public_hosts(&config);
        match expected {
            Ok(hosts) => assert_eq!(
                found,
                Ok(hosts.map(|hosts| hosts.iter().map(|h| h.to_string()).collect())),
                "{name}"
            ),
            Err(wanted) => {
                let message = found.unwrap_err().message;
                assert!(
                    message.starts_with(FILE) && message.contains(wanted),
                    "{name}: {message}"
                );
            }
        }
    }
}
