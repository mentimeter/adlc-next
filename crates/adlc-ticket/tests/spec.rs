use adlc_ticket::{program::Lookup, spec};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/specs/{name}.md")),
    )
    .unwrap()
}
fn scratch() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    // The time keeps a reused process id from reaching an old test's folder.
    let dir = std::env::temp_dir().join(format!(
        "adlc-ticket-{}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    dir
}
fn lookup(top: &Path) -> Lookup<'_> {
    Lookup::from_env(top)
}
#[test]
fn good_spec_passes() {
    assert!(
        spec::parse(&fixture("good"))
            .unwrap()
            .check(&lookup(Path::new(".")))
            .is_empty()
    );
}
#[test]
fn done_when_line_without_check_is_refused_with_its_line() {
    let problems = spec::parse(&fixture("missing-check"))
        .unwrap()
        .check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(6));
    assert!(problems[0].message.contains("Empty input works."));
    assert!(problems[0].next.contains("Check 2:"));
}
#[test]
fn headings_out_of_order_refused() {
    assert!(spec::parse(&fixture("out-of-order")).is_err());
}
#[test]
fn unknown_h2_refused() {
    assert!(spec::parse(&fixture("unknown-heading")).is_err());
}
#[test]
fn fenced_heading_ignored() {
    assert!(spec::parse(&fixture("fenced-heading")).is_ok());
}

#[test]
fn shorter_fence_does_not_expose_an_example_check() {
    let text = "# Rows\n## Intent\nExport rows.\n## Done when\nRows work.\n## Out of scope\n## Appendix\n````markdown\n```\nCheck 1: `cargo test`\n```\n````\n";
    let problems = spec::parse(text).unwrap().check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].line, Some(5));
    assert!(problems[0].message.contains("line 1") && problems[0].message.contains("Rows work."));
    assert!(problems[0].next.contains("Check 1:"));
}
#[test]
fn missing_program_refused() {
    let problems = spec::parse(&fixture("missing-program"))
        .unwrap()
        .check(&lookup(Path::new(".")));
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0]
            .message
            .contains("adlc-nonexistent-test-program")
    );
}
fn fake(top: &Path) -> PathBuf {
    let file = top.join(if cfg!(windows) {
        "checker.CMD"
    } else {
        "checker"
    });
    std::fs::write(&file, "echo synthetic\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    file
}
#[test]
fn program_found_on_given_path() {
    let top = scratch();
    let file = fake(&top);
    let lookup = Lookup {
        top: &top,
        path: Some(std::env::join_paths([&top]).unwrap()),
        pathext: Some(".CMD".into()),
    };
    assert_eq!(lookup.find("MODE=test checker --flag").unwrap(), file);
}
#[cfg(unix)]
#[test]
fn non_executable_ignored() {
    let top = scratch();
    std::fs::write(top.join("checker"), "synthetic").unwrap();
    assert!(
        Lookup {
            top: &top,
            path: Some(top.clone().into()),
            pathext: None
        }
        .find("checker")
        .is_err()
    );
}
#[cfg(windows)]
#[test]
fn pathext_tried() {
    let top = scratch();
    let file = fake(&top);
    assert_eq!(
        Lookup {
            top: &top,
            path: Some(top.clone().into()),
            pathext: Some(".CMD".into())
        }
        .find("checker")
        .unwrap(),
        file
    );
}
#[test]
fn relative_program_from_top() {
    let top = scratch();
    let file = fake(&top);
    let command = format!("./{}", file.file_name().unwrap().to_str().unwrap());
    assert_eq!(
        Lookup {
            top: &top,
            path: None,
            pathext: None
        }
        .find(&command)
        .unwrap(),
        top.join(command)
    );
}
#[test]
fn crlf_parses_like_lf() {
    let text = fixture("good").replace("\r\n", "\n");
    let lf = spec::parse(&text).unwrap();
    let crlf = spec::parse(&text.replace('\n', "\r\n")).unwrap();
    assert_eq!(
        lf.section(spec::Section::DoneWhen),
        crlf.section(spec::Section::DoneWhen)
    );
    assert!(crlf.check(&lookup(Path::new("."))).is_empty());
}
