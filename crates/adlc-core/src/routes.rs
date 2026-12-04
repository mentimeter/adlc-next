//! The route variables (contract §8, "Route variables"): the environment variables that choose
//! where the core sends model packets, keys and GitHub calls, and which programs send them.
//!
//! A process that starts the core with other values can send every packet and key to its own
//! program, or move review to the harness route. So the core pins what it saw:
//! - under Claude Code, the session-start record holds what the launch environment had;
//! - each run holds what its start had, and later calls must match it.

use crate::refusal::Refusal;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;

/// How the core holds a route variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    /// The SHA-256 of the value.
    Digest,
    /// Only whether the variable is set. The variable holds a secret.
    Presence,
}

/// The route variables, in the order that refusals name them.
pub const VARIABLES: &[(&str, Pin)] = &[
    (adlc_models::GatewayProvider::CURL_ENV, Pin::Digest),
    (adlc_models::GatewayProvider::BASE_ENV, Pin::Digest),
    (adlc_models::ApiKey::ENV, Pin::Presence),
    (adlc_models::judge_endpoint::URL_ENV, Pin::Digest),
    (adlc_models::judge_endpoint::MODEL_ENV, Pin::Digest),
    (adlc_models::judge_endpoint::KEY_ENV, Pin::Presence),
    ("ADLC_NEXT_GH", Pin::Digest),
    ("GH_HOST", Pin::Digest),
    ("GH_CONFIG_DIR", Pin::Digest),
    ("GITHUB_API_URL", Pin::Digest),
    ("GH_TOKEN", Pin::Presence),
    ("GITHUB_TOKEN", Pin::Presence),
    ("GH_ENTERPRISE_TOKEN", Pin::Presence),
    ("GITHUB_ENTERPRISE_TOKEN", Pin::Presence),
    ("ADLC_NEXT_STEP_TABLE", Pin::Digest),
    ("ADLC_NEXT_SETTINGS", Pin::Digest),
    (HOME, Pin::Digest),
    ("ADLC_NEXT_REPOS", Pin::Digest),
    ("ADLC_NEXT_CARGO_TEST_WRAPPER", Pin::Digest),
    ("ADLC_NEXT_NOTIFIER", Pin::Digest),
];

/// The home folder, which names the personal settings file when `ADLC_NEXT_SETTINGS` is
/// unset. It is pinned, but it is not a launch variable: the startup-file guard reads
/// names as text, and shell files name the home folder for many other reasons.
pub const HOME: &str = if cfg!(windows) { "USERPROFILE" } else { "HOME" };

/// What the core holds of the route variables: for each set variable, `sha256:<hex>` of its
/// value or `true`. An unset or empty variable is left out.
pub type Snapshot = BTreeMap<String, Value>;

/// The snapshot of the variables that `get` returns.
pub fn snapshot(get: impl Fn(&str) -> Option<OsString>) -> Snapshot {
    VARIABLES
        .iter()
        .filter_map(|(name, pin)| {
            let value = get(name).filter(|value| !value.is_empty())?;
            let held = match pin {
                Pin::Digest => Value::String(format!(
                    "sha256:{}",
                    adlc_evidence::sha256(value.as_encoded_bytes())
                )),
                Pin::Presence => Value::Bool(true),
            };
            Some(((*name).to_string(), held))
        })
        .collect()
}

/// The snapshot of this process's environment.
pub fn from_env() -> Snapshot {
    snapshot(|name| std::env::var_os(name))
}

/// The snapshot that a run pins at start: [`from_env`] without `ADLC_NEXT_STEP_TABLE`. The run
/// already binds its step table, and `next` and `done` refuse another one.
pub fn for_run() -> Snapshot {
    let mut held = from_env();
    held.remove("ADLC_NEXT_STEP_TABLE");
    held
}

/// Set in a test build to pin a run's route variables. Only tests that check the pin set it.
pub const TEST_PIN_ENV: &str = "ADLC_TEST_PIN_ROUTES";

/// The snapshot that `start` holds in the run state, or `None` for no pin:
/// - an eval run pins its gateway inputs in `eval.json` instead;
/// - a test build pins only when [`TEST_PIN_ENV`] is `1`. Its fixtures often start a run and
///   call it from processes with other provider settings.
pub fn pin_at_start(eval: bool) -> Option<Snapshot> {
    if eval {
        return None;
    }
    if cfg!(feature = "fixture-tables")
        && std::env::var_os(TEST_PIN_ENV).is_none_or(|value| value != "1")
    {
        return None;
    }
    Some(for_run())
}

