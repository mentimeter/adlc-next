use crate::support;
#[test]
fn lf_crlf_and_repeated_runs_have_the_same_records() {
    let mut engine = support::load();
    let mut lf = support::input();
    lf.bytes = String::from_utf8(lf.bytes)
        .unwrap()
        .replace("\r\n", "\n")
        .into_bytes();
    let crlf = adlc_mutator::Input {
        file: lf.file.clone(),
        bytes: String::from_utf8(lf.bytes.clone())
            .unwrap()
            .replace('\n', "\r\n")
            .into_bytes(),
        lines: None,
    };
    let first = engine.generate(vec![lf]).unwrap();
    let second = engine.generate(vec![crlf]).unwrap();
    let third = engine.generate(vec![support::input()]).unwrap();
    let records = |out: adlc_mutator::Generated| serde_json::to_value(out.mutants).unwrap();
    assert_eq!(records(first), records(second));
    assert_eq!(
        records(third),
        records(engine.generate(vec![support::input()]).unwrap())
    );
}

#[test]
fn line_hash_names_the_line_text_and_follows_a_moved_line() {
    use sha2::{Digest, Sha256};
    let mut engine = support::load();
    let input = support::input();
    let source = String::from_utf8(input.bytes.clone()).unwrap();
    let first = engine.generate(vec![input]).unwrap().mutants;
    assert!(!first.is_empty());
    for mutant in &first {
        let line = source.lines().nth(mutant.line - 1).unwrap();
        let line = line.strip_suffix('\r').unwrap_or(line);
        assert_eq!(
            mutant.line_sha256,
            adlc_evidence::lower_hex(&Sha256::digest(line.as_bytes())),
            "{mutant:?}"
        );
        let saved = serde_json::to_value(mutant).unwrap();
        assert_eq!(saved["lineSha256"], mutant.line_sha256.as_str());
    }
    // Lines above the mutants move every mutant down, but its line text stays the same.
    let moved = engine
        .generate(vec![adlc_mutator::Input {
            file: "src/lib.rs".into(),
            bytes: format!("// one\n// two\n{source}").into_bytes(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert_eq!(moved.len(), first.len());
    for (before, after) in first.iter().zip(&moved) {
        assert_eq!(after.line, before.line + 2);
        assert_eq!(after.line_sha256, before.line_sha256);
    }
    // A changed line has a different hash.
    let target = &first[0];
    let line = source.lines().nth(target.line - 1).unwrap();
    let edited = source.replacen(line, &format!("{line} // edited"), 1);
    let changed = engine
        .generate(vec![adlc_mutator::Input {
            file: "src/lib.rs".into(),
            bytes: edited.into_bytes(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    let same_place = changed
        .iter()
        .find(|m| m.line == target.line && m.column == target.column && m.rule == target.rule)
        .unwrap();
    assert_ne!(same_place.line_sha256, target.line_sha256);
}
