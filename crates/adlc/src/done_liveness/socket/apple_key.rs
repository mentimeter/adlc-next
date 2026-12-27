//! A per-call Ed25519 key authenticates the writer, not the owner of a socket descriptor.
use ed25519_compact::{KeyPair, PublicKey, Seed, Signature};
use std::io;

pub(super) const REPLY: usize = Signature::BYTES;

pub(in crate::done_liveness) struct Key(KeyPair);

impl Key {
    pub(in crate::done_liveness) fn generate() -> io::Result<(Self, [u8; PublicKey::BYTES])> {
        let key = KeyPair::try_from_seed(Seed::new(crate::forward::random()?))
            .map_err(|_| io::Error::other("Cannot make a done liveness key"))?;
        let public = *key.pk;
        Ok((Self(key), public))
    }

    pub(in crate::done_liveness) fn sign(&self, request: &[u8]) -> [u8; REPLY] {
        *self.0.sk.sign(request, None)
    }

    pub(super) fn verify(public: &str, request: &[u8], reply: &[u8; REPLY]) -> io::Result<()> {
        let invalid = || io::Error::other("Cannot authenticate the done response");
        if public.len() != PublicKey::BYTES * 2
            || !public.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(invalid());
        }
        let mut bytes = [0; PublicKey::BYTES];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&public[2 * i..2 * i + 2], 16).map_err(|_| invalid())?;
        }
        let key = PublicKey::from_slice(&bytes).map_err(|_| invalid())?;
        let signature = Signature::from_slice(reply).map_err(|_| invalid())?;
        key.verify(request, &signature).map_err(|_| invalid())
    }
}
