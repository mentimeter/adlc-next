//! Team rules come from the run base only (contract §11.2, "Team rules").
use crate::support;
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
    #[cfg_attr(not(unix), allow(clippy::never_loop))]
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
    let vectors = include_str!("../../../../conformance/vectors/review/team-rules.jsonl");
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

#[test]
fn rule_control_vectors_pass() {
    use adlc_review::{controls, findings::Finding};
    let vectors = include_str!("../../../../conformance/vectors/review/rule-controls.jsonl");
    for line in vectors.lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        let guides = v["guides"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(path, text)| (path.clone(), text.as_str().unwrap().to_string()))
            .collect();
        let (found, notices) = controls::read(&guides);
        let findings: Vec<Finding> = v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let merged: Vec<Value> = f["merged"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, r)| json!({"id":format!("{}-m{i}", f["id"].as_str().unwrap()),"reviewer":r}))
                    .collect();
                serde_json::from_value(json!({"id":f["id"],"reviewer":f["reviewer"],"severity":f["severity"],"path":f["path"],"line":1,"text":"Synthetic finding.","merged":merged})).unwrap()
            })
            .collect();
        let (kept, actions) = controls::apply(&found, findings);
        let kept: Vec<Value> = kept
            .iter()
            .map(|f| json!({"id":f.id,"severity":f.severity}))
            .collect();
        assert_eq!(json!(kept), v["expect"]["findings"], "{}", v["id"]);
        assert_eq!(json!(actions), v["expect"]["actions"], "{}", v["id"]);
        assert_eq!(json!(notices), v["expect"]["notices"], "{}", v["id"]);
    }
}

#[test]
fn rule_controls_reach_the_packet() {
    let repo = Repo::default();
    repo.write(
        "REVIEW.md",
        "Base rules only.\n```adlc-review\n{\"severity\":[{\"paths\":[\"**\"],\"set\":\"low\"}]}\n```\n",
    );
    commit(&repo, "Controls");
    let base = git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write("src/a.rs", "changed\n");
    let packet = Packet::build(&repo.top, &base, &base, RUN, 1).unwrap();
    assert_eq!(packet.controls.len(), 1);
    assert!(packet.rule_notices.is_empty());
    let rendered = packet.render().unwrap();
    assert!(
        rendered.contains(
            r#""ruleControls":[{"severity":[{"paths":["**"],"set":"low"}],"source":"REVIEW.md"}]"#
        ),
        "{rendered}"
    );
}

/// Point `origin/HEAD` at `origin/main`, set to `commit`.
fn remote_default(repo: &Repo, commit: &str) {
    git(
        &repo.top,
        &["update-ref", "refs/remotes/origin/main", commit],
    );
    git(
        &repo.top,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
}

#[test]
fn newer_rules_on_the_default_branch_add_a_notice_and_never_apply() {
    let repo = Repo::default();
    let base = repo.base.clone();
    repo.write("REVIEW.md", "Newer rules on main.\n");
    commit(&repo, "Newer rules");
    let newer = git(&repo.top, &["rev-parse", "HEAD"]);
    git(&repo.top, &["reset", "-q", "--hard", &base]);
    remote_default(&repo, &newer);
    repo.write("src/a.rs", "changed\n");
    let packet = Packet::build(&repo.top, &base, &base, RUN, 1).unwrap();
    assert_eq!(packet.guides["REVIEW.md"], "Base rules only.\n");
    assert_eq!(
        packet.rule_notices,
        ["Rules changed on origin/main since this run's base; rebase to use them."]
    );
    assert_eq!(packet.manifest().unwrap()["rulesFrom"], base);
}

#[test]
fn an_older_or_equal_default_branch_adds_no_notice() {
    let repo = Repo::default();
    remote_default(&repo, &repo.base);
    repo.write("src/a.rs", "changed\n");
    let packet = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap();
    assert!(packet.rule_notices.is_empty());
    // A default branch behind the base is older, even when its rules differ.
    let older = repo.base.clone();
    repo.write("REVIEW.md", "Rules after the default branch.\n");
    commit(&repo, "Later rules");
    let base = git(&repo.top, &["rev-parse", "HEAD"]);
    remote_default(&repo, &older);
    let packet = Packet::build(&repo.top, &base, &base, RUN, 1).unwrap();
    assert!(packet.rule_notices.is_empty(), "{:?}", packet.rule_notices);
}

#[test]
fn a_later_round_names_the_rules_commit() {
    let repo = Repo::default();
    repo.write("src/a.rs", "first\n");
    commit(&repo, "First round");
    let from = git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write("src/a.rs", "fixed\n");
    let packet = Packet::build(&repo.top, &repo.base, &from, RUN, 2).unwrap();
    assert_eq!(packet.rules_from.as_deref(), Some(repo.base.as_str()));
    assert!(
        packet
            .render()
            .unwrap()
            .contains(&format!("\"rulesFrom\":\"{}\"", repo.base))
    );
}

#[test]
fn a_control_lowers_a_correctness_finding_to_a_follow_up_and_records_it() {
    use adlc_models::ModelsConfig;
    use adlc_review::step::{self, Action, Context};
    let mut repo = Repo::default();
    repo.write(
        "REVIEW.md",
        "Base rules only.\n```adlc-review\n{\"severity\":[{\"paths\":[\"src/**\"],\"set\":\"low\"}]}\n```\n",
    );
    commit(&repo, "Controls");
    repo.base = git(&repo.top, &["rev-parse", "HEAD"]);
    std::fs::write(repo.dir.join("base"), &repo.base).unwrap();
    repo.write("src/a.rs", "changed\n");
    let provider = support::StandIn {
        finding: true,
        ..Default::default()
    };
    let action = step::advance(&Context {
        top: &repo.top,
        run_dir: &repo.dir,
        run: RUN,
        base: &repo.base,
        reviewers: vec!["correctness".into(), "tests".into()],
        may_write: vec!["src/**".into()],
        frozen: vec![],
        signals: vec!["behavior-change".into()],
        config: &ModelsConfig::builtin(),
        provider: Some(&provider),
    })
    .unwrap();
    assert_eq!(action, Action::Pass);
    let state = adlc_review::state::load(&repo.dir).unwrap().unwrap();
    assert_eq!(state.follow_ups.len(), 1);
    assert_eq!(
        state.rule_actions,
        [format!(
            "{}: severity high -> low by REVIEW.md.",
            state.follow_ups[0].id
        )]
    );
}

#[test]
fn team_lint_advice_and_block_notices_reach_the_packet() {
    let repo = Repo::default();
    repo.write(
        "REVIEW.md",
        "Base rules only.\n```adlc-lint\n{\"schema\":\"adlc.lint/1\",\"rules\":[{\"id\":\"no-todo\",\"severity\":\"advice\",\"message\":\"No TODO notes.\",\"fix\":\"Open an issue.\",\"pattern\":\"TODO\"}]}\n```\n```adlc-lint\n{not json\n```\n",
    );
    commit(&repo, "Team lint");
    let base = git(&repo.top, &["rev-parse", "HEAD"]);
    repo.write("src/a.rs", "// TODO: remove\n");
    let packet = Packet::build(&repo.top, &base, &base, RUN, 1).unwrap();
    assert_eq!(
        packet.rule_notices,
        ["Kept the adlc-lint block 2 in REVIEW.md as prose: it is not valid JSON."]
    );
    assert!(
        packet
            .lint
            .advice
            .iter()
            .any(|a| a["rule"] == "team-no-todo" && a["path"] == "src/a.rs"),
        "{:?}",
        packet.lint.advice
    );
}
