//! The Go pack on the synthetic module of `conformance/packs/go/module`, with real `go`: what
//! `test-first` takes as proof and how `build` proves the tests of test-first from the
//! `go test -json` results (contract §11.1, "Runner results at `build`"), and what the static
//! checks of the pack refuse.
#![cfg(unix)]
use super::{Scenario, support};
use adlc_packs::{
    changes,
    steps::{self, Verdict},
};
use std::path::{Path, PathBuf};

/// The synthetic Go module.
fn module() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance/packs/go/module")
}

/// Whether the test must skip because `go` does not run.
fn skip_without_go(test: &str) -> bool {
    adlc_conformance::test_env::skip_without_program(
        test,
        "go",
        &["version"],
        "Install Go 1.21 or later and put its bin folder on PATH.",
    )
}

/// Copy the files of `from` below `to`.
fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            support::copy_fixture_text(&entry.path(), &target);
        }
    }
}

/// Where the Go code of a scenario lives.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    /// The module at the repository root.
    Root,
    /// The module in `backend/`, with no `go.mod` or `go.work` at the root.
    Folder,
    /// The module in `backend/`, and a root `go.work` that uses it.
    Workspace,
    /// The packages at the root, with no `go.mod`: `go` runs in GOPATH mode. The package that
    /// imports another one by its module path is left out.
    GoPath,
}

impl Layout {
    /// The folder of the Go code from the repository root, with a trailing `/`.
    fn folder(self) -> &'static str {
        match self {
            Layout::Root | Layout::GoPath => "",
            Layout::Folder | Layout::Workspace => "backend/",
        }
    }
}

/// A run with `command` as its test command, in a repository that holds the Rust fixture and
/// the Go module. The run base holds both.
fn scenario(label: &str, command: &str) -> Scenario {
    scenario_in(label, command, Layout::Root)
}

/// [`scenario`] with the Go code in `layout`.
fn scenario_in(label: &str, command: &str, layout: Layout) -> Scenario {
    let s = Scenario::new(label, true, command);
    let folder = s.top.join(layout.folder());
    std::fs::create_dir_all(&folder).unwrap();
    copy_tree(&module(), &folder);
    match layout {
        Layout::Root | Layout::Folder => {}
        Layout::Workspace => {
            std::fs::write(s.top.join("go.work"), "go 1.21\n\nuse ./backend\n").unwrap();
        }
        Layout::GoPath => {
            std::fs::remove_file(s.top.join("go.mod")).unwrap();
            std::fs::remove_dir_all(s.top.join("ledger")).unwrap();
        }
    }
    // The root ignore file of the Rust fixture is replaced by the one of the module.
    std::fs::write(s.top.join(".gitignore"), "/target\n").unwrap();
    support::commit(&s.top);
    changes::record_base(&s.top, &s.state).unwrap();
    s
}

/// The test file of each scenario: it fails until `Refund` returns the amount.
const TEST: &str = "billing/refund_test.go";
const FAILS_IN_ITS_BODY: &str = "package billing\n\nimport \"testing\"\n\nfunc TestRefundReturnsTheAmount(t *testing.T) {\n\tif Refund(100) != 100 {\n\t\tt.Fatal(\"the refund is wrong\")\n\t}\n}\n";
const FIXED: &str = "package billing\n\n// Refund returns the amount to pay back for a refund request.\nfunc Refund(amount int) int {\n\treturn amount\n}\n";

