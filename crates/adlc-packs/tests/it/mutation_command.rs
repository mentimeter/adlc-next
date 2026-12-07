#![cfg(windows)]
use crate::support;
use adlc_packs::command::{self, Exit, Limits};
use std::{process::Command, time::Duration};

#[test]
fn mutation_timeout_stops_the_test_process_and_its_child() {
    let top = support::scratch("mutation-process-tree");
    std::fs::write(
        top.join("helper.rs"),
        r#"
use std::{env,fs,process::Command,thread,time::Duration};
fn main() {
    if env::args().any(|arg| arg == "child") {
        fs::write("child-started", "yes").unwrap();
        thread::sleep(Duration::from_secs(4));
        fs::write("escaped", "must not happen").unwrap();
    } else {
        Command::new(env::current_exe().unwrap()).arg("child").spawn().unwrap();
        thread::sleep(Duration::from_secs(30));
    }
}
"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .args(["helper.rs", "-o", "helper.exe"])
            .current_dir(&top)
            .status()
            .unwrap()
            .success()
    );
    let ran = command::run(
        &top,
        "./helper.exe",
        &Limits {
            timeout: Duration::from_secs(1),
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(ran.exit, Exit::TimedOut);
    assert!(
        top.join("child-started").is_file(),
        "exercise a running child before the deadline"
    );
    std::thread::sleep(Duration::from_secs(4));
    assert!(!top.join("escaped").exists());
}
