use adlc_models::{ApiKey, GatewayProvider};

#[test]
fn model_base_serves_only_matching_valid_urls() {
    let key = ApiKey::new(["fixture", "key"].join("-")).unwrap();
    let provider = GatewayProvider::new(key, "https://EXAMPLE.test:443/v1/").unwrap();
    for url in ["https://example.test/v1", "https://EXAMPLE.TEST:443/v1/"] {
        assert!(provider.serves(url), "{url}");
    }
    for url in [
        "https://example.test",
        "https://example.test/v2",
        "http://example.test/v1",
        "not a URL",
        "https://example.test/v1?q=1",
        "https://example.test/v1#x",
    ] {
        assert!(!provider.serves(url), "{url}");
    }
    let userinfo = ["https://user", "@example.test/v1"].concat();
    assert!(!provider.serves(&userinfo));
    let stub = GatewayProvider::new(
        ApiKey::new(["fixture", "key"].join("-")).unwrap(),
        "http://localhost:12345/v1",
    )
    .unwrap();
    assert!(stub.serves("http://LOCALHOST:12345/v1/"));
    assert!(!stub.serves("http://localhost:12346/v1"));
}

#[test]
fn model_base_serves_rejects_host_and_path_lookalikes() {
    let key = ApiKey::new(["fixture", "key"].join("-")).unwrap();
    let provider = GatewayProvider::new(key, "https://gateway.example.test/v1").unwrap();
    assert!(!provider.serves("https://gateway.example.test.evil.test/v1"));
    assert!(!provider.serves("https://gateway.example.test/v1/extra"));
}

#[test]
fn model_base_serves_default_http_port_and_ipv6_loopback() {
    let key = || ApiKey::new(["fixture", "key"].join("-")).unwrap();
    let default_port = GatewayProvider::new(key(), "http://localhost:80/v1").unwrap();
    assert!(default_port.serves("http://LOCALHOST/v1/"));
    let ipv6 = GatewayProvider::new(key(), "http://[::1]:3000/v1").unwrap();
    assert!(ipv6.serves("http://[::1]:3000/v1/"));
    assert!(!ipv6.serves("http://[::1]:3001/v1"));
    assert!(!ipv6.serves("http://[::2]:3000/v1"));
}
