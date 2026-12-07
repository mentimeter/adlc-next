use adlc_packs::changes::differ;
use serde_json::json;

#[test]
fn snapshot_differ_names_added_removed_modified_and_restored_paths() {
    let before = json!({"files":[
        {"path":"removed.rs","sha256":"one"},
        {"path":"changed.rs","sha256":"one"},
        {"path":"same.rs","sha256":null},
        {"path":"restored.rs","sha256":null}
    ]});
    let after = json!({"files":[
        {"path":"changed.rs","sha256":"two"},
        {"path":"Cargo.lock","sha256":"new"},
        {"path":"restored.rs","sha256":"restored"},
        {"path":"same.rs","sha256":null}
    ]});
    assert_eq!(
        differ(&before, &after),
        ["Cargo.lock", "changed.rs", "removed.rs", "restored.rs"]
    );
    assert!(differ(&before, &before).is_empty());
    let mut reordered = before.clone();
    reordered["files"].as_array_mut().unwrap().reverse();
    assert!(differ(&before, &reordered).is_empty());
}
