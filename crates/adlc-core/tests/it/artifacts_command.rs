//! `adlc-next artifacts`: the run's pages written again from its records, and published on
//! request, against a loopback GitHub stub.
use crate::feedback::{command, fixture, record, reply};
use crate::pull_server;

use adlc_core::{git, state};
use serde_json::{Value, json};

const REPOSITORY: &str = "example/project";
const REPORT: &str = "adlc-run-report";

fn head(root: &std::path::Path) -> String {
    let status = adlc_conformance::test_env::git()
        .current_dir(root)
        .args(["commit", "--allow-empty", "-q", "-m", "Synthetic change"])
        .status()
        .unwrap();
    assert!(status.success());
    let output = adlc_conformance::test_env::git()
        .current_dir(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn the_command_writes_the_pages_and_publishes_them_only_on_request() {
    let no_commit = fixture("artifacts-no-commit", None);
    let output = command(&no_commit.root.path)
        .args(["artifacts", "--run", no_commit.run.as_str()])
        .output()
        .unwrap();
    assert_eq!(reply(&output)["refusal"]["code"], "no-commit", "{output:?}");
    // (label, has a pull request record, --publish, expected refusal code)
    for (label, recorded, publish, refused) in [
        ("artifacts-write", false, false, None),
        ("artifacts-write-recorded", true, false, None),
        ("artifacts-publish", true, true, None),
        (
            "artifacts-publish-no-record",
            false,
            true,
            Some("no-pull-request"),
        ),
    ] {
        let fx = fixture(label, None);
        let sha = head(&fx.root.path);
        let dir = state::run_dir(&git::discover(&fx.root.path).unwrap().common_dir, &fx.run);
        if recorded {
            std::fs::write(dir.join("pull-request.json"), format!("{}\n", record(&sha))).unwrap();
        }
        let server = pull_server::Server::new();
        let path = format!("/repos/{REPOSITORY}/pulls/7/artifacts/{REPORT}");
        server.respond_path(&path, 201, json!({"number": 3}));
        let mut args = vec!["artifacts", "--run", fx.run.as_str()];
        if publish {
            args.push("--publish");
        }
        let output = command(&fx.root.path)
            .args(&args)
            .env("GITHUB_API_URL", &server.url)
            .env("GITHUB_REPOSITORY", REPOSITORY)
            .env("GH_TOKEN", ["synthetic", "write"].join("-"))
            .output()
            .unwrap();
        let reply = reply(&output);
        let requests = server.requests.lock().unwrap().clone();
        if let Some(code) = refused {
            assert_eq!(output.status.code(), Some(1), "{label}: {reply}");
            assert_eq!(reply["refusal"]["code"], code, "{label}: {reply}");
            assert!(requests.is_empty(), "{label}: {requests:?}");
            continue;
        }
        assert_eq!(output.status.code(), Some(0), "{label}: {reply}");
        assert_eq!(reply["commit"], sha.as_str(), "{label}");
        // A local origin is not a GitHub remote: the level is off, so only the run report.
        let names: Vec<&str> = reply["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|page| page["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, [REPORT], "{label}: {reply}");
        let page = std::fs::read_to_string(dir.join("artifacts").join(format!("{REPORT}.html")))
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        assert!(page.starts_with("<!doctype html>"), "{label}");
        if publish {
            // One write: the page, tied to the recorded head. The record keeps its URL.
            assert_eq!(requests.len(), 1, "{label}: {requests:?}");
            assert!(
                requests[0].starts_with(&format!("PUT {path}")),
                "{requests:?}"
            );
            let body = server.bodies.lock().unwrap()[0].clone();
            assert_eq!(body["commit_oid"], sha.as_str());
            assert_eq!(body["body"], page.as_str());
            let url = "https://github.com/example/project/pull/7/artifacts/3";
            assert_eq!(reply["artifacts"][0]["url"], url, "{reply}");
            let kept: Value =
                serde_json::from_slice(&std::fs::read(dir.join("pull-request.json")).unwrap())
                    .unwrap();
            assert_eq!(kept["artifacts"][0]["url"], url, "{kept}");
            assert_eq!(kept["headSha"], sha.as_str(), "{kept}");
        } else {
            // Without --publish, nothing goes to the host and the page passes GitHub's filter.
            assert!(requests.is_empty(), "{label}: {requests:?}");
            assert!(reply["artifacts"][0].get("problem").is_none(), "{reply}");
            assert!(reply["artifacts"][0].get("url").is_none(), "{reply}");
            assert_eq!(
                page.contains("pull/7"),
                recorded,
                "{label}: the report links the pull request"
            );
        }
    }
}
