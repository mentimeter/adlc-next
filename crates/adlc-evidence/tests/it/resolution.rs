use crate::support;
use adlc_evidence::resolution::{self, Kind, Tier};
use support::*;

/// Each vector certifies a change, moves origin's default branch so that the two conflict,
/// then resolves the conflict by a merge or a rebase. The check finds the resolution and its
/// tier with plain git (contract §9.1, "Conflict resolutions").
#[test]
fn resolution_vectors() {
    const FILE: &str = "evidence/resolution.jsonl";
    let cases = adlc_conformance::vectors::parse(
        FILE,
        include_str!("../../../../conformance/vectors/evidence/resolution.jsonl"),
    )
    .unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        adlc_conformance::schema::check_vector(FILE, &case.value)
            .unwrap_or_else(|error| panic!("{}: {error}", case.at()));
        let v = &case.value;
        let text = |key: &str| v[key].as_str().unwrap();
        let file = text("file");
        let write = |repo: &Repo, path: &str, content: &str| {
            let path = repo.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        };
        let files = |key: &str| {
            v[key]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(path, content)| (path.clone(), content.as_str().unwrap().to_owned()))
                .collect::<Vec<_>>()
        };
        let repo = Repo::new();
        write(&repo, "README.md", "# Project\n");
        write(&repo, file, text("base"));
        git(&repo.0, &["add", "-A"]);
        git(&repo.0, &["commit", "--quiet", "-m", "base"]);
        let base = repo.head();
        git(&repo.0, &["checkout", "--quiet", "-b", "change", &base]);
        write(&repo, file, text("change"));
        for (path, content) in files("changeFiles") {
            write(&repo, &path, &content);
        }
        git(&repo.0, &["add", "-A"]);
        git(&repo.0, &["commit", "--quiet", "-m", "certified change"]);
        let certified = repo.head();
        git(&repo.0, &["checkout", "--quiet", "main"]);
        let main = repo.commit(file, text("main"));
        let started = match text("kind") {
            "merge" => {
                git(&repo.0, &["checkout", "--quiet", "change"]);
                output(
                    &repo.0,
                    &["merge", "--quiet", "--no-ff", "--no-edit", "main"],
                    &[],
                )
            }
            _ => {
                git(&repo.0, &["checkout", "--quiet", "-b", "rebased", &main]);
                output(&repo.0, &["cherry-pick", &certified], &[])
            }
        };
        assert_eq!(
            started.status.success(),
            v["expect"] == "none",
            "{}: {}",
            case.at(),
            String::from_utf8_lossy(&started.stderr)
        );
        if let Some(resolved) = v["resolved"].as_str() {
            write(&repo, file, resolved);
            for (path, content) in files("edits") {
                write(&repo, &path, &content);
            }
            git(&repo.0, &["add", "-A"]);
            git(
                &repo.0,
                &["commit", "--quiet", "--no-edit", "--allow-empty"],
            );
        }
        let head = git(&repo.0, &["rev-parse", "HEAD"]);
        let found = resolution::find(&repo.0, &certified, &head, &main).unwrap();
        let tier = found.as_ref().map(|found| found.tier.as_str());
        let expected = Some(text("expect")).filter(|expect| *expect != "none");
        assert_eq!(tier, expected, "{}: {found:?}", case.at());
        let Some(found) = found else {
            continue;
        };
        assert_eq!(found.commit, head, "{}", case.at());
        let kind = if text("kind") == "merge" {
            Kind::Merge
        } else {
            Kind::Rebase
        };
        assert_eq!(found.kind, kind, "{}", case.at());
        assert_eq!(found.conflicted, [file], "{}", case.at());
        assert_eq!(
            found.outside.is_empty(),
            found.tier != Tier::Outside,
            "{}",
            case.at()
        );
        // The resolution diff is git's merge, with its markers, against the committed tree.
        let diff = git_bytes(
            &repo.0,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--binary",
                "--full-index",
                &found.merged,
                &format!("{head}^{{tree}}"),
                "--",
            ],
            &[],
        );
        assert_eq!(found.diff, adlc_evidence::sha256(&diff), "{}", case.at());
        // The new line of an edited hunk is an added line, which the resolution round
        // mutates. Its number is in the committed file.
        if v["id"].as_str().unwrap().ends_with("writes-a-new-line") {
            assert_eq!(found.added.get(file), Some(&vec![3]), "{}", case.at());
        }
    }
}
