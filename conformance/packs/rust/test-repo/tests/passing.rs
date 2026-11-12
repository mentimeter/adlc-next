//! Passes. It stands for a test command that succeeds, as after `build`.

use shipping::shipping_fee;

#[test]
fn a_light_parcel_costs_the_base_fee() {
    assert_eq!(shipping_fee(1, false), 500);
}
