//! A tiny synthetic library for the Rust pack's test repository.
//!
//! Every line here is a mutation target. Keep the code free of equivalent
//! mutants: each plausible mutant must change an observable result, or the
//! strong test cannot kill it.

/// Returns the shipping fee in cents.
///
/// A parcel up to 2 kg costs 500 cents and a heavier one 800 cents. Express
/// delivery doubles the fee. A parcel over 30 kg goes as freight, at 9900
/// cents, express or not.
pub fn shipping_fee(weight_kg: u32, express: bool) -> u32 {
    if weight_kg > 30 {
        return 9900;
    }
    let base = if weight_kg > 2 { 800 } else { 500 };
    if express { base * 2 } else { base }
}

/// Returns true when a parcel needs a signature on delivery: its value is at
/// least 20000 cents and the receiver is not trusted.
pub fn needs_signature(value_cents: u32, trusted: bool) -> bool {
    !trusted && value_cents >= 20000
}

pub mod unviable;
