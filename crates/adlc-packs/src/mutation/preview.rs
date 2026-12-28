//! The mutation preview: what the mutation step would run, from static work only (contract
//! §6, "Mutation: preview").
//!
//! With mutation off, the step writes the preview in place of running mutants. With mutation
//! on, it writes the preview from the mutants that it generated, before it runs them, so a
//! reader can compare the prediction with the result. The preview runs no build and no test,
//! and it never stops the step: a failure or the time limit leaves a partial preview.
use super::{
    Baseline, Chosen, MS_PER_MINUTE, build_baseline, choose_command, error, generate, load_staged,
    save_explained, stop_at, summary,
};
use crate::{PackError, changes, config, manifest::Pack, related_selection::Reuse, steps::Ctx};
use adlc_mutator::Generated;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

/// The schema of the preview file.
pub const SCHEMA: &str = "adlc.mutation-preview/1";

/// The preview file, in the `mutation` folder of the run.
pub const FILE: &str = "preview.json";

/// The most time that the mutant generation of a preview may take. A preview that reaches it
/// lists no mutant and says that it is partial.
pub(crate) const LIMIT: Duration = Duration::from_secs(30);

/// How mutation chose its command.
pub(crate) struct Selection<'a> {
    /// The command that the mutants run.
    pub(crate) command: &'a str,
    /// The kept related selection, when it applies.
    pub(crate) kept: Option<&'a Reuse>,
    /// Why no kept selection applies, when the run selects related tests.
    pub(crate) unavailable: Option<&'a str>,
    /// Why `test.command` runs, or `null`.
    pub(crate) fallback: &'a Value,
}

/// The parts of a preview.
struct Parts<'a> {
    mode: &'a str,
    source: Option<&'a str>,
    command: Option<&'a str>,
    selection: Option<Selection<'a>>,
    generated: Option<&'a Generated>,
    baseline_ms: Option<u64>,
    limit_ms: u64,
    partial: Option<String>,
    started: Instant,
}

