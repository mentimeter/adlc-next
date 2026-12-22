//! The result file and the thresholds of a measurement (contract §11.2, "Measurement results
//! and verdict").
//!
//! A repository's measurement command writes counts. The core never reads a score: it reads
//! whole numbers and compares them with whole-number thresholds. Nothing here knows what a
//! target or a label means.
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The schema of a result file.
pub const MEASUREMENT_SCHEMA: &str = "adlc.measurement/1";
/// The most bytes of one result file.
pub const MAX_RESULT_BYTES: usize = 8 * 1024 * 1024;
/// The most observations of one result file.
pub const MAX_OBSERVATIONS: usize = 100_000;
/// The most findings of one observation.
pub const MAX_FINDINGS: usize = 50;
/// The most characters of a target, a label key or a label value.
pub const MAX_NAME_CHARS: usize = 128;
/// The most keys of `groupBy`.
pub const MAX_GROUP_KEYS: usize = 8;
/// The most trials of one kind.
pub const MAX_TRIALS: u64 = 10;

/// The counts of one observation, or the sum of several.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: u64,
    pub failed: u64,
    pub skipped: u64,
    pub errored: u64,
}

/// The most checks that pooled counts may hold on one side of one group. Past it the verdict
/// is `inconclusive`: below it, every product that the verdict forms from two sums and a
/// limit of at most 100 stays within 128 bits.
pub const MAX_POOLED_CHECKS: u128 = 1 << 56;

/// Counts that cannot be added: a count overflows, or the total passes [`MAX_POOLED_CHECKS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overflow;

impl Counts {
    /// The checks that gave a pass or a fail.
    pub fn decided(&self) -> u128 {
        u128::from(self.passed) + u128::from(self.failed)
    }

    /// All four counts.
    pub fn total(&self) -> u128 {
        self.decided() + u128::from(self.skipped) + u128::from(self.errored)
    }

    /// Adds `other`. `Err` when a count overflows or the total passes [`MAX_POOLED_CHECKS`]; the
    /// counts are then not valid for any comparison.
    pub fn add(&mut self, other: &Counts) -> Result<(), Overflow> {
        let sum = |a: u64, b: u64| a.checked_add(b).ok_or(Overflow);
        let next = Counts {
            passed: sum(self.passed, other.passed)?,
            failed: sum(self.failed, other.failed)?,
            skipped: sum(self.skipped, other.skipped)?,
            errored: sum(self.errored, other.errored)?,
        };
        if next.total() > MAX_POOLED_CHECKS {
            return Err(Overflow);
        }
        *self = next;
        Ok(())
    }
}

/// A finding that the command passes on as data. It never changes a verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub path: String,
    pub line: u64,
    pub rule: String,
    pub message: String,
}

/// The counts for one target and one set of labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub target: String,
    pub labels: BTreeMap<String, String>,
    pub counts: Counts,
    pub findings: Vec<Finding>,
}

/// A valid result file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Measurement {
    pub observations: Vec<Observation>,
    /// The cost that the command reports. The core shows it and never trusts it as a limit.
    pub usd: Option<f64>,
}

fn invalid(what: &str) -> String {
    format!(
        "{what}. Fix the measurement command so that it writes a valid `{MEASUREMENT_SCHEMA}` file."
    )
}

fn only_keys(object: &Map<String, Value>, allowed: &[&str], what: &str) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(invalid(&format!("{what} has the unknown key `{key}`")));
        }
    }
    Ok(())
}

fn name(value: &Value, what: &str) -> Result<String, String> {
    let text = value
        .as_str()
        .ok_or_else(|| invalid(&format!("{what} must be a string")))?;
    if text.is_empty()
        || text.chars().count() > MAX_NAME_CHARS
        || text.chars().any(|c| c.is_control())
    {
        return Err(invalid(&format!(
            "{what} must have 1 to {MAX_NAME_CHARS} characters and no control character"
        )));
    }
    Ok(text.to_owned())
}

