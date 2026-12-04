use super::*;

fn survivor(id: &str, line: usize) -> Value {
    json!({"id":id,"file":"src/lib.rs","line":line,"original":"<","replacement":"<=","outcome":"survived"})
}

#[test]
fn only_survivors_with_a_valid_reason_are_recorded() {
    let result = json!({"mutants":[
        survivor("a", 3),
        survivor("b", 4),
        {"id":"c","file":"src/lib.rs","line":5,"original":"0","replacement":"1","outcome":"killed"},
    ]});
    let notes = vec![
        ("a".to_string(), "  The bound is never equal.  ".to_string()),
        (
            "a".to_string(),
            "A second reason does not count.".to_string(),
        ),
        ("b".to_string(), "   ".to_string()),
        (
            "c".to_string(),
            "Killed mutants need no reason.".to_string(),
        ),
        ("gone".to_string(), "No longer generated.".to_string()),
    ];
    assert_eq!(
        explained(&notes, &result),
        vec![json!({
            "mutant":"a","path":"src/lib.rs","line":3,"original":"<","replacement":"<=",
            "reason":"The bound is never equal.",
        })]
    );
}

#[test]
fn more_explained_survivors_than_the_cap_are_refused() {
    let entries = |count: usize| {
        let mutants: Vec<Value> = (0..count)
            .map(|i| survivor(&format!("m{i}"), i + 1))
            .collect();
        let notes: Vec<(String, String)> = (0..count)
            .map(|i| (format!("m{i}"), "No test can observe this.".to_string()))
            .collect();
        explained(&notes, &json!({"mutants":mutants}))
    };
    explained_within_cap(&entries(MAX_EXPLAINED)).unwrap();
    let error = explained_within_cap(&entries(MAX_EXPLAINED + 1)).unwrap_err();
    assert_eq!(
        error.message,
        format!(
            "mutation.json explains {} surviving mutants. A run can explain at most {MAX_EXPLAINED}.",
            MAX_EXPLAINED + 1
        )
    );
    assert!(
        error.next.contains("add tests that kill survivors"),
        "{}",
        error.next
    );
}

#[test]
fn saved_explanations_are_read_back_and_cleared() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "explained-saved")
            .unwrap();
    let dir = scratch.path.clone();
    let state = dir.join("mutation");
    let entry = json!({"mutant":"a","path":"src/lib.rs","line":3,"original":"<","replacement":"<=","reason":"r"});
    save_explained(&state, std::slice::from_ref(&entry)).unwrap();
    assert_eq!(explained_survivors(&dir), vec![entry]);
    save_explained(&state, &[]).unwrap();
    assert!(explained_survivors(&dir).is_empty());
}
