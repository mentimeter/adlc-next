//! The switched build of a form that names its test files (contract, "Mutation: switched
//! build", "A form with test files"). The core holds no language form, so these tests find
//! the built-in pack with such a form instead of naming it.
use super::{switched::*, *};
use adlc_mutator::Site;

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

/// The built-in pack whose related forms name their test files, with those forms.
fn files_pack() -> (&'static Pack, Vec<&'static manifest::RelatedForm>) {
    let pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| {
            pack.mutation
                .related
                .iter()
                .any(|form| form.switch.as_ref().is_some_and(|s| s.files.is_some()))
        })
        .expect("a built-in pack has a form with files");
    let forms = pack
        .mutation
        .related
        .iter()
        .filter(|form| form.switch.is_some())
        .collect();
    (pack, forms)
}

/// A form that names its test files, as the built-in one does.
fn files_form() -> manifest::Switch {
    manifest::Switch {
        env: vec![],
        list: vec![],
        units: BTreeMap::new(),
        rest: vec![],
        check_args: words("--short"),
        check_error: ": error".into(),
        check_command: Some("./check --all".into()),
        files: Some(words("run {files} --isolate")),
        workers: None,
    }
}

#[test]
fn a_builtin_form_with_files_reads_its_words_and_its_check_command() {
    let (pack, forms) = files_pack();
    assert!(forms.len() >= 2);
    for form in forms {
        let switch = form.switch.as_ref().unwrap();
        let files = switch.files.as_ref().unwrap();
        assert_eq!(files.iter().filter(|word| *word == "{files}").count(), 1);
        // The runner does not check the types, so the form names a check of its own.
        assert!(switch.check_command.is_some());
        assert!(!switch.check_args.is_empty() && !switch.check_error.is_empty());
        assert!(switch.list.is_empty() && switch.units.is_empty() && switch.env.is_empty());
    }
    // The kill reads the report of a test file, so the pack has no failed-test line.
    assert!(pack.mutation.stop_at.is_none() && pack.syntax_check.is_some());
}