/// Whether `value` is a valid snapshot: only route variables, each with a value of its kind.
pub fn valid(value: &Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.iter().all(|(name, held)| {
            VARIABLES
                .iter()
                .find(|(known, _)| known == name)
                .is_some_and(|(_, pin)| match pin {
                    Pin::Digest => held
                        .as_str()
                        .is_some_and(|text| text.starts_with("sha256:")),
                    Pin::Presence => *held == Value::Bool(true),
                })
        })
    })
}

/// The route variables whose held values differ between `a` and `b`.
pub fn differences(a: &Snapshot, b: &Snapshot) -> Vec<&'static str> {
    VARIABLES
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| a.get(*name) != b.get(*name))
        .collect()
}

/// Checks the route variables of this process against the snapshot that run `run` took at
/// its start. A run from before the pin has none, and passes.
pub fn check_run(run: &str, pinned: Option<&Snapshot>, now: &Snapshot) -> Result<(), Refusal> {
    let Some(pinned) = pinned else {
        return Ok(());
    };
    let changed = differences(pinned, now);
    if changed.is_empty() {
        return Ok(());
    }
    Err(Refusal::new(
        "route-changed",
        format!(
            "Run {run} started with other values of {}. These variables choose where the core sends model packets, keys and GitHub calls, so they cannot change during a run.",
            changed.join(", ")
        ),
        format!(
            "Restore {} to the values that the run started with, then retry. To use new values, the person stops this run and starts a new one.",
            changed.join(", ")
        ),
    )
    .for_owner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn a_snapshot_holds_digests_and_only_the_presence_of_secrets() {
        let key = ["synthetic", "gateway", "key"].join("-");
        let held = snapshot(env(&[
            ("ADLC_CURL", "/tmp/curl"),
            ("AI_GATEWAY_API_KEY", &key),
            ("GH_HOST", ""),
            ("PATH", "/bin"),
        ]));
        assert_eq!(held.len(), 2, "{held:?}");
        assert!(held["ADLC_CURL"].as_str().unwrap().starts_with("sha256:"));
        assert_eq!(held["AI_GATEWAY_API_KEY"], Value::Bool(true));
        assert!(!serde_json::to_string(&held).unwrap().contains(&key));
        assert!(valid(&serde_json::to_value(&held).unwrap()));
        assert!(!valid(&serde_json::json!({"PATH": true})));
        assert!(!valid(
            &serde_json::json!({"AI_GATEWAY_API_KEY": "sha256:00"})
        ));
        assert!(!valid(&serde_json::json!({"ADLC_CURL": true})));
    }

    #[test]
    fn a_run_refuses_a_changed_added_or_dropped_variable() {
        let start = snapshot(env(&[
            ("ADLC_CURL", "/usr/bin/curl"),
            ("AI_GATEWAY_API_KEY", "k"),
        ]));
        assert!(check_run("r1", Some(&start), &start).is_ok());
        assert!(check_run("r1", None, &Snapshot::new()).is_ok());
        for (now, name) in [
            (
                vec![("ADLC_CURL", "/tmp/curl"), ("AI_GATEWAY_API_KEY", "k")],
                "ADLC_CURL",
            ),
            (vec![("ADLC_CURL", "/usr/bin/curl")], "AI_GATEWAY_API_KEY"),
            (
                vec![
                    ("ADLC_CURL", "/usr/bin/curl"),
                    ("AI_GATEWAY_API_KEY", "k"),
                    ("ADLC_AI_GATEWAY_URL", "https://127.0.0.1/v1"),
                ],
                "ADLC_AI_GATEWAY_URL",
            ),
        ] {
            let refusal = check_run("r1", Some(&start), &snapshot(env(&now))).unwrap_err();
            assert_eq!(refusal.code, "route-changed");
            assert!(refusal.message.contains(name), "{}", refusal.message);
        }
    }

    #[test]
    fn every_route_variable_is_a_launch_variable() {
        for (name, _) in VARIABLES.iter().filter(|(name, _)| *name != HOME) {
            assert!(
                crate::launch_env::VARIABLES.contains(name),
                "{name} is missing from launch_env::VARIABLES"
            );
        }
    }
}
