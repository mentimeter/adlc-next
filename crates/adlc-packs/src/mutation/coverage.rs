//! Covering tests: a mutant first runs only the test units whose measured coverage touches
//! its line (contract, "Mutation: covering tests"). Nothing here can decide that a mutant
//! survived. It only orders the work: a kill needs a failed test, and everything else runs
//! the full command.
use super::*;
use std::collections::BTreeSet;

/// The fewest pending mutants of one related command that make a measurement worth its time.
pub(crate) const MIN_MUTANTS: usize = 4;
/// The least time that the full runs of the pending mutants must be expected to take. A
/// measurement builds everything once more and runs every unit once, so less work than
/// this does not repay it.
pub(crate) const MIN_ESTIMATE: Duration = Duration::from_secs(600);
/// A measurement may use at most this share of the time left when it starts.
const SHARE: u32 = 2;
/// Output above this size may be cut, so it cannot be read as a whole list or report.
const OUTPUT: usize = 8 * 1024 * 1024;

/// One listed test unit: the words that select it and the programs that hold its code.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unit {
    select: Vec<String>,
    objects: Vec<String>,
}

/// The related command split around the place where the extra words go: before the kept
/// options, which stay last.
fn split<'a>(command: &'a str, keep: &[String]) -> Option<(&'a str, String)> {
    let keep = keep
        .iter()
        .map(|word| format!(" {word}"))
        .collect::<String>();
    Some((command.strip_suffix(keep.as_str())?, keep))
}

/// The related command with `words` added before its kept options.
pub(super) fn with_words(command: &str, keep: &[String], words: &[String]) -> Option<String> {
    let (head, keep) = split(command, keep)?;
    let words = words
        .iter()
        .map(|word| related::literal(word))
        .collect::<Option<Vec<_>>>()?;
    Some(format!("{head} {}{keep}", words.join(" ")))
}

/// The units and the other measured programs that the list command printed. Each line
/// that counts is a JSON object with a string `executable`, `target.kind`, `target.name`
/// and `profile.test`. A unit of a kind that the pack does not name is left out.
fn units(form: &manifest::Coverage, output: &str) -> (Vec<Unit>, Vec<String>) {
    let mut found: Vec<Unit> = Vec::new();
    let mut others = BTreeSet::new();
    for line in output.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(executable) = value["executable"].as_str() else {
            continue;
        };
        let (Some(kind), Some(name)) = (
            value["target"]["kind"][0].as_str(),
            value["target"]["name"].as_str(),
        ) else {
            continue;
        };
        if value["profile"]["test"] != true {
            if form.objects.iter().any(|known| known == kind) {
                others.insert(executable.to_owned());
            }
            continue;
        }
        let Some(words) = form.units.get(kind) else {
            continue;
        };
        // A name that could read as an option selects nothing.
        if name.is_empty() || name.starts_with('-') || name.contains(['\0', '\r', '\n']) {
            continue;
        }
        let select = words
            .iter()
            .map(|word| if word == "{name}" { name } else { word }.to_owned())
            .collect::<Vec<_>>();
        match found.iter_mut().find(|unit| unit.select == select) {
            Some(unit) => unit.objects.push(executable.to_owned()),
            None => found.push(Unit {
                select,
                objects: vec![executable.to_owned()],
            }),
        }
    }
    (found, others.into_iter().collect())
}

/// The lines with a count above zero in a line report, by file under `top`. The report
/// has `SF:<file>` lines, each followed by `DA:<line>,<count>` lines.
fn covered(top: &Path, report: &str) -> BTreeMap<String, BTreeSet<usize>> {
    let mut lines = BTreeMap::<String, BTreeSet<usize>>::new();
    let mut file = None;
    for line in report.lines().map(str::trim) {
        if let Some(path) = line.strip_prefix("SF:") {
            file = Path::new(path)
                .strip_prefix(top)
                .ok()
                .and_then(Path::to_str)
                .map(|path| path.replace('\\', "/"));
        } else if let Some((number, count)) = line
            .strip_prefix("DA:")
            .and_then(|entry| entry.split_once(','))
            && let Some(file) = &file
            && let Ok(number) = number.parse::<usize>()
            && count
                .split(',')
                .next()
                .and_then(|count| count.parse::<u128>().ok())
                .is_some_and(|count| count > 0)
        {
            lines.entry(file.clone()).or_default().insert(number);
        }
    }
    lines
}

