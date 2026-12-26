//! Load one scenario and check the schema of the whole vector file.
#![allow(dead_code)]
use adlc_conformance::{schema, vectors};
use std::{fs, path::Path};

pub fn case(file: &str, scenario: &str) -> vectors::Case {
    let cases = vectors::load(file).unwrap();
    for case in &cases {
        schema::check_vector(file, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
    }
    let mut matching = cases
        .into_iter()
        .filter(|case| case.str("scenario") == scenario);
    let result = matching
        .next()
        .unwrap_or_else(|| panic!("{file}: missing {scenario}"));
    assert!(matching.next().is_none(), "{file}: duplicate {scenario}");
    result
}

#[allow(dead_code)]
pub fn write_allowed(case: &vectors::Case, dir: &Path) {
    for name in case.get("allowed").as_array().unwrap() {
        let path = dir.join(name.as_str().unwrap());
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "{}\n").unwrap();
    }
}

#[allow(dead_code)]
pub fn assert_allowed(case: &vectors::Case, dir: &Path) {
    for name in case.get("allowed").as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(name)).unwrap(),
            "{}\n",
            "{}: {name}",
            case.at()
        );
    }
}
