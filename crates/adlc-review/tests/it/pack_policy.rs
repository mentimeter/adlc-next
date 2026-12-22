//! Organisation pack locks and nested pack configs come from the run base only (contract
//! §12, "Rule pack locks and nested configs").
use crate::support;
use adlc_packs::external::Loaded;
use serde_json::{Value, json};
use support::{Repo, git};

/// A repository whose base holds the vector's root config and files. Returns `None` when
/// the vector needs Unix symlinks on another host.
fn vector_repo(v: &Value) -> Option<Repo> {
    let mut repo = Repo::default();
    match v.get("config") {
        Some(config) => repo.write(".adlc/config.json", &config.to_string()),
        None => {
            std::fs::remove_file(repo.top.join(".adlc/config.json")).unwrap();
        }
    }
    for (path, text) in v["base"].as_object().into_iter().flatten() {
        repo.write(path, text.as_str().unwrap());
    }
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
    git(&repo.top, &["add", "-A"]);
    git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Vector base"],
    );
    repo.base = git(&repo.top, &["rev-parse", "HEAD"]);
    Some(repo)
}

fn actual(choice: &adlc_packs::rule_packs::Choice, with_external: bool) -> Value {
    let mut value = json!({
        "packs": choice.packs.iter().map(|pack| &pack.id).collect::<Vec<_>>(),
    });
    if with_external {
        value["external"] = choice
            .external
            .iter()
            .map(|pack| {
                json!({
                    "id": pack.config.id,
                    "path": pack.config.path,
                    "paths": pack.config.paths,
                    "state": match pack.state {
                        Loaded::Active(_) => "active",
                        Loaded::Refused(_) => "refused",
                        Loaded::Unread => "unread",
                    },
                })
            })
            .collect();
    }
    value
}

#[test]
fn pack_policy_vectors_pass() {
    let file = "packs/pack-policy.jsonl";
    let cases = adlc_conformance::vectors::load(file).unwrap();
    assert!(cases.len() >= 20, "add vectors to {file}");
    let mut failures = Vec::new();
    for case in &cases {
        let v = &case.value;
        adlc_conformance::schema::check_vector(file, v)
            .unwrap_or_else(|e| panic!("{}: {e}", case.at()));
        let Some(repo) = vector_repo(v) else {
            continue;
        };
        let expect = &v["expect"];
        let choice = adlc_review::external::base_choice(&repo.top, &repo.base)
            .unwrap_or_else(|e| panic!("{}: git failed: {e}", case.at()));
        match (choice, expect["refused"].as_str()) {
            (Ok(choice), None) => {
                let mut want = expect.clone();
                let with_external = want.get("external").is_some();
                if !with_external {
                    want.as_object_mut().unwrap().remove("external");
                }
                let got = actual(&choice, with_external);
                if got != want {
                    failures.push(format!("{}: got {got}", case.at()));
                }
                if !with_external && !choice.external.is_empty() {
                    failures.push(format!("{}: unexpected external packs", case.at()));
                }
            }
            (Ok(choice), Some(needle)) => failures.push(format!(
                "{}: expected a refusal with {needle:?}, got {}",
                case.at(),
                actual(&choice, true)
            )),
            (Err(error), needle) => {
                let text = format!("{} {}", error.message, error.next);
                if !needle.is_some_and(|needle| text.contains(needle)) {
                    failures.push(format!("{}: refused with {text}", case.at()));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The working tree and the branch never change the locks or nested packs of a run.
#[test]
fn policy_and_nested_configs_come_from_the_base_only() {
    let mut repo = Repo::default();
    repo.write(
        ".adlc/config.json",
        r#"{"policy": "policy/org.json", "packs": {"use": ["accessibility", "rust-lint", "typescript-lint"]}}"#,
    );
    repo.write(
        "policy/org.json",
        r#"{"packs": {"lock": ["accessibility"]}}"#,
    );
    git(&repo.top, &["add", "-A"]);
    git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Base"],
    );
    repo.base = git(&repo.top, &["rev-parse", "HEAD"]);
    // A branch commit and the working tree lock a pack that the base does not use, and add
    // a nested config that turns a pack off.
    repo.write(
        "policy/org.json",
        r#"{"packs": {"lock": ["visual-check"]}}"#,
    );
    repo.write("web/.adlc/config.json", r#"{"packs": {"off": []}}"#);
    git(&repo.top, &["add", "-A"]);
    git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Branch"],
    );
    repo.write(
        "policy/org.json",
        r#"{"packs": {"lock": ["visual-check"]}}"#,
    );
    let choice = adlc_review::external::base_choice(&repo.top, &repo.base)
        .unwrap()
        .unwrap();
    assert_eq!(
        actual(&choice, true),
        json!({"packs": ["accessibility", "rust-lint", "typescript-lint"], "external": []})
    );
    // The branch commit as a base reads its own policy: its lock refuses first.
    let head = git(&repo.top, &["rev-parse", "HEAD"]);
    let error = adlc_review::external::base_choice(&repo.top, &head)
        .unwrap()
        .unwrap_err();
    assert!(
        error.message.contains("Pack `visual-check` is locked on"),
        "{error}"
    );
}

/// The reviewer guides of a nested pack apply only to changed paths under its folder.
#[test]
fn a_nested_pack_applies_only_under_its_folder() {
    let mut repo = Repo::default();
    repo.write(
        "web/.adlc/config.json",
        r#"{"packs": {"external": [{"id": "web-names", "path": "tools/names"}]}}"#,
    );
    repo.write(
        "web/tools/names/pack.json",
        r#"{"schema": "adlc.external-pack/1", "id": "web-names", "version": "0.1.0", "rules": [{"id": "web-names/widget-name", "level": "advice", "verify": "manual", "anchor": "reviewer#widget-names"}], "prose": {"reviewer": "reviewer.md"}}"#,
    );
    repo.write(
        "web/tools/names/reviewer.md",
        "# Names\n\n## Widget names\n\nEach widget has a name.\n",
    );
    git(&repo.top, &["add", "-A"]);
    git(
        &repo.top,
        &["-c", "commit.gpgsign=false", "commit", "-qm", "Base"],
    );
    repo.base = git(&repo.top, &["rev-parse", "HEAD"]);
    let packs = adlc_review::external::base_packs(&repo.top, &repo.base).unwrap();
    let outside = adlc_review::external::reviewer_guides(&packs, &["src/a.rs".to_owned()]);
    assert!(outside.is_empty(), "{outside:?}");
    let inside = adlc_review::external::reviewer_guides(&packs, &["web/src/button.tsx".to_owned()]);
    assert_eq!(
        inside.keys().collect::<Vec<_>>(),
        ["web/tools/names/reviewer.md"]
    );
}
