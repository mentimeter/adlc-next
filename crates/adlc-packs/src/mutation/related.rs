use super::*;
use crate::manifest::RelatedTests;
use adlc_ticket::program::{Word, words};
use std::collections::{BTreeMap, BTreeSet};

fn literal(word: &str) -> Option<String> {
    if word.contains(['\r', '\n']) {
        return None;
    }
    if words(word).is_ok_and(|parsed| {
        parsed.len() == 1
            && parsed[0].unquoted
            && !parsed[0].assignment_ok
            && parsed[0].text == word
    }) {
        return Some(word.into());
    }
    Some(format!("'{}'", word.replace('\'', "'\"'\"'")))
}

fn render(words: &[Word], start_of_args: usize) -> Option<Vec<String>> {
    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            if i < start_of_args {
                let (name, value) = word.text.split_once('=')?;
                return Some(format!("{name}={}", literal(value)?));
            }
            literal(&word.text)
        })
        .collect()
}

fn name(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    name.strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(name)
}

fn ts_runner(args: &[&str]) -> usize {
    match args {
        [launcher, "exec", "--", ..] if matches!(name(launcher), "npm" | "pnpm" | "yarn") => 3,
        [launcher, "exec", ..] if matches!(name(launcher), "pnpm" | "yarn") => 2,
        [launcher, "--no-install", ..] if name(launcher) == "npx" => 2,
        [launcher, ..] if matches!(name(launcher), "node" | "npx" | "bunx") => 1,
        _ => 0,
    }
}

type Packages = Vec<(PathBuf, String)>;

fn cargo_packages(
    top: &Path,
    prefix: &[String],
    flags: &[&str],
    deadline: Instant,
) -> Option<Packages> {
    let timeout = deadline.saturating_duration_since(Instant::now());
    if timeout.is_zero() {
        return None;
    }
    let mode = flags
        .iter()
        .copied()
        .filter(|flag| matches!(*flag, "--offline" | "--locked" | "--frozen"));
    let command = prefix
        .iter()
        .map(String::as_str)
        .chain(["metadata", "--no-deps", "--format-version", "1"])
        .chain(mode)
        .collect::<Vec<_>>()
        .join(" ");
    let output = command::run(
        top,
        &command,
        &Limits {
            id: "mutation-packages".into(),
            timeout,
            tail_bytes: command::LOG_BYTES,
            ..Limits::default()
        },
    )
    .ok()?;
    if !output.passed() {
        return None;
    }
    let metadata: Value = output
        .tail
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())?;
    let members = if flags.contains(&"--workspace") {
        "workspace_members"
    } else {
        "workspace_default_members"
    };
    let members = metadata[members].as_array()?;
    metadata["packages"]
        .as_array()?
        .iter()
        .filter(|p| members.contains(&p["id"]))
        .map(|p| {
            let dir = Path::new(p["manifest_path"].as_str()?)
                .parent()?
                .canonicalize()
                .ok()?;
            Some((dir, p["name"].as_str()?.into()))
        })
        .collect()
}

fn planned(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
) -> (BTreeMap<String, String>, bool) {
    let Some((words, program)) = words(selected).ok().and_then(|words| {
        let program = words.iter().position(|word| !word.assignment_ok)?;
        Some((words, program))
    }) else {
        return (BTreeMap::new(), false);
    };
    let Some(rendered) = render(&words, program) else {
        return (BTreeMap::new(), false);
    };
    let args = words[program..]
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>();
    let mut packages = None;
    let mut commands = BTreeMap::new();
    let files = mutants
        .iter()
        .filter(|m| m.outcome == "pending")
        .map(|m| m.file.as_str())
        .collect::<BTreeSet<_>>();
    for file in files {
        let Some(pack) = packs.iter().find(|p| p.owns(file)) else {
            continue;
        };
        let command = match pack.related_tests {
            Some(RelatedTests::VitestOrJest) => {
                let index = ts_runner(&args);
                let argument = if file.starts_with('-') {
                    format!("./{file}")
                } else {
                    file.into()
                };
                let Some(argument) = literal(&argument) else {
                    continue;
                };
                match args.get(index..) {
                    Some([runner, "run"]) if name(runner) == "vitest" => {
                        let prefix = rendered[..=program + index].join(" ");
                        format!("{prefix} related {argument} --run --bail=1")
                    }
                    Some([runner]) if name(runner) == "jest" => {
                        format!("{selected} --findRelatedTests {argument} --bail")
                    }
                    _ => continue,
                }
            }
            Some(RelatedTests::CargoPackage) => {
                let [cargo, "test", flags @ ..] = args.as_slice() else {
                    continue;
                };
                if name(cargo) != "cargo"
                    || !flags.iter().all(|f| {
                        matches!(
                            *f,
                            "--offline"
                                | "--locked"
                                | "--frozen"
                                | "--workspace"
                                | "--all-targets"
                                | "-q"
                        )
                    })
                {
                    continue;
                }
                let Some(packages) = packages.get_or_insert_with(|| {
                    cargo_packages(top, &rendered[..=program], flags, deadline)
                }) else {
                    continue;
                };
                let Ok(root) = top.canonicalize() else {
                    continue;
                };
                let path = root.join(file);
                let Some((_, package)) = packages
                    .iter()
                    .filter(|(dir, _)| path.starts_with(dir))
                    .max_by_key(|(dir, _)| dir.components().count())
                else {
                    continue;
                };
                let Some(package) = literal(package) else {
                    continue;
                };
                let prefix = rendered[..program + 2].join(" ");
                let options = flags
                    .iter()
                    .copied()
                    .filter(|f| *f != "--workspace")
                    .map(|f| format!(" {f}"))
                    .collect::<String>();
                format!("{prefix}{options} -p {package}")
            }
            None => continue,
        };
        commands.insert(file.into(), command);
    }
    (commands, packages.is_some())
}

