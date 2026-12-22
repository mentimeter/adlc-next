use adlc_evidence::{Allowed, Domain, HostVerification, Outcome, judge, judge_allowed};

#[test]
fn identity_requires_verified_exact_domain_and_person_approval() {
    let domain = Domain::parse("example.org").unwrap();
    for (email, certified) in [
        ("a@example.org", true),
        ("A@Example.ORG", true),
        ("a@example.com", false),
        ("a@example.org.attacker.example", false),
        ("a@notexample.org", false),
        ("a@sub.example.org", false),
        ("a@b@example.org", false),
        ("@example.org", false),
        ("a@example.org.", false),
        ("web-flow@noreply.github.com", false),
    ] {
        let v = HostVerification {
            sha: "a".repeat(40),
            verified: true,
            reason: "valid".into(),
            committer_email: email.into(),
        };
        assert_eq!(
            judge(&v, &domain, "build", "run") == Outcome::Certified,
            certified,
            "{email}"
        );
        assert_eq!(
            judge(&v, &domain, "plan-approval", "run"),
            Outcome::EvidenceOnly {
                reason: "approval-by-run".into()
            }
        );
    }
    for reason in ["unknown_key", "unsigned"] {
        let v = HostVerification {
            sha: "a".repeat(40),
            verified: false,
            reason: reason.into(),
            committer_email: "a@example.org".into(),
        };
        let outcome = judge(&v, &domain, "build", "run");
        assert_eq!(outcome == Outcome::Unsigned, reason == "unsigned");
        assert_ne!(outcome, Outcome::Certified);
    }
    let v = HostVerification {
        sha: "a".repeat(40),
        verified: true,
        reason: "valid".into(),
        committer_email: "a@example.org".into(),
    };
    assert_eq!(
        judge(&v, &domain, "plan-approval", "person"),
        Outcome::Certified
    );
}

#[test]
fn policy_domain_rejects_host_domains_and_malformed_values() {
    for domain in [
        "github.com",
        "noreply.github.com",
        "Example.org",
        "@example.org",
        ".example.org",
        "example.org.",
        "",
        "exämple.org",
        "example..org",
        "example.org/path",
    ] {
        assert!(Domain::parse(domain).is_err(), "{domain}");
    }
}

#[test]
fn signing_vectors_match_identity_judgments() {
    let text = include_str!("../../../../conformance/vectors/signing/identity.jsonl");
    for line in text.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let domain = Domain::parse(v["domain"].as_str().unwrap());
        if v["expect"] == "config-error" {
            assert!(domain.is_err());
            continue;
        }
        let verification: HostVerification =
            serde_json::from_value(v["verification"].clone()).unwrap();
        let outcome = judge_allowed(
            &verification,
            &domain.unwrap(),
            v["step"].as_str().unwrap(),
            v["actor"].as_str().unwrap(),
            Allowed {
                express: v["allowExpress"].as_bool().unwrap_or(false),
                policy: v["allowPolicy"].as_bool().unwrap_or(false),
                policy_waiver: v["allowPolicyWaiver"].as_bool().unwrap_or(false),
                leader: v["allowLeader"].as_bool().unwrap_or(false),
            },
        );
        assert_eq!(
            serde_json::to_value(outcome).unwrap()["outcome"],
            v["expect"],
            "{}",
            v["id"]
        );
    }
}

#[test]
fn delegated_signer_vectors_match_the_judgment() {
    use adlc_evidence::{ApprovalSource, Delegation, delegated_outcome};
    let text = include_str!("../../../../conformance/vectors/signing/delegated-signer.jsonl");
    for line in text.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let domain = Domain::parse(v["domain"].as_str().unwrap()).unwrap();
        let verification: HostVerification =
            serde_json::from_value(v["verification"].clone()).unwrap();
        let step = v["step"].as_str().unwrap();
        let actor = v["actor"].as_str().unwrap();
        let outcome = judge_allowed(
            &verification,
            &domain,
            step,
            actor,
            Allowed {
                express: v["allowExpress"].as_bool().unwrap_or(false),
                policy: v["allowPolicy"].as_bool().unwrap_or(false),
                policy_waiver: v["allowPolicyWaiver"].as_bool().unwrap_or(false),
                leader: v["allowLeader"].as_bool().unwrap_or(false),
            },
        );
        // The trusted base's files: one that sets `signing.delegatedSigners` to `off`
        // turns the delegation off, and one whose signing settings do not parse is a config
        // error.
        let files: Vec<String> = ["baseConfig", "policy"]
            .iter()
            .filter_map(|name| v.get(*name))
            .map(serde_json::Value::to_string)
            .collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let Ok(allowed) = adlc_evidence::delegated_signers_allowed_in(&files) else {
            assert_eq!(v["expect"], "config-error", "{}", v["id"]);
            continue;
        };
        let delegation = v["delegation"]
            .as_object()
            .filter(|_| allowed)
            .map(|d| Delegation {
                id: "remote-000000000000".into(),
                key: d["key"].as_str().unwrap().into(),
                expires: d["expires"].as_str().unwrap().into(),
                from: d
                    .get("from")
                    .and_then(|from| from.as_str())
                    .map(str::to_string),
            });
        // `signedBy`: the public key that signed the statement; absent, the delegated key.
        let signer = v["signedBy"]
            .as_str()
            .map(str::to_string)
            .or_else(|| delegation.as_ref().map(|d| d.key.clone()))
            .unwrap_or_default();
        let (outcome, by) = delegated_outcome(
            outcome,
            delegation
                .as_ref()
                .and_then(|d| adlc_evidence::delegation_for_signer(d, &signer)),
            step,
            actor,
            v["source"].as_str().and_then(ApprovalSource::parse),
            v["time"].as_str().unwrap(),
            v["now"].as_str().unwrap(),
        );
        let reply = serde_json::to_value(&outcome).unwrap();
        assert_eq!(reply["outcome"], v["expect"], "{}", v["id"]);
        assert_eq!(reply.get("reason"), v.get("reason"), "{}", v["id"]);
        // Only a certified statement names the delegation that certified it.
        assert!(by.is_none() || outcome == Outcome::Certified, "{}", v["id"]);
    }
}