/// The preview of the change at the checkout of `ctx`. Its lists are sorted, so two previews of
/// the same change are equal but for `ms`.
fn build(ctx: &Ctx, parts: Parts) -> Value {
    let tree = adlc_evidence::subject(ctx.top, "HEAD", None)
        .map(|subject| subject.git_tree)
        .ok();
    let empty = Generated::default();
    let generated = parts.generated.unwrap_or(&empty);
    let mut mutants = generated
        .mutants
        .iter()
        .map(|m| json!({"id": m.id, "file": m.file, "line": m.line, "rule": m.rule}))
        .collect::<Vec<_>>();
    mutants.sort_by(|a, b| {
        (a["file"].as_str(), a["line"].as_u64(), a["id"].as_str()).cmp(&(
            b["file"].as_str(),
            b["line"].as_u64(),
            b["id"].as_str(),
        ))
    });
    let mut per_file = BTreeMap::<&str, u64>::new();
    for mutant in &generated.mutants {
        *per_file.entry(mutant.file.as_str()).or_default() += 1;
    }
    let files = per_file
        .iter()
        .map(|(file, count)| json!({"file": file, "mutants": count}))
        .collect::<Vec<_>>();
    let mut skipped = generated.skipped.clone();
    skipped.sort_by(|a, b| a["file"].as_str().cmp(&b["file"].as_str()));
    let mut unmatched = generated.unmatched.clone();
    unmatched.sort();
    let (tests, selection) = match &parts.selection {
        Some(selection) => {
            let mut tests = selection
                .kept
                .map(|kept| {
                    kept.commands
                        .iter()
                        .flat_map(|command| command.tests.iter())
                        .map(|test| json!({"path": test.path, "name": test.name}))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            tests.sort_by(|a, b| {
                (a["path"].as_str(), a["name"].as_str())
                    .cmp(&(b["path"].as_str(), b["name"].as_str()))
            });
            tests.dedup();
            (
                tests,
                json!({
                    "kept": selection.kept.map(Reuse::how),
                    "unavailable": selection.unavailable,
                    "fallback": selection.fallback,
                }),
            )
        }
        None => (Vec::new(), Value::Null),
    };
    let count = u64::try_from(mutants.len()).unwrap_or(u64::MAX);
    let estimate_ms = parts.baseline_ms.map(|ms| ms.saturating_mul(count));
    let would_pause = match (parts.partial.is_some(), estimate_ms) {
        (false, Some(estimate)) => json!(parts.limit_ms == 0 || estimate > parts.limit_ms),
        _ => Value::Null,
    };
    json!({
        "schema": SCHEMA,
        "mode": parts.mode,
        "source": parts.source,
        "tree": tree,
        "partial": parts.partial.is_some(),
        "reason": parts.partial,
        "ms": u64::try_from(adlc_base::clock::since(parts.started).as_millis()).unwrap_or(u64::MAX),
        "command": parts.command,
        "selection": selection,
        "tests": tests,
        "files": files,
        "skipped": skipped,
        "unmatched": unmatched,
        "mutants": mutants,
        "estimate": {
            "baselineMs": parts.baseline_ms,
            "mutantsMs": estimate_ms,
            "limitMs": parts.limit_ms,
            "wouldPause": would_pause,
        },
    })
}

/// The runaway limit of the run, as the mutation step counts it: `mutation.runawayMinutes`,
/// or two step budgets.
fn limit_ms(ctx: &Ctx) -> u64 {
    match config::mutation_runaway_minutes(ctx.top, ctx.run_dir) {
        Ok(Some(minutes)) => minutes.saturating_mul(MS_PER_MINUTE),
        _ => {
            let budget = crate::steps::step_budget(ctx.top, ctx.run_dir);
            2 * u64::try_from(budget.as_millis()).unwrap_or(u64::MAX / 2)
        }
    }
}

/// The time of build's passing run of `command` on this change, when build kept one.
fn baseline_ms(
    ctx: &Ctx,
    packs: &[Pack],
    before: &Value,
    base: &str,
    command: &str,
) -> Option<u64> {
    let baseline: Baseline = build_baseline::load_command(
        ctx.top,
        ctx.run_dir,
        base,
        before,
        command,
        stop_at(packs, command),
    )?;
    u64::try_from(baseline.took.as_millis()).ok()
}

fn save(ctx: &Ctx, preview: &Value) -> Result<(), PackError> {
    let state = ctx.run_dir.join("mutation");
    std::fs::create_dir_all(&state).map_err(|e| error(e.to_string()))?;
    adlc_evidence::write_atomic(&state.join(FILE), preview.to_string().as_bytes())
        .map_err(|e| error(format!("Cannot save the mutation preview: {e}.")))
}

/// Writes the preview of a run with mutation on, from the mutants that the step generated.
/// A failure to write it never stops the step.
pub(crate) fn save_on(
    ctx: &Ctx,
    packs: &[Pack],
    before: &Value,
    base: &str,
    selection: Selection,
    generated: &Generated,
    started: Instant,
) {
    let command = selection.command;
    let preview = build(
        ctx,
        Parts {
            mode: "on",
            source: None,
            command: Some(command),
            selection: Some(selection),
            generated: Some(generated),
            baseline_ms: baseline_ms(ctx, packs, before, base, command),
            limit_ms: limit_ms(ctx),
            partial: None,
            started,
        },
    );
    let _ = save(ctx, &preview);
}

/// The mutation step with mutation off: it writes the preview and gives the totals of the step,
/// which hold `off`. It never refuses: a part that fails leaves a partial preview.
pub(crate) fn off(
    ctx: &Ctx,
    packs: &[Pack],
    read: &mut impl FnMut(&Pack, &str) -> Result<Vec<u8>, PackError>,
    before: &Value,
    base: &str,
    source: &str,
    started: Instant,
) -> Value {
    // An off step has no survivor, so it lists none of an older call.
    let _ = save_explained(&ctx.run_dir.join("mutation"), &[]);
    let mut partial = None;
    let chosen = match choose_command(ctx, packs, before) {
        Ok(chosen) => Some(chosen),
        Err(e) => {
            partial = Some(format!("ADLC could not choose the command: {}", e.message));
            None
        }
    };
    let generated = match changes::ChangeSnapshot::read_in(ctx.top, ctx.run_dir, base) {
        Ok(mut changed) => {
            let limit = started + LIMIT;
            let ci_only = chosen
                .as_ref()
                .map(|chosen| chosen.ci_only.as_slice())
                .unwrap_or(&[]);
            let result = generate(ctx, packs, &mut changed, base, ci_only, |pack| {
                if adlc_base::clock::now() >= limit {
                    return Err(format!(
                        "The preview reached its time limit of {} s before it generated every mutant.",
                        LIMIT.as_secs()
                    ));
                }
                load_staged(pack, |name| read(pack, name)).map_err(|failure| {
                    format!(
                        "The mutator of pack {} did not load: {}",
                        pack.id, failure.error.message
                    )
                })
            });
            match result {
                Ok(Ok(generated)) => Some(generated),
                Ok(Err((_, reason))) => {
                    partial.get_or_insert(reason);
                    None
                }
                Err(e) => {
                    partial.get_or_insert(format!(
                        "ADLC could not generate the mutants: {}",
                        e.message
                    ));
                    None
                }
            }
        }
        Err(e) => {
            partial.get_or_insert(format!(
                "ADLC could not read the changed files: {}",
                e.message
            ));
            None
        }
    };
    let command = chosen.as_ref().map(|chosen| chosen.choice.command.as_str());
    let preview = build(
        ctx,
        Parts {
            mode: "off",
            source: Some(source),
            command,
            selection: chosen.as_ref().map(
                |Chosen {
                     choice,
                     selection,
                     selection_unavailable,
                     ..
                 }| {
                    Selection {
                        command: &choice.command,
                        kept: selection.as_ref(),
                        unavailable: selection_unavailable.as_deref(),
                        fallback: &choice.fallback,
                    }
                },
            ),
            generated: generated.as_ref(),
            baseline_ms: command.and_then(|command| baseline_ms(ctx, packs, before, base, command)),
            limit_ms: limit_ms(ctx),
            partial,
            started,
        },
    );
    let line = line(&preview);
    let _ = save(ctx, &preview);
    let _ = summary(ctx, &line);
    json!({
        "off": source,
        "preview": {
            "mutants": preview["mutants"].as_array().map_or(0, Vec::len),
            "files": preview["files"].as_array().map_or(0, Vec::len),
            "partial": preview["partial"],
            "wouldPause": preview["estimate"]["wouldPause"],
        },
    })
}

/// The saved preview of the run in `run_dir`, when it has one of this schema.
pub fn read(run_dir: &Path) -> Option<Value> {
    let bytes = std::fs::read(run_dir.join("mutation").join(FILE)).ok()?;
    let preview: Value = serde_json::from_slice(&bytes).ok()?;
    (preview["schema"] == SCHEMA).then_some(preview)
}

/// The one line that says that mutation did not run, with the preview's counts. `preview` is a
/// saved preview, or the `preview` part of the totals of an off step.
pub fn line(preview: &Value) -> String {
    let count = |field: &str| match &preview[field] {
        Value::Array(list) => list.len() as u64,
        value => value.as_u64().unwrap_or(0),
    };
    let (mutants, files) = (count("mutants"), count("files"));
    let plural = |n: u64, word: &str| {
        if n == 1 {
            format!("{n} {word}")
        } else {
            format!("{n} {word}s")
        }
    };
    let pause = match preview["estimate"]["wouldPause"]
        .as_bool()
        .or(preview["wouldPause"].as_bool())
    {
        Some(true) => ", would have paused: yes",
        Some(false) => ", would have paused: no",
        None => "",
    };
    let partial = if preview["partial"] == true {
        " (partial)"
    } else {
        ""
    };
    format!(
        "Mutation testing did not run (off). Preview{partial}: {} on {}{pause}.",
        plural(mutants, "mutant"),
        plural(files, "file")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_line_names_its_counts() {
        let mutants = |n: usize| json!(vec![json!({}); n]);
        for (name, preview, line) in [
            (
                "saved preview",
                json!({"mutants": mutants(42), "files": mutants(6), "partial": false,
                       "estimate": {"wouldPause": false}}),
                "Mutation testing did not run (off). Preview: 42 mutants on 6 files, would have paused: no.",
            ),
            (
                "one of each, would pause",
                json!({"mutants": mutants(1), "files": mutants(1),
                       "estimate": {"wouldPause": true}}),
                "Mutation testing did not run (off). Preview: 1 mutant on 1 file, would have paused: yes.",
            ),
            (
                "counts of the totals, no estimate",
                json!({"mutants": 3, "files": 2, "wouldPause": null}),
                "Mutation testing did not run (off). Preview: 3 mutants on 2 files.",
            ),
            (
                "partial",
                json!({"mutants": 0, "files": 0, "partial": true}),
                "Mutation testing did not run (off). Preview (partial): 0 mutants on 0 files.",
            ),
        ] {
            assert_eq!(super::line(&preview), line, "{name}");
        }
    }
}
