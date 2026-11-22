use super::*;
use adlc_ticket::program::{Word, words};
use std::collections::BTreeSet;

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

fn render_prefix(words: &[Word], program: usize) -> Option<Vec<String>> {
    words
        .iter()
        .enumerate()
        .map(|(i, word)| {
            if i < program {
                let (name, value) = word.text.split_once('=')?;
                return Some(format!("{name}={}", literal(value)?));
            }
            literal(&word.text)
        })
        .collect()
}

fn program_name(word: &str) -> &str {
    let name = word.split(['/', '\\']).next_back().unwrap_or(word);
    name.strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".exe"))
        .unwrap_or(name)
}

fn matches_words(actual: &[Word], expected: &[String]) -> bool {
    let Some(((first, tail), (name, args))) = actual.split_first().zip(expected.split_first())
    else {
        return false;
    };
    program_name(&first.text) == name && tail.iter().map(|word| &word.text).eq(args.iter())
}

fn match_prefix<'a>(actual: &'a [Word], expected: &[String]) -> Option<Option<&'a str>> {
    let (first, tail) = actual.split_first()?;
    let (name, args) = expected.split_first()?;
    if program_name(&first.text) != name || tail.len() != args.len() {
        return None;
    }
    let mut dir = None;
    for (word, expected) in tail.iter().zip(args) {
        if expected == "{dir}" {
            dir = Some(word.text.as_str());
        } else if word.text != *expected {
            return None;
        }
    }
    Some(dir)
}

fn form<'a, 'b>(
    pack: &'a Pack,
    args: &'b [Word],
) -> Option<(usize, &'a manifest::RelatedForm, Option<&'b str>)> {
    pack.mutation.related.iter().find_map(|rule| {
        let start = args.len().checked_sub(rule.ends_with.len())?;
        let (prefix, suffix) = args.split_at(start);
        if !matches_words(suffix, &rule.ends_with) {
            return None;
        }
        let dir = if prefix.is_empty() {
            None
        } else {
            pack.mutation
                .related_prefixes
                .iter()
                .find_map(|allowed| match_prefix(prefix, allowed))?
        };
        Some((start, rule, dir))
    })
}

fn scoped_file<'a>(top: &Path, dir: &str, file: &'a str) -> Option<&'a str> {
    // Do not rely on Windows canonical paths to verify the no-symlink rule.
    if cfg!(windows)
        || dir.is_empty()
        || dir.starts_with('-')
        || dir.contains(['\\', '\0', '\r', '\n'])
        || Path::new(dir).is_absolute()
    {
        return None;
    }
    let dir = dir.strip_prefix("./").unwrap_or(dir).trim_end_matches('/');
    if dir.is_empty() || dir.split('/').any(|part| part == "." || part == "..") {
        return None;
    }
    let relative = file.strip_prefix(dir)?.strip_prefix('/')?;
    if relative.is_empty() {
        return None;
    }
    let top = top.canonicalize().ok()?;
    let folder = top.join(dir);
    if !folder.is_dir() || folder.canonicalize().ok()? != folder || !folder.starts_with(&top) {
        return None;
    }
    Some(relative)
}

fn planned(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
) -> BTreeMap<String, (String, bool)> {
    let Ok(words) = words(selected) else {
        return BTreeMap::new();
    };
    let Some(program) = words.iter().position(|word| !word.assignment_ok) else {
        return BTreeMap::new();
    };
    mutants
        .iter()
        .filter(|m| m.outcome == "pending")
        .map(|m| m.file.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|file| {
            let pack = packs.iter().find(|pack| pack.owns(file))?;
            let (start, rule, dir) = form(pack, &words[program..])?;
            let mut command = render_prefix(&words[..=program + start], program)?;
            let relative = if let Some(dir) = dir {
                scoped_file(top, dir, file)?
            } else {
                file
            };
            let file_arg = if relative.starts_with('-') {
                format!("./{relative}")
            } else {
                relative.into()
            };
            // Keep the matched executable and replace only its trailing arguments.
            for word in &rule.args {
                command.push(literal(if word == "{file}" { &file_arg } else { word })?);
            }
            Some((file.into(), (command.join(" "), rule.require_test)))
        })
        .collect()
}

pub(crate) struct Baselines<'a> {
    pub key: &'a str,
    pub records: &'a mut serde_json::Map<String, Value>,
}

fn passed(record: &Value, key: &str, command: &str) -> bool {
    record["passed"] == true
        && record["key"] == key
        && record["command"] == command
        && record["baselineMs"].is_u64()
}

pub(crate) fn verified_kill(result: &Value, mutant: &Value) -> bool {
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

pub(crate) fn prepare(
    top: &Path,
    packs: &[Pack],
    selected: &str,
    mutants: &[Mutant],
    deadline: Instant,
    baselines: Baselines<'_>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<BTreeMap<String, String>, PackError> {
    let candidates = planned(top, packs, selected, mutants);
    // Commands that serve more than one file need the strongest requirement.
    let require_test: BTreeSet<_> = candidates
        .values()
        .filter_map(|(command, require)| require.then_some(command.as_str()))
        .collect();
    let mut related = BTreeMap::new();
    for (file, (command, _)) in &candidates {
        // A previous call may have run out of time before trying this command.
        if !baselines.records.contains_key(command) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let started = Instant::now();
            let passed = crate::trace::without_causes(|| {
                run_tests(top, command, left, Kind::Baseline, None)
            })
            .is_ok_and(|ran| {
                ran.passed()
                    && (!require_test.contains(command.as_str())
                        || test_report::reports_passing_test(&ran.tail))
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
            .get(command)
            .is_some_and(|record| passed(record, baselines.key, command))
        {
            related.insert(file.clone(), command.clone());
        }
    }
    Ok(related)
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use adlc_mutator::Input;

    #[test]
    fn scoped_related_falls_back_on_windows() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-windows").unwrap();
        fs::create_dir_all(scratch.path.join("packages/web/src")).unwrap();
        let mutants = crate::mutation::builtin("typescript")
            .unwrap()
            .generate(vec![Input {
                file: "packages/web/src/rows.ts".into(),
                bytes: b"export const answer = 42;\n".to_vec(),
                lines: None,
            }])
            .unwrap()
            .mutants;
        assert!(!mutants.is_empty());
        let packs = manifest::builtin().unwrap();
        assert!(
            planned(
                &scratch.path,
                packs,
                "pnpm --dir packages/web exec vitest run",
                &mutants
            )
            .is_empty()
        );
        assert!(!planned(&scratch.path, packs, "vitest run", &mutants).is_empty());
    }
}