fn limits(id: &str, timeout: Duration) -> Limits {
    Limits {
        kind: Kind::Baseline,
        id: id.into(),
        timeout,
        tail_bytes: OUTPUT,
        log: None,
        git_config: Default::default(),
    }
}

/// The whole output of a command that passed, or none.
fn whole(ran: Result<command::Ran, PackError>) -> Option<String> {
    let ran = ran.ok()?;
    // Lossy decoding never shrinks text, so cut output stays within 3 bytes of the cap.
    (ran.passed() && ran.tail.len() + 3 < OUTPUT).then_some(ran.tail)
}

fn join(words: impl IntoIterator<Item = String>) -> Option<String> {
    Some(
        words
            .into_iter()
            .map(|word| related::literal(&word))
            .collect::<Option<Vec<_>>>()?
            .join(" "),
    )
}

/// The merge and report programs of a form. With `tools`, each program must be a file in
/// the folder that the command prints. `Err` names the programs that are missing.
pub(crate) fn programs(
    top: &Path,
    form: &manifest::Coverage,
    timeout: Duration,
) -> Result<(String, String), Vec<String>> {
    let names = [form.merge[0].clone(), form.report[0].clone()];
    let Some(tools) = &form.tools else {
        return Ok((names[0].clone(), names[1].clone()));
    };
    let missing = || names.to_vec();
    let command = join(tools.dir.iter().cloned()).ok_or_else(missing)?;
    let printed = whole(crate::trace::without_causes(|| {
        command::run(top, &command, &limits("coverage-tools", timeout))
    }))
    .ok_or_else(missing)?;
    let folder = printed
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| Path::new(line).join(&tools.relative))
        .ok_or_else(missing)?;
    let find = |name: &str| {
        [name.to_owned(), format!("{name}.exe")]
            .into_iter()
            .map(|file| folder.join(file))
            .find(|path| path.is_file())
            .and_then(|path| path.to_str().map(str::to_owned))
    };
    match (find(&names[0]), find(&names[1])) {
        (Some(merge), Some(report)) => Ok((merge, report)),
        (merge, report) => Err([(merge, &names[0]), (report, &names[1])]
            .into_iter()
            .filter(|(found, _)| found.is_none())
            .map(|(_, name)| name.clone())
            .collect()),
    }
}

/// The coverage tools of a pack, as `doctor` reports them (contract §9, "doctor").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tools {
    /// The pack has no coverage form.
    NoForm,
    /// The measurement finds every program.
    Found,
    /// The programs that the measurement cannot find, with the fix of the form.
    Missing { programs: Vec<String>, fix: String },
}

/// The coverage tools of `pack` in `top`. Finding them may run the form's `tools.dir`
/// command, within `timeout`.
pub fn tools(top: &Path, pack: &Pack, timeout: Duration) -> Tools {
    let mut forms = pack
        .mutation
        .related
        .iter()
        .filter_map(|related| related.coverage.as_ref())
        .peekable();
    if forms.peek().is_none() {
        return Tools::NoForm;
    }
    forms
        .find_map(|form| {
            programs(top, form, timeout)
                .err()
                .map(|programs| Tools::Missing {
                    programs,
                    fix: form.fix.clone(),
                })
        })
        .unwrap_or(Tools::Found)
}

/// What one measurement needs from its caller.
pub(crate) struct Measure<'a> {
    pub top: &'a Path,
    /// The core's coverage folder, outside the checkout.
    pub dir: &'a Path,
    pub key: &'a str,
    pub deadline: Instant,
    /// The selected test command.
    pub selected: &'a str,
    /// The baseline time of each full command, in milliseconds.
    pub baselines: BTreeMap<String, u64>,
    /// The least expected time of the pending full runs that makes a measurement.
    pub min_estimate: Duration,
}

/// The full command of a file's mutants, its kept options and the file's coverage form.
/// That is the related command when its baseline passed, and the selected command
/// otherwise. A selected command has no kept options, so the extra words go at its end.
fn base<'a>(
    prepared: &'a related::Prepared,
    selected: &'a str,
    file: &str,
) -> Option<(&'a str, &'a [String], &'a manifest::Coverage)> {
    let form = prepared.coverage.get(file)?;
    match prepared.related.get(file) {
        Some(command) => Some((command, &prepared.plans.get(file)?.keep, form)),
        None => Some((selected, &[], form)),
    }
}

