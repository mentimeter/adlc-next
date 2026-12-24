//! The related-test selection of the last passing `build` check, which later steps reuse
//! (contract §11.1, "One selection per tree").
//!
//! Build keeps the commands of its related-test plan with the change snapshot that they
//! passed on. A later step on the same snapshot runs the same commands. A later step on a
//! snapshot that differs only in test files extends the commands with the pack's narrowed
//! command for those files. The core checks every command again with the rules of a fresh
//! agent reply before it runs it, so the file authorizes nothing that a reply could not.
use crate::PackError;
use crate::config::TestSelection;
use crate::related_plan::{PlannedCommand, PlannedTest};
use crate::steps::Ctx;
use serde_json::{Value, json};
use std::path::Path;

/// The run-folder file of the kept selection.
pub const FILE: &str = "related-selection.json";
/// The schema of that file. A file with another schema is never read.
const SCHEMA: &str = "adlc.related-selection/1";
/// Why there is no kept selection.
pub(crate) const NO_RECORD: &str = "no passing related build kept a selection";

/// Forgets the selection of the last build. Every build check starts here.
pub(crate) fn clear(run_dir: &Path) {
    let _ = std::fs::remove_file(run_dir.join(FILE));
}

/// The reason that a step ran no kept related selection, for the run record and the log.
/// With `"auto"`, a missing record means that `build` ran the configured tests.
pub(crate) fn unavailable(setting: TestSelection, why: String) -> String {
    if setting == TestSelection::Auto && why == NO_RECORD {
        "build ran the configured tests".into()
    } else {
        why
    }
}

/// Keeps the plan of a passing build. `snapshot` is the change snapshot that the plan's
/// commands started on and left as they found it. A failed write keeps nothing.
pub(crate) fn save(
    run_dir: &Path,
    base: &str,
    snapshot: &Value,
    plan: &crate::related_plan::Plan,
    source: &str,
) {
    let record = json!({
        "schema": SCHEMA,
        "binaryVersion": crate::binary_version(),
        "base": base,
        "tree": plan.tree.to_ascii_lowercase(),
        "source": source,
        "snapshot": snapshot,
        "commands": commands_json(&plan.commands),
    });
    let path = run_dir.join(FILE);
    if adlc_evidence::write_atomic(&path, format!("{record}\n").as_bytes()).is_err() {
        let _ = std::fs::remove_file(&path);
    }
}

/// The commands of a selection as JSON, with their reasons and listed tests.
pub(crate) fn commands_json(commands: &[PlannedCommand]) -> Value {
    json!(
        commands
            .iter()
            .map(|command| json!({
                "command": command.command,
                "reason": command.reason,
                "tests": command
                    .tests
                    .iter()
                    .map(|test| json!({"path": test.path, "name": test.name}))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>()
    )
}

/// A selection that a later step may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reuse {
    /// The tree that build selected for.
    pub tree: String,
    /// `agent` or `deterministic`, as build recorded it.
    pub source: String,
    /// Build's commands, then one narrowed command for the test files that changed since.
    pub commands: Vec<PlannedCommand>,
    /// The test files that changed since build selected. Empty on the same snapshot.
    pub extended: Vec<String>,
    /// The other files that changed since build selected, which no command was selected for.
    /// Only a review rerun carries the selection over such files; the next build selects again.
    pub carried: Vec<String>,
    /// True when the core selected the commands again for the change now, as `build` would,
    /// in place of carrying a kept `deterministic` selection over other changed files.
    pub selected_again: bool,
    /// The binary that kept the selection, when it is not the running core. The schema
    /// matched and each command passed the checks of a fresh reply again.
    pub binary_changed: Option<String>,
}

impl Reuse {
    /// How the step came to its commands, for the run record.
    pub fn how(&self) -> &'static str {
        if self.selected_again {
            "selected again"
        } else if !self.carried.is_empty() {
            "carried"
        } else if self.extended.is_empty() {
            "same tree"
        } else {
            "extended"
        }
    }

    /// The binary change since build kept the selection, or `null`.
    pub fn binary_changed_json(&self) -> Value {
        match &self.binary_changed {
            Some(kept) => json!({"kept": kept, "running": crate::binary_version()}),
            None => Value::Null,
        }
    }

    /// The step-tests record of a step that ran these commands (contract §7.2, "The run
    /// record"). `baseline` says where mutation's baseline came from.
    pub fn record(&self, step: &str, tree: &str, baseline: Option<&str>) -> Value {
        json!({
            "schema": "adlc.step-tests/1",
            "step": step,
            "tree": tree,
            "selectedAt": self.tree,
            "source": self.source,
            "selection": self.how(),
            "extended": self.extended,
            "carried": self.carried,
            "commands": commands_json(&self.commands),
            "baseline": baseline,
            "broadTests": "ci",
        })
    }
}

fn read(run_dir: &Path) -> Result<Value, &'static str> {
    let path = run_dir.join(FILE);
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return Err(NO_RECORD);
    }
    let bytes = std::fs::read(&path).map_err(|_| "the kept selection cannot be read")?;
    let record: Value =
        serde_json::from_slice(&bytes).map_err(|_| "the kept selection cannot be read")?;
    // A selection does not depend on the binary: the step checks each command again with the
    // rules of a fresh reply before it runs it. So only the schema must match.
    if record["schema"] != SCHEMA || !record["binaryVersion"].is_string() {
        return Err("the kept selection is from another schema");
    }
    Ok(record)
}

