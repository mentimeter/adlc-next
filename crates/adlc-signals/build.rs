//! Collects the `testSupport` globs, the `testFiles` globs and the focus and skip markers of
//! every built-in pack, so the signal rules hold no language-specific code (contract §5, "Paths that change no behavior").
use serde_json::Value;
use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../packs");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut manifests: Vec<_> = fs::read_dir(&root)
        .expect("Read packs/ to collect the test support globs")
        .map(|entry| entry.expect("Read a pack folder").path().join("pack.json"))
        .filter(|path| path.is_file())
        .collect();
    manifests.sort();
    let mut globs = Vec::new();
    let mut tests = Vec::new();
    let strings = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| item.as_str().expect("pack lists hold strings").to_owned())
            .collect()
    };
    for manifest in manifests {
        println!("cargo:rerun-if-changed={}", manifest.display());
        let text = fs::read_to_string(&manifest).expect("Read a pack manifest");
        let value: Value = serde_json::from_str(&text).expect("Read pack manifest JSON");
        for glob in value["testSupport"].as_array().into_iter().flatten() {
            globs.push(glob.as_str().expect("testSupport holds strings").to_owned());
        }
        tests.push((
            strings(&value["testFiles"]),
            strings(&value["testFocusSkipMarkers"]),
        ));
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("test_support.rs");
    let tests: Vec<String> = tests
        .iter()
        .map(|(files, markers)| format!("(&{files:?}, &{markers:?})"))
        .collect();
    fs::write(
        out,
        format!(
            "const TEST_SUPPORT: &[&str] = &{globs:?};\n/// The `testFiles` globs and the `testFocusSkipMarkers` of each built-in pack.\nconst TEST_FILES: &[(&[&str], &[&str])] = &[{}];\n",
            tests.join(", ")
        ),
    )
        .expect("Write the test support globs");
}
