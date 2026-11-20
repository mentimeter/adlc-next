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

pub(super) fn prepare(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
    results: &mut serde_json::Map<String, Value>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<BTreeMap<String, String>, PackError> {
    let (candidates, checked_workspace) =
        crate::trace::without_causes(|| planned(top, packs, selected, mutants, deadline));
    if checked_workspace {
        verify()?;
    }
    let mut related = BTreeMap::new();
    for (file, command) in candidates {
        if !results.contains_key(&command) {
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
            results.insert(command.clone(), json!({"baselineMs":ms,"passed":passed}));
        }
        if results[&command]["passed"] == true {
            related.insert(file, command);
        }
    }
    Ok(related)
}
