use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn watch(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
}

/// The commit a release build sets in `ADLC_BUILD_COMMIT`. Other builds have
/// none: a git lookup here would go stale when a source file changes, so the
/// core hashes the running binary instead.
fn build_commit() -> Option<String> {
    println!("cargo:rerun-if-env-changed=ADLC_BUILD_COMMIT");
    let commit = env::var("ADLC_BUILD_COMMIT").ok()?;
    let commit = commit.trim();
    (!commit.is_empty()).then(|| commit.to_string())
}

fn main() {
    if let Some(commit) = build_commit() {
        println!("cargo:rustc-env=ADLC_BUILD_COMMIT={commit}");
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../packs");
    watch(&root);
    let mut manifests: Vec<_> = fs::read_dir(&root)
        .expect("Read packs/ to generate the built-in manifest list")
        .map(|entry| entry.expect("Read a pack folder").path().join("pack.json"))
        .filter(|path| path.is_file())
        .collect();
    manifests.sort();
    let mut output = String::from("const BUILT_IN: &[EmbeddedPack] = &[\n");
    for manifest in manifests {
        let dir = manifest.parent().unwrap();
        let id = dir.file_name().unwrap().to_str().unwrap();
        let text = fs::read_to_string(&manifest).expect("Read a pack manifest");
        let value: Value = serde_json::from_str(&text).expect("Read pack manifest JSON");
        let mut files = vec!["pack.json".to_string()];
        for check in value["staticChecks"].as_array().into_iter().flatten() {
            if let Some(file) = check["lint"].as_str() {
                files.push(file.into());
            }
        }
        if let Some(rules) = value["rules"].as_str() {
            files.push(rules.into());
        }
        if let Some(grammars) = value["grammars"].as_array() {
            for grammar in grammars {
                files.push(grammar["wasm"].as_str().unwrap().into());
            }
        }
        files.sort();
        files.dedup();
        output.push_str(&format!(
            "EmbeddedPack {{ id: {id:?}, manifest: {text:?}, files: &["
        ));
        for name in files {
            assert!(
                !name.contains(['\\', ':'])
                    && !name.split('/').any(|part| ["", ".", ".."].contains(&part)),
                "pack asset must be a relative path"
            );
            let path = dir.join(&name);
            watch(&path);
            output.push_str(&format!(
                "({name:?}, include_bytes!({:?})),",
                path.canonicalize().unwrap()
            ));
        }
        output.push_str("] },\n");
    }
    output.push_str("];\n");
    let target = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("built_in.rs");
    fs::write(target, output).expect("Write the generated manifest list to OUT_DIR");
}
