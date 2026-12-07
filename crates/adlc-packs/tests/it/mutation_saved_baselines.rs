//! The one-off mutation reply reuses a saved passing baseline only when every input of it is
//! the same (contract, "Mutation: saved baselines").
#[cfg(unix)]
use crate::support;
#[cfg(unix)]
use {
    adlc_conformance::fixture::Scratch,
    adlc_packs::mutation::mutate_reply,
    serde_json::{Value, json},
    std::{fs, os::unix::fs::PermissionsExt, path::Path, path::PathBuf},
};

/// A repository whose `vitest` script logs each baseline run outside the tree, and a
/// control folder that makes a run of one mode fail. The folder beside the repository, which
/// holds the saved baselines, goes with it.
#[cfg(unix)]
struct Fixture {
    repo: Scratch,
    control: Scratch,
}

#[cfg(unix)]
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(beside(&self.repo.path));
    }
}

#[cfg(unix)]
fn beside(top: &Path) -> PathBuf {
    let mut beside = top.as_os_str().to_owned();
    beside.push(".adlc-switched");
    beside.into()
}

#[cfg(unix)]
const SOURCE: &str = "export const answer = 42;\n";

#[cfg(unix)]
fn fixture(name: &str) -> Option<Fixture> {
    if !support::needs_node(name, false) {
        return None;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let repo = Scratch::new(&root, name).unwrap();
    let control = Scratch::new(&root, &format!("{name}-control")).unwrap();
    let top = &repo.path;
    fs::write(top.join("src.ts"), SOURCE).unwrap();
    fs::write(top.join("src.test.ts"), "// checks src.ts\n").unwrap();
    fs::create_dir_all(top.join("node_modules/typescript/bin")).unwrap();
    fs::write(top.join("node_modules/typescript/bin/tsc"), "").unwrap();
    // Only a run on the unmutated source is a baseline. It fails when the control folder
    // holds `fail-<mode>`, and otherwise logs its mode.
    let control_dir = control.path.display();
    let script = format!(
        "#!/bin/sh\nif grep -q 'answer = 42;' src.ts; then\n  [ -f '{control_dir}/fail-'\"$1\" ] && exit 1\n  printf '%s\\n' \"$1\" >> '{control_dir}/runs'\nfi\ngrep -q 'answer = 42;' src.ts || exit 1\nprintf '      Tests  1 passed (1)\\n'\n"
    );
    fs::write(top.join("vitest"), script).unwrap();
    fs::set_permissions(top.join("vitest"), fs::Permissions::from_mode(0o755)).unwrap();
    adlc_conformance::test_env::init_repo(top);
    Some(Fixture { repo, control })
}

#[cfg(unix)]
impl Fixture {
    fn top(&self) -> &Path {
        &self.repo.path
    }

    fn reply(&self, command: &str, reuse: bool) -> Value {
        mutate_reply(
            &json!({"repo":self.top(),"pack":"typescript","testCommand":command,
            "changed":[{"file":"src.ts","lines":null}],"reuseBaselines":reuse}),
        )
    }

    /// The modes of the baseline runs since the last call.
    fn runs(&self) -> Vec<String> {
        let path = self.control.path.join("runs");
        let runs = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        runs.lines().map(str::to_owned).collect()
    }

    fn saved(&self) -> PathBuf {
        beside(self.top()).join("baselines.json")
    }

    fn fail(&self, mode: &str, on: bool) {
        let path = self.control.path.join(format!("fail-{mode}"));
        if on {
            fs::write(path, "").unwrap();
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

/// What decides each verdict, without the times.
#[cfg(unix)]
fn verdicts(result: &Value) -> Vec<Value> {
    let mutants = result["mutants"]
        .as_array()
        .unwrap_or_else(|| panic!("{result}"));
    assert!(!mutants.is_empty(), "{result}");
    mutants
        .iter()
        .map(|m| {
            json!({"id":m["id"],"outcome":m["outcome"],"command":m["command"],
                "tests":m["tests"],"path":m["path"],"timeoutMs":m["timeoutMs"]})
        })
        .collect()
}

#[cfg(unix)]
fn reused(result: &Value) -> (bool, u64) {
    (
        result["stages"]["baselineReused"]
            .as_bool()
            .unwrap_or_else(|| panic!("{result}")),
        result["stages"]["relatedReused"]
            .as_u64()
            .unwrap_or_else(|| panic!("{result}")),
    )
}

#[cfg(unix)]
const RELATED: &str = "./vitest related src.ts --run --bail=1 --isolate";

#[cfg(unix)]
#[test]
fn a_second_reply_on_an_unchanged_tree_reuses_both_baselines() {
    let Some(fixture) = fixture("saved-baselines-reuse") else {
        return;
    };
    let first = fixture.reply("./vitest run", true);
    assert_eq!(fixture.runs(), ["run", "related"], "{first}");
    assert_eq!(reused(&first), (false, 0), "{first}");
    for mutant in first["mutants"].as_array().unwrap() {
        assert_eq!(mutant["command"], RELATED, "{first}");
        assert_eq!(mutant["outcome"], "killed", "{first}");
    }
    let second = fixture.reply("./vitest run", true);
    assert!(fixture.runs().is_empty(), "{second}");
    assert_eq!(reused(&second), (true, 1), "{second}");
    assert_eq!(second["stages"]["baselineMs"], 0, "{second}");
    // The saved baseline gives the same limits, so every verdict is the same.
    assert_eq!(verdicts(&first), verdicts(&second));
    // Without the request to reuse, the reply runs both baselines and decides the same.
    let without = fixture.reply("./vitest run", false);
    assert_eq!(fixture.runs(), ["run", "related"], "{without}");
    assert_eq!(reused(&without), (false, 0), "{without}");
    let strip = |verdicts: Vec<Value>| {
        verdicts
            .into_iter()
            .map(|mut v| {
                v["timeoutMs"] = Value::Null;
                v
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(strip(verdicts(&first)), strip(verdicts(&without)));
}

#[cfg(unix)]
#[test]
fn any_change_to_a_source_a_test_or_the_command_runs_the_baselines_again() {
    let Some(fixture) = fixture("saved-baselines-change") else {
        return;
    };
    let top = fixture.top();
    let warm = |command: &str| {
        fixture.reply(command, true);
        fixture.runs();
        let again = fixture.reply(command, true);
        assert!(fixture.runs().is_empty(), "{again}");
        assert_eq!(reused(&again), (true, 1), "{again}");
    };
    let changes: [(&str, &dyn Fn()); 3] = [
        ("source", &|| {
            // A comment adds no mutant, so each run with `answer = 42;` stays a baseline.
            fs::write(top.join("src.ts"), format!("// a note\n{SOURCE}")).unwrap()
        }),
        ("test", &|| {
            fs::write(top.join("src.test.ts"), "// checks src.ts again\n").unwrap()
        }),
        ("untracked test", &|| {
            fs::write(top.join("more.test.ts"), "// a new test file\n").unwrap()
        }),
    ];
    for (change, apply) in changes {
        warm("./vitest run");
        apply();
        let result = fixture.reply("./vitest run", true);
        assert_eq!(fixture.runs(), ["run", "related"], "{change}: {result}");
        assert_eq!(reused(&result), (false, 0), "{change}: {result}");
    }
    // Another command runs its own baseline.
    warm("./vitest run");
    let result = fixture.reply("./vitest  run", true);
    assert!(!reused(&result).0, "{result}");
    assert_eq!(fixture.runs().first().map(String::as_str), Some("run"));
}

#[cfg(unix)]
#[test]
fn a_failing_baseline_is_never_saved_or_reused() {
    let Some(fixture) = fixture("saved-baselines-failing") else {
        return;
    };
    // A failing selected baseline ends the reply and saves nothing.
    fixture.fail("run", true);
    let failed = fixture.reply("./vitest run", true);
    assert!(failed["error"].is_string(), "{failed}");
    assert!(!fixture.saved().exists(), "{failed}");
    fixture.fail("run", false);
    fixture.runs();
    let result = fixture.reply("./vitest run", true);
    assert_eq!(fixture.runs(), ["run", "related"], "{result}");
    // A failing related baseline is not saved: the next reply runs it again.
    fs::write(fixture.top().join("src.test.ts"), "// a new tree\n").unwrap();
    fixture.fail("related", true);
    let result = fixture.reply("./vitest run", true);
    assert_eq!(fixture.runs(), ["run"], "{result}");
    assert_eq!(
        result["relatedBaselines"][RELATED]["passed"], false,
        "{result}"
    );
    fixture.fail("related", false);
    let result = fixture.reply("./vitest run", true);
    assert_eq!(fixture.runs(), ["related"], "{result}");
    assert_eq!(reused(&result), (true, 0), "{result}");
}

#[cfg(unix)]
#[test]
fn a_saved_record_that_cannot_be_read_or_checked_runs_the_baselines_again() {
    let Some(fixture) = fixture("saved-baselines-closed") else {
        return;
    };
    let result = fixture.reply("./vitest run", true);
    assert_eq!(fixture.runs(), ["run", "related"], "{result}");
    let good: Value = serde_json::from_slice(&fs::read(fixture.saved()).unwrap()).unwrap();
    type Edit = fn(&mut Value);
    let cases: [(&str, Edit, &[&str]); 9] = [
        (
            "other inputs",
            |v| v["inputs"] = json!("0".repeat(64)),
            &["run", "related"],
        ),
        (
            "no schema",
            |v| v["schema"] = Value::Null,
            &["run", "related"],
        ),
        (
            "failed selected",
            |v| v["selected"]["passed"] = json!(false),
            &["run"],
        ),
        (
            "no time",
            |v| v["selected"]["baselineMs"] = Value::Null,
            &["run"],
        ),
        (
            "bad passed tests",
            |v| v["selected"]["passedTests"] = json!("x"),
            &["run"],
        ),
        (
            "other command",
            |v| v["selected"]["command"] = json!("./vitest"),
            &["run"],
        ),
        (
            "failed related",
            |v| v["related"][RELATED]["passed"] = json!(false),
            &["related"],
        ),
        (
            "other related key",
            |v| v["related"][RELATED]["key"] = json!("old"),
            &["related"],
        ),
        (
            "related without time",
            |v| v["related"][RELATED]["baselineMs"] = json!("1"),
            &["related"],
        ),
    ];
    for (case, edit, runs) in cases {
        let mut saved = good.clone();
        edit(&mut saved);
        fs::write(fixture.saved(), saved.to_string()).unwrap();
        let result = fixture.reply("./vitest run", true);
        assert_eq!(fixture.runs(), runs, "{case}: {result}");
        assert!(result["mutants"].is_array(), "{case}: {result}");
    }
    for bytes in [&b"{not json"[..], b""] {
        fs::write(fixture.saved(), bytes).unwrap();
        let result = fixture.reply("./vitest run", true);
        assert_eq!(fixture.runs(), ["run", "related"], "{result}");
    }
    // A saved file that is a folder cannot be read either.
    fs::remove_file(fixture.saved()).unwrap();
    fs::create_dir(fixture.saved()).unwrap();
    let result = fixture.reply("./vitest run", true);
    assert_eq!(fixture.runs(), ["run", "related"], "{result}");
    assert_eq!(reused(&result), (false, 0), "{result}");
    assert!(result["mutants"].is_array(), "{result}");
}
