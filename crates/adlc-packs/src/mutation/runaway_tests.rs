//! The runaway pause over the calls of one cache key (contract, "Mutation: runaway pause").
use super::*;

const MINUTE: u64 = 60_000;

/// A saved result with `done` decided mutants of `total`, each of which took `each_ms`, and the
/// fast paths unavailable as a Rust repository without `llvm-tools` leaves them.
fn result_with(
    total: usize,
    done: usize,
    each_ms: u64,
    prior_finished: Option<(u64, u64)>,
) -> Value {
    let mutants = (0..total)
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
        "priorFinished": prior_finished.map(|(count, ms)| json!({"count": count, "ms": ms})),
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
        total: usize,
        done: usize,
        prior_finished: Option<(u64, u64)>,
        paused: Option<&'static [&'static str]>,
        allowed_after: u64,
    }
    let budget = Duration::from_secs(25 * 60);
    let mean = 300_000;
    let cases = [
        Case {
            // The first call that reaches the mutants checks the estimate, also when an earlier
            // call of the key ran only the stages of the switched build.
            name: "first check, no finished mutant labels the baseline estimate as an upper bound",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 27 * MINUTE,
            estimate_ms: 46 * 530_000,
            owner: Owner::Unanswered,
            total: 46,
            done: 0,
            prior_finished: None,
            paused: Some(&[
                "Mutation paused before running 46 pending mutants. Estimated time (upper bound from baseline): about 407 min; limit: 50.00 min.",
                "Estimated time left: about 407 min for 46 pending mutants at about 530 s each (upper bound from the baseline test run, without rebuilds)",
                "Why it is slow:\n- Switched build not used: `cargo test` does not pass on the switched copy with the switch off. Failed tests: it::slow.",
                "- Covering tests not used for `cargo test`: llvm-profdata and llvm-cov not found. Run `rustup component add llvm-tools`.",
            ]),
            allowed_after: 27 * MINUTE + 46 * 530_000 + 50 * MINUTE,
        },
        Case {
            name: "first check of a new key uses the mean of finished mutants (150 s, 19 pending, 50 min limit, no pause)",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 0,
            estimate_ms: 19 * 530_000,
            owner: Owner::Unanswered,
            total: 19,
            done: 0,
            prior_finished: Some((19, 19 * 150_000)),
            paused: None,
            allowed_after: 19 * 150_000 + 50 * MINUTE,
        },
        Case {
            name: "first check of a new key over limit with finished mutants uses their mean, not upper bound",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 0,
            estimate_ms: 19 * 530_000,
            owner: Owner::Unanswered,
            total: 19,
            done: 0,
            prior_finished: Some((19, 19 * 200_000)),
            paused: Some(&[
                "Mutation paused before running 19 pending mutants. Estimated time: about 64 min (mean of 19 finished mutants); limit: 50.00 min.",
                "Estimated time left: about 64 min for 19 pending mutants at about 200 s each (the mean of 19 finished mutants)",
                "Why it is slow:",
            ]),
            allowed_after: 19 * 200_000 + 50 * MINUTE,
        },
        Case {
            name: "first check, estimate within the limit",
            limit_ms: 50 * MINUTE,
            allowed_ms: None,
            spent_ms: 5 * MINUTE,
            estimate_ms: 40 * MINUTE,
            owner: Owner::Unanswered,
            total: 46,
            done: 0,
            prior_finished: None,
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
            total: 46,
            done: 0,
            prior_finished: None,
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
            total: 46,
            done: 30,
            prior_finished: None,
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
            total: 46,
            done: 20,
            prior_finished: None,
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
            total: 46,
            done: 30,
            prior_finished: None,
            paused: Some(&[
                "Mutation paused after about 240 min of wall time, with 30 of 46 mutants done and 16 pending; limit: 50.00 min beyond the estimate.",
                "Estimated time left: about 80 min for 16 pending mutants at about 300 s each (the mean of 30 finished mutants)",
                "Why it is slow:",
                "Run `rustup component add llvm-tools`.",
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
            total: 46,
            done: 0,
            prior_finished: None,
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
            total: 46,
            done: 0,
            prior_finished: None,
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
            total: 46,
            done: 30,
            prior_finished: None,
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
            total: 46,
            done: 0,
            prior_finished: None,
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
            total: 46,
            done: 30,
            prior_finished: None,
            paused: None,
            allowed_after: 4 * 60 * MINUTE + 16 * mean + 50 * MINUTE,
        },
    ];
    for case in cases {
        let mut saved = result_with(case.total, case.done, mean, case.prior_finished);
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
            (Some(parts), Some((error, _))) => {
                assert_eq!(error.cause, Some(RUNAWAY_CAUSE), "{}", case.name);
                for part in parts {
                    assert!(
                        error.message.contains(part),
                        "{}: {part}\n{}",
                        case.name,
                        error.message
                    );
                }
                if case.prior_finished.is_some() {
                    assert!(
                        !error.message.contains("upper bound"),
                        "{}: unexpected upper bound\n{}",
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

    // Carrying finished mutant timings across cache keys adds only non-carried finished mutants.
    let earlier = json!({
        "priorFinished": {"count": 2, "ms": 300_000},
        "mutants": [
            {"outcome": "killed", "command": "cargo test", "ms": 150_000},
            {"outcome": "killed", "command": "cargo test", "ms": 1, "carried": true},
            {"outcome": "pending"},
        ]
    });
    assert_eq!(
        prior_finished_from(Some(&earlier), true),
        Some((2, 300_000))
    );
    assert_eq!(
        prior_finished_from(Some(&earlier), false),
        Some((3, 450_000))
    );
    assert_eq!(prior_finished_from(None, false), None);

    // The saved answer to a pause names who gave it, unless the owner did: a leader chat's
    // answer is never the owner's (contract §12, "Leader answers").
    let run_dir = std::env::temp_dir().join(format!("adlc-runaway-by-{}", std::process::id()));
    // (who answered, choice, the saved answer)
    for (by, choice, saved) in [
        ("owner", "continue", json!({"choice": "continue"})),
        (
            "leader",
            "continue",
            json!({"choice": "continue", "by": "leader"}),
        ),
        (
            "leader",
            "retry",
            json!({"choice": "retry", "acceptedMs": 60_000, "by": "leader"}),
        ),
    ] {
        let _ = fs::remove_dir_all(&run_dir);
        save_pause(&run_dir.join("mutation"), 60_000).unwrap();
        record_answer_by(&run_dir, choice, by).unwrap();
        let written: Value =
            serde_json::from_slice(&fs::read(run_dir.join("mutation").join(ANSWER_FILE)).unwrap())
                .unwrap();
        assert_eq!(written, saved, "{by} {choice}");
    }
    let _ = fs::remove_dir_all(&run_dir);
}
