use crate::{
    changes, manifest,
    mutation::{Mode, check_with_mode},
    steps::{self, Ctx, Verdict},
    test_record,
};
use adlc_conformance::fixture::Scratch;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Instant};

const RUN: &str = "T-00000000000000000000000000";

struct Scenario {
    scratch: Scratch,
    state: PathBuf,
}

impl Scenario {
    fn new() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let scratch = Scratch::new(&root.join("target/tmp"), "snapshot-reads").unwrap();
        let top = &scratch.path;
        std::fs::create_dir_all(top.join("src")).unwrap();
        std::fs::write(top.join("src/sample.ts"), "export const value = 0;\n").unwrap();
        for args in [
            vec!["init", "--quiet", "--initial-branch=master"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--quiet",
                "-m",
                "fixture",
            ],
        ] {
            assert!(
                adlc_conformance::test_env::git()
                    .args(args)
                    .current_dir(top)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let state = top.join(".git/run");
        std::fs::create_dir_all(&state).unwrap();
        changes::record_base(top, &state).unwrap();
        let dir = top.join(".adlc/changes").join(RUN);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ticket: Value = serde_json::from_str(include_str!(
            "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(RUN);
        ticket["tests"] =
            json!({"required":false,"skipReason":"This synthetic change needs no tests."});
        std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(dir.join("spec.md"), "# Change\n\n## Intent\nCheck the change.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git --version`\n").unwrap();
        let mut overrides = serde_json::Map::new();
        for pack in manifest::builtin().unwrap() {
            for check in &pack.static_checks {
                if check.lint.is_none() {
                    overrides.insert(format!("{}/{}", pack.id, check.id), json!("git --version"));
                }
            }
        }
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({
                "test":{"command":"git --version"},"staticChecks":overrides
            })
            .to_string(),
        )
        .unwrap();
        crate::commit_config_for_tests(top);
        std::fs::write(top.join("src/sample.ts"), "export const value = 1;\n").unwrap();
        let scenario = Self { scratch, state };
        test_record::accept_planner_ticket(&scenario.scratch.path, RUN, &scenario.state).unwrap();
        assert_eq!(
            steps::prepare_without_test_first(&scenario.ctx()),
            Verdict::Pass
        );
        scenario
    }

    fn ctx(&self) -> Ctx<'_> {
        Ctx {
            top: &self.scratch.path,
            run: RUN,
            folder: RUN,
            run_dir: &self.state,
            deadline: Instant::now() + steps::STEP_BUDGET,
            tests_required: false,
            config_only_no_test: false,
            frozen_at: None,
            frozen_base: None,
            built_tree: None,
            retroactive: None,
            verification: Vec::new(),
            reuse: None,
            later_review: false,
            round_base: None,
        }
    }
}

#[test]
fn static_checks_read_the_snapshot_only_before_and_after_checks() {
    let s = Scenario::new();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.built_tree = Some(
        adlc_evidence::subject(ctx.top, "HEAD", None)
            .unwrap()
            .git_tree,
    );
    changes::SNAPSHOT_READS.set(0);
    assert_eq!(steps::static_checks(&ctx), Verdict::Pass);
    let reads = changes::SNAPSHOT_READS.get();
    assert!(
        reads > 0 && reads <= 2,
        "static checks read the snapshot {reads} times; expected at most 2"
    );
}

#[test]
fn static_checks_reuse_the_fresh_snapshot_after_a_build_refresh() {
    let s = Scenario::new();
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    changes::SNAPSHOT_READS.set(0);
    assert_eq!(steps::static_checks(&s.ctx()), Verdict::Pass);
    let reads = changes::SNAPSHOT_READS.get();
    assert!(
        reads > 0 && reads <= 3,
        "refreshed static checks read the snapshot {reads} times; expected at most 3"
    );
}

#[test]
fn build_reads_the_snapshot_only_before_and_after_checks() {
    let s = Scenario::new();
    changes::SNAPSHOT_READS.set(0);
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let reads = changes::SNAPSHOT_READS.get();
    assert!(
        reads > 0 && reads <= 2,
        "build read the snapshot {reads} times; expected at most 2"
    );
}

/// The snapshot, and its changed paths, read in a thread outside any shared scope.
fn fresh(top: &std::path::Path, state: &std::path::Path) -> Result<(Value, Vec<String>), String> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| read(top, state))
            .join()
            .expect("fresh snapshot thread")
    })
}

fn read(top: &std::path::Path, state: &std::path::Path) -> Result<(Value, Vec<String>), String> {
    let base = changes::base(state).map_err(|e| e.message)?;
    let change = changes::ChangeSnapshot::read(top, &base).map_err(|e| e.message)?;
    Ok((change.snapshot().map_err(|e| e.message)?, change.paths))
}