fn count(object: &Map<String, Value>, key: &str, what: &str) -> Result<u64, String> {
    object.get(key).and_then(Value::as_u64).ok_or_else(|| {
        invalid(&format!(
            "{what}.{key} must be a whole number, zero or more"
        ))
    })
}

fn finding(value: &Value, what: &str) -> Result<Finding, String> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid(&format!("{what} must be an object")))?;
    only_keys(object, &["path", "line", "rule", "message"], what)?;
    let text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| invalid(&format!("{what}.{key} must be a string")))
    };
    Ok(Finding {
        path: text("path")?,
        line: count(object, "line", what)?,
        rule: text("rule")?,
        message: text("message")?,
    })
}

fn observation(value: &Value, index: usize) -> Result<Observation, String> {
    let what = format!("observations[{index}]");
    let object = value
        .as_object()
        .ok_or_else(|| invalid(&format!("{what} must be an object")))?;
    only_keys(
        object,
        &[
            "target", "labels", "passed", "failed", "skipped", "errored", "findings",
        ],
        &what,
    )?;
    let target = name(
        object.get("target").unwrap_or(&Value::Null),
        &format!("{what}.target"),
    )?;
    let labels = object
        .get("labels")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid(&format!("{what}.labels must be an object")))?;
    let mut parsed = BTreeMap::new();
    for (key, value) in labels {
        let key = name(&Value::String(key.clone()), &format!("{what} label key"))?;
        parsed.insert(key.clone(), name(value, &format!("{what}.labels.{key}"))?);
    }
    let mut findings = Vec::new();
    if let Some(list) = object.get("findings") {
        let list = list
            .as_array()
            .ok_or_else(|| invalid(&format!("{what}.findings must be a list")))?;
        if list.len() > MAX_FINDINGS {
            return Err(invalid(&format!(
                "{what}.findings has more than {MAX_FINDINGS} entries"
            )));
        }
        for (i, entry) in list.iter().enumerate() {
            findings.push(finding(entry, &format!("{what}.findings[{i}]"))?);
        }
    }
    Ok(Observation {
        target,
        labels: parsed,
        counts: Counts {
            passed: count(object, "passed", &what)?,
            failed: count(object, "failed", &what)?,
            skipped: count(object, "skipped", &what)?,
            errored: count(object, "errored", &what)?,
        },
        findings,
    })
}

impl Measurement {
    /// Read a result file. An unknown key, a missing key or a wrong type is an error.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > MAX_RESULT_BYTES {
            return Err(invalid("the result file is over 8 MiB"));
        }
        let value: Value = serde_json::from_str(text)
            .map_err(|error| invalid(&format!("the result file is not valid JSON ({error})")))?;
        let object = value
            .as_object()
            .ok_or_else(|| invalid("the result file must be a JSON object"))?;
        only_keys(
            object,
            &["schema", "observations", "usage"],
            "the result file",
        )?;
        if object.get("schema").and_then(Value::as_str) != Some(MEASUREMENT_SCHEMA) {
            return Err(invalid(&format!(
                "the result file must have the schema `{MEASUREMENT_SCHEMA}`"
            )));
        }
        let list = object
            .get("observations")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("`observations` must be a list"))?;
        if list.len() > MAX_OBSERVATIONS {
            return Err(invalid(&format!(
                "the result file has more than {MAX_OBSERVATIONS} observations"
            )));
        }
        let observations = list
            .iter()
            .enumerate()
            .map(|(index, value)| observation(value, index))
            .collect::<Result<Vec<_>, _>>()?;
        let usd = match object.get("usage") {
            None => None,
            Some(usage) => {
                let usage = usage
                    .as_object()
                    .ok_or_else(|| invalid("`usage` must be an object"))?;
                only_keys(usage, &["usd"], "`usage`")?;
                let usd = usage
                    .get("usd")
                    .and_then(Value::as_f64)
                    .filter(|usd| usd.is_finite() && *usd >= 0.0)
                    .ok_or_else(|| invalid("`usage.usd` must be a number, zero or more"))?;
                Some(usd)
            }
        };
        Ok(Self { observations, usd })
    }
}

