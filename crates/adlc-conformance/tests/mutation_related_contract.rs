use adlc_conformance::vectors;
use serde_json::{Value, json};
use std::fs;

#[test]
fn scoped_related_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    for prefix in [
        json!(["pnpm", "--dir", "{dir}", "exec"]),
        json!(["pnpm", "--dir", "{dir}", "exec", "--"]),
        json!(["pnpm", "-C", "{dir}", "exec"]),
        json!(["pnpm", "-C", "{dir}", "exec", "--"]),
    ] {
        assert!(
            pack["mutation"]["relatedPrefixes"]
                .as_array()
                .unwrap()
                .contains(&prefix),
            "{prefix}"
        );
    }
    for prefix in [
        json!(["yarn", "--cwd", "{dir}", "exec"]),
        json!(["yarn", "--cwd", "{dir}", "exec", "--"]),
    ] {
        assert!(
            !pack["mutation"]["relatedPrefixes"]
                .as_array()
                .unwrap()
                .contains(&prefix),
            "{prefix}"
        );
    }
    for text in [
        "pnpm --dir <dir> exec",
        "pnpm -C <dir> exec",
        "On Windows, the folder check always fails, so scoped forms run the selected command.",
        "file path relative to `<dir>`",
        "symbolic link",
        "mutant runs the selected command",
        "`{dir}` once",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}

#[test]
fn recheck_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    let vitest = pack["mutation"]["related"]
        .as_array()
        .unwrap()
        .iter()
        .find(|form| form["endsWith"] == json!(["vitest", "run"]))
        .unwrap();
    // Both the related run and the recheck force file isolation, so a file's result alone is
    // its result inside the related run.
    assert_eq!(
        vitest["args"],
        json!(["related", "{file}", "--run", "--bail=1", "--isolate"])
    );
    assert_eq!(
        vitest["recheck"],
        json!({"args":["run","{file}","--isolate"],"project":["--project","{project}"]})
    );
    for form in pack["mutation"]["related"].as_array().unwrap() {
        if form["endsWith"] != json!(["vitest", "run"]) {
            assert!(form.get("recheck").is_none(), "{form}");
        }
    }
    for text in [
        "`vitest related <file> --run --bail=1 --isolate`",
        "`vitest run <file> --isolate`",
        "#### Mutation: rechecking earlier kills",
        "`lineSha256`",
        "A match must be unique in both results.",
        "lists exactly\n  the killing file",
        "at most a quarter of\nthe time left",
        "the mutant stays\n`pending`",
        "A recheck never makes a survivor",
        "| `rechecked` |",
        "| `new` |",
        "`mutation.related[].recheck`",
        "`recheck` for a kill by the killing file\nalone, `related` or `selected` for a full run",
        "A plan whose killing file no longer exists runs in full",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}
