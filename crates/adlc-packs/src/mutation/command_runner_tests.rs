use super::*;

#[test]
fn slow_classification_counts_as_timeout_without_a_viability_decision() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch =
        adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), "classification-timeout")
            .unwrap();
    let top = &scratch.path;
    fs::write(
        top.join("helper.rs"),
        r#"
fn main() {
    if std::env::args().nth(1).as_deref() == Some("syntax") {
        std::fs::write("syntax-started", "yes").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
    } else {
        std::process::exit(1);
    }
}
"#,
    )
    .unwrap();
    let executable = format!("helper{}", std::env::consts::EXE_SUFFIX);
    assert!(
        std::process::Command::new("rustc")
            .current_dir(top)
            .args(["helper.rs", "-o", &executable])
            .status()
            .unwrap()
            .success()
    );
    let command = format!("./{executable}");
    let mut pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.id == "rust")
        .unwrap()
        .clone();
    pack.syntax_check = Some(format!("{command} syntax"));
    let packs = [pack];
    fs::write(top.join("source.rs"), "fn main() { let _ = 1; }\n").unwrap();
    let mut mutants = builtin("rust")
        .unwrap()
        .generate(vec![Input {
            file: "source.rs".into(),
            bytes: fs::read(top.join("source.rs")).unwrap(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    mutants.truncate(1);
    assert_eq!(mutants.len(), 1);
    let mut runner = CommandRunner {
        top,
        command: &command,
        packs: &packs,
        log: None,
    };
    adlc_mutator::run(
        top,
        &top.join("state"),
        &mut mutants,
        Instant::now(),
        Duration::from_secs(2),
        &mut runner,
    )
    .unwrap();
    assert!(
        top.join("syntax-started").exists(),
        "exercise the real slow syntaxCheck"
    );
    assert_eq!(mutants[0].outcome, "timeout");
    assert_eq!(mutants[0].timeout_ms, 2000);
}
