use crate::support;
use adlc_mutator::Input;
use std::collections::BTreeSet;

const SOURCE: &str = "#[derive(Debug)]
pub struct Quota {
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
    let out = generate(&[7]);
    let ids = out
        .mutants
        .iter()
        .map(|m| (m.id.as_str(), m.replacement.as_str(), m.outcome.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [("src/quota.rs:7:9:remove-statement", "", "pending")],
        "{ids:?}"
    );
    assert_eq!(
        out.mutants[0].original,
        "self.used = self.used.saturating_sub(units);"
    );
}

#[test]
fn a_call_statement_is_deleted_but_a_tail_call_is_not() {
    let out = generate(&[11, 15]);
    let ids = out
        .mutants
        .iter()
        .map(|m| m.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["src/quota.rs:11:9:remove-statement"]);
}

#[test]
fn code_lines_name_changed_code_but_not_comments_or_blank_lines() {
    let out = generate(&[10, 14, 22]);
    assert!(out.mutants.is_empty(), "{:?}", out.mutants);
    assert_eq!(out.code_lines["src/quota.rs"], BTreeSet::from([14]));
}

#[test]
fn code_lines_leave_out_attributes_declarations_and_signatures() {
    let all = generate(&(1..=22).collect::<Vec<_>>());
    // Only statements and tail expressions inside function bodies are code.
    assert_eq!(
        all.code_lines["src/quota.rs"],
        BTreeSet::from([7, 11, 14, 15, 20])
    );
}

#[test]
fn statement_mutants_and_code_lines_are_deterministic() {
    let lines = (1..=22).collect::<Vec<_>>();
    let first = generate(&lines);
    let second = generate(&lines);
    assert_eq!(
        serde_json::to_value(&first.mutants).unwrap(),
        serde_json::to_value(&second.mutants).unwrap()
    );
    assert_eq!(first.code_lines, second.code_lines);
}

#[test]
fn a_code_query_without_its_capture_is_refused() {
    let rules = serde_json::json!({"schema":"adlc.rules/1","code":"(block) @other","rules":[]});
    let error = adlc_mutator::Mutator::load(
        vec![support::grammar("a.wasm", &["**/*.rs"])],
        &rules.to_string(),
    )
    .err()
    .expect("a code query needs @code");
    assert!(error.message.contains("@code"), "{error}");
}

#[test]
fn code_lines_cover_every_line_of_a_multi_line_expression() {
    let source = "pub fn fee(weight: u32) -> u32 {\n    weight\n        .checked_ilog2()\n        .map_or(u32::MIN, |_| u32::MAX)\n}\n";
    let out = support::load()
        .generate(vec![Input {
            file: "src/fee.rs".into(),
            bytes: source.as_bytes().to_vec(),
            lines: None,
        }])
        .unwrap();
    assert_eq!(out.code_lines["src/fee.rs"], BTreeSet::from([2, 3, 4]));
}
