//! The runaway pause over the calls of one cache key (contract, "Mutation: runaway pause").
use super::*;

const MINUTE: u64 = 60_000;

/// A saved result with `done` decided mutants of 46, each of which took `each_ms`, and the
/// fast paths unavailable as a Rust repository without `llvm-tools` leaves them.
fn result(done: usize, each_ms: u64) -> Value {
    let mutants = (0..46)
        .map(|index| {
            if index < done {
                json!({"outcome": "killed", "command": "cargo test", "ms": each_ms})
            } else {
                json!({"outcome": "pending"})
            }
        })
        .collect::<Vec<_>>();
    json!({
        "baselineMs": 530_000,
        "mutants": mutants,
        "switched": {
            "status": "unavailable",
            "note": "`cargo test` does not pass on the switched copy with the switch off. Failed tests: it::slow."
        },
        "coverage": {
            "cargo test": {
                "status": "unavailable",
                "note": "llvm-profdata and llvm-cov not found. Run `rustup component add llvm-tools`. Each mutant runs every test of the command."
            }
        },
    })
}

#[test]
fn the_runaway_pause_checks_the_estimate_once_and_then_the_wall_time_of_the_key() {
    struct Case {
        name: &'static str,
        limit_ms: u64,
        allowed_ms: Option<u64>,
        spent_ms: u64,
        estimate_ms: u64,
        owner: Owner,
        done: usize,
        paused: Option<&'static [&'static str]>,
        allowed_after: u64,
    }
    let budget = Duration::from_secs(25 * 60);
    let mean = 300_000;
    let cases = [
        Case {
            // The first call that reaches the mutants checks the estimate, also when an earlier
            // call of the key ran only the stages of the switched build.
            name: "first check, estimate over the limit",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 27 * MINUTE,
            estimate_ms: 46 * 530_000,
            owner: Owner::Unanswered,
            done: 0,
            paused: Some(&[
                "Mutation paused before running 46 pending mutants. Estimated time: 407 min; limit: 50.00 min.",
                "Switched build not used: `cargo test` does not pass on the switched copy with the switch off. Failed tests: it::slow.",
                "Covering tests not used for `cargo test`: llvm-profdata and llvm-cov not found. Run `rustup component add llvm-tools`.",
                "Estimated time left: about 407 min for 46 pending mutants at about 530 s each",
            ]),
            allowed_after: 27 * MINUTE + 46 * 530_000 + 50 * MINUTE,
        },
        Case {
            name: "first check, estimate within the limit",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 5 * MINUTE,
            estimate_ms: 40 * MINUTE,
            owner: Owner::Unanswered,
            done: 0,
            paused: None,
            allowed_after: 5 * MINUTE + 46 * 530_000 + 50 * MINUTE,
        },
        Case {
            name: "a limit of 0 always asks first",
            limit_ms: 0,
            allowed_ms: None,
            spent_ms: 0,
            estimate_ms: 0,
            owner: Owner::Unanswered,
            done: 0,
            paused: Some(&["Mutation paused before running 46 pending mutants."]),
            allowed_after: 46 * 530_000,
        },
        Case {
            // The owner chose retry after a limit of 0: no more pauses for this key.
            name: "a limit of 0 asks no more",
            limit_ms: 0,
            allowed_ms: Some(1),
            spent_ms: 4 * 60 * MINUTE,
            estimate_ms: 0,
            owner: Owner::Unanswered,
            done: 30,
            paused: None,
            allowed_after: 4 * 60 * MINUTE + 16 * mean,
        },
        Case {
            name: "a later call within the allowed time",
            limit_ms: 50 * MINUTE,
            allowed_ms: Some(120 * MINUTE),
            spent_ms: 119 * MINUTE,
            estimate_ms: 0,
            owner: Owner::Unanswered,
            done: 20,
            paused: None,
            allowed_after: 119 * MINUTE + 26 * mean + 50 * MINUTE,
        },
        Case {
            // The run took one limit beyond its estimate: the owner decides again.
            name: "a later call past the allowed time",
            limit_ms: 50 * MINUTE,
            allowed_ms: Some(120 * MINUTE),
            spent_ms: 4 * 60 * MINUTE,
            estimate_ms: 0,
            owner: Owner::Unanswered,
            done: 30,
            paused: Some(&[
                "Mutation paused after about 240 min of wall time, with 30 of 46 mutants done and 16 pending; limit: 50.00 min beyond the estimate.",
                "Run `rustup component add llvm-tools`.",
                "Estimated time left: about 80 min for 16 pending mutants at about 300 s each (the mean of 30 finished mutants)",
            ]),
            allowed_after: 4 * 60 * MINUTE + 16 * mean + 50 * MINUTE,
        },
        Case {
            // A new key, such as one from a new binary, after the owner's retry at an estimate
            // that is at most one limit lower: no pause.
            name: "first check of a new key within the estimate that the owner accepted",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 8 * MINUTE,
            estimate_ms: 139 * MINUTE,
            owner: Owner::Retry {
                accepted_ms: 111 * MINUTE,
            },
            done: 0,
            paused: None,
            allowed_after: 8 * MINUTE + 46 * 530_000 + 50 * MINUTE,
        },
        Case {
            name: "first check of a new key more than one limit beyond the accepted estimate",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 8 * MINUTE,
            estimate_ms: 46 * 530_000,
            owner: Owner::Retry {
                accepted_ms: 111 * MINUTE,
            },
            done: 0,
            paused: Some(&["Mutation paused before running 46 pending mutants."]),
            allowed_after: 8 * MINUTE + 46 * 530_000 + 50 * MINUTE,
        },
        Case {
            // After retry, the wall-time cap of the key still applies.
            name: "a later call past the allowed time after a retry",
            limit_ms: 50 * MINUTE,
            allowed_ms: Some(120 * MINUTE),
            spent_ms: 4 * 60 * MINUTE,
            estimate_ms: 0,
            owner: Owner::Retry {
                accepted_ms: 111 * MINUTE,
            },
            done: 30,
            paused: Some(&["Mutation paused after about 240 min of wall time"]),
            allowed_after: 4 * 60 * MINUTE + 16 * mean + 50 * MINUTE,
        },
        Case {
            name: "continue: the first check of a new key does not pause",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 0,
            estimate_ms: 46 * 530_000,
            owner: Owner::Continue,
            done: 0,
            paused: None,
            allowed_after: 46 * 530_000 + 50 * MINUTE,
        },
        Case {
            name: "continue: a later call past the allowed time does not pause",
            limit_ms: 50 * MINUTE,
            allowed_ms: Some(120 * MINUTE),
            spent_ms: 4 * 60 * MINUTE,
            estimate_ms: 0,
            owner: Owner::Continue,
            done: 30,
            paused: None,
            allowed_after: 4 * 60 * MINUTE + 16 * mean + 50 * MINUTE,
        },
    ];
    for case in cases {
        let mut saved = result(case.done, mean);
        let paused = Runaway {
            limit_ms: case.limit_ms,
            allowed_ms: case.allowed_ms,
            spent_ms: case.spent_ms,
            estimate_ms: case.estimate_ms,
            owner: case.owner,
        }
        .check(&mut saved, budget);
        match (case.paused, &paused) {
            (None, None) => {}
            (Some(parts), Some(error)) => {
                assert_eq!(error.cause, Some(RUNAWAY_CAUSE), "{}", case.name);
                for part in parts {
                    assert!(
                        error.message.contains(part),
                        "{}: {part}\n{}",
                        case.name,
                        error.message
                    );
                }
            }
            _ => panic!("{}: {paused:?}", case.name),
        }
        assert_eq!(
            saved["runawayAllowedMs"], case.allowed_after,
            "{}",
            case.name
        );
    }
}
