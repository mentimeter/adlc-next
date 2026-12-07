use crate::support;
use adlc_models::*;

#[test]
fn repo_roles_always_use_harness_and_packet_roles_fall_back_without_key() {
    let key = ApiKey::new(support::secret()).unwrap();
    for role in [Role::Planner, Role::Builder, Role::Verifier, Role::Fixer] {
        assert!(matches!(route(&role, Some(&key)), Route::Harness { .. }));
    }
    for role in [
        Role::Judge,
        Role::Reviewer("tests".into()),
        Role::SecondOpinion,
    ] {
        let dispatch = Dispatch {
            resolution: resolve(&support::config(), &role),
            brief: "Check the packet".into(),
            route: route(&role, None),
        }
        .to_json();
        assert_eq!(dispatch["route"], "harness");
        assert!(dispatch["note"].as_str().unwrap().contains(ApiKey::ENV));
        assert_eq!(dispatch["role"], role.as_str());
        assert_eq!(dispatch["brief"], "Check the packet");
        assert!(matches!(route(&role, Some(&key)), Route::Provider));
    }
}
