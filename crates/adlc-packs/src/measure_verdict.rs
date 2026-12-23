//! The verdict of a measurement (contract §11.2, "Measurement results and verdict").
//!
//! A pure function: result files, rules and the set of added targets in, a verdict and its
//! reasons out. No model, no command, no clock and no floating point. Rates are compared by
//! whole-number cross multiplication.
use adlc_evidence::measure::{
    BaseMode, Counts, GainScope, MAX_POOLED_CHECKS, Measurement, Overflow, Rules,
};
use std::collections::{BTreeMap, BTreeSet};

/// The result of a measurement, or of one of its reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
    Inconclusive,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Inconclusive => "inconclusive",
        }
    }
}

/// One paired trial. A side is a valid result file, or the reason that it is not.
#[derive(Debug, Clone)]
pub struct Trial {
    pub base: Result<Measurement, String>,
    pub head: Result<Measurement, String>,
}

/// What a line that is not a pass broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A result file, a trial, a target, a label set or a count is missing or cannot be compared.
    Incomplete,
    /// Skipped and errored checks over `maxSkippedRate`.
    Skips,
    /// An added target below `added.minPassRate`.
    AddedPassRate,
    /// An added target below `added.minGainPoints`.
    AddedGain,
    /// A label set of an added target that drops past `existing.maxDropPoints`, with
    /// `added.gainScope` `any`.
    AddedDrop,
    /// An existing group that drops past `existing.maxDropPoints`.
    ExistingDrop,
    /// An existing group over `existing.maxNewFailed`.
    ExistingNewFailed,
    /// A group below `head.minPassRate`.
    HeadFloor,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Incomplete => "incomplete",
            Self::Skips => "skips",
            Self::AddedPassRate => "added-pass-rate",
            Self::AddedGain => "added-gain",
            Self::AddedDrop => "added-drop",
            Self::ExistingDrop => "existing-drop",
            Self::ExistingNewFailed => "existing-new-failed",
            Self::HeadFloor => "head-floor",
        }
    }
}

/// One group, one added target or one global check, with the counts and the limit it met.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub subject: String,
    pub base: Option<Counts>,
    pub head: Option<Counts>,
    pub detail: String,
    /// `Pass` for a line that holds.
    pub outcome: Outcome,
    /// A group with too few decided checks to decide. The line is a `Pass` that the report shows.
    pub small: bool,
    /// The added target of the line. `None` for a group of all other targets, a side or a trial.
    pub target: Option<String>,
    /// The `groupBy` values of the line, in `groupBy` order. Empty for a line of no label set.
    pub groups: Vec<String>,
    /// What the line broke. Empty for a pass.
    pub kinds: Vec<Kind>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub outcome: Outcome,
    pub lines: Vec<Line>,
    /// The paired trials that the counts pool.
    pub trials: usize,
}

impl Verdict {
    /// The lines that gave the verdict: every line that is not a pass.
    pub fn reasons(&self) -> impl Iterator<Item = &Line> {
        self.lines
            .iter()
            .filter(|line| line.outcome != Outcome::Pass)
    }

    /// The groups that were reported and not decided, because a side had too few decided checks.
    pub fn reported(&self) -> impl Iterator<Item = &Line> {
        self.lines.iter().filter(|line| line.small)
    }
}

/// The verdict of `trials`, with the staging of `rules.trials`: the first trials decide, and
/// a `fail` that more trials are available for pools them and decides again.
pub fn verdict(
    rules: &Rules,
    targets: &[String],
    added: &BTreeSet<String>,
    trials: &[Trial],
) -> Verdict {
    let first = rules.trials.first as usize;
    let have = trials.len();
    let staged = evaluate(rules, targets, added, &trials[..first.min(have)], first);
    if staged.outcome == Outcome::Fail && rules.trials.on_fail > 0 && have > first {
        // A final verdict after a `fail` needs every extra trial. A missing one is a trial with
        // no result files, which is `inconclusive`.
        let upto = first + rules.trials.on_fail as usize;
        return evaluate(rules, targets, added, &trials[..upto.min(have)], upto);
    }
    staged
}

type Key = (String, BTreeMap<String, String>);
/// A gain as its numerator and denominator.
type Gain = (i128, u128);
type Pool = BTreeMap<Key, Counts>;

