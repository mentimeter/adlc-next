//! Fails on purpose. It stands for the test that `test-first` writes before
//! the build: the test command must fail while it is here.

use shipping::shipping_fee;

#[test]
fn light_parcels_ship_for_free() {
    assert_eq!(shipping_fee(1, false), 0);
}
