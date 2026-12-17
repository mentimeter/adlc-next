//! The plus-one mutant of the byte parses but cannot fit in the byte binding.
//! The plus-one mutants of the other literals build, and nothing checks them.
fn main() {
    let _byte: u8 = 255;
    let _small: u8 = 1;
    let _count: u32 = 7;
}