/// Which sides a measurement runs (contract §11.2, "Measurement results and verdict").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseMode {
    /// Both sides run, and thresholds compare them.
    Overlay,
    /// The head side only.
    None,
}

/// The limits on existing groups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExistingLimits {
    pub max_drop_points: Option<u64>,
    pub max_new_failed: Option<u64>,
    /// A group with fewer decided checks than this on either side is reported, not decided, by
    /// the `maxDropPoints` rule. The count and the added rules ignore it.
    pub min_decided: Option<u64>,
}

/// The label sets of an added target that `added.minGainPoints` applies to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GainScope {
    /// Every label set must gain.
    #[default]
    All,
    /// At least one label set must gain. The others must not drop.
    Any,
}

/// The limits on added targets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AddedLimits {
    pub min_pass_rate: Option<u64>,
    pub min_gain_points: Option<u64>,
    pub gain_scope: GainScope,
}

/// The paired trials of one measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trials {
    pub first: u64,
    pub on_fail: u64,
}

/// What `measure.base`, `measure.groupBy`, `measure.thresholds` and `measure.trials` say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub base: BaseMode,
    pub group_by: Vec<String>,
    pub existing: ExistingLimits,
    pub added: AddedLimits,
    pub head_min_pass_rate: Option<u64>,
    pub max_skipped_rate: u64,
    pub trials: Trials,
}

/// The keys that `--set` takes.
pub const SETTABLE: &[&str] = &[
    "existing.maxDropPoints",
    "existing.maxNewFailed",
    "existing.minDecided",
    "added.minPassRate",
    "added.minGainPoints",
    "head.minPassRate",
    "maxSkippedRate",
    "trials.first",
    "trials.onFail",
];

fn rules_error(what: &str) -> String {
    format!("measure {what}. Fix the practice in the pack file, then run the command again.")
}

fn limit(
    object: &Map<String, Value>,
    key: &str,
    max: u64,
    what: &str,
) -> Result<Option<u64>, String> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => match value.as_u64() {
            Some(number) if number <= max => Ok(Some(number)),
            _ => Err(rules_error(&format!(
                "`{what}.{key}` must be a whole number from 0 to {max}"
            ))),
        },
    }
}

fn section<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    keys: &[&str],
) -> Result<Option<&'a Map<String, Value>>, String> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let section = value
        .as_object()
        .ok_or_else(|| rules_error(&format!("`{key}` must be an object")))?;
    for found in section.keys() {
        if !keys.contains(&found.as_str()) {
            return Err(rules_error(&format!(
                "`{key}` has the unknown key `{found}`. Its keys are {}",
                keys.join(", ")
            )));
        }
    }
    Ok(Some(section))
}

