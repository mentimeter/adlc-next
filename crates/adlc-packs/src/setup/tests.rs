use super::*;
use adlc_conformance::fixture::Scratch;

const TOOL: &str = "vendor/checker/bin/check";
const COMMAND: &str = "runner vendor/checker/bin/check --syntax";

fn pack() -> Pack {
    let mut pack = manifest::builtin()
        .unwrap()
        .iter()
        .find(|pack| pack.id == "rust")
        .unwrap()
        .clone();
    pack.syntax_check = Some(COMMAND.into());
    pack.setup = Some(manifest::Setup {
        tools: vec![TOOL.into()],
        missing: vec!["Cannot load".into()],
        fix: "Install the checker in the package.".into(),
        package_file: Some("package.json".into()),
        dependencies: None,
    });
    pack
}

fn write(top: &Path, path: &str) {
    let path = top.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "{}").unwrap();
}

fn runs(top: &Path, pack: &Pack, files: &[&str]) -> Result<Vec<SyntaxRun>, PackError> {
    let files: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
    syntax_runs(
        top,
        pack,
        "Pack `rust` baseline syntaxCheck",
        COMMAND,
        &files,
        false,
        &command::Limits::default(),
    )
}

fn run(dir: &str, files: &[&str]) -> SyntaxRun {
    SyntaxRun {
        dir: dir.into(),
        files: files.iter().map(|file| (*file).to_owned()).collect(),
    }
}

#[test]
fn a_root_tool_without_nested_packages_runs_at_the_root() {
    let top = Scratch::temp("syntax-root");
    write(&top, "package.json");
    write(&top, TOOL);
    assert_eq!(
        runs(&top, &pack(), &["src/a.ts"]).unwrap(),
        [run("", &["src/a.ts"])]
    );
}

#[test]
fn a_nested_package_tool_runs_in_that_package() {
    let top = Scratch::temp("syntax-nested");
    write(&top, "package.json");
    write(&top, "pkg/package.json");
    write(&top, &format!("pkg/{TOOL}"));
    assert_eq!(
        runs(&top, &pack(), &["pkg/src/a.ts", "pkg/b.ts"]).unwrap(),
        [run("pkg", &["src/a.ts", "b.ts"])]
    );
}

#[test]
fn a_nested_package_uses_a_tool_hoisted_to_the_root() {
    let top = Scratch::temp("syntax-hoisted");
    write(&top, "package.json");
    write(&top, "pkg/package.json");
    write(&top, TOOL);
    assert_eq!(
        runs(&top, &pack(), &["pkg/src/a.ts"]).unwrap(),
        [run("", &["pkg/src/a.ts"])]
    );
}

#[test]
fn each_package_gets_its_own_run() {
    let top = Scratch::temp("syntax-two-packages");
    for package in ["apps/web", "libs/core"] {
        write(&top, &format!("{package}/package.json"));
        write(&top, &format!("{package}/{TOOL}"));
    }
    assert_eq!(
        runs(&top, &pack(), &["libs/core/x.ts", "apps/web/y.ts"]).unwrap(),
        [run("apps/web", &["y.ts"]), run("libs/core", &["x.ts"])]
    );
}

#[test]
fn a_missing_nested_tool_refuses_and_names_the_nearest_package() {
    let top = Scratch::temp("syntax-missing-nested");
    write(&top, "package.json");
    write(&top, "pkg/package.json");
    let error = runs(&top, &pack(), &["pkg/src/a.ts"]).unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::Setup);
    assert_eq!(error.cause, Some("setup"));
    for text in [
        "needs `vendor/checker/bin/check` for `pkg/src/a.ts`",
        "nearest package of `pkg/src/a.ts` is `pkg`",
        "The `pkg/vendor` directory is missing entirely.",
    ] {
        assert!(error.message.contains(text), "{}", error.message);
    }
    assert!(
        error.next.contains("Install them in the `pkg` folder."),
        "{}",
        error.next
    );
    assert!(!error.next.contains("root"), "{}", error.next);
    assert!(
        error
            .next
            .contains("Try each fix that the step allows before you report a blocker."),
        "{}",
        error.next
    );
    // The package ships the tool under another name: the refusal names both files and the copy.
    write(&top, &format!("pkg/{TOOL}6"));
    let error = runs(&top, &pack(), &["pkg/src/a.ts"]).unwrap_err();
    assert!(
        error.next.contains("The package ships `vendor/checker/bin/check6` but not `vendor/checker/bin/check`. Try this first: in the `pkg` folder, run `cp vendor/checker/bin/check6 vendor/checker/bin/check`"),
        "{}",
        error.next
    );
}

#[test]
fn a_missing_root_tool_refuses_and_names_the_root() {
    let top = Scratch::temp("syntax-missing-root");
    let error = runs(&top, &pack(), &["src/a.ts"]).unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::Setup);
    assert!(
        error
            .message
            .contains("nearest package of `src/a.ts` is the repository root"),
        "{}",
        error.message
    );
    assert!(
        error
            .message
            .contains("The `vendor` directory is missing entirely."),
        "{}",
        error.message
    );
    assert!(
        error
            .next
            .contains("Install them in the repository root folder."),
        "{}",
        error.next
    );
    assert!(!error.next.contains("Try this first"), "{}", error.next);
    write(&top, &format!("{TOOL}-next"));
    let error = runs(&top, &pack(), &["src/a.ts"]).unwrap_err();
    assert!(
        error.next.contains("in the repository root folder, run `cp vendor/checker/bin/check-next vendor/checker/bin/check`, or link it with `ln -s check-next vendor/checker/bin/check`"),
        "{}",
        error.next
    );
}

#[test]
fn without_a_package_file_the_root_preflight_applies() {
    let top = Scratch::temp("syntax-no-package-file");
    write(&top, "pkg/package.json");
    write(&top, &format!("pkg/{TOOL}"));
    let mut pack = pack();
    pack.setup.as_mut().unwrap().package_file = None;
    let error = runs(&top, &pack, &["pkg/a.ts"]).unwrap_err();
    assert!(
        error
            .message
            .contains("needs `vendor/checker/bin/check`, which is missing"),
        "{}",
        error.message
    );
    write(&top, TOOL);
    assert_eq!(
        runs(&top, &pack, &["pkg/a.ts"]).unwrap(),
        [run("", &["pkg/a.ts"])]
    );
}

#[cfg(unix)]
#[test]
fn a_package_linked_from_outside_the_repository_never_hosts_a_run() {
    let top = Scratch::temp("syntax-linked-package");
    let outside = Scratch::temp("syntax-linked-outside");
    write(&outside, "package.json");
    write(&outside, TOOL);
    std::os::unix::fs::symlink(&outside.path, top.join("pkg")).unwrap();
    let error = runs(&top, &pack(), &["pkg/a.ts"]).unwrap_err();
    assert_eq!(error.kind, crate::ErrorKind::Setup);
    write(&top, TOOL);
    assert_eq!(
        runs(&top, &pack(), &["pkg/a.ts"]).unwrap(),
        [run("", &["pkg/a.ts"])]
    );
}
