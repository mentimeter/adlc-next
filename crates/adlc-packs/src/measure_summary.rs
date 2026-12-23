//! The owner's view of a measurement that did not pass (contract §11.2, "The `measure` step").
//!
//! A pure function of the reasons of a verdict: one plain lead line, then a Markdown table for
//! each added target and leading `groupBy` values. Rows with the same counts and the same reason
//! join into one row. Targets and labels come from a repository's command, so they show in code
//! spans with `|` escaped and control characters removed.
use crate::measure_verdict::{Kind, Line, Outcome, Verdict};
use adlc_evidence::measure::Counts;
use std::collections::BTreeMap;

/// The most items that one joined row names. The rest show as a count.
pub const NAMED_ITEMS: usize = 3;
/// The most rows of one table. The rest show as a count.
pub const MAX_ROWS: usize = 15;

/// The lead line of an added target that passes on the base too.
pub const PASSES_ON_BASE: &str =
    "An added target passes on the base too, so it does not prove the change.";
/// The lead line of a measurement that could not decide, for a cause other than skips.
pub const INCOMPLETE: &str = "The measurement result is incomplete, so it cannot decide.";

/// The lead line and the tables of a verdict that is not a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub lead: String,
    /// Markdown. Empty for a verdict with no reason.
    pub table: String,
}

/// The summary of `verdict`, for a practice with the `groupBy` keys `group_by`.
pub fn summary(verdict: &Verdict, group_by: &[String]) -> Summary {
    let reasons: Vec<&Line> = verdict.reasons().collect();
    Summary {
        lead: lead(&reasons),
        table: table(&reasons, group_by),
    }
}

/// One plain sentence that says what failed and what it means.
pub fn lead(reasons: &[&Line]) -> String {
    let kinds: Vec<Kind> = {
        let mut kinds: Vec<Kind> = reasons
            .iter()
            .flat_map(|line| line.kinds.iter().copied())
            .collect();
        kinds.sort();
        kinds.dedup();
        kinds
    };
    if reasons
        .iter()
        .any(|line| line.outcome == Outcome::Inconclusive)
    {
        return if kinds == [Kind::Skips] {
            "Too many checks were skipped or errored, so the measurement cannot decide.".into()
        } else {
            INCOMPLETE.into()
        };
    }
    match kinds.as_slice() {
        [] => "The measurement passed.".into(),
        [Kind::AddedGain] if reasons.iter().all(|line| passes_on_base(line)) => {
            PASSES_ON_BASE.into()
        }
        [Kind::AddedGain] => {
            "An added target does not gain enough from the base to the branch, so it does not prove the change.".into()
        }
        [Kind::AddedPassRate] => {
            "An added target passes less often on the branch than the minimum pass rate.".into()
        }
        [Kind::AddedDrop] => "A check of an added target dropped on the branch.".into(),
        [Kind::ExistingDrop] | [Kind::ExistingNewFailed] | [Kind::ExistingDrop, Kind::ExistingNewFailed] => {
            "Existing checks dropped on the branch.".into()
        }
        [Kind::HeadFloor] => "The branch pass rate is below the minimum.".into(),
        _ => "The measurement failed for more than one reason.".into(),
    }
}

/// Whether the base passes every decided check of a line. A line of a whole added target has no
/// counts: the base side passed when its best gain is not above zero.
fn passes_on_base(line: &Line) -> bool {
    match line.base {
        Some(base) => base.decided() > 0 && u128::from(base.passed) == base.decided(),
        None => {
            line.detail.starts_with("best gain 0 points") || line.detail.starts_with("best gain -")
        }
    }
}

/// `text` for a Markdown code span in a table cell.
pub fn code(text: &str) -> String {
    format!("`{}`", cell(&text.replace('`', "'")))
}

/// `text` for a Markdown table cell: no control characters, no line breaks and `|` escaped.
pub fn cell(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .replace('|', "\\|")
}

/// `passed/decided`, and the skipped and errored counts when they are not zero.
fn counts(counts: Option<&Counts>) -> String {
    let Some(c) = counts else {
        return "none".into();
    };
    let mut text = format!("{}/{}", c.passed, c.decided());
    let mut lost = Vec::new();
    if c.skipped > 0 {
        lost.push(format!("{} skipped", c.skipped));
    }
    if c.errored > 0 {
        lost.push(format!("{} errored", c.errored));
    }
    if !lost.is_empty() {
        text.push_str(&format!(" ({})", lost.join(", ")));
    }
    text
}

