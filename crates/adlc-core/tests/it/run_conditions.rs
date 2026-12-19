//! Run conditions are best effort: a failing sampler or an unwritable `host.jsonl` never
//! changes a reply or a log line (contract §7.2, "Run conditions").

use crate::support;

use adlc_core::host_load::{self, Sample};
use adlc_core::{engine::Engine, git, state, steps};
use serde_json::{Value, json};
use std::fs;

/// The last request line of the run log, without the fields that change with each request.
fn last_line(dir: &std::path::Path) -> Value {
    let log = fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let mut line: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    let fields = line.as_object_mut().unwrap();
    for key in ["ts", "ms", "phases", "commands"] {
        fields.remove(key);
    }
    let reply = fields["reply"].as_object_mut().unwrap();
    reply.retain(|key, _| ["ok", "step", "position", "waitingFor"].contains(&key.as_str()));
    line
}

#[test]
fn a_failing_sampler_or_an_unwritable_file_still_accepts_done_with_the_same_log_line() {
    type Source = fn() -> Option<Sample>;
    let valid: Source = || {
        Some(Sample {
            load1: Some(2.0),
            cpus: Some(4),
            other_checks: Some(0),
            other_active: Some(1),
        })
    };
    let rows: [(&str, Option<Source>, bool); 5] = [
        ("nothing", None, false),
        ("panics", Some(|| panic!("Synthetic sampler panic")), false),
        (
            "garbage",
            Some(|| {
                Some(Sample {
                    load1: Some(f64::NAN),
                    cpus: Some(0),
                    ..Sample::default()
                })
            }),
            false,
        ),
        ("unwritable host.jsonl", Some(valid), true),
        ("valid", Some(valid), false),
    ];
    let mut expected: Option<Value> = None;
    for (name, source, unwritable) in rows {
        host_load::inject(source.map(|source| Box::new(source) as Box<dyn Fn() -> _>));
        let root = support::scratch_repo("run-conditions");
        let engine = Engine::new(root.path.clone(), steps::stubs());
        let started = support::handle(
            &engine,
            &json!({"session":"fixture","op":"start","request":"Synthetic request"}),
        );
        assert_eq!(started["ok"], true, "{name}: {started}");
        let run = started["run"].as_str().unwrap();
        let dir = state::run_dir(&git::discover(&root).unwrap().common_dir, run);
        if unwritable {
            let _ = fs::remove_file(dir.join(host_load::FILE));
            fs::create_dir(dir.join(host_load::FILE)).unwrap();
        }
        let folder = started["folder"].as_str().unwrap();
        let note = root.join(format!(".adlc/changes/{folder}/stub-one.md"));
        fs::create_dir_all(note.parent().unwrap()).unwrap();
        fs::write(&note, "done\n").unwrap();
        let done = support::handle(
            &engine,
            &json!({"session":"fixture","op":"done","step":"stub-one"}),
        );
        assert_eq!(done["ok"], true, "{name}: {done}");
        assert_eq!(done["step"], "stub-two", "{name}: {done}");
        let line = last_line(&dir);
        match &expected {
            None => expected = Some(line),
            Some(expected) => assert_eq!(&line, expected, "{name}"),
        }
        let samples = fs::read_to_string(dir.join(host_load::FILE)).unwrap_or_default();
        let samples: Vec<Value> = samples
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if name == "valid" {
            let start = &samples[0];
            assert_eq!(
                (&start["op"], &start["step"], start.get("when")),
                (&json!("start"), &json!("stub-one"), None),
                "{samples:?}"
            );
            let done: Vec<_> = samples.iter().filter(|line| line["op"] == "done").collect();
            assert_eq!(
                done.iter().map(|line| &line["when"]).collect::<Vec<_>>(),
                [&json!("before"), &json!("after")],
                "{samples:?}"
            );
            assert!(done.iter().all(|line| line["step"] == "stub-two"
                && line["load1"] == 2.0
                && line["otherActive"] == 1));
        } else {
            assert!(samples.is_empty(), "{name}: {samples:?}");
        }
    }
    host_load::inject(None);
}
