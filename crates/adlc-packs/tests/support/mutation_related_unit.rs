use crate::{
    manifest,
    mutation::{
        builtin,
        related::{Baselines, prepare, verified_kill},
    },
};
use adlc_mutator::Input;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};

#[test]
fn resume_runs_an_unrecorded_related_baseline_when_time_allows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root, "related-baseline-resume").unwrap();
    let top = &scratch.path;
    let runner = top.join("vitest");
    fs::write(&runner, "#!/bin/sh\nprintf 'Tests  1 passed (1)\\n'\n").unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let mutants = builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "src.ts".into(),
            bytes: b"export const answer = 42;\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    let mut records = serde_json::Map::new();
    let key = "this-key";
    let prepare = |records: &mut serde_json::Map<String, Value>, budget| {
        prepare(
            top,
            manifest::builtin().unwrap(),
            "./vitest run",
            &mutants,
            Instant::now() + budget,
            Baselines { key, records },
            || Ok(()),
        )
        .unwrap()
    };
    assert!(prepare(&mut records, Duration::ZERO).is_empty());
    assert!(records.is_empty());
    let command = "./vitest related src.ts --run --bail=1";
    assert_eq!(
        prepare(&mut records, Duration::from_secs(15))
            .get("src.ts")
            .map(String::as_str),
        Some(command)
    );
    let saved = json!({"key":key,"relatedBaselines":records});
    assert!(verified_kill(
        &saved,
        &json!({"outcome":"killed","tests":"related","command":command})
    ));
}

#[test]
fn resumed_related_baseline_must_belong_to_this_key_and_command() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-baseline").unwrap();
    let top = &scratch.path;
    // A baseline that ran would pass and enable the related command.
    let runner = top.join("vitest");
    fs::write(&runner, "#!/bin/sh\nprintf 'Tests  1 passed (1)\\n'\n").unwrap();
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    let mutants = builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "src.ts".into(),
            bytes: b"export const answer = 42;\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(!mutants.is_empty());
    let packs = manifest::builtin().unwrap();
    let command = "./vitest related src.ts --run --bail=1";
    let key = "this-key";
    let prepare = |results: &mut serde_json::Map<String, Value>| {
        prepare(
            top,
            packs,
            "./vitest run",
            &mutants,
            Instant::now() + Duration::from_secs(15),
            Baselines {
                key,
                records: results,
            },
            || Ok(()),
        )
        .unwrap()
    };
    let valid = json!({"baselineMs":10,"passed":true,"key":key,"command":command});
    assert_eq!(
        prepare(&mut [(command.into(), valid.clone())].into_iter().collect())["src.ts"],
        command
    );
    let mut wrong_key = valid.clone();
    wrong_key["key"] = json!("old-key");
    let mut wrong_command = valid.clone();
    wrong_command["command"] = json!("another command");
    let mut malformed = valid;
    malformed["baselineMs"] = Value::Null;
    let kill = json!({"outcome":"killed","tests":"related","command":command});
    assert!(!verified_kill(
        &json!({"key":key,"relatedBaselines":{}}),
        &kill
    ));
    for record in [wrong_key, wrong_command, malformed] {
        let mut results: serde_json::Map<_, _> = [(command.into(), record)].into_iter().collect();
        assert!(prepare(&mut results).is_empty(), "{results:?}");
        let saved = json!({"key":key,"relatedBaselines":results});
        assert!(!verified_kill(&saved, &kill));
    }
}
