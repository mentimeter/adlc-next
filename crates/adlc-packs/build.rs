use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../packs");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut manifests: Vec<_> = fs::read_dir(&root)
        .expect("Read packs/ to generate the built-in manifest list")
        .map(|entry| entry.expect("Read a pack folder").path().join("pack.json"))
        .filter(|path| path.is_file())
        .collect();
    manifests.sort();
    let mut output = String::from("const BUILT_IN: &[(&str, &str)] = &[\n");
    for manifest in manifests {
        let id = manifest
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        output.push_str(&format!("({id:?}, include_str!({:?})),\n", manifest));
    }
    output.push_str("];\n");
    let target = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("built_in.rs");
    fs::write(target, output).expect("Write the generated manifest list to OUT_DIR");
}