fn git(top: &std::path::Path, args: &[&str]) {
    assert!(
        adlc_conformance::test_env::git()
            .args(args)
            .current_dir(top)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn snapshots_in_one_check_read_the_clone_fresh_after_each_command() {
    let s = Scenario::new();
    let (top, state) = (&s.scratch.path, &s.state);
    adlc_evidence::reuse_object_reads(|| {
        let first = read(top, state).unwrap();
        assert_eq!(first, fresh(top, state).unwrap());
        // Each step stands for a command that runs between two snapshots of one check.
        let steps: [(&str, &dyn Fn()); 7] = [
            ("a working file edit", &|| {
                std::fs::write(top.join("src/sample.ts"), "export const value = 2;\n").unwrap()
            }),
            ("an untracked file", &|| {
                std::fs::write(top.join("src/extra.ts"), "export const extra = 1;\n").unwrap()
            }),
            ("a staged file", &|| git(top, &["add", "src/extra.ts"])),
            ("a removed file", &|| {
                std::fs::remove_file(top.join("src/sample.ts")).unwrap()
            }),
            ("a filter in the clone's config and attributes", &|| {
                git(top, &["config", "filter.synthetic.clean", "cat"]);
                std::fs::create_dir_all(top.join(".git/info")).unwrap();
                std::fs::write(top.join(".git/info/attributes"), "*.ts filter=synthetic\n")
                    .unwrap();
            }),
            ("the filter removed again", &|| {
                git(top, &["config", "--unset", "filter.synthetic.clean"]);
                std::fs::remove_file(top.join(".git/info/attributes")).unwrap();
            }),
            ("the edits undone", &|| {
                git(top, &["rm", "--cached", "--quiet", "src/extra.ts"]);
                std::fs::remove_file(top.join("src/extra.ts")).unwrap();
                std::fs::write(top.join("src/sample.ts"), "export const value = 1;\n").unwrap();
            }),
        ];
        let mut seen = vec![first.clone()];
        for (name, step) in steps {
            // A check boundary ends the read phase before each command, as a mutant's does.
            adlc_evidence::reset_request_reads();
            step();
            let shared = read(top, state);
            assert_eq!(shared, fresh(top, state), "{name}");
            seen.push(shared.unwrap());
        }
        assert_eq!(
            seen.last(),
            Some(&first),
            "the undone edits match the start"
        );
        assert!(
            seen.windows(2).filter(|pair| pair[0] != pair[1]).count() >= 4,
            "the work tree and index steps each changed the snapshot: {seen:?}"
        );
    });
}

/// Move every object of the clone out of its object store, or back. The store folder stays,
/// so git still finds the clone.
fn move_objects(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if entry.file_type().unwrap().is_dir() && name != "info" && name != "pack" {
            std::fs::rename(entry.path(), to.join(&name)).unwrap();
        }
    }
    for pack in std::fs::read_dir(from.join("pack")).into_iter().flatten() {
        let pack = pack.unwrap();
        std::fs::create_dir_all(to.join("pack")).unwrap();
        std::fs::rename(pack.path(), to.join("pack").join(pack.file_name())).unwrap();
    }
}

#[test]
fn snapshots_in_one_check_reuse_the_base_listing_and_blobs() {
    let s = Scenario::new();
    let (top, state) = (&s.scratch.path, &s.state);
    let objects = top.join(".git/objects");
    let moved = top.join(".git/objects-moved");
    let without_objects = || {
        move_objects(&objects, &moved);
        let shared = read(top, state);
        let outside = fresh(top, state);
        move_objects(&moved, &objects);
        (shared, outside)
    };
    adlc_evidence::reuse_object_reads(|| {
        let first = read(top, state).unwrap();
        // Without the objects, only reads keyed by a full object id can still answer.
        let (shared, outside) = without_objects();
        assert_eq!(shared.unwrap(), first, "the scope reused the base reads");
        assert!(
            outside.is_err(),
            "a fresh read needs the objects: {outside:?}"
        );
        // The kept reads are not a snapshot: an edit after them is still seen.
        std::fs::write(top.join("src/sample.ts"), "export const value = 3;\n").unwrap();
        let (shared, _) = without_objects();
        assert_ne!(shared.unwrap(), first, "the working file is read again");
    });
    // The scope ended, so its reads are gone.
    let (after, _) = without_objects();
    assert!(
        after.is_err(),
        "the next check reads the base again: {after:?}"
    );
}

#[test]
fn mutation_off_reads_the_snapshot_at_most_four_times() {
    let s = Scenario::new();
    for args in [
        vec!["add", "src/sample.ts"],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "change",
        ],
    ] {
        assert!(
            adlc_conformance::test_env::git()
                .args(args)
                .current_dir(&s.scratch.path)
                .status()
                .unwrap()
                .success()
        );
    }
    assert_eq!(steps::build(&s.ctx()), Verdict::Pass);
    let mut ctx = s.ctx();
    ctx.tests_required = true;
    changes::SNAPSHOT_READS.set(0);
    let result = check_with_mode(
        &ctx,
        &Mode::Off {
            source: "personal".into(),
        },
    );
    let reads = changes::SNAPSHOT_READS.get();
    assert!(result.is_ok(), "{result:?} reads {reads}");
    assert!(
        reads > 0 && reads <= 4,
        "mutation off read the snapshot {reads} times; expected at most 4"
    );
}
