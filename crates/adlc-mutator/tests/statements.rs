mod support;
use adlc_mutator::Input;
use std::collections::BTreeSet;

const SOURCE: &str = "pub struct Quota {
    used: u32,
}
impl Quota {
    pub fn release(&mut self, units: u32) {
        self.used = self.used.saturating_sub(units);
    }
    pub fn log(&self) {
        // A note on the next call.
        record(self.used);
    }
    pub fn total(&self) -> u32 {
        let _spare = self.used;
        tally(self.used)
    }
}
fn record(_: u32) {}
fn tally(used: u32) -> u32 {
    used
}
";

fn generate(lines: &[usize]) -> adlc_mutator::Generated {
    support::load()
        .generate(vec![Input {
            file: "src/quota.rs".into(),
            bytes: SOURCE.as_bytes().to_vec(),
            lines: Some(lines.iter().copied().collect()),
        }])
        .unwrap()
}

#[test]
fn a_changed_assignment_statement_gets_a_deletion_mutant() {
    let out = generate(&[6]);
    let ids = out
        .mutants
        .iter()
        .map(|m| (m.id.as_str(), m.replacement.as_str(), m.outcome.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [("src/quota.rs:6:9:remove-statement", "", "pending")],
        "{ids:?}"
    );
    assert_eq!(
        out.mutants[0].original,
        "self.used = self.used.saturating_sub(units);"
    );
}

#[test]
fn a_call_statement_is_deleted_but_a_tail_call_is_not() {
    let out = generate(&[10, 14]);
    let ids = out
        .mutants
        .iter()
        .map(|m| m.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["src/quota.rs:10:9:remove-statement"]);
}

#[test]
fn code_lines_name_changed_code_but_not_comments_or_blank_lines() {
    let out = generate(&[9, 13, 21]);
    assert!(out.mutants.is_empty(), "{:?}", out.mutants);
    assert_eq!(out.code_lines["src/quota.rs"], BTreeSet::from([13]));
    let all = support::load()
        .generate(vec![Input {
            file: "src/quota.rs".into(),
            bytes: SOURCE.as_bytes().to_vec(),
            lines: None,
        }])
        .unwrap();
    assert!(!all.code_lines["src/quota.rs"].contains(&9));
    assert!(all.code_lines["src/quota.rs"].contains(&1));
}
