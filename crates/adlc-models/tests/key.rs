mod support;
use adlc_models::ApiKey;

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