#[test]
fn build_proves_the_tests_of_test_first_from_the_json_results_of_go_test() {
    if skip_without_go(
        "go_step::build_proves_the_tests_of_test_first_from_the_json_results_of_go_test",
    ) {
        return;
    }
    // The configured command runs red at test-first and green at build; the core copies the
    // JSON of `go test` into the results file. Each row: the layout, the command, and whether
    // the core can name the test files of the results. In GOPATH mode it cannot, so the run
    // records the test of test-first as unproven.
    for (layout, command, proven) in [
        (Layout::Root, "go test ./...", true),
        (Layout::Root, "go test -count=1 ./...", true),
        (Layout::Folder, "go -C backend test ./...", true),
        (Layout::Workspace, "go test ./backend/...", true),
        (Layout::GoPath, "GO111MODULE=off go test ./...", false),
    ] {
        let s = scenario_in(
            &format!("go-build-{layout:?}-{}", command.len()),
            command,
            layout,
        );
        let test = format!("{}{TEST}", layout.folder());
        std::fs::write(s.top.join(&test), FAILS_IN_ITS_BODY).unwrap();
        assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass, "{command}");
        std::fs::write(
            s.top.join(format!("{}billing/refund.go", layout.folder())),
            FIXED,
        )
        .unwrap();
        assert_eq!(steps::build(&s.ctx()), Verdict::Pass, "{command}");
        let record = std::fs::read_to_string(s.state.join(steps::UNPROVEN_FILE)).ok();
        assert_eq!(
            record.is_some_and(|record| record.contains(&test)),
            !proven,
            "{command}"
        );
    }
    // A helper test file and a `TestMain` file beside the test declare no test. They need no
    // entry in the results, and the run records them as unproven.
    let s = scenario("go-helper", "go test ./...");
    std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
    for (path, text) in [
        (
            "billing/helpers_test.go",
            "package billing\n\nconst wanted = 100\n",
        ),
        (
            "billing/main_test.go",
            "package billing\n\nimport (\n\t\"os\"\n\t\"testing\"\n)\n\nfunc TestMain(m *testing.M) {\n\tos.Exit(m.Run())\n}\n",
        ),
    ] {
        std::fs::write(s.top.join(path), text).unwrap();
    }
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("billing/refund.go"), FIXED).unwrap();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let record = std::fs::read_to_string(s.state.join(steps::UNPROVEN_FILE)).unwrap();
    assert!(record.contains("billing/helpers_test.go"), "{record}");
    assert!(record.contains("billing/main_test.go"), "{record}");
    assert!(!record.contains(TEST), "{record}");
    // A test that passes at test-first is no proof.
    let s = scenario("go-passes-first", "go test ./...");
    std::fs::write(s.top.join("billing/refund.go"), FIXED).unwrap();
    std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
    let Verdict::NotReady { message, .. } = steps::test_first(&s.ctx()) else {
        panic!("a test that passes before the change must refuse");
    };
    assert!(message.contains("passed; it must fail first"), "{message}");
    // A skip that the change adds to the test file at build refuses.
    let s = scenario("go-skipped", "go test ./...");
    std::fs::write(s.top.join(TEST), FAILS_IN_ITS_BODY).unwrap();
    assert_eq!(steps::test_first(&s.ctx()), Verdict::Pass);
    std::fs::write(s.top.join("billing/refund.go"), FIXED).unwrap();
    std::fs::write(
        s.top.join(TEST),
        FAILS_IN_ITS_BODY.replace("\tif Refund", "\tt.Skip(\"later\")\n\tif Refund"),
    )
    .unwrap();
    let Verdict::NotReady { message, .. } = steps::build(&s.ctx()) else {
        panic!("a skipped test of test-first must refuse");
    };
    assert!(
        message.contains("skip") || message.contains("Skip"),
        "{message}"
    );
}

/// A source file that `gofmt` and `go vet` accept.
const CLEAN: &str = "package billing\n\n// Refund returns the amount to pay back for a refund request.\nfunc Refund(amount int) int {\n\treturn amount\n}\n";
/// A source file that `gofmt` would change.
const UNFORMATTED: &str = "package billing\n\n// Refund returns the amount to pay back for a refund request.\nfunc Refund(amount int) int {\nreturn   amount\n}\n";
/// A source file that `go vet` refuses: the format verb does not match its argument.
const VET_FAILS: &str = "package billing\n\nimport \"fmt\"\n\n// Refund returns the amount to pay back for a refund request.\nfunc Refund(amount int) int {\n\t_ = fmt.Sprintf(\"%d\", \"text\")\n\treturn amount\n}\n";

