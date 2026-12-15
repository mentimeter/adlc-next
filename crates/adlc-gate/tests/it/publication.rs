//! The ref that the gate reads a run's chain from (contract §10, step 3).
use adlc_conformance::{schema, vectors};
use adlc_gate::git::{Source, choose_source};

const FILE: &str = "gate/publication.jsonl";

#[test]
fn publication_source_vectors_pass() {
    let cases = vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/gate/publication.jsonl"),
    )
    .expect("read publication vectors");
    assert!(!cases.is_empty());
    let mut failures = Vec::new();
    for case in cases {
        schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let canonical = case.value.get("canonical").and_then(|v| v.as_str());
        let mirror = case.value.get("mirror").and_then(|v| v.as_str());
        let actual = match choose_source(canonical, mirror) {
            Ok(Source::Canonical) => "canonical",
            Ok(Source::Mirror) => "mirror",
            Err(refusal) => refusal.name(),
        };
        if actual != case.str("expect") {
            failures.push(format!(
                "{}: expected {}, got {actual}",
                case.at(),
                case.str("expect")
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
