use sha2::{Digest, Sha256};

pub(crate) fn hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex(bytes))
}

/// The first two hex digits of the SHA-256 of the ticket's UTF-8 bytes.
pub fn shard(ticket: &str) -> String {
    hex(ticket.as_bytes())[..2].to_string()
}
