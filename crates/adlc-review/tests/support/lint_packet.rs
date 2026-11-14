use super::support::{RUN, Repo};
use adlc_review::packet::{DATA_HEADER, Packet};
use serde_json::Value;
use sha2::{Digest, Sha256};

#[test]
fn lint_listing_is_rebuilt_from_the_reviewed_tree_and_scrubbed() {
    let repo = Repo::default();
    let secret = ["ghp_", &"a".repeat(36)].concat();
    repo.write("src/sample.ts", &format!("// adlc-lint-ignore code-from-string -- This fixture exercises trusted generated expressions {secret}\neval(source);\n// eslint-disable-next-line x\nrun();\n"));
    std::fs::write(repo.dir.join("lint.json"), "{}").unwrap();
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(&packet).unwrap();
    let entries = value["lint"]["ignores"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["kind"], "adlc-lint");
    assert_eq!(entries[0]["target"], 2);
    assert!(!entries[0]["reason"].as_str().unwrap().contains(&secret));
    assert!(
        entries[0]["reason"]
            .as_str()
            .unwrap()
            .contains("<redacted:token>")
    );
    assert_eq!(entries[1]["kind"], "other-tool");
    assert!(
        value["lint"]["advice"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["rule"] == "lint-off-comment")
    );
    repo.write("src/sample.ts", "run();\n");
    let rebuilt = Packet::between(
        &repo.top, &repo.base, &repo.base, &packet.to, RUN, 1, &packet.to,
    )
    .unwrap();
    assert_eq!(rebuilt.render().unwrap(), packet.render().unwrap());
}

#[test]
fn empty_lint_keeps_packet_bytes_and_hash() {
    let repo = Repo::default();
    repo.write("src/a.rs", "fn changed() {}\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let mut value = serde_json::to_value(&packet).unwrap();
    assert!(value.get("lint").is_none());
    value.as_object_mut().unwrap().remove("lint");
    let original = format!("{DATA_HEADER}\n{value}");
    assert_eq!(packet.render().unwrap(), original);
    assert_eq!(
        packet.manifest().unwrap()["packetHash"],
        format!("sha256:{:x}", Sha256::digest(original.as_bytes()))
    );
    let old: Packet = serde_json::from_value::<Value>(value)
        .and_then(serde_json::from_value)
        .unwrap();
    assert_eq!(old.render().unwrap(), original);
}

#[test]
fn lint_lists_are_capped_and_count_the_remaining_entries() {
    let repo = Repo::default();
    repo.write(
        "notes.txt",
        &"// eslint-disable-next-line x\ncall();\n".repeat(205),
    );
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    let value = serde_json::to_value(packet).unwrap();
    assert_eq!(value["lint"]["ignores"].as_array().unwrap().len(), 200);
    assert_eq!(value["lint"]["advice"].as_array().unwrap().len(), 200);
    assert_eq!(value["lint"]["ignoresMore"], 5);
    assert_eq!(value["lint"]["adviceMore"], 5);
}
