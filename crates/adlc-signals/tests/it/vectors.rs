use serde_json::Value;

fn check(text: &str, reply: fn(&Value) -> Value) {
    let mut failures = Vec::new();
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let actual = reply(&v);
        for (key, expected) in v["expect"].as_object().unwrap() {
            if key == "reasonHas" || key == "reasonIs" {
                for (id, needle) in expected.as_object().unwrap() {
                    let reason = actual["signals"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|s| s["id"] == *id)
                        .and_then(|s| s["reason"].as_str())
                        .unwrap_or("");
                    let needle = needle.as_str().unwrap();
                    let matched = if key == "reasonIs" {
                        reason == needle
                    } else {
                        reason.contains(needle)
                    };
                    assert!(matched, "{} ({key}): {actual}", v["id"]);
                }
            } else if key == "signals" {
                let stripped: Vec<_> = actual["signals"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| serde_json::json!({"id":s["id"],"from":s["from"]}))
                    .collect();
                if serde_json::json!(stripped) != *expected {
                    failures.push(format!("{}: {actual}", v["id"]));
                }
            } else if actual[key] != *expected {
                failures.push(format!("{} ({key}): {actual}", v["id"]));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn rule_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/rules.jsonl"),
        adlc_signals::conformance::rules_reply,
    );
}
#[test]
fn step_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/steps.jsonl"),
        adlc_signals::conformance::steps_reply,
    );
    levels::check(include_str!(
        "../../../../conformance/vectors/signals/levels-exhaustive.jsonl"
    ));
}

/// The exhaustive level vectors: each line names one rule of the run level and the steps, and its
/// result over every signal set, both `bounded` values and every `previous` level.
///
/// The table holds 2^19 sets × 2 × 4 = 4,194,304 derivations. A 20th signal doubles it, and the
/// CI budget of the test (180 s in a debug build) then needs a new look.
mod levels {
    use adlc_signals::{Signal, SignalId, SignalSet, Source, steps};
    use serde_json::Value;

    const LEVELS: [&str; 4] = ["quick", "light", "full", "deep"];
    const MAX_SHOWN: usize = 20;

    /// One derivation: the level rank, and the steps and the reviewers as bits of the name lists.
    #[derive(Clone, Copy, Default)]
    struct Entry {
        rank: u8,
        steps: u64,
        reviewers: u64,
    }

    struct Table {
        entries: Vec<Entry>,
        steps: Vec<String>,
        reviewers: Vec<String>,
    }

    fn index(mask: usize, bounded: usize, previous: usize) -> usize {
        mask * 8 + bounded * 4 + previous
    }

    fn bits(names: &[String], list: &mut Vec<String>) -> u64 {
        names.iter().fold(0, |acc, name| {
            let bit = list.iter().position(|n| n == name).unwrap_or_else(|| {
                list.push(name.clone());
                list.len() - 1
            });
            assert!(bit < 64, "more than 64 step or reviewer names");
            acc | 1 << bit
        })
    }

    fn set_of(mask: usize) -> SignalSet {
        let mut set = SignalSet::default();
        set.merge(ids(mask).map(|id| Signal {
            id,
            from: Source::Request,
            reason: "vector".into(),
        }));
        set
    }

    fn ids(mask: usize) -> impl Iterator<Item = SignalId> {
        (0..SignalId::ALL.len())
            .filter(move |bit| mask & (1 << bit) != 0)
            .map(|bit| SignalId::ALL[bit])
    }

    fn names(mask: usize) -> String {
        let ids: Vec<_> = ids(mask).map(SignalId::as_str).collect();
        format!("{{{}}}", ids.join(", "))
    }

