//! Collects the `testSupport` globs of every built-in pack, so the signal rules hold no
//! language-specific code (contract §5, "Paths that change no behavior").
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
    for manifest in manifests {
        println!("cargo:rerun-if-changed={}", manifest.display());
        let text = fs::read_to_string(&manifest).expect("Read a pack manifest");
        let value: Value = serde_json::from_str(&text).expect("Read pack manifest JSON");
        for glob in value["testSupport"].as_array().into_iter().flatten() {
            globs.push(glob.as_str().expect("testSupport holds strings").to_owned());
        }
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("test_support.rs");
    fs::write(out, format!("const TEST_SUPPORT: &[&str] = &{globs:?};\n"))
        .expect("Write the test support globs");
}
