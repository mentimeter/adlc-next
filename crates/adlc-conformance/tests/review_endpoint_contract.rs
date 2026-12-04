//! The contract states how review takes its model route from the pinned routes, and how its
//! statement names the endpoint.
use adlc_conformance::vectors;
use std::fs;

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md"))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn the_contract_states_the_pinned_review_route() {
    let contract = contract();
    for rule in [
        "Review and `second-opinion` choose their model route from the run's pinned routes, not from the live environment:",
        "The gateway route is used only when the pin holds `AI_GATEWAY_API_KEY`.",
        "Otherwise review takes the harness route, and a key or gateway base set after start is ignored.",
        "With a pinned key, `ADLC_CURL`, `curl-program`, the proxy and CA variables, `ADLC_AI_GATEWAY_URL` and the presence of `AI_GATEWAY_API_KEY` must match the pin.",
        "With a pinned key, a gateway that cannot be built refuses `route-unusable` for the owner.",
        "Review never moves to the harness route while the pin holds the key.",
        "The refusal says that the run was started before routes were pinned.",
        "Any other value refuses `route-changed` for the owner, also when the value was added after start.",
        "A run without pinned routes refuses `route-unpinned` for the owner.",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}

#[test]
fn the_contract_states_the_review_endpoint_evidence() {
    let contract = contract();
    for rule in [
        "#### Review endpoint evidence",
        "A `review` or `second-opinion` statement has one evidence entry that names the model endpoint that judged it.",
        "On the harness route, the name is `review-endpoint:harness`.",
        "Its digest pins scrubbed JSON with `schema` (`adlc.review-endpoint/1`), `route` (`gateway` or `harness`) and `host`",
        "It never records a path or a key.",
    ] {
        assert!(contract.contains(rule), "the contract must state: {rule}");
    }
}
