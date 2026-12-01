//! Advisories for dependency versions that a change adds (contract §6, `advisory-check`).
//!
//! The check reads each changed lockfile at the run base and at HEAD. It asks the
//! advisory database only about the versions that the base did not pin.
pub mod lockfiles;
pub mod osv;

use crate::refusal::Refusal;
use lockfiles::Package;
use osv::{Advisory, Client};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

/// The repository config key of this check.
pub const CONFIG_KEY: &str = "advisories";

/// One accepted advisory: its id and the reason a person gave.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Accepted {
    pub id: String,
    pub reason: String,
    /// The owner accepted it during the run, not in the config.
    pub by_owner: bool,
}

/// The `advisories` settings of one config file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    /// `None` when the file does not set it.
    pub enabled: Option<bool>,
    pub accept: Vec<Accepted>,
}

fn config_error(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "config",
        message,
        "Fix `advisories` in .adlc/config.json: `enabled` is true or false, and `accept` is a list of {\"id\":\"<advisory id>\",\"reason\":\"<one line>\"}. Commit the fix, then call done.",
    )
}

/// Reads `advisories` from config bytes. Missing config gives the defaults.
pub fn parse_config(bytes: Option<&[u8]>) -> Result<Config, Refusal> {
    let Some(bytes) = bytes else {
        return Ok(Config::default());
    };
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| config_error(".adlc/config.json is not valid JSON."))?;
    let Some(section) = value.get(CONFIG_KEY) else {
        return Ok(Config::default());
    };
    let section = section
        .as_object()
        .ok_or_else(|| config_error("`advisories` must be an object."))?;
    let mut config = Config::default();
    for (key, value) in section {
        match key.as_str() {
            "enabled" => {
                config.enabled =
                    Some(value.as_bool().ok_or_else(|| {
                        config_error("`advisories.enabled` must be true or false.")
                    })?);
            }
            "accept" => {
                let entries = value
                    .as_array()
                    .ok_or_else(|| config_error("`advisories.accept` must be a list."))?;
                for entry in entries {
                    let field = |name: &str| {
                        entry[name]
                            .as_str()
                            .map(str::trim)
                            .filter(|text| {
                                !text.is_empty()
                                    && text.chars().count() <= 300
                                    && !text.chars().any(char::is_control)
                            })
                            .map(String::from)
                    };
                    let (Some(id), Some(reason)) = (field("id"), field("reason")) else {
                        return Err(config_error(
                            "Each `advisories.accept` entry needs an `id` and a `reason`, each one line of at most 300 characters.",
                        ));
                    };
                    if entry.as_object().is_some_and(|o| o.len() != 2) {
                        return Err(config_error(
                            "An `advisories.accept` entry holds only `id` and `reason`.",
                        ));
                    }
                    config.accept.push(Accepted {
                        id,
                        reason,
                        by_owner: false,
                    });
                }
            }
            other => {
                return Err(config_error(format!(
                    "`advisories.{other}` is not a known key."
                )));
            }
        }
    }
    Ok(config)
}

/// The settings that apply to a run: only the run base can turn the check off,
/// and accepted advisories come from the base and the working tree.
pub fn effective(base: &Config, working: &Config) -> Config {
    let mut accept: Vec<Accepted> = base.accept.iter().chain(&working.accept).cloned().collect();
    accept.sort();
    accept.dedup();
    Config {
        enabled: Some(base.enabled != Some(false)),
        accept,
    }
}

/// What the check found.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// The check ran. `blocking` is empty when it passes.
    Ran {
        checked: Vec<Package>,
        blocking: Vec<Advisory>,
        advice: Vec<Advisory>,
        accepted: Vec<(Advisory, Accepted)>,
    },
    /// The check did not run, with its reason.
    NotRun { reason: String },
}

impl Verdict {
    /// The run-folder record of the verdict.
    pub fn record(&self) -> Value {
        let advisory = |a: &Advisory| {
            json!({
                "id": a.id,
                "aliases": a.aliases,
                "ecosystem": a.package.ecosystem.osv(),
                "name": a.package.name,
                "version": a.package.version,
                "level": a.level.as_str(),
                "basis": a.basis,
                "summary": a.summary,
            })
        };
        match self {
            Verdict::NotRun { reason } => {
                json!({"schema":"adlc.advisories/1","result":"not-run","reason":reason})
            }
            Verdict::Ran {
                checked,
                blocking,
                advice,
                accepted,
            } => json!({
                "schema": "adlc.advisories/1",
                "result": if blocking.is_empty() { "pass" } else { "refused" },
                "database": osv::OSV_API,
                "checked": checked.iter().map(|p| json!({"ecosystem":p.ecosystem.osv(),"name":p.name,"version":p.version})).collect::<Vec<_>>(),
                "blocking": blocking.iter().map(advisory).collect::<Vec<_>>(),
                "advice": advice.iter().map(advisory).collect::<Vec<_>>(),
                "accepted": accepted.iter().map(|(a, why)| {
                    let mut entry = advisory(a);
                    entry["reason"] = json!(why.reason);
                    entry["by"] = json!(if why.by_owner { "owner" } else { "config" });
                    entry
                }).collect::<Vec<_>>(),
            }),
        }
    }
}

