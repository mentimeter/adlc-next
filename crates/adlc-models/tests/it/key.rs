use crate::support;
use adlc_models::ApiKey;

#[test]
fn pasted_key_trims_surrounding_whitespace() {
    let raw = support::secret();
    let key = ApiKey::new(format!(" \t{raw}\r\n")).unwrap();
    assert_eq!(key.scrub(&raw), "<redacted>");
    let stub = adlc_models::stub::Stub::start(vec![adlc_models::stub::Response::json(
        200,
        support::completion(),
    )]);
    let provider = adlc_models::GatewayProvider::new(key, &stub.url()).unwrap();
    adlc_models::Provider::send(&provider, &support::request()).unwrap();
    assert_eq!(
        stub.requests()[0].headers["authorization"],
        format!("Bearer {raw}")
    );
}

#[test]
fn key_is_redacted_and_scrub_removes_every_copy() {
    let raw = support::secret();
    let key = ApiKey::new(raw.clone()).unwrap();
    assert_eq!(format!("{key}"), "<redacted>");
    assert_eq!(format!("{key:?}"), "<redacted>");
    assert!(
        !key.scrub(&format!("Bearer {raw}; twice: {raw}"))
            .contains(&raw)
    );
    for blank in ["", " ", "\n\t"] {
        assert!(ApiKey::new(blank.into()).is_none());
    }
}
