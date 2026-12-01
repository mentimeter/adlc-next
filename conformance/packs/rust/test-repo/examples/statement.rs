//! Deleting the assignment statement still compiles, and the test catches it.
struct Quota {
    used: u32,
}

impl Quota {
    fn release(&mut self, units: u32) {
        self.used = self.used.saturating_sub(units);
    }
}

fn main() {
    let mut quota = Quota { used: 1 };
    quota.release(1);
    println!("{}", quota.used);
}

#[test]
fn release_lowers_the_used_units() {
    let mut quota = Quota { used: 5 };
    quota.release(2);
    assert_eq!(quota.used, 3);
}
