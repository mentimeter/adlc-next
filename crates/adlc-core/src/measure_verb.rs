//! `adlc-next measure`: apply the thresholds of a practice to result files on disk, run its
//! measurement for the current change, or apply other thresholds to the stored measurements of
//! past runs (contract §7.1, "Measurement verdict: `adlc-next measure verdict`", "`adlc-next
//! measure try`" and "`adlc-next measure replay`"). The rules are in [`adlc_packs::measure_verdict`].

use adlc_evidence::measure::{self, Measurement, Rules};
use adlc_packs::measure_verdict::{self, Line, Outcome, Trial, Verdict};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The usage line of the verb.
pub const USAGE: &str = "Use measure verdict --pack FILE [--practice ID] --results DIR [--set KEY=VALUE]… [--target TARGET]… [--added TARGET]…, measure try [--base REV] [--practice ID] [--set KEY=VALUE]… [--target TARGET]… [--added TARGET]…, or measure replay [--last N] [--practice ID] [--set KEY=VALUE]….";

/// Exit code of an inconclusive verdict. Exit code 2 stays a usage error.
const INCONCLUSIVE_EXIT: i32 = 3;

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    pack: Option<PathBuf>,
    practice: Option<String>,
    results: Option<PathBuf>,
    base: Option<String>,
    last: Option<usize>,
    set: Vec<(String, String)>,
    targets: Vec<String>,
    added: Vec<String>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|v| !v.starts_with("--"))
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value. {USAGE}"))
        };
        match arg.as_str() {
            "--pack" if parsed.pack.is_none() => parsed.pack = Some(value()?.into()),
            "--practice" if parsed.practice.is_none() => parsed.practice = Some(value()?),
            "--results" if parsed.results.is_none() => parsed.results = Some(value()?.into()),
            "--base" if parsed.base.is_none() => parsed.base = Some(value()?),
            "--last" if parsed.last.is_none() => {
                let text = value()?;
                parsed.last = Some(text.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(
                    || format!("--last takes a whole number above 0, not `{text}`. {USAGE}"),
                )?);
            }
            "--set" => {
                let text = value()?;
                let (key, value) = text
                    .split_once('=')
                    .ok_or_else(|| format!("--set takes KEY=VALUE, not `{text}`. {USAGE}"))?;
                parsed.set.push((key.to_owned(), value.to_owned()));
            }
            "--target" => parsed.targets.push(value()?),
            "--added" => parsed.added.push(value()?),
            _ => return Err(format!("Unexpected argument {arg}. {USAGE}")),
        }
    }
    Ok(parsed)
}

/// The `measure` object of one practice of a pack file. With no `--practice`, the pack must
/// hold exactly one practice with a `measure` object.
fn practice_measure(pack: &Value, practice: Option<&str>) -> Result<Value, String> {
    let list = pack["practices"].as_array().ok_or_else(|| {
        "The pack file has no `practices` list. Pass the pack.json of a pack with a practice, with --pack."
            .to_string()
    })?;
    let with_measure: Vec<&Value> = list
        .iter()
        .filter(|entry| entry.get("measure").is_some())
        .collect();
    let chosen = match practice {
        Some(id) => with_measure
            .iter()
            .find(|entry| entry["id"] == id)
            .ok_or_else(|| {
                format!("No practice `{id}` with a `measure` section in the pack file. Check the id with --practice.")
            })?,
        None => match with_measure.as_slice() {
            [only] => only,
            [] => {
                return Err(
                    "No practice in the pack file has a `measure` section. Pass the pack.json of a measured practice."
                        .into(),
                );
            }
            _ => {
                return Err(
                    "The pack file has more than one measured practice. Name one with --practice ID."
                        .into(),
                );
            }
        },
    };
    Ok(chosen["measure"].clone())
}

fn read_side(path: &Path) -> Result<Measurement, String> {
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|_| {
        format!("{shown} is missing. Run the trial again so that it writes the file")
    })?;
    if meta.len() > measure::MAX_RESULT_BYTES as u64 {
        return Err(format!(
            "{shown} is over 8 MiB. Make the command write fewer observations"
        ));
    }
    let text = std::fs::read_to_string(path).map_err(|_| {
        format!("{shown} cannot be read as UTF-8 text. Make the command write JSON")
    })?;
    Measurement::parse(&text).map_err(|error| format!("{shown}: {error}"))
}

