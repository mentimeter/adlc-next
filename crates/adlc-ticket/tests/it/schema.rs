use adlc_ticket::{TICKET_SCHEMA, schema};
use serde_json::Value;
use std::path::PathBuf;

fn fixtures(kind: &str) -> Vec<PathBuf> {
    std::fs::read_dir(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tickets")
            .join(kind),
    )
    .unwrap()
    .map(|e| e.unwrap().path())
    .filter(|p| p.extension().is_some_and(|e| e == "json"))
    .collect()
}

#[test]
fn published_schema_is_the_embedded_one() {
    let disk = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("schema/adlc.ticket-1.schema.json"),
    )
    .unwrap();
    assert_eq!(disk, TICKET_SCHEMA);
    schema::Schema::parse(&disk).unwrap();
}
#[test]
fn unknown_keyword_is_refused() {
    assert!(
        schema::Schema::parse(r#"{"type":"string","format":"date"}"#)
            .unwrap_err()
            .contains("format")
    );
}
#[test]
fn good_tickets_validate() {
    let files = fixtures("good");
    assert!(!files.is_empty());
    for file in files {
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert!(
            schema::ticket().validate(&value).is_empty(),
            "{}",
            file.display()
        );
    }
    let original: Value =
        serde_json::from_str(include_str!("../fixtures/tickets/good/basic.json")).unwrap();
    for (size, schema_valid, reader_valid) in [
        ("quick", true, true),
        ("light", true, true),
        ("full", true, true),
        ("deep", true, true),
        ("small", false, true),
        ("minimal", false, true),
        ("bounded", false, true),
        ("standard", false, true),
        ("unknown", false, false),
    ] {
        let mut ticket = original.clone();
        ticket["size"] = serde_json::json!(size);
        assert_eq!(
            schema::ticket().validate(&ticket).is_empty(),
            schema_valid,
            "{size}"
        );
        let bytes = serde_json::to_vec(&ticket).unwrap();
        let read = adlc_ticket::ticket::from_bytes(&bytes, ticket["id"].as_str().unwrap());
        assert_eq!(read.is_ok(), reader_valid, "{size}");
        if reader_valid {
            assert_eq!(read.unwrap(), ticket, "{size}");
        }
    }
    // The pull request title is optional, and it is never empty.
    for (name, title, valid) in [
        ("absent", None, true),
        ("conventional", Some("feat(export): export rows"), true),
        ("empty", Some(""), false),
    ] {
        let mut ticket = original.clone();
        if let Some(title) = title {
            ticket["pullRequestTitle"] = serde_json::json!(title);
        }
        let violations = schema::ticket().validate(&ticket);
        assert_eq!(violations.is_empty(), valid, "{name}: {violations:?}");
        if !valid {
            assert!(
                violations.iter().any(|v| v.pointer == "/pullRequestTitle"),
                "{name}: {violations:?}"
            );
        }
        let bytes = serde_json::to_vec(&ticket).unwrap();
        let read = adlc_ticket::ticket::from_bytes(&bytes, ticket["id"].as_str().unwrap());
        assert_eq!(read.is_ok(), valid, "{name}");
    }
}
#[test]
fn bad_tickets_fail_at_their_pointer() {
    let files = fixtures("bad");
    assert!(files.len() >= 10);
    for file in files {
        let value: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let pointer = std::fs::read_to_string(file.with_extension("expect")).unwrap();
        let violations = schema::ticket().validate(&value);
        assert!(
            violations.iter().any(|v| v.pointer == pointer.trim()),
            "{}: {violations:?}",
            file.display()
        );
    }
}

#[test]
fn validator_subset_and_local_refs() {
    let schema = schema::Schema::parse(r##"{"$defs":{"item":{"type":["string","null"],"minLength":2,"pattern":"^a[b-d]{1,2}x?y*z+$"}},"type":"array","minItems":1,"items":{"$ref":"#/$defs/item"}}"##).unwrap();
    assert!(
        schema
            .validate(&serde_json::json!(["abxzz", null]))
            .is_empty()
    );
    for bad in [
        serde_json::json!([]),
        serde_json::json!(["ab"]),
        serde_json::json!([1]),
    ] {
        assert!(!schema.validate(&bad).is_empty());
    }
}
