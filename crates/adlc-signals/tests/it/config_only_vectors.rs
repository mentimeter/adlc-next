use adlc_conformance::{schema, vectors};
use adlc_signals::{Diff, FileChange, Status, config_only_diff};
use serde_json::Value;

const FILE: &str = "retroactive/config-only.jsonl";

// These vectors exercise the classifier, not the separate tree-mode checks.
fn file_change(file: &Value) -> FileChange {
    let status = match file["status"].as_str().expect("checked status") {
        "A" => Status::Added,
        "M" => Status::Modified,
        "D" => Status::Deleted,
        "R" => Status::Renamed {
            from: file["from"].as_str().expect("checked rename source").into(),
        },
        "T" => Status::ModeOnly,
        _ => unreachable!("schema checks status"),
    };
    let old = (status != Status::Added).then(|| "before\n".into());
    let new = (status != Status::Deleted).then(|| "after\n".into());
    FileChange {
        path: file["path"].as_str().expect("checked path").into(),
        status,
        old,
        new,
        binary: file["binary"].as_bool().unwrap_or(false),
        mode_changed: file["mode"].as_bool().unwrap_or(false),
        symlink_changed: file["symlink"].as_bool().unwrap_or(false),
        old_link: false,
        new_link: false,
        generated: file["generated"].as_bool().unwrap_or(false),
        same_bytes: false,
    }
}

#[test]
fn config_only_vectors_pass() {
    let cases = vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/retroactive/config-only.jsonl"),
    )
    .expect("read config-only vectors");
    let mut failures = Vec::new();
    for case in cases {
        schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let diff = Diff {
            base_links: vec![],
            base_rule_imports: vec![],
            base_paths: None,
            generated_rename_sources: Default::default(),
            files: case
                .get("files")
                .as_array()
                .unwrap()
                .iter()
                .map(file_change)
                .collect(),
        };
        let actual = config_only_diff(&diff, case.str("run"));
        let expected = case.get("expect").as_bool().unwrap();
        if actual != expected {
            failures.push(format!("{}: expected {expected}, got {actual}", case.at()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn config_only_schema_rejects_bad_file_shapes() {
    let base = serde_json::json!({
        "id": "config-only.schema", "section": "6", "issue": 666,
        "run": "T-1", "files": [{"path": "biome.json", "status": "M"}], "expect": true
    });
    schema::check_vector(FILE, &base).unwrap();
    for file in [
        serde_json::json!({"path":"biome.json","status":"R"}),
        serde_json::json!({"path":"biome.json","status":"M","from":"src/lib.rs"}),
        serde_json::json!({"path":"biome.json","status":"M","symlink":"yes"}),
        serde_json::json!({"path":"biome.json","status":"M","unknown":true}),
        serde_json::json!({"path":"biome.json","status":"unknown"}),
    ] {
        let mut value = base.clone();
        value["files"] = serde_json::json!([file]);
        assert!(schema::check_vector(FILE, &value).is_err(), "{value}");
    }
}

#[test]
fn proof_schema_accepts_config_only_kind() {
    let mut value: Value = serde_json::from_str(
        include_str!("../../../../conformance/vectors/retroactive/base-proof.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    value["expect"]["kind"] = serde_json::json!("config-only-no-test");
    schema::check_vector("retroactive/base-proof.jsonl", &value).unwrap();
}