/// The trials of `<dir>/<n>/{base,head}.json`, from trial 1 while the folder exists, at most
/// `most` of them.
fn read_trials(dir: &Path, rules: &Rules, most: u64) -> Result<Vec<Trial>, String> {
    if !dir.is_dir() {
        return Err(format!(
            "--results names {}, which is not a folder. Pass the folder with one subfolder per trial, such as 1/head.json.",
            dir.display()
        ));
    }
    let overlay = rules.base == measure::BaseMode::Overlay;
    let mut trials = Vec::new();
    for number in 1..=most {
        let folder = dir.join(number.to_string());
        if !folder.is_dir() {
            break;
        }
        trials.push(Trial {
            base: if overlay {
                read_side(&folder.join("base.json"))
            } else {
                Err("the base side did not run".into())
            },
            head: read_side(&folder.join("head.json")),
        });
    }
    Ok(trials)
}

fn counts(counts: &Option<measure::Counts>) -> String {
    counts.map_or_else(
        || "-".to_string(),
        |c| format!("{}/{}", c.passed, c.decided()),
    )
}

/// The text that the verb prints: the outcome, then one line for each group, target or check.
pub fn render(verdict: &Verdict) -> String {
    let mut text = format!("{}\n", verdict.outcome.as_str());
    let width = verdict
        .lines
        .iter()
        .map(|line| line.subject.chars().count())
        .max()
        .unwrap_or(0);
    for Line {
        subject,
        base,
        head,
        detail,
        ..
    } in &verdict.lines
    {
        let sides = if base.is_none() && head.is_none() {
            String::new()
        } else {
            format!("base {} → head {}   ", counts(base), counts(head))
        };
        let pad = " ".repeat(width - subject.chars().count());
        text.push_str(&format!("  {subject}{pad}  {sides}{detail}\n"));
    }
    text
}

fn execute(args: &Args) -> Result<Verdict, String> {
    let (Some(pack), Some(results)) = (&args.pack, &args.results) else {
        return Err(format!(
            "measure verdict needs --pack and --results. {USAGE}"
        ));
    };
    let text = std::fs::read_to_string(pack).map_err(|_| {
        format!(
            "Cannot read the pack file {}. Pass the path of a pack.json with --pack.",
            pack.display()
        )
    })?;
    let pack: Value = serde_json::from_str(&text).map_err(|error| {
        format!("The pack file is not valid JSON ({error}). Fix it, then run the command again.")
    })?;
    let measure = practice_measure(&pack, args.practice.as_deref())?;
    let mut rules = Rules::parse(&measure)?;
    for (key, value) in &args.set {
        rules.set(key, value)?;
    }
    let most = rules.trials.first + rules.trials.on_fail;
    let trials = read_trials(results, &rules, most)?;
    let mut targets: BTreeSet<String> = args.targets.iter().cloned().collect();
    for trial in &trials {
        for file in [&trial.base, &trial.head].into_iter().flatten() {
            targets.extend(file.observations.iter().map(|o| o.target.clone()));
        }
    }
    let targets: Vec<String> = targets.into_iter().collect();
    let added: BTreeSet<String> = args.added.iter().cloned().collect();
    Ok(measure_verdict::verdict(&rules, &targets, &added, &trials))
}

/// A commit of the working tree as it is now, uncommitted edits included, so that a local verb
/// reads the config and the pack that the owner is editing. It has no ref and holds no run data.
fn working_commit(top: &Path) -> Result<String, String> {
    adlc_review::snapshot::working_commit(top)
        .map_err(|error| format!("Cannot read the working tree: {error}"))
}