impl Rules {
    /// Read the rule keys of a practice's `measure` object. The other keys of `measure` are not
    /// read here.
    pub fn parse(measure: &Value) -> Result<Self, String> {
        let object = measure
            .as_object()
            .ok_or_else(|| rules_error("must be an object"))?;
        let base = match object.get("base") {
            None => BaseMode::Overlay,
            Some(value) => match value.as_str() {
                Some("overlay") => BaseMode::Overlay,
                Some("none") => BaseMode::None,
                _ => return Err(rules_error("`base` must be `overlay` or `none`")),
            },
        };
        let group_by = match object.get("groupBy") {
            None => Vec::new(),
            Some(value) => {
                let keys: Vec<String> = value
                    .as_array()
                    .and_then(|list| {
                        list.iter()
                            .map(|key| key.as_str().map(str::to_owned))
                            .collect()
                    })
                    .ok_or_else(|| rules_error("`groupBy` must be a list of label keys"))?;
                let mut sorted = keys.clone();
                sorted.sort();
                sorted.dedup();
                if keys.len() > MAX_GROUP_KEYS
                    || sorted.len() != keys.len()
                    || keys.iter().any(|key| {
                        key.is_empty()
                            || key.chars().count() > MAX_NAME_CHARS
                            || key.chars().any(|c| c.is_control())
                    })
                {
                    return Err(rules_error(&format!(
                        "`groupBy` must hold at most {MAX_GROUP_KEYS} different label keys"
                    )));
                }
                keys
            }
        };
        let thresholds = object
            .get("thresholds")
            .and_then(Value::as_object)
            .ok_or_else(|| rules_error("needs a `thresholds` object"))?;
        for found in thresholds.keys() {
            if !["existing", "added", "head", "maxSkippedRate"].contains(&found.as_str()) {
                return Err(rules_error(&format!(
                    "`thresholds` has the unknown key `{found}`. Its keys are existing, added, head, maxSkippedRate"
                )));
            }
        }
        let existing = section(
            thresholds,
            "existing",
            &["maxDropPoints", "maxNewFailed", "minDecided"],
        )?;
        let added = section(
            thresholds,
            "added",
            &["minPassRate", "minGainPoints", "gainScope"],
        )?;
        let gain_scope = match added.and_then(|added| added.get("gainScope")) {
            None => GainScope::All,
            Some(value) => match value.as_str() {
                Some("all") => GainScope::All,
                Some("any") => GainScope::Any,
                _ => return Err(rules_error("`added.gainScope` must be `all` or `any`")),
            },
        };
        let head = section(thresholds, "head", &["minPassRate"])?;
        let read = |object: Option<&Map<String, Value>>, key, max, what| {
            object
                .map(|o| limit(o, key, max, what))
                .transpose()
                .map(Option::flatten)
        };
        let mut rules = Self {
            base,
            group_by,
            existing: ExistingLimits {
                max_drop_points: read(existing, "maxDropPoints", 100, "existing")?,
                max_new_failed: read(existing, "maxNewFailed", u64::from(u32::MAX), "existing")?,
                min_decided: read(existing, "minDecided", u64::from(u32::MAX), "existing")?,
            },
            added: AddedLimits {
                min_pass_rate: read(added, "minPassRate", 100, "added")?,
                min_gain_points: read(added, "minGainPoints", 100, "added")?,
                gain_scope,
            },
            head_min_pass_rate: read(head, "minPassRate", 100, "head")?,
            max_skipped_rate: limit(thresholds, "maxSkippedRate", 100, "thresholds")?.unwrap_or(0),
            trials: Trials {
                first: 1,
                on_fail: 0,
            },
        };
        if let Some(trials) = section(object, "trials", &["first", "onFail"])? {
            if let Some(first) = limit(trials, "first", MAX_TRIALS, "trials")? {
                rules.trials.first = first;
            }
            if let Some(on_fail) = limit(trials, "onFail", MAX_TRIALS, "trials")? {
                rules.trials.on_fail = on_fail;
            }
        }
        rules.check()?;
        Ok(rules)
    }

    /// The rules that hold for every set of values, also after `--set`.
    pub fn check(&self) -> Result<(), String> {
        if self.trials.first == 0 {
            return Err(rules_error("`trials.first` must be at least 1"));
        }
        let limits = self.existing.max_drop_points.is_some()
            || self.existing.max_new_failed.is_some()
            || self.added != AddedLimits::default()
            || self.head_min_pass_rate.is_some();
        if !limits {
            return Err(rules_error(
                "needs at least one limit under `thresholds` (`existing`, `added` or `head`). Without one, no result could fail",
            ));
        }
        if self.base == BaseMode::None
            && (self.existing != ExistingLimits::default() || self.added.min_gain_points.is_some())
        {
            return Err(rules_error(
                "has `base` set to `none`, so no base side exists to compare. Remove `existing` and `added.minGainPoints`, or set `base` to `overlay`",
            ));
        }
        if self.added.gain_scope == GainScope::Any && self.added.min_gain_points.is_none() {
            return Err(rules_error(
                "has `added.gainScope` set to `any` without `added.minGainPoints`. The scope applies to the gain rule only. Add `added.minGainPoints`, or remove `added.gainScope`",
            ));
        }
        if self.existing.min_decided.is_some() && self.existing.max_drop_points.is_none() {
            return Err(rules_error(
                "has `existing.minDecided` without `existing.maxDropPoints`. The minimum applies to the drop rule only. Add `existing.maxDropPoints`, or remove `existing.minDecided`",
            ));
        }
        Ok(())
    }