pub(super) struct Baselines<'a> {
    pub key: &'a str,
    pub records: &'a mut serde_json::Map<String, Value>,
}

fn passed(record: &Value, key: &str, command: &str) -> bool {
    record["passed"] == true
        && record["key"] == key
        && record["command"] == command
        && record["baselineMs"].is_u64()
}

pub(super) fn verified_kill(result: &Value, mutant: &Value) -> bool {
    // A carried kill was established under its source key, not this one.
    mutant["outcome"] != "killed"
        || mutant["tests"] != "related"
        || mutant["carried"] == true
        || result["key"]
            .as_str()
            .zip(mutant["command"].as_str())
            .is_some_and(|(key, command)| {
                passed(&result["relatedBaselines"][command], key, command)
            })
}

pub(super) fn prepare(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
    baselines: Baselines<'_>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<BTreeMap<String, String>, PackError> {
    let (candidates, checked_workspace) =
        crate::trace::without_causes(|| planned(top, packs, selected, mutants, deadline));
    if checked_workspace {
        verify()?;
    }
    let mut related = BTreeMap::new();
    for (file, command) in candidates {
        // A previous call may have run out of time before trying this command.
        if !baselines.records.contains_key(&command) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let started = Instant::now();
            let needs_test_count = packs
                .iter()
                .find(|p| p.owns(&file))
                .is_some_and(|p| p.related_tests == Some(RelatedTests::VitestOrJest));
            let passed = crate::trace::without_causes(|| {
                run_tests(top, &command, left, Kind::Baseline, None)
            })
            .is_ok_and(|ran| {
                ran.passed() && (!needs_test_count || test_report::reports_passing_test(&ran.tail))
            });
            let ms = started.elapsed().as_millis();
            verify()?;
            let mut record = json!({"baselineMs":ms,"passed":passed});
            // Only a passing run vouches for this key and exact command.
            if passed {
                record["key"] = json!(baselines.key);
                record["command"] = json!(command);
            }
            baselines.records.insert(command.clone(), record);
        }
        if baselines
            .records
            .get(&command)
            .is_some_and(|record| passed(record, baselines.key, &command))
        {
            related.insert(file, command);
        }
    }
    Ok(related)
}

#[cfg(all(test, unix))]
mod regression {
    use super::*;

    #[test]
    fn resume_runs_an_unrecorded_related_baseline_when_time_allows() {
        use std::os::unix::fs::PermissionsExt;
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
        assert!(passed(&records[command], key, command));
    }

    #[test]
    fn resumed_related_baseline_must_belong_to_this_key_and_command() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-baseline").unwrap();
        let top = &scratch.path;
        // A baseline that ran would pass and enable the related command.
        let runner = top.join("vitest");
        fs::write(&runner, "#!/bin/sh\nprintf 'Tests  1 passed (1)\\n'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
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
            let mut results: serde_json::Map<_, _> =
                [(command.into(), record)].into_iter().collect();
            assert!(prepare(&mut results).is_empty(), "{results:?}");
            let saved = json!({"key":key,"relatedBaselines":results});
            assert!(!verified_kill(&saved, &kill));
        }
    }
}
