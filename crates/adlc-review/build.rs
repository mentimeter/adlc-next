use std::{env, fs, path::PathBuf};

fn main() {
    let mut source = String::new();
    embed("reviewers", "FILES", &mut source);
    embed("rule-packs", "PACKS", &mut source);
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("reviewers.rs"),
        source,
    )
    .unwrap();
}
fn embed(folder: &str, name: &str, source: &mut String) {
    println!("cargo:rerun-if-changed={folder}");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join(folder);
    let mut files = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    source.push_str(&format!("pub const {name}: &[(&str, &str)] = &[\n"));
    for path in files {
        let name = path.file_name().unwrap().to_str().unwrap();
        source.push_str(&format!(
            "({name:?}, include_str!({:?})),\n",
            path.to_str().unwrap()
        ));
    }
    source.push_str("];\n");
}