/// Runs a git read in `top` and returns stdout, or `None` when git says no.
fn git(top: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, Refusal> {
    let unreadable = |detail: String| {
        Refusal::new(
            "advisory-check",
            format!("Cannot read the lockfiles with git: {detail}."),
            "Make the repository readable with git, then call done.",
        )
    };
    let output = adlc_evidence::git_read_command(top)
        .map_err(|e| unreadable(e.message))?
        .args(args)
        .output()
        .map_err(|e| unreadable(e.to_string()))?;
    Ok(output.status.success().then_some(output.stdout))
}

/// The packages that a lockfile pins at a commit. An absent file pins none.
fn pinned(top: &Path, commit: &str, path: &str) -> Result<BTreeSet<Package>, Refusal> {
    let Some(kind) = lockfiles::kind(path) else {
        return Ok(BTreeSet::new());
    };
    let Some(bytes) = git(top, &["cat-file", "blob", &format!("{commit}:{path}")])? else {
        return Ok(BTreeSet::new());
    };
    let text =
        String::from_utf8(bytes).map_err(|_| unreadable_lockfile(path, "it is not UTF-8"))?;
    lockfiles::read(kind, &text).map_err(|why| unreadable_lockfile(path, &why))
}

fn unreadable_lockfile(path: &str, why: &str) -> Refusal {
    Refusal::new(
        "advisory-check",
        format!("Cannot read the lockfile {path}: {why}."),
        format!("Regenerate {path} with its package manager, commit it, then call done."),
    )
}

/// The registry package versions that the change adds, from every changed lockfile.
pub fn added_packages(top: &Path, base: &str, head: &str) -> Result<Vec<Package>, Refusal> {
    let names = git(
        top,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            base,
            head,
            "--",
        ],
    )?
    .ok_or_else(|| {
        Refusal::new(
            "advisory-check",
            "Cannot list the files that the change touches.",
            "Fetch the run base commit, then call done.",
        )
    })?;
    let mut added = BTreeSet::new();
    for path in names.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let Ok(path) = std::str::from_utf8(path) else {
            continue;
        };
        if lockfiles::kind(path).is_none() {
            continue;
        }
        let old = pinned(top, base, path)?;
        let new = pinned(top, head, path)?;
        added.extend(lockfiles::added(&old, &new));
    }
    Ok(added.into_iter().collect())
}

/// Checks the added package versions against the advisory database.
pub fn evaluate(packages: Vec<Package>, config: &Config, client: &Client) -> Verdict {
    if config.enabled == Some(false) {
        return Verdict::NotRun {
            reason: "advisory-check is turned off: the run base's .adlc/config.json sets `advisories.enabled` to false".into(),
        };
    }
    let found = if packages.is_empty() {
        vec![]
    } else {
        match client.advisories(&packages) {
            Ok(found) => found,
            Err(reason) => {
                return Verdict::NotRun {
                    reason: format!("advisory-check did not run: {reason}"),
                };
            }
        }
    };
    let mut blocking = vec![];
    let mut advice = vec![];
    let mut accepted = vec![];
    for advisory in found {
        let accept = config
            .accept
            .iter()
            .find(|entry| entry.id == advisory.id || advisory.aliases.contains(&entry.id));
        match accept {
            Some(entry) => accepted.push((advisory, entry.clone())),
            None if advisory.level.blocks() => blocking.push(advisory),
            None => advice.push(advisory),
        }
    }
    Verdict::Ran {
        checked: packages,
        blocking,
        advice,
        accepted,
    }
}

impl Verdict {
    /// Moves each blocking advisory that `accept` returns a reason for into the
    /// accepted list.
    pub fn accept_by_owner(&mut self, accept: impl Fn(&Advisory) -> Option<String>) {
        let Verdict::Ran {
            blocking, accepted, ..
        } = self
        else {
            return;
        };
        let mut still = vec![];
        for advisory in std::mem::take(blocking) {
            match accept(&advisory) {
                Some(reason) => {
                    let id = advisory.id.clone();
                    accepted.push((
                        advisory,
                        Accepted {
                            id,
                            reason,
                            by_owner: true,
                        },
                    ));
                }
                None => still.push(advisory),
            }
        }
        *blocking = still;
    }
}

/// The text of one advisory, for an owner question., one line per advisory.
pub fn describe(a: &Advisory) -> String {
    format!(
        "{} {}@{} has {} advisory {} ({}){}",
        a.package.ecosystem.osv(),
        a.package.name,
        a.package.version,
        a.level.as_str(),
        a.id,
        a.basis,
        if a.summary.is_empty() {
            String::new()
        } else {
            format!(": {}", a.summary)
        }
    )
}

#[cfg(test)]
pub(crate) mod tests;