fn line(
    subject: impl Into<String>,
    outcome: Outcome,
    detail: impl Into<String>,
    base: Option<Counts>,
    head: Option<Counts>,
) -> Line {
    Line {
        subject: subject.into(),
        base,
        head,
        detail: detail.into(),
        outcome,
        small: false,
        target: None,
        groups: Vec::new(),
        kinds: if outcome == Outcome::Inconclusive {
            vec![Kind::Incomplete]
        } else {
            Vec::new()
        },
    }
}

impl Line {
    /// The line of `target`, or of no target, with the `groupBy` values `groups`.
    fn at(mut self, target: Option<&str>, groups: &[String]) -> Self {
        self.target = target.map(str::to_owned);
        self.groups = groups.to_vec();
        self
    }

    fn broke(mut self, kinds: Vec<Kind>) -> Self {
        self.kinds = kinds;
        self
    }
}

/// Add the counts of every trial of one side, per target and label set. `Err` names the first
/// file that does not hold up.
fn pool(rules: &Rules, side: &str, files: &[(usize, &Measurement)]) -> Result<Pool, Vec<Line>> {
    let mut pool = Pool::new();
    let mut problems = Vec::new();
    for (number, file) in files {
        for observation in &file.observations {
            if let Some(key) = rules
                .group_by
                .iter()
                .find(|key| !observation.labels.contains_key(*key))
            {
                problems.push(line(
                    format!("trial {number} {side}"),
                    Outcome::Inconclusive,
                    format!(
                        "the observation of {} has no label `{key}`, which `groupBy` names",
                        observation.target
                    ),
                    None,
                    None,
                ));
                continue;
            }
            if pool
                .entry((observation.target.clone(), observation.labels.clone()))
                .or_default()
                .add(&observation.counts)
                .is_err()
            {
                problems.push(too_large(
                    format!("trial {number} {side}"),
                    &observation.target,
                ));
            }
        }
    }
    if problems.is_empty() {
        Ok(pool)
    } else {
        Err(problems)
    }
}

fn too_large(subject: String, what: &str) -> Line {
    line(
        subject,
        Outcome::Inconclusive,
        format!(
            "the counts of {what} add up past {MAX_POOLED_CHECKS} checks, which no verdict compares. Fix the measurement command"
        ),
        None,
        None,
    )
}

