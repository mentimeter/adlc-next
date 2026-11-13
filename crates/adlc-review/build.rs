use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=reviewers");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("reviewers");
    let mut files = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    files.sort();
    let mut source = String::from("pub const FILES: &[(&str, &str)] = &[\n");
    for path in files {
        let name = path.file_name().unwrap().to_str().unwrap();
        source.push_str(&format!(
            "({name:?}, include_str!({:?})),\n",
            path.to_str().unwrap()
        ));
    }
    source.push_str("];\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("reviewers.rs"),
        source,
    )
    .unwrap();
}