#[test]
fn go_static_checks_refuse_an_unformatted_file_and_a_vet_failure() {
    if skip_without_go("go_step::go_static_checks_refuse_an_unformatted_file_and_a_vet_failure") {
        return;
    }
    // Each row: label, layout, changed files, the check ids that run, the refused check.
    type Row = (
        &'static str,
        Layout,
        &'static [(&'static str, &'static str)],
        &'static [&'static str],
        Option<&'static str>,
    );
    let rows: [Row; 6] = [
        (
            "go-static-clean",
            Layout::Root,
            &[("billing/refund.go", CLEAN)],
            &["go-format", "go-vet"],
            None,
        ),
        (
            "go-static-unformatted",
            Layout::Root,
            &[("billing/refund.go", UNFORMATTED)],
            &["go-format", "go-vet"],
            Some("go/format"),
        ),
        (
            "go-static-vet",
            Layout::Root,
            &[("billing/refund.go", VET_FAILS)],
            &["go-format", "go-vet"],
            Some("go/vet"),
        ),
        // A change in another package runs both checks on it.
        (
            "go-static-other-package",
            Layout::Root,
            &[(
                "unrelated/unrelated.go",
                "package unrelated\n\n// Name returns the name of this package.\nfunc Name() string {\n\treturn \"other\"\n}\n",
            )],
            &["go-format", "go-vet"],
            None,
        ),
        // `go vet` needs a module at the root to run there. Without a root `go.mod` or
        // `go.work`, it does not run; with `go.work`, it runs and refuses.
        (
            "go-static-folder-vet",
            Layout::Folder,
            &[("backend/billing/refund.go", VET_FAILS)],
            &["go-format"],
            None,
        ),
        (
            "go-static-workspace-vet",
            Layout::Workspace,
            &[("backend/billing/refund.go", VET_FAILS)],
            &["go-format", "go-vet"],
            Some("go/vet"),
        ),
    ];
    for (label, layout, change, runs, refused) in rows {
        let s = scenario_in(label, "go test ./...", layout);
        for (path, text) in change {
            std::fs::write(s.top.join(path), text).unwrap();
        }
        assert_eq!(steps::record_minimal(&s.ctx()), Verdict::Pass, "{label}");
        // A check that does not run says so, with the files that turn it on.
        let instruction = steps::static_check_instruction(&s.top, &s.state)
            .unwrap()
            .unwrap_or_default();
        assert_eq!(
            instruction.contains("go/vet does not run (the run base has no "),
            layout == Layout::Folder,
            "{label}: {instruction}"
        );
        let mut ctx = s.ctx();
        ctx.built_tree = Some(support::git(&s.top, &["rev-parse", "HEAD^{tree}"]));
        let (verdict, trace) = adlc_packs::trace::recording(|| steps::static_checks(&ctx));
        let ran: Vec<String> = trace
            .commands
            .iter()
            .filter_map(|command| command["id"].as_str())
            // A failed check runs again on the run base as `<id>-base`.
            .filter(|id| id.starts_with("go-") && !id.ends_with("-base"))
            .map(str::to_owned)
            .collect();
        assert_eq!(ran, runs, "{label}: {:?}", trace.commands);
        match (refused, verdict) {
            (None, Verdict::Pass) => {}
            (Some(check), Verdict::NotReady { message, .. }) => {
                assert!(
                    message.contains(&format!("Static check `{check}`")),
                    "{label}: {message}"
                );
            }
            (expected, verdict) => panic!("{label}: expected {expected:?}, got {verdict:?}"),
        }
        // The checks change no file of the change.
        for (path, text) in change {
            assert_eq!(
                &std::fs::read_to_string(s.top.join(path)).unwrap(),
                text,
                "{label}"
            );
        }
    }
}
