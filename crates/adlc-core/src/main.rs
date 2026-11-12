//! The `adlc-next` binary. It only forwards to the core.

fn main() {
    let code = adlc_core::cli::main(std::env::args().skip(1).collect());
    std::process::exit(code);
}
