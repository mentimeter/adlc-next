//! `adlc-next serve`: JSON Lines in, one reply line per request line out.

use crate::engine::Engine;
use std::io::{self, BufRead, Write};

/// Reads requests until the end of `input` and writes each reply, with the
/// request's `id`, to `out`.
pub fn serve(_engine: &Engine, _input: impl BufRead, _out: impl Write) -> io::Result<()> {
    unimplemented!("serve")
}
