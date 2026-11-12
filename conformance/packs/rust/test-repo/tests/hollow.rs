//! A hollow test: it passes and calls the code, but checks almost nothing.
//! The mutation step must catch it, so mutants must survive it.

use shipping::{needs_signature, shipping_fee};

#[test]
fn a_fee_is_charged() {
    assert!(shipping_fee(1, false) > 0);
}

#[test]
fn the_signature_check_runs() {
    let _ = needs_signature(100, true);
}
