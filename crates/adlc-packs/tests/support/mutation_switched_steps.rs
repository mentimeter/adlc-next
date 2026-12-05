//! A step scenario for the switched build (contract, "Mutation: switched build"). A synthetic
//! runner stands in for the build tool, so the scenario controls how long the build takes.
use super::*;
use crate::manifest::{PackageKey, RelatedForm, Switch};

/// The runner is a program outside the repository, so the same test command runs on the
/// builder's tree and on the switched copy. Its control files are beside the program.
///
/// On the switched copy, the runner reads the folder of the switch and the mutant numbers
/// from the switched source. Its one test fails for every active mutant. On the builder's
/// tree it fails when the source differs from the built source.
const RUNNER: &str = r##"
use std::{env, fs, io::Write, process, thread, time::Duration};
fn main() {
    let home = env::current_exe().unwrap().parent().unwrap().to_path_buf();
    let flag = |name: &str| home.join(name).exists();
    let args: Vec<String> = env::args().skip(1).collect();
    let source = fs::read_to_string("src/lib.rs").unwrap();
    let dir = source.split("read_to_string(\"").nth(1)
        .and_then(|rest| rest.split("/active\")").next()).map(str::to_owned);
    // On the tree, the red test of test-first fails until the build writes this marker.
    if dir.is_none() && !std::path::Path::new(".git/green").exists() { process::exit(1) }
    let numbers: Vec<&str> = source.split("active == \"").skip(1)
        .filter_map(|rest| rest.split('"').next()).filter(|number| *number != "0").collect();
    let active = dir.as_ref()
        .map(|dir| fs::read_to_string(format!("{dir}/active")).unwrap_or_default())
        .unwrap_or_default();
    let unit = env::vars().find(|(name, _)| source.contains(&format!("static {name}:")))
        .map_or_else(|| "none".to_owned(), |(_, unit)| unit);
    let place = if dir.is_some() { "copy" } else { "tree" };
    let mut log = fs::OpenOptions::new().create(true).append(true).open(home.join("calls")).unwrap();
    writeln!(log, "{place}|{}|{unit}|{}", active.trim(), args.join(" ")).unwrap();
    if args.iter().any(|word| word == "list") {
        if flag("slow-build") { thread::sleep(Duration::from_secs(8)); }
        println!("{}", r#"{"executable":"/bin/checks","target":{"kind":["test"],"name":"checks"},"profile":{"test":true}}"#);
        process::exit(0)
    }
    let failed = match &dir {
        Some(dir) => {
            if active.trim() == "0" {
                let mut reach = fs::OpenOptions::new().create(true).append(true)
                    .open(format!("{dir}/reach/{unit}")).unwrap();
                for number in &numbers { writeln!(reach, "{number} /bin/checks").unwrap(); }
            }
            numbers.contains(&active.trim())
        }
        None => fs::read(".git/source").is_ok_and(|built| built != source.as_bytes()),
    };
    if failed { println!("test checks ... FAILED"); process::exit(101) }
    println!("test checks ... ok");
}
"##;

struct Switched {
    scenario: Scenario,
    pack: manifest::Pack,
    /// The folder of the runner and its control files.
    home: Scratch,
}

impl Switched {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let home = Scratch::new(&root.join("target/tmp"), "pack-step-switched-runner").unwrap();
        fs::write(home.path.join("helper.source"), RUNNER).unwrap();
        let program = home
            .path
            .canonicalize()
            .unwrap()
            .join(format!("helper{}", std::env::consts::EXE_SUFFIX));
        assert!(
            std::process::Command::new("rustc")
                .arg(home.path.join("helper.source"))
                .arg("-o")
                .arg(&program)
                .status()
                .unwrap()
                .success()
        );
        let scenario = Scenario::with_test(
            true,
            Some(json!({"command": format!("{} run", program.display())})),
        );
        let top = &scenario.scratch.path;
        fs::copy(top.join("src/lib.rs"), top.join(".git/source")).unwrap();
        // Only the calls of the mutation step count.
        let _ = fs::remove_file(home.path.join("calls"));
        let mut pack = manifest::builtin()
            .unwrap()
            .iter()
            .find(|p| p.id == "rust")
            .unwrap()
            .clone();
        pack.syntax_check = Some("git diff --no-index --quiet -- .git/green .git/green".into());
        pack.mutation.related = vec![RelatedForm {
            switch: Some(Switch {
                env: vec![("SWITCHED_DIR".into(), "{dir}".into())],
                list: vec!["list".into()],
                units: [("test".to_owned(), vec!["--unit".into(), "{name}".into()])].into(),
                // The form names no way to run the tests that are no unit, so the whole
                // command is the baseline on the copy.
                rest: vec![],
                check_args: vec!["--short".into()],
                check_error: ": error".into(),
                check_command: None,
                files: None,
                workers: None,
            }),
            ends_with: vec!["helper".into(), "run".into()],
            args: vec!["run".into(), "--scoped".into(), "{package}".into()],
            require_test: false,
            package: Some(PackageKey {
                manifest: "Cargo.toml".into(),
                table: "package".into(),
                key: "name".into(),
            }),
            same_build: vec![],
            script_options: vec![],
            options: None,
            dependents: None,
            coverage: None,
            recheck: None,
        }];
        Self {
            scenario,
            pack,
            home,
        }
    }

    fn check(&self) -> Verdict {
        check_with_packs(
            &self.scenario.ctx(),
            std::slice::from_ref(&self.pack),
            |pack, name| Ok(manifest::builtin_file(&pack.id, name).unwrap().to_vec()),
        )
    }

    fn flag(&self, name: &str, on: bool) {
        let path = self.home.path.join(name);
        if on {
            fs::write(path, "yes").unwrap();
        } else {
            let _ = fs::remove_file(path);
        }
    }

    /// The calls of the runner: the place, the active mutant, the unit and the words.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.home.path.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn a_done_call_cut_in_the_switched_build_resumes_and_decides_every_mutant_without_a_rebuild() {
    let fixture = Switched::new();
    let state = fixture.scenario.state.join("mutation");
    let lists = |calls: &[String]| calls.iter().filter(|call| call.ends_with(" list")).count();
    // The build takes longer than the first call has. That call counts as a try, because
    // its cache key is new.
    fixture.flag("slow-build", true);
    crate::mutation::set_budget_from_first_test_command(Some(Duration::from_secs(2)));
    let verdict = fixture.check();
    let Verdict::NotReady { message, next } = &verdict else {
        panic!("{verdict:?}");
    };
    assert!(
        message.contains("in the build of the switched build of the mutants"),
        "{message}"
    );
    assert!(next.contains("Call done to continue"), "{next}");
    let cut = fixture.scenario.report();
    assert!(cut["baselineMs"].is_u64(), "{cut}");
    assert_eq!(cut["switched"]["status"], "building");
    assert_eq!(cut["switched"]["copied"], true);
    let name = cut["switched"]["name"].as_str().unwrap().to_owned();
    assert!(
        cut["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["outcome"] == "pending")
    );
    let related = cut["relatedBaselines"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    assert!(related.contains("helper run --scoped "), "{related}");
    // The selected baseline and the related baseline ran on the builder's tree, and the
    // build started on the copy.
    let first = fixture.calls();
    assert_eq!(first[0], "tree||none|run");
    assert!(
        first[1].starts_with("tree||none|run --scoped "),
        "{first:?}"
    );
    assert_eq!(lists(&first), 1);
    assert_eq!(first.len(), 3);
    // The second call resumes the same key. The budget cuts the build again, and the call
    // reports progress, so it adds no try.
    crate::mutation::set_budget_from_first_test_command(Some(Duration::from_secs(2)));
    let verdict = fixture.check();
    assert!(matches!(verdict, Verdict::Progressed { .. }), "{verdict:?}");
    let second = fixture.calls();
    // No baseline ran again: only the build did.
    assert_eq!(second.len(), 4);
    assert_eq!(lists(&second), 2);
    // The third call finishes the build, the baseline and the reach map on the copy, and
    // every mutant is one run with the switch on, then the two runs of the test alone.
    fixture.flag("slow-build", false);
    crate::mutation::set_budget_from_first_test_command(None);
    assert_eq!(fixture.check(), Verdict::Pass);
    let report = fixture.scenario.report();
    assert_eq!(report["switched"]["status"], "ready");
    assert_eq!(report["switched"]["name"], name.as_str());
    assert_eq!(report["switched"]["commands"][&related]["cuts"], 2);
    let mutants = report["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty());
    for mutant in mutants {
        assert_eq!(mutant["outcome"], "killed", "{mutant}");
        assert_eq!(mutant["path"], "switch", "{mutant}");
        assert_eq!(mutant["tests"], "related", "{mutant}");
        assert_eq!(mutant["command"], related.as_str(), "{mutant}");
        assert_eq!(mutant["stoppedAt"], "test checks ... FAILED", "{mutant}");
        assert_eq!(mutant["reach"]["units"], 1, "{mutant}");
        assert_eq!(mutant["reach"]["complete"], true, "{mutant}");
        assert!(
            mutant["reach"]["command"]
                .as_str()
                .is_some_and(|command| command.ends_with(" --unit checks")),
            "{mutant}"
        );
    }
    let calls = fixture.calls();
    assert_eq!(lists(&calls), 3);
    // After the cuts, nothing ran on the builder's tree: no baseline again and no mutant.
    assert!(
        calls[4..].iter().all(|call| call.starts_with("copy|")),
        "{calls:?}"
    );
    assert!(
        calls[4].starts_with("copy||none|run --scoped ") && calls[4].ends_with(" list"),
        "{calls:?}"
    );
    assert!(
        calls[5].starts_with("copy|0|1|run --scoped ") && calls[5].ends_with("--unit checks"),
        "{calls:?}"
    );
    assert!(calls[6].starts_with("copy|0|0|run --scoped "), "{calls:?}");
    let numbers = report["switched"]["numbers"].as_object().unwrap();
    assert_eq!(numbers.len(), mutants.len());
    for number in numbers.values() {
        assert!(
            calls
                .iter()
                .any(|call| call.starts_with(&format!("copy|{number}|none|run "))),
            "{calls:?}"
        );
    }
    // The summary names the path of each mutant, and the passed step removes the build.
    let summary: Value =
        serde_json::from_slice(&fs::read(state.join("summary.json")).unwrap()).unwrap();
    let message = summary["message"].as_str().unwrap();
    assert!(
        message.contains(&format!(
            " Switched build: {} decided by the tests that reach the mutant, 0 by the whole command on the switched build, 0 the classic way, ",
            mutants.len()
        )),
        "{message}"
    );
    // The mutants used the related command, so the summary gives no reason.
    assert!(!message.contains("related unavailable"), "{message}");
    assert!(!state.join("switched").exists());
    assert!(state.join("switched.json").is_file());
    // A later call reuses every saved outcome, with the saved build as its evidence.
    let before = fixture.calls().len();
    assert_eq!(fixture.check(), Verdict::Pass);
    assert_eq!(fixture.calls().len(), before);
}