fn parse_commands(value: &Value) -> Option<Vec<PlannedCommand>> {
    value
        .as_array()?
        .iter()
        .map(|command| {
            Some(PlannedCommand {
                command: command["command"].as_str()?.to_owned(),
                reason: command["reason"].as_str()?.to_owned(),
                tests: command["tests"]
                    .as_array()?
                    .iter()
                    .map(|test| {
                        Some(PlannedTest {
                            path: test["path"].as_str()?.to_owned(),
                            name: match &test["name"] {
                                Value::Null => None,
                                Value::String(name) => Some(name.clone()),
                                _ => return None,
                            },
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
            })
        })
        .collect()
}

/// The text of `path` in the change snapshot that the kept selection passed on, or `None` when
/// the core cannot read it with certainty. A path that the snapshot leaves out was as the run
/// base `base` holds it. For a path that it names, the text is the file in the kept tree, and
/// its digest must match.
fn text_at_selection(ctx: &Ctx, record: &Value, base: &str, path: &str) -> Option<String> {
    let entry = record["snapshot"]["files"]
        .as_array()?
        .iter()
        .find(|file| file["path"] == path);
    let (object, digest) = match entry {
        None => (base, None),
        Some(file) => (
            record["tree"]
                .as_str()
                .filter(|tree| adlc_evidence::object_id(tree))?,
            Some(file["sha256"].as_str()?),
        ),
    };
    let out =
        crate::changes::git(ctx.top, &["cat-file", "blob", &format!("{object}:{path}")]).ok()?;
    let digest_matches = digest.is_none_or(|digest| {
        use sha2::Digest as _;
        adlc_evidence::lower_hex(&sha2::Sha256::digest(&out.stdout)) == digest
    });
    if !out.status.success() || !digest_matches {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// The selection that a step on the change snapshot `snapshot` runs, or why there is none.
/// The kept selection applies when its schema and run base are this run's, and every path
/// that changed since it is a test or test data file that still exists and that the pack can
/// narrow a configured command to. With `carry`, another changed file does not stop the reuse
/// (a review rerun after a fix). For a `deterministic` selection, the core then selects again
/// as `build` would. When it cannot, or for an `agent` selection, the file is listed in
/// `carried`.
pub fn reuse(ctx: &Ctx, snapshot: &Value, carry: bool) -> Result<Reuse, String> {
    let record = read(ctx.run_dir).map_err(str::to_owned)?;
    let base = crate::changes::base(ctx.run_dir).map_err(|error| error.message)?;
    if record["base"] != base.as_str() {
        return Err("the kept selection is for another run base".into());
    }
    let mut commands = parse_commands(&record["commands"])
        .filter(|commands| !commands.is_empty())
        .ok_or("the kept selection has no readable commands")?;
    let tree = record["tree"]
        .as_str()
        .ok_or("the kept selection names no tree")?
        .to_owned();
    let source = record["source"]
        .as_str()
        .filter(|source| matches!(*source, "agent" | "deterministic"))
        .ok_or("the kept selection names no source")?
        .to_owned();
    let moved: Vec<String> = crate::changes::differ(&record["snapshot"], snapshot)
        .into_iter()
        .filter(|path| !path.starts_with(".adlc/changes/"))
        .collect();
    let packs = crate::manifest::builtin().map_err(|error| error.message)?;
    let data = crate::steps::test_data_at_run_base(ctx).map_err(|error| error.message)?;
    let (extended, carried): (Vec<String>, Vec<String>) = moved.into_iter().partition(|path| {
        ctx.top.join(path).is_file() && crate::test_data::is_test_or_data(packs, &data, path)
    });
    if let Some(path) = carried.first().filter(|_| !carry) {
        return Err(format!(
            "`{path}` changed after the selection, and it is no test file that still exists"
        ));
    }
    let binary_changed = record["binaryVersion"]
        .as_str()
        .filter(|kept| *kept != crate::binary_version())
        .map(str::to_owned);
    // The core made the kept selection itself, so it can make the selection for the change
    // now. The record only decides whether to try: the new commands come from the tree.
    if !carried.is_empty()
        && source == "deterministic"
        && let Ok(plan) = crate::steps::select_related_again(ctx)
        && crate::steps::recheck_saved_selection(ctx, &plan.tree, &plan.commands, true).is_ok()
    {
        return Ok(Reuse {
            tree: plan.tree.to_ascii_lowercase(),
            source,
            commands: plan.commands,
            extended: Vec::new(),
            carried: Vec::new(),
            selected_again: true,
            binary_changed,
        });
    }
    if !extended.is_empty() {
        // At a review rerun, a Cargo test harness that only gained plain `mod` lines since the
        // kept selection runs only the added modules. Any other harness change runs its target.
        let harnesses: Vec<(String, Vec<String>)> = if carry {
            extended
                .iter()
                .filter(|path| {
                    path.ends_with("main.rs")
                        && crate::test_targets::cargo_target_of(path).is_some()
                })
                .filter_map(|path| {
                    let before = text_at_selection(ctx, &record, &base, path)?;
                    let modules =
                        crate::test_targets::harness_added_modules(ctx.top, path, &before)?;
                    Some((path.clone(), modules))
                })
                .collect()
        } else {
            Vec::new()
        };
        let added = crate::steps::narrowed_test_commands_with(ctx, &extended, &harnesses).map_err(|_| {
            "the pack cannot narrow a test command to the test files that changed after the selection"
                .to_owned()
        })?;
        for command in added {
            match commands
                .iter_mut()
                .find(|kept| kept.command == command.command)
            {
                Some(kept) => {
                    for test in command.tests {
                        if !kept.tests.contains(&test) {
                            kept.tests.push(test);
                        }
                    }
                }
                None => commands.push(command),
            }
        }
    }
    crate::steps::recheck_saved_selection(ctx, &tree, &commands, source == "deterministic")
        .map_err(|error: PackError| error.message)?;
    Ok(Reuse {
        tree,
        source,
        commands,
        extended,
        carried,
        selected_again: false,
        binary_changed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::related_plan::Plan;
    use std::time::{Duration, Instant};

    fn put(top: &Path, path: &str, text: &str) {
        let path = top.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// The change after build kept its selection, the saved commands, and whether the step
    /// carries the selection over other changed files.
    enum After {
        Nothing,
        AddTest,
        /// The harness `tests/it/main.rs` gains a plain `mod b;` line and `b.rs`.
        AddModule,
        /// The harness gains `mod b;` and another line.
        EditHarness,
        EditCode,
        EditOther,
        EditDoc,
        /// The manifest of `crates/other` gains a comment line.
        EditManifest,
        RemoveTest,
        OtherBase,
        OtherBinary,
        OtherSchema,
        NoRecord,
    }

    /// The Cargo layout of the repository. `Root` is one root package, and its configured
    /// commands are never run. The other layouts have the packages `example` and `other` in
    /// `crates/`, the configured command `./cargo test`, and a stand-in `./cargo` that prints
    /// the roots listing: both packages of a virtual workspace, or only `example` when it is
    /// the one default member of the root package `app`.
    enum Layout {
        Root,
        Virtual,
        DefaultMembers,
    }

    /// Each row: the layout, what changes after build kept the selection, the saved command,
    /// `carry`, and the expected `how` or a part of the reason that there is none. A row whose
    /// name starts with `core:` saves the selection with the source `deterministic`.
    #[test]
    fn a_later_step_reuses_extends_or_refuses_the_kept_selection() {
        if adlc_conformance::test_env::in_git_isolated_child() {
            return;
        }
        let a = "cargo test -p example --test a";
        type Row<'a> = (
            &'a str,
            Layout,
            After,
            &'a str,
            bool,
            Result<&'a str, &'a str>,
        );
        let rows: &[Row] = &[
            (
                "the same snapshot",
                Layout::Root,
                After::Nothing,
                a,
                false,
                Ok("same tree"),
            ),
            (
                "an added test file",
                Layout::Root,
                After::AddTest,
                a,
                false,
                Ok("extended"),
            ),
            (
                "an added harness module at a review rerun",
                Layout::Root,
                After::AddModule,
                a,
                true,
                Ok("extended"),
            ),
            (
                "an added harness module at mutation",
                Layout::Root,
                After::AddModule,
                a,
                false,
                Ok("extended"),
            ),
            (
                "another harness change at a review rerun",
                Layout::Root,
                After::EditHarness,
                a,
                true,
                Ok("extended"),
            ),
            (
                "a code change at mutation",
                Layout::Root,
                After::EditCode,
                a,
                false,
                Err("changed after the selection"),
            ),
            (
                "a code change at a review rerun",
                Layout::Root,
                After::EditCode,
                a,
                true,
                Ok("carried"),
            ),
            (
                "a removed listed test",
                Layout::Root,
                After::RemoveTest,
                a,
                false,
                Err("changed after the selection"),
            ),
            (
                "a kept package command",
                Layout::Root,
                After::Nothing,
                "cargo test -p example",
                false,
                Err("broad test command"),
            ),
            (
                "core: a kept package command of a configured package",
                Layout::Root,
                After::Nothing,
                "cargo test -p example",
                false,
                Ok("same tree"),
            ),
            (
                "core: a kept command of two packages of the workspace command",
                Layout::Root,
                After::Nothing,
                "cargo test -p example -p other",
                false,
                Ok("same tree"),
            ),
            (
                "core: a kept command that names a package twice",
                Layout::Root,
                After::Nothing,
                "cargo test -p example -p example",
                false,
                Err("broad test command"),
            ),
            (
                "core: a kept package command with another word",
                Layout::Root,
                After::Nothing,
                "cargo test -p example --release",
                false,
                Err("broad test command"),
            ),
            (
                "a kept configured command",
                Layout::Root,
                After::Nothing,
                "cargo test --workspace",
                false,
                Err("broad test command"),
            ),
            (
                "a kept inline shell",
                Layout::Root,
                After::Nothing,
                "sh -c true",
                false,
                Err("shell command"),
            ),
            (
                "a kept record of another base",
                Layout::Root,
                After::OtherBase,
                a,
                false,
                Err("another run base"),
            ),
            (
                "a kept record of another binary",
                Layout::Root,
                After::OtherBinary,
                a,
                false,
                Ok("same tree"),
            ),
            (
                "a kept record of another schema",
                Layout::Root,
                After::OtherSchema,
                a,
                false,
                Err("another schema"),
            ),
            (
                "no kept record",
                Layout::Root,
                After::NoRecord,
                a,
                false,
                Err("no passing related build"),
            ),
            (
                "core: a kept package command of a virtual workspace",
                Layout::Virtual,
                After::Nothing,
                "./cargo test -p example",
                false,
                Ok("same tree"),
            ),
            (
                "core: a kept command of a default member",
                Layout::DefaultMembers,
                After::Nothing,
                "./cargo test -p example",
                false,
                Ok("same tree"),
            ),
            (
                "core: a kept command of the root package outside default-members",
                Layout::DefaultMembers,
                After::Nothing,
                "./cargo test -p app",
                false,
                Err("broad test command"),
            ),
            (
                "core: a code change in another package at a review rerun",
                Layout::Virtual,
                After::EditOther,
                "./cargo test -p example",
                true,
                Ok("selected again"),
            ),
            (
                "a code change in another package at a review rerun",
                Layout::Virtual,
                After::EditOther,
                "./cargo test -p example --test a",
                true,
                Ok("carried"),
            ),
            (
                "core: a changed document at a review rerun",
                Layout::Virtual,
                After::EditDoc,
                "./cargo test -p example",
                true,
                Ok("selected again"),
            ),
            (
                "core: a changed package manifest at a review rerun",
                Layout::Virtual,
                After::EditManifest,
                "./cargo test -p example",
                true,
                Ok("carried"),
            ),
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
        for (index, (name, layout, after, command, carry, expected)) in rows.iter().enumerate() {
            // The stand-in `./cargo` is a shell script.
            if cfg!(windows) && !matches!(layout, Layout::Root) {
                continue;
            }
            let scratch = adlc_conformance::fixture::Scratch::new(
                &root,
                &format!("related-selection-{index}"),
            )
            .unwrap();
            let top = scratch.path.join("repo");
            let run_dir = scratch.path.join("run");
            std::fs::create_dir_all(&top).unwrap();
            std::fs::create_dir_all(&run_dir).unwrap();
            adlc_conformance::test_env::init_repo(&top);
            let dir = match layout {
                Layout::Root => {
                    put(
                        &top,
                        ".adlc/config.json",
                        r#"{"test":{"command":"cargo test --workspace","selection":"related","scopes":[{"paths":["src/**","tests/**"],"command":"cargo test -p example"}]}}"#,
                    );
                    put(
                        &top,
                        "Cargo.toml",
                        "[package]\nname = \"example\"\nversion = \"0.1.0\"\n",
                    );
                    ""
                }
                Layout::Virtual | Layout::DefaultMembers => {
                    put(
                        &top,
                        ".adlc/config.json",
                        r#"{"test":{"command":"./cargo test","selection":"related","scopes":[{"paths":["crates/**"],"command":"./cargo test"}]}}"#,
                    );
                    let workspace =
                        "[workspace]\nmembers = [\"crates/example\", \"crates/other\"]\n";
                    let (manifest, roots) = if matches!(layout, Layout::Virtual) {
                        (workspace.to_owned(), &["example", "other"][..])
                    } else {
                        (
                            format!(
                                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n{workspace}default-members = [\"crates/example\"]\n"
                            ),
                            &["example"][..],
                        )
                    };
                    put(&top, "Cargo.toml", &manifest);
                    for package in ["example", "other"] {
                        put(
                            &top,
                            &format!("crates/{package}/Cargo.toml"),
                            &format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\n"),
                        );
                        put(
                            &top,
                            &format!("crates/{package}/src/lib.rs"),
                            "pub fn one() -> u8 { 1 }\n",
                        );
                    }
                    let folder = top.canonicalize().unwrap();
                    let listing: String = roots
                        .iter()
                        .map(|package| {
                            format!(
                                "{package} v0.1.0 ({}) \n",
                                folder.join("crates").join(package).display()
                            )
                        })
                        .collect();
                    put(&top, "roots-list", &listing);
                    // Each package depends on itself only, and every tree prints the roots.
                    put(
                        &top,
                        "cargo",
                        "#!/bin/sh\ncase \"$*\" in\n  *' -i '*) echo \"$4 v0.1.0\";;\n  tree*) cat roots-list;;\n  *) exit 2;;\nesac\n",
                    );
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::set_permissions(
                            top.join("cargo"),
                            std::fs::Permissions::from_mode(0o755),
                        )
                        .unwrap();
                    }
                    "crates/example/"
                }
            };
            let test = format!("{dir}tests/a.rs");
            let code = format!("{dir}src/lib.rs");
            put(&top, &code, "pub fn one() -> u8 { 1 }\n");
            put(&top, &format!("{dir}tests/it/main.rs"), "mod a;\n");
            put(&top, &format!("{dir}tests/it/a.rs"), "#[test]\nfn a() {}\n");
            adlc_conformance::test_env::git_in(&top, &["add", "-A"]).unwrap();
            adlc_conformance::test_env::git_in(&top, &["commit", "--quiet", "-m", "base"]).unwrap();
            let base = adlc_conformance::test_env::git_in(&top, &["rev-parse", "HEAD"])
                .unwrap()
                .trim()
                .to_owned();
            std::fs::write(run_dir.join("base"), &base).unwrap();
            put(&top, &code, "pub fn one() -> u8 { 2 }\n");
            put(&top, &test, "#[test] fn a() {}\n");
            let ctx = Ctx {
                top: &top,
                run: "example",
                folder: "example",
                run_dir: &run_dir,
                deadline: Instant::now() + Duration::from_secs(30),
                tests_required: true,
                config_only_no_test: false,
                frozen_at: None,
                frozen_base: None,
                built_tree: None,
                retroactive: None,
                verification: Vec::new(),
                reuse: None,
                later_review: false,
                round_base: None,
            };
            let plan = Plan {
                tree: "a".repeat(40),
                commands: vec![PlannedCommand {
                    command: (*command).into(),
                    reason: "covers the changed rule".into(),
                    tests: vec![PlannedTest {
                        path: test.clone(),
                        name: None,
                    }],
                }],
                uncertainty: None,
            };
            let snapshot = crate::changes::snapshot(&top, &run_dir).unwrap();
            let saved_base = if matches!(after, After::OtherBase) {
                "b".repeat(40)
            } else {
                base.clone()
            };
            let source = if name.starts_with("core:") {
                "deterministic"
            } else {
                "agent"
            };
            if !matches!(after, After::NoRecord) {
                save(&run_dir, &saved_base, &snapshot, &plan, source);
            }
            if matches!(after, After::OtherBinary | After::OtherSchema) {
                let path = run_dir.join(FILE);
                let mut record: Value =
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                if matches!(after, After::OtherBinary) {
                    record["binaryVersion"] = json!("0.0.1+other");
                } else {
                    record["schema"] = json!("adlc.related-selection/0");
                }
                std::fs::write(&path, record.to_string()).unwrap();
            }
            match after {
                After::AddTest => put(&top, "tests/b.rs", "#[test] fn b() {}\n"),
                After::AddModule | After::EditHarness => {
                    put(&top, "tests/it/b.rs", "#[test]\nfn b() {}\n");
                    let harness = if matches!(after, After::AddModule) {
                        "mod a;\nmod b;\n"
                    } else {
                        "mod a;\nmod b;\nfn helper() {}\n"
                    };
                    put(&top, "tests/it/main.rs", harness);
                }
                After::EditCode => put(&top, &code, "pub fn one() -> u8 { 3 }\n"),
                After::EditOther => put(
                    &top,
                    "crates/other/src/lib.rs",
                    "pub fn one() -> u8 { 3 }\n",
                ),
                After::EditDoc => put(&top, "README.md", "An example.\n"),
                After::EditManifest => put(
                    &top,
                    "crates/other/Cargo.toml",
                    "[package]\nname = \"other\"\nversion = \"0.1.0\"\n# A note.\n",
                ),
                After::RemoveTest => std::fs::remove_file(top.join(&test)).unwrap(),
                _ => {}
            }
            let now = crate::changes::snapshot(&top, &run_dir).unwrap();
            let got = reuse(&ctx, &now, *carry);
            match (expected, &got) {
                (Ok(how), Ok(reuse)) => {
                    assert_eq!(reuse.how(), *how, "{name}");
                    // A selection made again runs the packages of the change now. No Rust file
                    // reads the changed document.
                    let first = match (reuse.selected_again, after) {
                        (true, After::EditDoc) => "./cargo test -p example",
                        (true, _) => "./cargo test -p example -p other",
                        (false, _) => command,
                    };
                    assert_eq!(reuse.commands[0].command, first, "{name}");
                    assert_eq!(reuse.source, source, "{name}");
                }
                (Err(part), Err(reason)) => {
                    assert!(reason.contains(part), "{name}: {reason}");
                }
                _ => panic!("{name}: {got:?}"),
            }
            if let (After::AddTest, Ok(reuse)) = (after, &got) {
                assert_eq!(reuse.extended, ["tests/b.rs"]);
                assert!(
                    reuse.commands[1..]
                        .iter()
                        .any(|added| added.command.contains("--test b")
                            && added.tests.iter().any(|test| test.path == "tests/b.rs")),
                    "{reuse:?}"
                );
            }
            // Only a review rerun narrows a harness that gained plain `mod` lines to the added
            // modules. Any other harness change, and mutation, run the whole target.
            if let (After::AddModule | After::EditHarness, Ok(reuse)) = (after, &got) {
                let added = reuse.commands.last().unwrap();
                let narrowed = if matches!(after, After::AddModule) && *carry {
                    "cargo test -p example --test it -- b::"
                } else {
                    "cargo test -p example --test it"
                };
                assert_eq!(added.command, narrowed, "{name}");
                assert!(
                    added
                        .tests
                        .iter()
                        .any(|test| test.path == "tests/it/main.rs"),
                    "{name}: {added:?}"
                );
            }
            // A core update keeps the selection and names the binary that kept it.
            if let Ok(reuse) = &got {
                let changed = matches!(after, After::OtherBinary);
                assert_eq!(
                    reuse.binary_changed.as_deref(),
                    changed.then_some("0.0.1+other"),
                    "{name}"
                );
                assert_eq!(
                    reuse.binary_changed_json()["kept"].is_string(),
                    changed,
                    "{name}"
                );
            }
            if let (
                After::EditCode | After::EditOther | After::EditDoc | After::EditManifest,
                Ok(reuse),
            ) = (after, &got)
            {
                let changed = match after {
                    After::EditCode => "src/lib.rs",
                    After::EditOther => "crates/other/src/lib.rs",
                    After::EditManifest => "crates/other/Cargo.toml",
                    _ => "README.md",
                };
                let carried: &[&str] = if reuse.selected_again {
                    &[]
                } else {
                    &[changed]
                };
                assert_eq!(reuse.carried, carried, "{name}");
                assert_eq!(reuse.commands.len(), 1, "{name}");
            }
            // The record names the step's commands, their reasons and where broad tests run.
            if let Ok(reuse) = &got {
                let record = reuse.record("mutation", &"c".repeat(40), Some("build"));
                let reason = if reuse.selected_again {
                    "changed Rust packages and the tested packages that depend on them"
                } else {
                    "covers the changed rule"
                };
                assert_eq!(record["commands"][0]["reason"], reason, "{name}");
                assert_eq!(record["selection"], reuse.how(), "{name}");
                assert_eq!(record["broadTests"], "ci");
                assert_eq!(record["baseline"], "build");
            }
            // A new build check forgets the kept selection.
            clear(&run_dir);
            assert!(reuse(&ctx, &now, *carry).is_err(), "{name}");
        }
    }
}