#[test]
fn a_switch_form_needs_a_package_or_its_test_files() {
    let id = files_pack().0.id.as_str();
    let text =
        String::from_utf8(manifest::builtin_file(id, "pack.json").unwrap().to_vec()).unwrap();
    assert!(manifest::parse(id, &text).is_ok());
    let mut value: Value = serde_json::from_str(&text).unwrap();
    for (wrong, why) in [
        (Value::Null, "no package and no files"),
        (json!(["run", "{file}"]), "a placeholder other than {files}"),
        (json!(["run", "{files}", "{files}"]), "{files} twice"),
        (json!(["run"]), "no {files}"),
    ] {
        let mut value = value.clone();
        value["mutation"]["related"][0]["switch"]["files"] = wrong;
        if value["mutation"]["related"][0]["switch"]["files"].is_null() {
            value["mutation"]["related"][0]["switch"]
                .as_object_mut()
                .unwrap()
                .remove("files");
        }
        let error = manifest::parse(id, &value.to_string())
            .expect_err(why)
            .message;
        assert!(
            error.contains("only a form with package or files has switch"),
            "{why}: {error}"
        );
    }
    value["mutation"]["related"][0]["switch"]["files"] = json!(["run", "{files}"]);
    assert!(manifest::parse(id, &value.to_string()).is_ok());
    // A form with a package and without files builds and lists its units with its own words.
    let rust = String::from_utf8(
        manifest::builtin_file("rust", "pack.json")
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    for field in ["env", "list", "units"] {
        let mut value: Value = serde_json::from_str(&rust).unwrap();
        value["mutation"]["related"][0]["switch"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        let error = manifest::parse("rust", &value.to_string())
            .expect_err(field)
            .message;
        assert!(
            error.contains("A form without files needs env, list and units."),
            "{error}"
        );
    }
}

#[test]
fn a_form_with_files_runs_the_named_files_in_place_of_its_args() {
    let form = files_form();
    let prefix = words("npx runner");
    let keep = words("--silent");
    let full = Full {
        command: "npx runner related src/a.ts --run --silent",
        keep: &keep,
        prefix: Some(&prefix),
        form: &form,
        kept: None,
    };
    assert_eq!(
        full.select(&words("tests/a.test.ts tests/b c.test.ts"))
            .as_deref(),
        Some("npx runner run tests/a.test.ts tests/b c.test.ts --isolate --silent")
    );
    assert_eq!(
        full.select(&["tests/b c.test.ts".to_owned()]).as_deref(),
        Some("npx runner run 'tests/b c.test.ts' --isolate --silent")
    );
    // A name that reads as an option, or no name, selects nothing.
    assert_eq!(full.select(&words("-t")), None);
    assert_eq!(full.select(&[]), None);
    // Without the words before the form's arguments, there is no command.
    let without = Full {
        prefix: None,
        ..full
    };
    assert_eq!(without.select(&words("tests/a.test.ts")), None);
}

#[test]
fn the_check_reads_both_error_forms_and_the_innermost_switch_at_the_column_holds_the_error() {
    let copy = Path::new("/state/switched/src");
    let places = error_places(
        "src/a.ts(3,41): error TS2322: Type 'undefined' is not assignable to type 'number'.\nsrc/b.rs:7:2: error[E1]: bad\nsrc/a.ts(9,1): error TS1005: ';' expected.\nsrc/c.ts(4,1): warning TS1: not counted\n",
        ": error",
        copy,
    );
    assert_eq!(
        places.into_iter().collect::<Vec<_>>(),
        [
            ("src/a.ts".to_owned(), 3, 41),
            ("src/a.ts".to_owned(), 9, 1),
            ("src/b.rs".to_owned(), 7, 2),
        ]
    );
    let site = |id: &str, lines: (usize, usize), columns: (usize, usize)| Site {
        id: id.into(),
        number: 1,
        lines,
        columns,
    };
    // Two switches nest on line 3, a third lies beside them, and a fourth spans lines 5 to 6.
    let sites = [
        site("outer", (3, 3), (10, 80)),
        site("inner", (3, 3), (30, 60)),
        site("beside", (3, 3), (90, 120)),
        site("long", (5, 6), (20, 8)),
    ];
    let ids = |line, column| {
        let mut found = switches_at(&sites, line, column)
            .into_iter()
            .map(|site| site.id.as_str())
            .collect::<Vec<_>>();
        found.sort();
        found
    };
    assert_eq!(ids(3, 41), ["inner"]);
    assert_eq!(ids(3, 20), ["outer"]);
    assert_eq!(ids(3, 95), ["beside"]);
    // A place on the line outside every switch blames each switch on the line.
    assert_eq!(ids(3, 5), ["beside", "inner", "outer"]);
    assert_eq!(ids(5, 25), ["long"]);
    assert_eq!(ids(6, 3), ["long"]);
    assert_eq!(ids(6, 9), ["long"]);
    assert!(ids(4, 1).is_empty());
    // Without a column, as for a build error, the error belongs to each switch on its line.
    assert_eq!(ids(3, 0), ["beside", "inner", "outer"]);
    assert_eq!(ids(6, 0), ["long"]);
}

#[test]
fn the_units_of_a_form_with_files_are_the_test_files_of_a_whole_report() {
    let form = files_form();
    let pass = include_str!("../../tests/fixtures/vitest-3.2.4-related-pass.txt");
    let units = switched::units(&form, pass);
    let expected = test_report::executed_files(pass)
        .unwrap()
        .into_iter()
        .filter(|file| file.project.is_none())
        .map(|file| vec![file.file])
        .collect::<Vec<_>>();
    assert!(!expected.is_empty());
    assert_eq!(units, expected);
    // A report of a failed run names no unit.
    let failed = include_str!("../../tests/fixtures/vitest-3.2.7-two-files.txt");
    assert!(switched::units(&form, failed).is_empty());
    let jest = include_str!("../../tests/fixtures/jest-29.7-pass.txt");
    assert_eq!(switched::units(&form, jest).len(), 8);
}
