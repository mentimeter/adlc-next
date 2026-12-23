//! The `adlc-next` binary: the command line over `adlc-core`.

mod cli;
mod completion;
mod verbs;

use adlc_packs::mutation::lint_worker;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The hidden worker verb runs the mutation step's new-test lint for a parent core.
    if args.first().map(String::as_str) == Some(lint_worker::LINT_WORKER_VERB) {
        std::process::exit(lint_worker::lint_worker_main());
    }
    lint_worker::use_lint_worker(lint_worker::current_binary_worker);
    adlc_core::settings::allow_personal_file();
    let code = crate::cli::main(args);
    std::process::exit(code);
}
