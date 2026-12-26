//! Ticket ids: `T-` and 26 Crockford base32 characters (a ULID).

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const BODY_LEN: usize = 26;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A new ticket id: 48 bits of time in milliseconds, then 80 random bits, so
/// ids sort by creation time.
pub fn new_ticket_id() -> String {
    let now = adlc_base::clock::system_now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let millis = now.as_millis() as u64 & 0xFFFF_FFFF_FFFF;
    let random = random_80(now.as_nanos());
    let bits = (u128::from(millis) << 80) | random;
    let mut body = String::with_capacity(BODY_LEN);
    for i in (0..BODY_LEN).rev() {
        let index = ((bits >> (i * 5)) & 0x1F) as usize;
        body.push(char::from(ALPHABET[index]));
    }
    format!("T-{body}")
}

/// 80 bits from the standard library's randomly keyed hasher, mixed with the
/// time, the process and a counter. No outside crate is needed for this.
fn random_80(nanos: u128) -> u128 {
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut parts = [0u64; 2];
    for (salt, part) in parts.iter_mut().enumerate() {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(nanos);
        hasher.write_u32(std::process::id());
        hasher.write_u64(count);
        hasher.write_usize(salt);
        *part = hasher.finish();
    }
    (u128::from(parts[0]) << 16) ^ (u128::from(parts[1]) & ((1u128 << 80) - 1))
}

/// True when `text` has the shape of a ticket id. Run ids become folder names,
/// so anything else is refused before it reaches a path.
pub fn is_ticket_id(text: &str) -> bool {
    let Some(body) = text.strip_prefix("T-") else {
        return false;
    };
    // 26 characters hold 130 bits; the first holds only the top 3.
    body.len() == BODY_LEN
        && body.bytes().all(|b| ALPHABET.contains(&b))
        && body.as_bytes()[0] <= b'7'
}

/// The ticket id's creation timestamp in whole Unix seconds, from its leading 48-bit millisecond ULID prefix.
pub fn created_at_secs(text: &str) -> Option<u64> {
    if !is_ticket_id(text) {
        return None;
    }
    let mut millis = 0u64;
    for byte in &text.as_bytes()[2..12] {
        let digit = ALPHABET.iter().position(|ch| ch == byte)? as u64;
        millis = (millis << 5) | digit;
    }
    Some(millis / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::SystemTime;

    const CROCKFORD: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

    #[test]
    fn ticket_id_shape() {
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let id = new_ticket_id();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let body = id.strip_prefix("T-").expect("starts with T-");
        assert_eq!(body.len(), 26, "{id}");
        assert!(body.chars().all(|c| CROCKFORD.contains(c)), "{id}");
        assert!(is_ticket_id(&id));
        let created = created_at_secs(&id).expect("valid ticket id has timestamp");
        assert!((before..=after).contains(&created), "{created}");
        assert_eq!(created_at_secs("T-00000000000000000000000001"), Some(0));
        assert_eq!(created_at_secs("T-123"), None);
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
