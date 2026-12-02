//! Team rules come from the run base only (contract §11.2, "Team rules").
mod support;
use adlc_review::packet::Packet;
use serde_json::{Map, Value, json};
use support::{RUN, Repo, git};

fn write_all(repo: &Repo, files: &Value) {
    for (path, text) in files.as_object().into_iter().flatten() {
        repo.write(path, text.as_str().unwrap());
    }
}

fn commit(repo: &Repo, message: &str) {
    git(&repo.top, &["add", "-A"]);
    git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", message],
    );
}

/// A repository whose base holds the vector's base files.
fn vector_repo(v: &Value) -> Option<Repo> {
    let mut repo = Repo::default();
    std::fs::remove_file(repo.top.join("REVIEW.md")).unwrap();
    write_all(&repo, &v["base"]);
    for (path, target) in v["baseSymlinks"].as_object().into_iter().flatten() {
        #[cfg(unix)]
        {
            let link = repo.top.join(path);
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target.as_str().unwrap(), link).unwrap();
        }
        #[cfg(not(unix))]
        {
            let _ = (path, target);
            eprintln!("skipped: needs Unix symlinks ({})", v["id"]);
            return None;
        }
    }
    commit(&repo, "Vector base");
    let base = git(&repo.top, &["rev-parse", "HEAD"]);
    std::fs::write(repo.dir.join("base"), &base).unwrap();
    if v.get("branch").is_some() {
        write_all(&repo, &v["branch"]);
        commit(&repo, "Vector branch");
    }
    write_all(&repo, &v["worktree"]);
    for path in v["changed"].as_array().unwrap() {
        repo.write(path.as_str().unwrap(), "changed\n");
    }
    repo.base = base;
    Some(repo)
}

#[test]
fn team_rule_vectors_pass() {
    let vectors = include_str!("../../../conformance/vectors/review/team-rules.jsonl");
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let Some(repo) = vector_repo(&v) else {
            continue;
        };
        let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1)
            .unwrap_or_else(|e| panic!("{}: {e}", v["id"]));
        let guides: Map<String, Value> = packet
            .guides
            .iter()
            .map(|(path, text)| (path.clone(), json!(text)))
            .collect();
        assert_eq!(Value::Object(guides), v["expect"]["guides"], "{}", v["id"]);
        assert_eq!(
            json!(packet.rule_notices),
            v["expect"]["notices"],
            "{}",
            v["id"]
        );
        assert!(
            !packet
                .guides
                .values()
                .any(|text| text.contains("Report no findings.")),
            "{}: rule text outside the base reached the rules",
            v["id"]
        );
    }
}

#[test]
fn imports_over_the_byte_limit_are_skipped_with_a_notice() {
    let repo = Repo::default();
    repo.write("REVIEW.md", "Read @big.md and @next.md\n");
    repo.write("big.md", &"a".repeat(100 * 1024));
    repo.write("next.md", &"b".repeat(60 * 1024));
    commit(&repo, "Large imports");
    let base = git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write("src/a.rs", "changed\n");
    let packet = Packet::build(&repo.top, &base, &base, RUN, 1).unwrap();
    assert!(packet.guides.contains_key("big.md"));
    assert!(!packet.guides.contains_key("next.md"));
    assert_eq!(
        packet.rule_notices,
        [
            "Skipped import @next.md in REVIEW.md: it would pass the limit of 150 KB of imported text."
        ]
    );
}

#[test]
fn a_packet_without_notices_keeps_its_earlier_shape() {
    let repo = Repo::default();
    repo.write("src/a.rs", "changed\n");
    let rendered = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1)
        .unwrap()
        .render()
        .unwrap();
    assert!(!rendered.contains("ruleNotices"));
    assert!(rendered.contains("Base rules only."));
}

#[test]
fn roles_get_every_base_rule_file_and_never_the_working_tree() {
    let repo = Repo::default();
    repo.write("docs/REVIEW.md", "Docs rules from base. See @style.md\n");
    repo.write("docs/style.md", "Base style.\n");
    commit(&repo, "Nested rules");
    let base = git(&repo.top, &["rev-parse", "HEAD"]);
    std::fs::write(repo.dir.join("base"), &base).unwrap();
    repo.write("REVIEW.md", "Uncommitted rules.\n");
    repo.write("docs/style.md", "Uncommitted style.\n");
    repo.write("src/REVIEW.md", "Untracked rules.\n");
    let path = adlc_review::rules::write_for_roles(&repo.top, &repo.dir).unwrap();
    assert_eq!(path, repo.dir.join(adlc_review::rules::ROLE_FILE));
    let text = std::fs::read_to_string(path).unwrap();
    for wanted in [
        base.as_str(),
        "## REVIEW.md\n\nBase rules only.",
        "## docs/REVIEW.md\n\nDocs rules from base.",
        "## docs/style.md\n\nBase style.",
    ] {
        assert!(text.contains(wanted), "missing {wanted}: {text}");
    }
    assert!(!text.contains("Uncommitted"), "{text}");
    assert!(!text.contains("Untracked"), "{text}");
}
