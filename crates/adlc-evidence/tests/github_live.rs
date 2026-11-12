use adlc_evidence::{GitHub, HostVerifier, Secret};
#[test]
fn github_live_is_opt_in() {
    let (Ok(repo), Ok(token)) = (
        std::env::var("ADLC_NEXT_LIVE_REPO"),
        std::env::var("ADLC_NEXT_LIVE_TOKEN"),
    ) else {
        eprintln!(
            "Skipping live GitHub verification: set ADLC_NEXT_LIVE_REPO and ADLC_NEXT_LIVE_TOKEN."
        );
        return;
    };
    let sha = std::env::var("ADLC_NEXT_LIVE_SHA").unwrap_or_else(|_| {
        let output = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("Install git before running the live check.");
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().into()
    });
    let host = GitHub::new("https://api.github.com".into(), repo, Secret::new(token)).unwrap();
    assert_eq!(host.verify(&sha).unwrap().sha, sha);
}
