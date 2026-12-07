use crate::support;
use adlc_packs::{
    changes,
    command::{Limits, run},
    freeze::{self, Frozen},
};

#[test]
fn scenario_file_check_returns_one_for_missing_and_zero_for_existing_files() {
    let top = support::scratch("portable-file-check");
    let command = support::file_check("nested/notes.md");
    assert_eq!(
        run(&top, &command, &Limits::default()).unwrap().exit,
        adlc_packs::command::Exit::Code(1)
    );
    std::fs::create_dir(top.join("nested")).unwrap();
    std::fs::write(top.join("nested/notes.md"), "synthetic notes").unwrap();
    assert!(run(&top, &command, &Limits::default()).unwrap().passed());
}

#[test]
fn scratch_fixture_text_normalizes_checkout_crlf() {
    let top = support::scratch("fixture-crlf");
    let source = top.join("checkout.rs");
    let copied = top.join("scratch.rs");
    std::fs::write(&source, "pub fn sample() {\r\n}\r\n").unwrap();
    support::copy_fixture_text(&source, &copied);
    assert_eq!(std::fs::read(&copied).unwrap(), b"pub fn sample() {\n}\n");
    assert!(
        std::fs::read(&source).unwrap().contains(&b'\r'),
        "the source fixture must not change"
    );
}

#[test]
fn nested_changed_and_frozen_paths_use_forward_slashes() {
    let top = support::scratch("portable-paths");
    let state = top.join(".git/run");
    std::fs::create_dir(&state).unwrap();
    changes::record_base(&top, &state).unwrap();
    std::fs::create_dir_all(top.join("tests/sub")).unwrap();
    std::fs::write(top.join("tests/sub/a.rs"), "synthetic test").unwrap();
    let files = changes::changed_files(&top, &changes::base(&state).unwrap()).unwrap();
    assert_eq!(files, ["tests/sub/a.rs"]);
    freeze::freeze(&top, &files)
        .unwrap()
        .save(&top, &state)
        .unwrap();
    assert_eq!(
        Frozen::load(&state).unwrap().unwrap().files[0].path,
        "tests/sub/a.rs"
    );
    assert_eq!(freeze::frozen_paths(&state).unwrap(), ["tests/sub/a.rs"]);
}
