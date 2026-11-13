mod support;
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
