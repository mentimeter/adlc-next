/// Whether `text` is a full git object id: 40 or 64 lowercase hexadecimal characters.
pub fn object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::object_id;

    #[test]
    fn accepts_only_full_lowercase_ids() {
        for len in [40, 64] {
            assert!(object_id(&"a".repeat(len)));
            assert!(object_id(&"0123456789abcdef".repeat(4)[..len.min(64)]));
            assert!(!object_id(&"A".repeat(len)), "upper case");
            assert!(!object_id(&"g".repeat(len)), "not hex");
            assert!(!object_id(&format!("{} ", "a".repeat(len - 1))), "space");
        }
        for len in [0, 7, 12, 39, 41, 63, 65] {
            assert!(!object_id(&"a".repeat(len)), "length {len}");
        }
        assert!(!object_id(&"é".repeat(20)), "40 bytes that are not hex");
    }
}
