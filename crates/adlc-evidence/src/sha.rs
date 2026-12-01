use sha2::{Digest, Sha256};

/// Lowercase hex of `bytes`, two digits per byte. Digests the tool writes use this form.
pub fn lower_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    lower_hex(&Sha256::digest(bytes))
}

pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex(bytes))
}

/// The first two hex digits of the SHA-256 of the ticket's UTF-8 bytes.
pub fn shard(ticket: &str) -> String {
    hex(ticket.as_bytes())[..2].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lower_hex_writes_two_lowercase_digits_per_byte() {
        assert_eq!(lower_hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
        assert_eq!(
            hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