    /// Change one value, as `--set key=value` does. `key` is one of [`SETTABLE`].
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let number: u64 = value.parse().map_err(|_| {
            format!("--set {key}={value} needs a whole number. Use, for example, --set {key}=3.")
        })?;
        let range = |max: u64| {
            if number > max {
                Err(format!(
                    "--set {key}={value} is out of range. Use a whole number from 0 to {max}."
                ))
            } else {
                Ok(number)
            }
        };
        match key {
            "existing.maxDropPoints" => self.existing.max_drop_points = Some(range(100)?),
            "existing.maxNewFailed" => {
                self.existing.max_new_failed = Some(range(u64::from(u32::MAX))?)
            }
            "existing.minDecided" => self.existing.min_decided = Some(range(u64::from(u32::MAX))?),
            "added.minPassRate" => self.added.min_pass_rate = Some(range(100)?),
            "added.minGainPoints" => self.added.min_gain_points = Some(range(100)?),
            "head.minPassRate" => self.head_min_pass_rate = Some(range(100)?),
            "maxSkippedRate" => self.max_skipped_rate = range(100)?,
            "trials.first" => self.trials.first = range(MAX_TRIALS)?,
            "trials.onFail" => self.trials.on_fail = range(MAX_TRIALS)?,
            _ => {
                return Err(format!(
                    "--set does not take the key `{key}`. The keys are {}.",
                    SETTABLE.join(", ")
                ));
            }
        }
        self.check()
            .map_err(|error| format!("--set {key}={value}: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn result(extra: &str) -> String {
        format!(
            r#"{{"schema":"adlc.measurement/1","observations":[{{"target":"t:a","labels":{{"k":"v"}},"passed":1,"failed":0,"skipped":0,"errored":0{extra}}}]}}"#
        )
    }

    #[test]
    fn result_files_parse_or_name_the_fault() {
        let rows: &[(&str, String, Option<&str>)] = &[
            ("valid", result(""), None),
            (
                "findings",
                result(r#","findings":[{"path":"a.tsx","line":3,"rule":"r","message":"m"}]"#),
                None,
            ),
            (
                "unknown key",
                result(r#","extra":1"#),
                Some("unknown key `extra`"),
            ),
            (
                "wrong type",
                result("").replace(r#""passed":1"#, r#""passed":"1""#),
                Some("passed"),
            ),
            (
                "negative count",
                result("").replace(r#""passed":1"#, r#""passed":-1"#),
                Some("passed"),
            ),
            (
                "fraction",
                result("").replace(r#""passed":1"#, r#""passed":1.5"#),
                Some("passed"),
            ),
            (
                "missing count",
                result("").replace(r#""errored":0"#, r#""x":0"#),
                Some("unknown key `x`"),
            ),
            ("not json", "nope".into(), Some("not valid JSON")),
        ];
        for (name, text, expect) in rows {
            let got = Measurement::parse(text);
            match expect {
                None => assert!(got.is_ok(), "{name}: {got:?}"),
                Some(part) => {
                    let error = got.expect_err(name);
                    assert!(error.contains(part), "{name}: {error}");
                }
            }
        }
    }

    #[test]
    fn rules_refuse_what_cannot_decide() {
        let good = json!({"thresholds": {"existing": {"maxDropPoints": 5}}});
        assert!(Rules::parse(&good).is_ok());
        let rows = [
            json!({"thresholds": {}}),
            json!({"thresholds": {"existing": {"maxDropPoints": 101}}}),
            json!({"thresholds": {"existing": {"maxDropPoints": 5}}, "base": "none"}),
            json!({"thresholds": {"head": {"minPassRate": 90}, "oops": 1}}),
            json!({"thresholds": {"head": {"minPassRate": 90}}, "trials": {"first": 0}}),
            json!({"thresholds": {"head": {"minPassRate": 90}}, "groupBy": ["a", "a"]}),
        ];
        for row in rows {
            assert!(Rules::parse(&row).is_err(), "{row}");
        }
    }
}