/// The items of one row: up to [`NAMED_ITEMS`] names, then a count of the rest.
fn items(names: &[&str]) -> String {
    let shown: Vec<String> = names.iter().take(NAMED_ITEMS).map(|n| code(n)).collect();
    let rest = names.len().saturating_sub(NAMED_ITEMS);
    match (shown.len(), rest) {
        (_, 0) if shown.len() > 1 => {
            let (last, first) = shown.split_last().expect("two or more");
            format!("{} and {last}", first.join(", "))
        }
        (_, 0) => shown.concat(),
        (_, 1) => format!("{} and 1 other", shown.join(", ")),
        (_, rest) => format!("{} and {rest} others", shown.join(", ")),
    }
}

/// The tables of `reasons`: one for each added target and leading `groupBy` values, in the order
/// of the reasons. The first column holds the last `groupBy` value, or the subject of a line
/// with no label set. Rows with the same counts and reason join, and the rows with the fewest
/// items come first.
pub fn table(reasons: &[&Line], group_by: &[String]) -> String {
    type Section<'a> = (Option<&'a str>, &'a [String]);
    let mut order: Vec<Section> = Vec::new();
    let mut sections: BTreeMap<usize, Vec<&Line>> = BTreeMap::new();
    for line in reasons {
        let prefix = match line.groups.split_last() {
            Some((_, prefix)) => prefix,
            None => &[][..],
        };
        let key = (line.target.as_deref(), prefix);
        let index = order.iter().position(|k| *k == key).unwrap_or_else(|| {
            order.push(key);
            order.len() - 1
        });
        sections.entry(index).or_default().push(line);
    }
    let mut out = Vec::new();
    for (index, lines) in sections {
        let (target, prefix) = order[index];
        let mut title: Vec<String> = target.map(code).into_iter().collect();
        title.extend(prefix.iter().map(|value| code(value)));
        let mut text = String::new();
        if !title.is_empty() {
            text.push_str(&format!("{}\n\n", title.join(" · ")));
        }
        let grouped = lines.iter().all(|line| !line.groups.is_empty());
        let first = if grouped {
            group_by.last().map_or("Check".to_string(), |key| cell(key))
        } else {
            "Check".to_string()
        };
        text.push_str(&format!(
            "| {first} | Base | Branch | Reason |\n|---|---|---|---|\n"
        ));
        // Rows join by counts and reason, in the order of their first line.
        let mut rows: Vec<(String, String, String, Vec<&str>)> = Vec::new();
        for line in &lines {
            let name = match (line.groups.last(), &line.target) {
                (Some(value), _) => value.as_str(),
                (None, Some(target)) if line.subject == *target => target.as_str(),
                (None, _) => line.subject.as_str(),
            };
            let key = (
                counts(line.base.as_ref()),
                counts(line.head.as_ref()),
                cell(&line.detail),
            );
            match rows
                .iter_mut()
                .find(|(b, h, d, _)| (b, h, d) == (&key.0, &key.1, &key.2))
            {
                Some(row) => row.3.push(name),
                None => rows.push((key.0, key.1, key.2, vec![name])),
            }
        }
        rows.sort_by_key(|row| row.3.len());
        let more = rows.len().saturating_sub(MAX_ROWS);
        for (base, head, detail, names) in rows.iter().take(MAX_ROWS) {
            text.push_str(&format!(
                "| {} | {base} | {head} | {detail} |\n",
                items(names)
            ));
        }
        if more > 0 {
            text.push_str(&format!("\nAnd {more} more rows.\n"));
        }
        out.push(text.trim_end().to_owned());
    }
    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure_verdict::{Trial, verdict};
    use adlc_evidence::measure::{Measurement, Rules};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    fn obs(target: &str, labels: &[(&str, &str)], counts: [u64; 4]) -> Value {
        let labels: serde_json::Map<String, Value> = labels
            .iter()
            .map(|(k, v)| ((*k).to_owned(), json!(v)))
            .collect();
        json!({"target": target, "labels": labels, "passed": counts[0], "failed": counts[1], "skipped": counts[2], "errored": counts[3]})
    }

    fn file(observations: &[Value]) -> Result<Measurement, String> {
        Measurement::parse(
            &json!({"schema": "adlc.measurement/1", "observations": observations}).to_string(),
        )
    }

    /// The summary of one trial of `base` and `head` under `rules`, with `added` targets.
    fn summed(rules: Value, added: &[&str], base: &[Value], head: &[Value]) -> Summary {
        let rules = Rules::parse(&rules).unwrap();
        let added: BTreeSet<String> = added.iter().map(|t| (*t).to_owned()).collect();
        let trials = [Trial {
            base: file(base),
            head: file(head),
        }];
        summary(&verdict(&rules, &[], &added, &trials), &rules.group_by)
    }

    fn metric(target: &str, name: &str, counts: [u64; 4]) -> Value {
        obs(target, &[("surface", "alpha"), ("metric", name)], counts)
    }

    fn added_rules() -> Value {
        json!({"groupBy": ["surface", "metric"], "thresholds": {"added": {"minPassRate": 80, "minGainPoints": 50}}})
    }

    /// The table rows of a summary, without the header lines.
    fn rows(summary: &Summary) -> Vec<String> {
        summary
            .table
            .lines()
            .filter(|line| line.starts_with("| ") && !line.starts_with("| metric"))
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn identical_rows_join_and_an_outlier_comes_first() {
        let t = "scenario:check-a";
        let names: Vec<String> = (1..=15).map(|n| format!("baseline-{n}")).collect();
        // (name, the counts of baseline-1 on the base and the head, lead, rows)
        type Case<'a> = (&'a str, [u64; 4], [u64; 4], &'a str, &'a [&'a str]);
        let cases: &[Case] = &[
            (
                "fifteen equal checks",
                [3, 0, 0, 0],
                [3, 0, 0, 0],
                "An added target passes on the base too, so it does not prove the change.",
                &[
                    "| `baseline-1`, `baseline-10`, `baseline-11` and 12 others | 3/3 | 3/3 | head rate 100%, gain 0 points; gain below 50 points |",
                ],
            ),
            (
                "one outlier",
                [0, 3, 0, 0],
                [1, 2, 0, 0],
                "The measurement failed for more than one reason.",
                &[
                    "| `baseline-1` | 0/3 | 1/3 | head rate 33.3%, gain 33.3 points; head rate below 80%, gain below 50 points |",
                    "| `baseline-10`, `baseline-11`, `baseline-12` and 11 others | 3/3 | 3/3 | head rate 100%, gain 0 points; gain below 50 points |",
                ],
            ),
        ];
        for (name, first_base, first_head, lead, want) in cases {
            let side = |first: [u64; 4]| -> Vec<Value> {
                names
                    .iter()
                    .enumerate()
                    .map(|(i, n)| metric(t, n, if i == 0 { first } else { [3, 0, 0, 0] }))
                    .collect()
            };
            let got = summed(added_rules(), &[t], &side(*first_base), &side(*first_head));
            assert_eq!(got.lead, *lead, "{name}");
            assert_eq!(rows(&got), *want, "{name}: {}", got.table);
            assert!(
                got.table
                    .starts_with("`scenario:check-a` · `alpha`\n\n| metric |"),
                "{name}: {}",
                got.table
            );
        }
    }

    #[test]
    fn every_kind_of_reason_renders_one_lead_and_clean_rows() {
        let drop = json!({"groupBy": ["surface", "metric"], "thresholds": {"existing": {"maxDropPoints": 5, "maxNewFailed": 0}, "maxSkippedRate": 50}});
        let floor = json!({"base": "none", "groupBy": ["surface", "metric"], "thresholds": {"head": {"minPassRate": 90}, "maxSkippedRate": 50}});
        let flat = json!({"thresholds": {"existing": {"maxDropPoints": 5}}});
        let rate =
            json!({"groupBy": ["surface", "metric"], "thresholds": {"added": {"minPassRate": 80}}});
        let skips =
            json!({"groupBy": ["surface"], "thresholds": {"existing": {"maxDropPoints": 5}}});
        let a = |counts| {
            obs(
                "scenario:a",
                &[("surface", "alpha"), ("metric", "gamma")],
                counts,
            )
        };
        // (name, rules, added, base, head, lead, a part of the table, a part that must not show)
        type Case<'a> = (
            &'a str,
            Value,
            Vec<&'a str>,
            Vec<Value>,
            Vec<Value>,
            &'a str,
            &'a str,
            &'a str,
        );
        let cases: Vec<Case> = vec![
            (
                "existing drop and new failures",
                drop.clone(),
                vec![],
                vec![a([20, 0, 1, 0])],
                vec![a([14, 6, 0, 2])],
                "Existing checks dropped on the branch.",
                "| `gamma` | 20/20 (1 skipped) | 14/20 (2 errored) | drop 30 points, limit 5; failed 0 → 6, 6 new, limit 0 |",
                "",
            ),
            (
                "head floor with base none",
                floor,
                vec![],
                vec![],
                vec![a([8, 2, 0, 0])],
                "The branch pass rate is below the minimum.",
                "| `gamma` | none | 8/10 | head rate 80%, minimum 90% |",
                "",
            ),
            (
                "empty groupBy",
                flat.clone(),
                vec![],
                vec![a([10, 0, 0, 0])],
                vec![a([5, 5, 0, 0])],
                "Existing checks dropped on the branch.",
                "| Check | Base | Branch | Reason |\n|---|---|---|---|\n| `all targets` | 10/10 | 5/10 | drop 50 points, limit 5 |",
                "",
            ),
            (
                "skips over the limit",
                skips,
                vec![],
                vec![obs("scenario:a", &[("surface", "alpha")], [1, 0, 1, 0])],
                vec![obs("scenario:a", &[("surface", "alpha")], [1, 0, 0, 0])],
                "Too many checks were skipped or errored, so the measurement cannot decide.",
                "| `skipped and errored, base` | none | none | 1 of 2 checks, limit 0% |",
                "head",
            ),
            (
                "no observation on the head side",
                flat.clone(),
                vec![],
                vec![a([1, 0, 0, 0])],
                vec![],
                "The measurement result is incomplete, so it cannot decide.",
                "| Check | Base | Branch | Reason |\n|---|---|---|---|\n| `head side` | none | none | no observation. The command must report at least one target |",
                "",
            ),
            (
                "added target below the pass rate",
                rate,
                vec!["scenario:new"],
                vec![metric("scenario:new", "m", [0, 3, 0, 0])],
                vec![metric("scenario:new", "m", [1, 2, 0, 0])],
                "An added target passes less often on the branch than the minimum pass rate.",
                "| `m` | 0/3 | 1/3 | head rate 33.3%; head rate below 80% |",
                "",
            ),
            (
                "unsafe added target",
                added_rules(),
                vec!["t|`x`"],
                vec![metric("t|`x`", "m|1", [3, 0, 0, 0])],
                vec![metric("t|`x`", "m|1", [3, 0, 0, 0])],
                "An added target passes on the base too, so it does not prove the change.",
                "`t\\|'x'` · `alpha`\n\n| metric | Base | Branch | Reason |\n|---|---|---|---|\n| `m\\|1` | 3/3 | 3/3 |",
                "",
            ),
        ];
        for (name, rules, added, base, head, lead, part, absent) in cases {
            let got = summed(rules, &added, &base, &head);
            assert_eq!(got.lead, lead, "{name}");
            assert!(got.table.contains(part), "{name}: {}", got.table);
            if !absent.is_empty() {
                assert!(!got.table.contains(absent), "{name}: {}", got.table);
            }
        }
    }

    #[test]
    fn a_long_table_caps_its_rows() {
        let t = "scenario:many";
        let side = |head: bool| -> Vec<Value> {
            (0..20)
                .map(|n| {
                    let passed = if head { n % 20 } else { 19 };
                    metric(t, &format!("m{n:02}"), [passed, 19 - passed.min(19), 0, 0])
                })
                .collect()
        };
        let got = summed(added_rules(), &[t], &side(false), &side(true));
        assert_eq!(rows(&got).len(), MAX_ROWS, "{}", got.table);
        assert!(got.table.ends_with("And 5 more rows."), "{}", got.table);
    }
}
