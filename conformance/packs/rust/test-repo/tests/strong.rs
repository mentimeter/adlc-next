//! A strong test: it checks every boundary, so it kills every mutant of
//! src/lib.rs. The mutation step must accept it.

use shipping::{needs_signature, shipping_fee};

#[test]
fn fees_at_every_boundary() {
    assert_eq!(shipping_fee(1, false), 500);
    assert_eq!(shipping_fee(2, false), 500);
    assert_eq!(shipping_fee(3, false), 800);
    assert_eq!(shipping_fee(30, false), 800);
    assert_eq!(shipping_fee(31, false), 9900);
    assert_eq!(shipping_fee(2, true), 1000);
    assert_eq!(shipping_fee(3, true), 1600);
    assert_eq!(shipping_fee(31, true), 9900);
}

#[test]
fn signatures_at_every_boundary() {
    assert!(needs_signature(20000, false));
    assert!(!needs_signature(19999, false));
    assert!(!needs_signature(20000, true));
    assert!(!needs_signature(0, false));
    assert!(needs_signature(20001, false));
}
