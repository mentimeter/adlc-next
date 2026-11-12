//! Ticket ids: `T-` and 26 Crockford base32 characters (a ULID).

/// A new ticket id.
pub fn new_ticket_id() -> String {
    unimplemented!("ids")
}

/// True when `text` has the shape of a ticket id.
pub fn is_ticket_id(_text: &str) -> bool {
    unimplemented!("ids")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const CROCKFORD: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

    #[test]
    fn ticket_id_shape() {
        let id = new_ticket_id();
        let body = id.strip_prefix("T-").expect("starts with T-");
        assert_eq!(body.len(), 26, "{id}");
        assert!(body.chars().all(|c| CROCKFORD.contains(c)), "{id}");
        assert!(is_ticket_id(&id));
        assert!(!is_ticket_id("T-123"));
        assert!(!is_ticket_id("../../etc"));
        assert!(!is_ticket_id(&id.to_lowercase()));
    }

    #[test]
    fn ids_are_unique() {
        let ids: HashSet<String> = (0..1000).map(|_| new_ticket_id()).collect();
        assert_eq!(ids.len(), 1000);
    }
}