fn group_name(rules: &Rules, labels: &BTreeMap<String, String>) -> String {
    if rules.group_by.is_empty() {
        return "all targets".into();
    }
    rules
        .group_by
        .iter()
        .map(|key| labels[key].as_str())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The counts of every group of one side, for the targets that `keep` selects.
fn groups(
    rules: &Rules,
    pool: &Pool,
    keep: impl Fn(&str) -> bool,
) -> Result<BTreeMap<Vec<String>, Counts>, String> {
    let mut groups: BTreeMap<Vec<String>, Counts> = BTreeMap::new();
    for ((target, labels), counts) in pool {
        if keep(target) {
            let key: Vec<String> = rules.group_by.iter().map(|k| labels[k].clone()).collect();
            let name = name_of(&key);
            groups
                .entry(key)
                .or_default()
                .add(counts)
                .map_err(|_| name)?;
        }
    }
    Ok(groups)
}

fn name_of(key: &[String]) -> String {
    if key.is_empty() {
        "all targets".into()
    } else {
        key.join(" · ")
    }
}

/// `num / den` as points of 100, with one decimal place, by integer work.
fn points(num: i128, den: u128) -> String {
    let tenths = num * 1000 / den as i128;
    let sign = if tenths < 0 { "-" } else { "" };
    let tenths = tenths.unsigned_abs();
    if tenths.is_multiple_of(10) {
        format!("{sign}{}", tenths / 10)
    } else {
        format!("{sign}{}.{}", tenths / 10, tenths % 10)
    }
}

fn rate(counts: &Counts) -> String {
    points(i128::from(counts.passed), counts.decided())
}

fn side_total(pool: &Pool) -> Result<Counts, Overflow> {
    let mut total = Counts::default();
    for counts in pool.values() {
        total.add(counts)?;
    }
    Ok(total)
}

fn evaluate(
    rules: &Rules,
    targets: &[String],
    added: &BTreeSet<String>,
    trials: &[Trial],
    expected: usize,
) -> Verdict {
    let overlay = rules.base == BaseMode::Overlay;
    let done = |lines: Vec<Line>| {
        let outcome = if lines.iter().any(|l| l.outcome == Outcome::Inconclusive) {
            Outcome::Inconclusive
        } else if lines.iter().any(|l| l.outcome == Outcome::Fail) {
            Outcome::Fail
        } else {
            Outcome::Pass
        };
        Verdict {
            outcome,
            lines,
            trials: trials.len(),
        }
    };

    // 1. Validity.
    let mut lines = Vec::new();
    for number in trials.len() + 1..=expected {
        lines.push(line(
            format!("trial {number}"),
            Outcome::Inconclusive,
            "no result files. Run the missing trial, then check again",
            None,
            None,
        ));
    }
    let mut head_files = Vec::new();
    let mut base_files = Vec::new();
    for (index, trial) in trials.iter().enumerate() {
        let number = index + 1;
        match &trial.head {
            Ok(file) => head_files.push((number, file)),
            Err(error) => lines.push(line(
                format!("trial {number} head"),
                Outcome::Inconclusive,
                error.clone(),
                None,
                None,
            )),
        }
        if overlay {
            match &trial.base {
                Ok(file) => base_files.push((number, file)),
                Err(error) => lines.push(line(
                    format!("trial {number} base"),
                    Outcome::Inconclusive,
                    error.clone(),
                    None,
                    None,
                )),
            }
        }
    }
    if !lines.is_empty() {
        return done(lines);
    }

    // 3. Pool. Done before coverage so that a missing label shows as a validity problem.
    let head = match pool(rules, "head", &head_files) {
        Ok(pool) => pool,
        Err(problems) => return done(problems),
    };
    let base = match pool(rules, "base", &base_files) {
        Ok(pool) => pool,
        Err(problems) => return done(problems),
    };

    // 2. Coverage. A side with no observation at all proves nothing.
    for (side, pool, ran) in [("head", &head, true), ("base", &base, overlay)] {
        if ran && pool.is_empty() {
            lines.push(line(
                format!("{side} side"),
                Outcome::Inconclusive,
                "no observation. The command must report at least one target",
                None,
                None,
            ));
        }
    }
    let wanted: BTreeSet<&String> = targets.iter().chain(added.iter()).collect();
    for target in wanted {
        let seen = |pool: &Pool| pool.keys().any(|(name, _)| name == target);
        for (side, pool, ran) in [("head", &head, true), ("base", &base, overlay)] {
            if ran && !seen(pool) {
                lines.push(line(
                    target.as_str(),
                    Outcome::Inconclusive,
                    format!(
                        "no observation on the {side} side. The command must report every target it was given"
                    ),
                    None,
                    None,
                ));
            }
        }
    }
    if !lines.is_empty() {
        return done(lines);
    }

    // 4. Skips.
    for (side, pool, ran) in [("base", &base, overlay), ("head", &head, true)] {
        if !ran {
            continue;
        }
        let Ok(total) = side_total(pool) else {
            lines.push(too_large(format!("skipped and errored, {side}"), side));
            return done(lines);
        };
        let lost = u128::from(total.skipped) + u128::from(total.errored);
        let over = lost * 100 > u128::from(rules.max_skipped_rate) * total.total();
        let skips = line(
            format!("skipped and errored, {side}"),
            if over {
                Outcome::Inconclusive
            } else {
                Outcome::Pass
            },
            format!(
                "{lost} of {} checks, limit {}%",
                total.total(),
                rules.max_skipped_rate
            ),
            None,
            None,
        );
        lines.push(if over {
            skips.broke(vec![Kind::Skips])
        } else {
            skips
        });
    }

    // 5. Added targets.
    // The label sets of both sides: one that a single side has proves nothing.
    let added_keys: BTreeSet<&Key> = head
        .keys()
        .chain(base.keys())
        .filter(|(target, _)| added.contains(target))
        .collect();
    let any_scope = rules.added.gain_scope == GainScope::Any;
    // With `gainScope` `any`: for each added target, whether every label set was decided, and
    // the best gain of one label set as (gain, denominator).
    let mut best: BTreeMap<&str, (bool, Option<Gain>)> = BTreeMap::new();
    for key in added_keys {
        let subject = if rules.group_by.is_empty() {
            key.0.clone()
        } else {
            format!("{} · {}", key.0, group_name(rules, &key.1))
        };
        let values: Vec<String> = rules.group_by.iter().map(|k| key.1[k].clone()).collect();
        let at = |line: Line| line.at(Some(&key.0), &values);
        let seen = best.entry(key.0.as_str()).or_insert((true, None));
        let base_counts = if overlay { base.get(key) } else { None };
        let Some(head_counts) = head.get(key) else {
            seen.0 = false;
            lines.push(at(line(
                subject,
                Outcome::Inconclusive,
                "the head side has no observation with the same labels",
                base_counts.copied(),
                None,
            )));
            continue;
        };
        if head_counts.decided() == 0 {
            seen.0 = false;
            lines.push(at(line(
                subject,
                Outcome::Inconclusive,
                "the head side decided no check",
                base_counts.copied(),
                Some(*head_counts),
            )));
            continue;
        }
        if overlay {
            let Some(base_counts) = base_counts else {
                seen.0 = false;
                lines.push(at(line(
                    subject,
                    Outcome::Inconclusive,
                    "the base side has no observation with the same labels",
                    None,
                    Some(*head_counts),
                )));
                continue;
            };
            if base_counts.decided() == 0 {
                seen.0 = false;
                lines.push(at(line(
                    subject,
                    Outcome::Inconclusive,
                    "the base side decided no check",
                    Some(*base_counts),
                    Some(*head_counts),
                )));
                continue;
            }
        }
        let (hp, hd) = (u128::from(head_counts.passed), head_counts.decided());
        let mut failed = Vec::new();
        let mut kinds = Vec::new();
        let mut notes = vec![format!("head rate {}%", rate(head_counts))];
        if let Some(min) = rules.added.min_pass_rate
            && hp * 100 < u128::from(min) * hd
        {
            failed.push(format!("head rate below {min}%"));
            kinds.push(Kind::AddedPassRate);
        }
        if let (Some(min), Some(base_counts)) = (rules.added.min_gain_points, base_counts) {
            let (bp, bd) = (u128::from(base_counts.passed), base_counts.decided());
            let gain = (hp * bd) as i128 - (bp * hd) as i128;
            let den = hd * bd;
            notes.push(format!("gain {} points", points(gain, den)));
            let short = gain * 100 < (u128::from(min) * den) as i128;
            if any_scope {
                // One label set of the target must gain. The others must not drop.
                let better = seen
                    .1
                    .is_none_or(|(g, d)| gain * d as i128 > g * den as i128);
                if better {
                    seen.1 = Some((gain, den));
                }
                if let Some(limit) = rules.existing.max_drop_points
                    && -gain * 100 > (u128::from(limit) * den) as i128
                {
                    failed.push(format!("drop {} points, limit {limit}", points(-gain, den)));
                    kinds.push(Kind::AddedDrop);
                }
            } else if short {
                failed.push(format!("gain below {min} points"));
                kinds.push(Kind::AddedGain);
            }
        }
        let detail = if failed.is_empty() {
            "ok".to_string()
        } else {
            format!("{}; {}", notes.join(", "), failed.join(", "))
        };
        lines.push(
            at(line(
                subject,
                if failed.is_empty() {
                    Outcome::Pass
                } else {
                    Outcome::Fail
                },
                detail,
                base_counts.copied(),
                Some(*head_counts),
            ))
            .broke(kinds),
        );
    }
    if any_scope && let Some(min) = rules.added.min_gain_points {
        // A target with a label set that could not be decided is already `inconclusive`.
        for (target, (decided, gain)) in best {
            let Some((gain, den)) = gain.filter(|_| decided) else {
                continue;
            };
            if gain * 100 < (u128::from(min) * den) as i128 {
                lines.push(
                    line(
                        target,
                        Outcome::Fail,
                        format!(
                            "best gain {} points of all its label sets; gain below {min} points on every label set",
                            points(gain, den)
                        ),
                        None,
                        None,
                    )
                    .at(Some(target), &[])
                    .broke(vec![Kind::AddedGain]),
                );
            }
        }
    }

    // 6. Existing groups.
    let existing = rules.existing;
    if overlay && (existing.max_drop_points.is_some() || existing.max_new_failed.is_some()) {
        let not_added = |target: &str| !added.contains(target);
        let (base_groups, head_groups) = match (
            groups(rules, &base, not_added),
            groups(rules, &head, not_added),
        ) {
            (Ok(base), Ok(head)) => (base, head),
            (Err(name), _) | (_, Err(name)) => {
                lines.push(too_large(name, "this group"));
                return done(lines);
            }
        };
        let zero_fills = existing.max_new_failed.is_some() && existing.max_drop_points.is_none();
        let keys: BTreeSet<&Vec<String>> = base_groups.keys().chain(head_groups.keys()).collect();
        for key in keys {
            let subject = name_of(key);
            let (base_counts, head_counts) = (base_groups.get(key), head_groups.get(key));
            let (b, h) = match (base_counts, head_counts) {
                (Some(b), Some(h)) => (*b, *h),
                (None, Some(h)) if zero_fills => (Counts::default(), *h),
                (Some(b), None) if zero_fills => (*b, Counts::default()),
                (b, h) => {
                    let side = if b.is_some() { "base" } else { "head" };
                    lines.push(
                        line(
                            subject,
                            Outcome::Inconclusive,
                            format!("only the {side} side has this group"),
                            b.copied(),
                            h.copied(),
                        )
                        .at(None, key),
                    );
                    continue;
                }
            };
            // A group too small for the rate rule is reported. The count rule still applies.
            let small = existing
                .min_decided
                .filter(|min| b.decided() < u128::from(*min) || h.decided() < u128::from(*min));
            let mut kinds = Vec::new();
            let mut notes = Vec::new();
            let mut small_text = None;
            if let Some(limit) = existing.max_drop_points {
                if let Some(min) = small {
                    let drop = if b.decided() > 0 && h.decided() > 0 {
                        let drop = (u128::from(b.passed) * h.decided()) as i128
                            - (u128::from(h.passed) * b.decided()) as i128;
                        format!(", drop {} points", points(drop, b.decided() * h.decided()))
                    } else {
                        String::new()
                    };
                    small_text = Some(format!(
                        "too small to decide: {} and {} decided checks, minimum {min}{drop}",
                        b.decided(),
                        h.decided()
                    ));
                } else {
                    if b.decided() == 0 || h.decided() == 0 {
                        lines.push(
                            line(
                                subject,
                                Outcome::Inconclusive,
                                "a side decided no check",
                                Some(b),
                                Some(h),
                            )
                            .at(None, key),
                        );
                        continue;
                    }
                    let (bp, bd) = (u128::from(b.passed), b.decided());
                    let (hp, hd) = (u128::from(h.passed), h.decided());
                    let drop = (bp * hd) as i128 - (hp * bd) as i128;
                    let den = bd * hd;
                    notes.push(format!("drop {} points, limit {limit}", points(drop, den)));
                    if drop * 100 > (u128::from(limit) * den) as i128 {
                        kinds.push(Kind::ExistingDrop);
                    }
                }
            }
            if let Some(limit) = existing.max_new_failed {
                let new = i128::from(h.failed) - i128::from(b.failed);
                notes.push(format!(
                    "failed {} → {}, {new} new, limit {limit}",
                    b.failed, h.failed
                ));
                if new > i128::from(limit) {
                    kinds.push(Kind::ExistingNewFailed);
                }
            }
            let failed = !kinds.is_empty();
            let mut out = line(
                subject,
                if failed { Outcome::Fail } else { Outcome::Pass },
                if failed {
                    notes.join("; ")
                } else {
                    small_text.clone().unwrap_or_else(|| "ok".to_string())
                },
                Some(b),
                Some(h),
            )
            .at(None, key)
            .broke(kinds);
            out.small = small_text.is_some() && !failed;
            lines.push(out);
        }
    }

    // 6b. Head floor.
    if let Some(floor) = rules.head_min_pass_rate {
        let head_groups = match groups(rules, &head, |_| true) {
            Ok(found) => found,
            Err(name) => {
                lines.push(too_large(name, "this group"));
                return done(lines);
            }
        };
        for (key, counts) in head_groups {
            let subject = name_of(&key);
            if counts.decided() == 0 {
                lines.push(
                    line(
                        subject,
                        Outcome::Inconclusive,
                        "the head side decided no check",
                        None,
                        Some(counts),
                    )
                    .at(None, &key),
                );
                continue;
            }
            let below = u128::from(counts.passed) * 100 < u128::from(floor) * counts.decided();
            lines.push(
                line(
                    subject,
                    if below { Outcome::Fail } else { Outcome::Pass },
                    if below {
                        format!("head rate {}%, minimum {floor}%", rate(&counts))
                    } else {
                        "ok".to_string()
                    },
                    None,
                    Some(counts),
                )
                .at(None, &key)
                .broke(if below { vec![Kind::HeadFloor] } else { vec![] }),
            );
        }
    }

    done(lines)
}
