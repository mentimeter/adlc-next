use crate::support;

use std::path::Path;
use std::process::Command;

fn secret(part: &str) -> String {
    ["synthetic", part, &std::process::id().to_string()].join("-")
}

#[test]
fn eval_service_digest_tracks_endpoint_url_and_model_without_the_judge_key() {
    const CHILD: &str = "ADLC_TEST_DIGEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let repo = std::env::var_os("ADLC_TEST_DIGEST_REPO").unwrap();
        let config = std::env::var_os("ADLC_TEST_DIGEST_CONFIG").unwrap();
        let mode = adlc_core::eval::EvalMode::load(Path::new(&repo), Path::new(&config)).unwrap();
        println!(
            "digest={}",
            mode.gateway_digest("T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH").unwrap()
        );
        return;
    }
    let root = support::scratch_repo("eval-endpoint-digest");
    let dir = adlc_conformance::target_scratch!("eval-endpoint-config");
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"schema":"adlc.eval/1","questions":{"policy":"owner-model","model":"acme/medium","brief":"Keep output portable."}}"#).unwrap();
    let digest = |url: &str, model: &str, key: &str| {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "judge_endpoint::eval_service_digest_tracks_endpoint_url_and_model_without_the_judge_key",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("ADLC_TEST_DIGEST_REPO", &root)
            .env("ADLC_TEST_DIGEST_CONFIG", &path)
            .env("ADLC_JUDGE_URL", url)
            .env("ADLC_JUDGE_MODEL", model)
            .env("ADLC_JUDGE_API_KEY", key)
            .env_remove("AI_GATEWAY_API_KEY")
            .env_remove("ADLC_AI_GATEWAY_URL")
            .env_remove("ADLC_CURL")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        adlc_conformance::test_env::assert_ran_one_test(&output);
        String::from_utf8(output.stdout)
            .unwrap()
            .split("digest=")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_owned()
    };
    let key = secret("digest-a");
    let first = digest("https://first.example.test/v1", "acme/first", &key);
    assert_ne!(
        first,
        digest("https://second.example.test/v1", "acme/first", &key)
    );
    assert_ne!(
        first,
        digest("https://first.example.test/v1", "acme/second", &key)
    );
    assert_eq!(
        first,
        digest(
            "https://first.example.test/v1",
            "acme/first",
            &secret("digest-b")
        )
    );
}