/// Run the measurement of the current change, both sides, and render what it gave. The change
/// is the working tree as it is, uncommitted edits included, and the config and the pack come
/// from it too. Nothing is signed or stored.
fn try_measure(args: &Args) -> Result<(String, i32), String> {
    use adlc_packs::measure_run::{self, Ran};
    if args.pack.is_some() || args.results.is_some() {
        return Err(format!(
            "measure try takes no --pack and no --results. {USAGE}"
        ));
    }
    let cwd = std::env::current_dir()
        .map_err(|error| format!("Cannot read the current folder: {error}."))?;
    let repo = crate::git::discover(&cwd).map_err(|r| format!("{} {}", r.message, r.next))?;
    let working = working_commit(&repo.top)?;
    let (base, label) = match &args.base {
        Some(base) => (base.clone(), base.clone()),
        None => {
            let head =
                crate::statements::head(&repo).map_err(|r| format!("{} {}", r.message, r.next))?;
            let (commit, label) = crate::signals::run_base(&repo.top, &head)
                .map_err(|r| format!("{} {}", r.message, r.next))?;
            (
                commit,
                format!("{label} (the run base that start would choose)"),
            )
        }
    };
    let chosen: Vec<_> = crate::signals::practices::measured(&repo.top, Some(&working))
        .map_err(|r| format!("{} {}", r.message, r.next))?
        .into_iter()
        .filter(|item| {
            args.practice.as_ref().is_none_or(|id| {
                *id == item.practice || *id == format!("{}/{}", item.pack, item.practice)
            })
        })
        .collect();
    let [practice] = chosen.as_slice() else {
        return Err(match chosen.len() {
            0 => "No practice with a `measure` section matches. The working tree's config must use a pack that has one. Check the id with --practice.".into(),
            _ => "More than one practice has a `measure` section. Name one with --practice ID or --practice PACK/ID.".into(),
        });
    };
    let mut measure = practice.measure.clone();
    for (key, value) in &args.set {
        measure.rules.set(key, value)?;
    }
    let added: BTreeSet<String> = args.added.iter().cloned().collect();
    let extra: BTreeSet<String> = args.targets.iter().cloned().collect();
    let ran = measure_run::measure_working_tree(
        &repo.top,
        &base,
        &working,
        &measure,
        practice.files.as_ref(),
        &added,
        &extra,
        &BTreeSet::new(),
    )
    .map_err(|e| format!("{} {}", e.message, e.next))?;
    let (mut text, code) = match ran {
        Ran::NothingToMeasure => (format!("pass\n  {}\n", measure_run::NOTHING_TO_MEASURE), 0),
        Ran::Inconclusive(reason) => (format!("inconclusive\n  {reason}\n"), INCONCLUSIVE_EXIT),
        Ran::Measured(measured) => {
            let code = match measured.verdict.outcome {
                Outcome::Pass => 0,
                Outcome::Fail => 1,
                Outcome::Inconclusive => INCONCLUSIVE_EXIT,
            };
            (render(&measured.verdict), code)
        }
    };
    text = format!("base {label}\n{text}");
    text.push_str("This run is not evidence: nothing was signed or stored.\n");
    Ok((text, code))
}

/// Compare the stored measurements of past runs with the same measurements under the `--set`
/// thresholds, and render the verdicts that change. The rules are those of the practices in the
/// config of the working tree, uncommitted edits included.
fn replay_measurements(args: &Args) -> Result<String, String> {
    if args.pack.is_some()
        || args.results.is_some()
        || args.base.is_some()
        || !args.targets.is_empty()
        || !args.added.is_empty()
    {
        return Err(format!(
            "measure replay takes only --last, --practice and --set. {USAGE}"
        ));
    }
    let cwd = std::env::current_dir()
        .map_err(|error| format!("Cannot read the current folder: {error}."))?;
    let repo = crate::git::discover(&cwd).map_err(|r| format!("{} {}", r.message, r.next))?;
    let working = working_commit(&repo.top)?;
    let rules: std::collections::BTreeMap<String, Rules> =
        crate::signals::practices::measured(&repo.top, Some(&working))
            .map_err(|r| format!("{} {}", r.message, r.next))?
            .into_iter()
            .map(|item| {
                (
                    format!("{}/{}", item.pack, item.practice),
                    item.measure.rules,
                )
            })
            .filter(|(name, _)| {
                args.practice
                    .as_ref()
                    .is_none_or(|id| name == id || name.ends_with(&format!("/{id}")))
            })
            .collect();
    if rules.is_empty() {
        return Err("No practice with a `measure` section matches. The config of the working tree must use a pack that has one. Check the id with --practice.".into());
    }
    let (stored, skipped) = crate::measure_replay::gather(
        &repo.top,
        args.last.unwrap_or(crate::measure_replay::DEFAULT_LAST),
    )?;
    // A measurement of another practice is not a skip: the filter chose.
    let stored: Vec<_> = if args.practice.is_some() {
        stored
            .into_iter()
            .filter(|item| rules.contains_key(&item.practice))
            .collect()
    } else {
        stored
    };
    let replayed = crate::measure_replay::compare(&stored, &rules, &args.set)?;
    Ok(crate::measure_replay::render(&replayed, &skipped))
}

