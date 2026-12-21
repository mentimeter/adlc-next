use adlc_models::ModelsConfig;
use serde_json::{Value, json};

#[test]
fn per_role_fallback_setting_is_checked() {
    let parse = |roles: Value| {
        ModelsConfig::from_config_json(Some(&json!({"models":{"roles":roles}}).to_string()))
    };
    for roles in [
        json!({"reviewer.test":{"model":"acme/first","fallback":false}}),
        json!({"judge":{"strength":"cheap","fallback":false}}),
        json!({"builder":{"strength":"mid","fallback":"acme/other"}}),
        json!({"reviewer.test":{"strength":"mid","fallback":"no-slash"}}),
        json!({"reviewer.test":{"strength":"mid","fallback":3}}),
    ] {
        let error = parse(roles.clone()).unwrap_err().to_string();
        assert!(error.contains(".fallback"), "{roles}: {error}");
        assert!(error.contains("Fix the file"), "{roles}: {error}");
    }
    for roles in [
        json!({"reviewer.test":{"strength":"mid","fallback":true}}),
        json!({"reviewer":{"strength":"mid","fallback":false}}),
        json!({"second-opinion":{"strength":"frontier","fallback":"acme/other"}}),
        json!({"reviewer.test":{"model":"acme/first","fallback":"umbrella/backup"}}),
        json!({"second-opinion":{"model":"acme/first","fallback":"umbrella/backup"}}),
    ] {
        assert!(parse(roles.clone()).is_ok(), "{roles}");
    }
}