fn unavailable(command: &str, key: &str, note: String, started: Instant) -> Value {
    eprintln!("Covering tests are not used for `{command}`: {note}");
    json!({"key":key,"status":"unavailable","note":note,"ms":adlc_base::clock::since(started).as_millis()})
}

/// True when the record is a measurement of `command` under `key`.
fn measured(record: &Value, key: &str) -> bool {
    record["key"] == key && record["status"] == "measured" && record["units"].is_array()
}

/// True when the record can choose tests: it names every unit of the command under `key`,
/// and every unit passed alone. A unit that is not measured could run any line. A unit that
/// did not pass alone could also fail without any mutant, so nothing may run it apart from
/// the full command.
fn usable(record: &Value, key: &str) -> bool {
    measured(record, key)
        && record["complete"] == true
        && record["units"]
            .as_array()
            .is_some_and(|units| units.iter().all(|unit| unit["passed"] == true))
}

/// Measures, for each full command with enough pending mutants, which units run the
/// mutated lines of its files. It saves what it learns in `records`, by full command.
/// A record that cannot be made says why, and its mutants run as without coverage.
pub(crate) fn measure(
    ctx: &Measure<'_>,
    prepared: &related::Prepared,
    mutants: &[Mutant],
    records: &mut serde_json::Map<String, Value>,
    mut verify: impl FnMut() -> Result<(), PackError>,
) -> Result<(), PackError> {
    // The mutated lines of each full command, by file.
    let mut wanted = BTreeMap::<&str, BTreeMap<&str, BTreeSet<usize>>>::new();
    let mut pending = BTreeMap::<&str, usize>::new();
    for mutant in mutants {
        let Some((command, _, _)) = base(prepared, ctx.selected, &mutant.file) else {
            continue;
        };
        wanted
            .entry(command)
            .or_default()
            .entry(&mutant.file)
            .or_default()
            .insert(mutant.line);
        if mutant.outcome == "pending" {
            *pending.entry(command).or_default() += 1;
        }
    }
    let left = super::time_left(ctx.deadline);
    let until = adlc_base::clock::now() + left / SHARE;
    let left = || until.saturating_duration_since(adlc_base::clock::now());
    let mut ran = false;
    for (command, files) in wanted {
        let done = records.get(command).is_some_and(|record| {
            record["key"] == ctx.key
                && (record["status"] == "unavailable" || record["complete"] == true)
        });
        if done || left().is_zero() {
            continue;
        }
        let waiting = pending.get(command).copied().unwrap_or(0);
        // The pending mutants would each run the full command about once.
        let estimate = ctx
            .baselines
            .get(command)
            .copied()
            .unwrap_or(0)
            .saturating_mul(waiting as u64);
        let minimum = u64::try_from(ctx.min_estimate.as_millis()).unwrap_or(u64::MAX);
        if waiting < MIN_MUTANTS || estimate < minimum {
            if !records.get(command).is_some_and(|r| measured(r, ctx.key)) {
                records.insert(
                    command.to_owned(),
                    json!({"key":ctx.key,"status":"skipped","pending":waiting,
                        "minimumPending":MIN_MUTANTS,"estimateMs":estimate,"minimumMs":minimum}),
                );
            }
            continue;
        }
        let (_, keep, form) = files
            .keys()
            .find_map(|file| base(prepared, ctx.selected, file))
            .expect("a wanted file has a form");
        let started = adlc_base::clock::now();
        let earlier = records
            .get(command)
            .filter(|record| measured(record, ctx.key))
            .cloned();
        let earlier_ms = earlier.as_ref().and_then(|r| r["ms"].as_u64()).unwrap_or(0);
        let mut note = |note: String| {
            records.insert(
                command.to_owned(),
                unavailable(command, ctx.key, note, started),
            );
        };
        let (merge, report) = match programs(ctx.top, form, left()) {
            Ok(found) => found,
            Err(missing) => {
                note(format!(
                    "{} not found. {} Each mutant runs every test of the command.",
                    missing.join(" and "),
                    form.fix
                ));
                continue;
            }
        };
        let Some(dir) = ctx.dir.to_str() else {
            note("the coverage folder has no plain path.".into());
            continue;
        };
        let env = form
            .env
            .iter()
            .map(|(name, value)| (name.as_str(), value.replace("{dir}", dir)))
            .collect::<Vec<_>>();
        let env = env
            .iter()
            .map(|(name, value)| (*name, std::ffi::OsStr::new(value)))
            .collect::<Vec<_>>();
        let run = |words: &[String], id: &str, timeout: Duration| {
            let command = with_words(command, keep, words)?;
            crate::trace::without_causes(|| {
                command::run_test_with_env(ctx.top, &command, &limits(id, timeout), &env, &[])
            })
            .ok()
            .map(|(ran, _)| ran)
        };
        ran = true;
        let Some((listed, others)) = run(&form.list, "coverage-list", left())
            .and_then(|ran| whole(Ok(ran)))
            .map(|output| units(form, &output))
        else {
            note("the command that builds and lists the test units failed or did not finish in its share of the step time.".into());
            continue;
        };
        if listed.is_empty() {
            note("the list command named no test unit.".into());
            continue;
        }
        let Ok(top) = ctx.top.canonicalize() else {
            note("the checkout has no canonical path.".into());
            continue;
        };
        // A mutated file behind a link, or outside the checkout, has no sure name in a report.
        if files
            .keys()
            .any(|file| top.join(file).canonicalize().ok() != Some(top.join(file)))
        {
            note("a mutated file is behind a link or outside the checkout.".into());
            continue;
        }
        let sources = files
            .keys()
            .filter_map(|file| top.join(file).to_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let mut saved = earlier
            .and_then(|record| record["units"].as_array().cloned())
            .unwrap_or_default();
        let raw = ctx.dir.join("raw");
        let profile = ctx.dir.join("unit.profile");
        let mut complete = true;
        for unit in &listed {
            if saved
                .iter()
                .any(|record| record["select"] == json!(unit.select))
            {
                continue;
            }
            if left().is_zero() {
                complete = false;
                break;
            }
            let unit_started = adlc_base::clock::now();
            // Only this unit's processes may write the profiles that the report reads.
            let _ = fs::remove_dir_all(&raw);
            let _ = fs::remove_file(&profile);
            let lines = fs::create_dir_all(&raw)
                .ok()
                .and_then(|()| run(&unit.select, "coverage-unit", left()))
                .filter(command::Ran::passed)
                .and_then(|_| {
                    let (raw, profile) = (raw.to_str()?, profile.to_str()?);
                    let place = |word: &String| match word.as_str() {
                        "{raw}" => vec![raw.to_owned()],
                        "{profile}" => vec![profile.to_owned()],
                        "{sources}" => sources.clone(),
                        "{objects}" => unit
                            .objects
                            .iter()
                            .chain(&others)
                            .flat_map(|object| {
                                form.object.iter().map(move |word| {
                                    if word == "{object}" { object } else { word }.clone()
                                })
                            })
                            .collect(),
                        _ => vec![word.clone()],
                    };
                    let tool = |program: &str, words: &[String], id: &str| {
                        let command = join(
                            std::iter::once(program.to_owned())
                                .chain(words[1..].iter().flat_map(place)),
                        )?;
                        whole(crate::trace::without_causes(|| {
                            command::run(ctx.top, &command, &limits(id, left()))
                        }))
                    };
                    tool(&merge, &form.merge, "coverage-merge")?;
                    tool(&report, &form.report, "coverage-report")
                })
                .map(|report| covered(&top, &report));
            if lines.is_none() && left().is_zero() {
                // The time ran out, so this says nothing about the unit. A later call
                // measures it.
                complete = false;
                break;
            }
            let mut record = json!({
                "select": unit.select, "passed": lines.is_some(),
                "ms": adlc_base::clock::since(unit_started).as_millis(),
            });
            if let Some(lines) = lines {
                // Keep only the mutated lines: nothing else selects a unit.
                record["lines"] = json!(
                    files
                        .iter()
                        .filter_map(|(file, wanted)| {
                            let hit = lines
                                .get(*file)?
                                .intersection(wanted)
                                .copied()
                                .collect::<Vec<_>>();
                            (!hit.is_empty()).then_some((*file, hit))
                        })
                        .collect::<BTreeMap<_, _>>()
                );
            }
            saved.push(record);
        }
        let _ = fs::remove_dir_all(&raw);
        let _ = fs::remove_file(&profile);
        records.insert(
            command.to_owned(),
            json!({
                "key": ctx.key, "status": "measured", "complete": complete, "units": saved,
                "keep": keep,
                "ms": earlier_ms.saturating_add(u64::try_from(adlc_base::clock::since(started).as_millis()).unwrap_or(u64::MAX)),
            }),
        );
    }
    if ran {
        verify()?;
    }
    Ok(())
}

/// The words of the units that run `line` of `file`, and how many there are. Only a unit
/// that passed alone and whose report holds the line counts.
fn covering(record: &Value, file: &str, line: usize) -> (usize, Vec<String>) {
    let mut units = 0;
    let mut words = Vec::new();
    for unit in record["units"].as_array().into_iter().flatten() {
        let covers = unit["passed"] == true
            && unit["lines"][file]
                .as_array()
                .is_some_and(|lines| lines.iter().any(|l| l.as_u64() == Some(line as u64)));
        if !covers {
            continue;
        }
        let Ok(select) = serde_json::from_value::<Vec<String>>(unit["select"].clone()) else {
            continue;
        };
        units += 1;
        words.extend(select);
    }
    (units, words)
}

/// For each pending mutant with a measurement: how many units cover its line, and the
/// command that runs only those units. A mutant that no unit covers has no command.
pub(crate) fn subsets(
    prepared: &related::Prepared,
    selected: &str,
    mutants: &[Mutant],
    key: &str,
    records: &serde_json::Map<String, Value>,
) -> BTreeMap<String, (usize, Option<String>)> {
    mutants
        .iter()
        .filter(|mutant| mutant.outcome == "pending")
        .filter_map(|mutant| {
            let (command, keep, _) = base(prepared, selected, &mutant.file)?;
            let record = records.get(command).filter(|record| usable(record, key))?;
            let (units, words) = covering(record, &mutant.file, mutant.line);
            let subset = if units == 0 {
                None
            } else {
                Some(with_words(command, keep, &words)?)
            };
            Some((mutant.id.clone(), (units, subset)))
        })
        .collect()
}

/// True when a saved kill by covering tests has its own evidence under the result's key:
/// the baseline of its full command passed, and the measurement of that command gives the
/// mutant's command for its file and line.
pub(crate) fn verified(result: &Value, mutant: &Value) -> bool {
    let (Some(key), Some(command), Some(file), Some(line)) = (
        result["key"].as_str(),
        mutant["command"].as_str(),
        mutant["file"].as_str(),
        mutant["line"]
            .as_u64()
            .and_then(|line| usize::try_from(line).ok()),
    ) else {
        return false;
    };
    mutant["subset"]["command"] == command
        && mutant["subset"]["killed"] == true
        && result["coverage"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(related, record)| {
                let Ok(keep) = serde_json::from_value::<Vec<String>>(record["keep"].clone()) else {
                    return false;
                };
                // The full command passed on the unmutated tree under this key: as the
                // selected command, whose baseline the result holds, or as a related one.
                let baseline = (result["testCommand"] == related.as_str()
                    && result["baselineMs"].is_u64())
                    || related::passed(&result["relatedBaselines"][related], key, related);
                let (units, words) = covering(record, file, line);
                usable(record, key)
                    && baseline
                    && units > 0
                    && with_words(related, &keep, &words).as_deref() == Some(command)
            })
}

/// The part of the step summary about covering tests. Empty when no related command has a
/// coverage record.
pub(crate) fn summary(result: &Value) -> String {
    // A record that only says why nothing was measured adds nothing to the summary.
    let Some(records) = result["coverage"]
        .as_object()
        .filter(|records| records.values().any(|r| r["status"] != "skipped"))
    else {
        return String::new();
    };
    let mutants = result["mutants"].as_array().map(Vec::as_slice);
    let count = |pick: &dyn Fn(&Value) -> bool| {
        mutants
            .unwrap_or_default()
            .iter()
            .filter(|mutant| mutant["subset"].is_object() && pick(mutant))
            .count()
    };
    let ms = records
        .values()
        .filter_map(|record| record["ms"].as_u64())
        .sum::<u64>();
    let mut text = format!(
        " Covering tests: {} killed by covering tests, {} decided by the full command after covering tests, {} without a covering test, {ms} ms to measure.",
        count(&|mutant| mutant["subset"]["killed"] == true),
        count(&|mutant| mutant["subset"]["killed"] != true && mutant["subset"]["units"] != 0),
        count(&|mutant| mutant["subset"]["units"] == 0),
    );
    for (command, record) in records {
        if let Some(note) = record["note"].as_str() {
            text.push_str(&format!(" Covering tests not used for `{command}`: {note}"));
        }
    }
    text
}