/// Usage errors return `Err`; a verdict prints and returns its exit code: 0 for `pass`, 1 for
/// `fail` and 3 for `inconclusive`. A file or rule problem exits 1.
pub fn run(args: &[String]) -> Result<i32, String> {
    let [sub, rest @ ..] = args else {
        return Err(format!("measure needs a subcommand. {USAGE}"));
    };
    if !matches!(sub.as_str(), "verdict" | "try" | "replay") {
        return Err(format!("Unknown measure subcommand `{sub}`. {USAGE}"));
    }
    let args = parse(rest)?;
    if sub == "replay" {
        return match replay_measurements(&args) {
            Ok(text) => {
                print!("{text}");
                Ok(0)
            }
            Err(message) => {
                eprintln!("adlc-next: measure replay stopped: {message}");
                Ok(1)
            }
        };
    }
    if sub == "try" {
        return match try_measure(&args) {
            Ok((text, code)) => {
                print!("{text}");
                Ok(code)
            }
            Err(message) => {
                eprintln!("adlc-next: measure try stopped: {message}");
                Ok(1)
            }
        };
    }
    match execute(&args) {
        Ok(verdict) => {
            print!("{}", render(&verdict));
            Ok(match verdict.outcome {
                Outcome::Pass => 0,
                Outcome::Fail => 1,
                Outcome::Inconclusive => INCONCLUSIVE_EXIT,
            })
        }
        Err(message) => {
            eprintln!("adlc-next: measure verdict stopped: {message}");
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn arguments_parse_or_name_the_usage() {
        let rows: &[(&str, &[&str], bool)] = &[
            (
                "full",
                &[
                    "--pack",
                    "p.json",
                    "--results",
                    "out",
                    "--set",
                    "a.b=1",
                    "--added",
                    "t",
                ],
                true,
            ),
            ("set without a value", &["--set", "a.b"], false),
            ("flag without a value", &["--pack"], false),
            ("repeated pack", &["--pack", "a", "--pack", "b"], false),
            ("unknown flag", &["--json"], false),
        ];
        for (name, args, ok) in rows {
            assert_eq!(parse(&words(args)).is_ok(), *ok, "{name}");
        }
    }

    #[test]
    fn the_practice_is_found_or_named() {
        let measured = json!({"thresholds": {"head": {"minPassRate": 100}}});
        let pack = json!({"practices": [
            {"id": "a", "measure": measured},
            {"id": "b"},
            {"id": "c", "measure": measured},
        ]});
        let rows: &[(&str, Option<&str>, Result<(), &str>)] = &[
            ("two measured, none named", None, Err("more than one")),
            ("named", Some("c"), Ok(())),
            ("named without measure", Some("b"), Err("No practice `b`")),
            ("unknown", Some("z"), Err("No practice `z`")),
        ];
        for (name, practice, expect) in rows {
            let got = practice_measure(&pack, *practice);
            match expect {
                Ok(()) => assert_eq!(got.unwrap(), measured, "{name}"),
                Err(part) => assert!(got.unwrap_err().contains(part), "{name}"),
            }
        }
        let one = json!({"practices": [{"id": "a", "measure": measured}, {"id": "b"}]});
        assert_eq!(practice_measure(&one, None).unwrap(), measured);
        assert!(practice_measure(&json!({}), None).is_err());
    }
}
