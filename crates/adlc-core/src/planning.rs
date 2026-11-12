#[cfg(test)]
mod tests {
    #[test]
    fn core_ids_match_schema() {
        let mut value: serde_json::Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        for _ in 0..100 {
            value["id"] = serde_json::json!(crate::ids::new_ticket_id());
            assert!(adlc_ticket::schema::ticket().validate(&value).is_empty());
        }
    }
}