    /// Derives every case once. The sets are split over the threads of the machine; each thread
    /// keeps its own name lists, and the merge maps its bits onto one list.
    fn build() -> Table {
        let sets = 1usize << SignalId::ALL.len();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let chunk = sets.div_ceil(threads);
        let parts: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|t| {
                    scope.spawn(move || {
                        let (mut steps, mut reviewers) = (Vec::new(), Vec::new());
                        let mut entries = Vec::with_capacity(chunk * 8);
                        for mask in t * chunk..((t + 1) * chunk).min(sets) {
                            let set = set_of(mask);
                            for bounded in [false, true] {
                                for previous in LEVELS {
                                    let derived = steps::derive_at_least(
                                        &set,
                                        steps::ORDER,
                                        bounded,
                                        previous,
                                    );
                                    let rank =
                                        steps::size_rank(&derived.size).unwrap_or_else(|| {
                                            panic!("unknown level {}", derived.size)
                                        });
                                    entries.push(Entry {
                                        rank: rank as u8,
                                        steps: bits(&derived.steps, &mut steps),
                                        reviewers: bits(&derived.reviewers, &mut reviewers),
                                    });
                                }
                            }
                        }
                        (entries, steps, reviewers)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let mut table = Table {
            entries: Vec::with_capacity(sets * 8),
            steps: Vec::new(),
            reviewers: Vec::new(),
        };
        for (entries, steps, reviewers) in parts {
            let step_map: Vec<u64> = steps
                .iter()
                .map(|name| bits(std::slice::from_ref(name), &mut table.steps))
                .collect();
            let reviewer_map: Vec<u64> = reviewers
                .iter()
                .map(|name| bits(std::slice::from_ref(name), &mut table.reviewers))
                .collect();
            let remap = |value: u64, map: &[u64]| {
                (0..map.len())
                    .filter(|bit| value & (1 << bit) != 0)
                    .fold(0, |acc, bit| acc | map[bit])
            };
            table.entries.extend(entries.into_iter().map(|e| Entry {
                rank: e.rank,
                steps: remap(e.steps, &step_map),
                reviewers: remap(e.reviewers, &reviewer_map),
            }));
        }
        table
    }

    fn level(rank: u8) -> &'static str {
        LEVELS[rank as usize]
    }

    fn listed(value: u64, names: &[String]) -> String {
        let listed: Vec<_> = (0..names.len())
            .filter(|bit| value & (1 << bit) != 0)
            .map(|bit| names[bit].as_str())
            .collect();
        listed.join(",")
    }

    /// One rule violation. `add` is the added signal of a pair, `step` the lost step.
    #[derive(Clone, Copy)]
    struct Violation {
        mask: usize,
        add: Option<usize>,
        bounded: usize,
        previous: usize,
        from: Entry,
        to: Entry,
        step: Option<usize>,
    }

    impl Violation {
        fn message(&self, id: &str, rule: &str, table: &Table) -> String {
            let add = self
                .add
                .map(|bit| format!(", add {}", SignalId::ALL[bit].as_str()))
                .unwrap_or_default();
            let what = match (rule, self.step) {
                (_, Some(step)) => format!(
                    "lost step {}: [{}] became [{}]",
                    table.steps[step],
                    listed(self.from.steps, &table.steps),
                    listed(self.to.steps, &table.steps)
                ),
                ("add-signal-reviewers", _) => format!(
                    "reviewers [{}] became [{}]",
                    listed(self.from.reviewers, &table.reviewers),
                    listed(self.to.reviewers, &table.reviewers)
                ),
                _ => format!(
                    "level {} became {}",
                    level(self.from.rank),
                    level(self.to.rank)
                ),
            };
            format!(
                "{id}: {rule}: set {}{add}, bounded {}, previous {}: {what}",
                names(self.mask),
                self.bounded == 1,
                LEVELS[self.previous]
            )
        }
    }

    /// One entry of `expect.only`. A violation matches it when every field that the entry names
    /// is the same.
    struct Exception {
        add: Option<Option<usize>>,
        step: Option<Option<usize>>,
        bounded: Option<usize>,
        previous: Option<usize>,
        from: Option<u8>,
        to: Option<u8>,
    }

    impl Exception {
        fn read(entry: &Value, table: &Table) -> Self {
            let level = |key: &str| {
                entry[key]
                    .as_str()
                    .and_then(|name| LEVELS.iter().position(|l| *l == name))
            };
            Exception {
                add: entry["add"]
                    .as_str()
                    .map(|name| SignalId::ALL.iter().position(|id| id.as_str() == name)),
                step: entry["step"]
                    .as_str()
                    .map(|name| table.steps.iter().position(|s| s == name)),
                bounded: entry["bounded"].as_bool().map(usize::from),
                previous: level("previous"),
                from: level("from").map(|rank| rank as u8),
                to: level("to").map(|rank| rank as u8),
            }
        }

        fn covers(&self, v: &Violation) -> bool {
            self.add.is_none_or(|add| add.is_some() && add == v.add)
                && self
                    .step
                    .is_none_or(|step| step.is_some() && step == v.step)
                && self.bounded.is_none_or(|b| b == v.bounded)
                && self.previous.is_none_or(|p| p == v.previous)
                && self.from.is_none_or(|rank| rank == v.from.rank)
                && self.to.is_none_or(|rank| rank == v.to.rank)
        }
    }

    pub(super) fn check(text: &str) {
        let started = std::time::Instant::now();
        let table = build();
        eprintln!(
            "levels-exhaustive: {} derivations in {:.1?}",
            table.entries.len(),
            started.elapsed()
        );
        // The lines read one table, so they run on threads of their own.
        let failures: Vec<String> = std::thread::scope(|scope| {
            let table = &table;
            let handles: Vec<_> = text
                .lines()
                .map(|line| {
                    let v: Value = serde_json::from_str(line).unwrap();
                    scope.spawn(move || check_line(table, &v))
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        });
        eprintln!("levels-exhaustive: all lines in {:.1?}", started.elapsed());
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// The violations of one rule over its space, and the number of cases or pairs in it.
    fn violations(
        table: &Table,
        rule: &str,
        only_bounded: Option<usize>,
        limit: u32,
    ) -> (u64, Vec<Violation>) {
        let n = SignalId::ALL.len();
        let at = |mask, b, p| table.entries[index(mask, b, p)];
        let sets = || (0..1usize << n).filter(move |m| m.count_ones() <= limit);
        let mut counted = 0u64;
        let mut found = Vec::new();
        let case = |mask, b, p, from, to| Violation {
            mask,
            add: None,
            bounded: b,
            previous: p,
            from,
            to,
            step: None,
        };
        match rule {
            "not-below-previous" | "monotone-in-previous" => {
                for mask in sets() {
                    for b in 0..2 {
                        for p in 0..LEVELS.len() {
                            counted += 1;
                            let got = at(mask, b, p);
                            let floor = if rule == "not-below-previous" {
                                Entry {
                                    rank: p as u8,
                                    ..got
                                }
                            } else {
                                at(mask, b, p.saturating_sub(1))
                            };
                            if got.rank < floor.rank {
                                found.push(case(mask, b, p, floor, got));
                            }
                        }
                    }
                }
            }
            "bounded-never-raises" => {
                for mask in sets() {
                    for p in 0..LEVELS.len() {
                        counted += 1;
                        let (open, bounded) = (at(mask, 0, p), at(mask, 1, p));
                        if bounded.rank > open.rank {
                            found.push(case(mask, 1, p, open, bounded));
                        }
                    }
                }
            }
            _ => {
                for mask in 0..1usize << n {
                    for bit in (0..n).filter(|bit| mask & (1 << bit) == 0) {
                        let larger = mask | 1 << bit;
                        if larger.count_ones() > limit {
                            continue;
                        }
                        for b in (0..2).filter(|b| only_bounded.is_none_or(|o| o == *b)) {
                            for p in 0..LEVELS.len() {
                                counted += 1;
                                let (from, to) = (at(mask, b, p), at(larger, b, p));
                                let pair = Violation {
                                    add: Some(bit),
                                    ..case(mask, b, p, from, to)
                                };
                                match rule {
                                    "add-signal-level" if to.rank < from.rank => found.push(pair),
                                    "add-signal-steps" => {
                                        let mut lost = from.steps & !to.steps;
                                        while lost != 0 {
                                            let step = lost.trailing_zeros() as usize;
                                            lost &= lost - 1;
                                            found.push(Violation {
                                                step: Some(step),
                                                ..pair
                                            });
                                        }
                                    }
                                    "add-signal-reviewers"
                                        if from.reviewers & !to.reviewers != 0 =>
                                    {
                                        found.push(pair)
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }
        (counted, found)
    }

    /// Checks one line: the count of cases or pairs, the number of violations, and for `only`,
    /// that each violation matches one entry and that each entry has its count.
    fn check_line(table: &Table, v: &Value) -> Vec<String> {
        let id = v["id"].as_str().unwrap_or("?");
        let rule = v["rule"].as_str().unwrap_or("");
        let limit = v["maxSignals"].as_u64().map_or(u32::MAX, |n| n as u32);
        let only_bounded = v["bounded"].as_bool().map(usize::from);
        let (counted, found) = violations(table, rule, only_bounded, limit);
        let expect = &v["expect"];
        let mut failures = Vec::new();
        let space = if expect.get("pairs").is_some() {
            "pairs"
        } else {
            "cases"
        };
        if expect[space].as_u64() != Some(counted) {
            failures.push(format!(
                "{id}: expect.{space} is {}, but the space gives {counted}",
                expect[space]
            ));
        }
        if let Some(want) = expect["violations"].as_u64()
            && want != found.len() as u64
        {
            failures.push(format!(
                "{id}: expect.violations is {want}, but there are {}",
                found.len()
            ));
        }
        let only = expect["only"].as_array().cloned().unwrap_or_default();
        let exceptions: Vec<_> = only.iter().map(|e| Exception::read(e, table)).collect();
        let mut counts = vec![0u64; only.len()];
        let mut unmatched = 0;
        for violation in &found {
            match exceptions.iter().position(|e| e.covers(violation)) {
                Some(i) => counts[i] += 1,
                None => {
                    unmatched += 1;
                    if unmatched <= MAX_SHOWN {
                        failures.push(violation.message(id, rule, table));
                    }
                }
            }
        }
        if unmatched > MAX_SHOWN {
            failures.push(format!(
                "{id}: {} more violations not shown",
                unmatched - MAX_SHOWN
            ));
        }
        for (entry, got) in only.iter().zip(counts) {
            if entry["count"].as_u64() != Some(got) {
                failures.push(format!(
                    "{id}: the exception {entry} has {got} violations, not {}",
                    entry["count"]
                ));
            }
        }
        failures
    }
}
#[test]
fn approval_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/approval.jsonl"),
        adlc_signals::conformance::approval_reply,
    );
}
#[test]
fn why_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/why.jsonl"),
        adlc_signals::conformance::reply,
    );
}
#[test]
fn grant_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/grants.jsonl"),
        adlc_signals::conformance::grants_reply,
    );
}
#[test]
fn remote_decision_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signing/remote-decision.jsonl"),
        adlc_signals::conformance::remote_decision_reply,
    );
}
#[test]
fn human_gate_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/gates.jsonl"),
        adlc_signals::conformance::gates_reply,
    );
}
#[test]
fn retraction_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/retract.jsonl"),
        adlc_signals::conformance::reply,
    );
}
#[test]
fn practice_vectors_pass() {
    check(
        include_str!("../../../../conformance/vectors/signals/practices.jsonl"),
        adlc_signals::conformance::practices_reply,
    );
}
