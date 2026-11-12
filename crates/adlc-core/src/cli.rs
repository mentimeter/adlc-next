//! The command line of `adlc-next`:
//! `adlc-next [--session S] [--run ID] start <request…> | next | done [--step ID]
//! | answer <qid> <text…> | status | why [step] | serve`.

/// Runs the command line and returns the exit code: 0 ok, 1 refusal, 2 usage.
pub fn main(_args: Vec<String>) -> i32 {
    unimplemented!("cli")
}
