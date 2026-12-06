//! Worker copies decide the same verdicts as the sequential loop and never write the
//! builder's tree (contract, "Mutation: parallel workers").
use super::parallel::{self, Batch};
use super::*;
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

const SOURCE: &str = "export function scale(a: number): number {\n  return a > 3 ? a * 2 : 0;\n}\n";

/// A tree whose test command fails while `a > 3` is gone and passes otherwise. `extra` is
/// added to the test command before that check, with `{lock}` as a path outside the tree.
fn tree(label: &str, extra: &str) -> adlc_conformance::fixture::Scratch {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scratch = adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), label).unwrap();
    let top = &scratch.path;
    let extra = extra.replace("{lock}", &top.join("lock").display().to_string());
    fs::create_dir_all(top.join("src")).unwrap();
    fs::create_dir_all(top.join("state")).unwrap();
    fs::write(top.join("src/value.ts"), SOURCE).unwrap();
    fs::write(top.join("marker"), "present\n").unwrap();
    fs::write(
        top.join("check"),
        format!(
            "#!/bin/sh\nif test \"$1\" = syntax; then exit 0; fi\ntest -f marker || exit 2\n{extra}grep -q 'a > 3' src/value.ts || exit 1\nexit 0\n"
        ),
    )
    .unwrap();
    fs::set_permissions(top.join("check"), fs::Permissions::from_mode(0o755)).unwrap();
    // A shared modules folder with a package and a runner cache folder.
    let (shared, own) = shared();
    fs::create_dir_all(top.join(&shared).join("pkg")).unwrap();
    fs::create_dir_all(top.join(&shared).join(&own)).unwrap();
    fs::write(
        top.join(&shared).join("pkg/index.js"),
        "module.exports = 1;\n",
    )
    .unwrap();
    fs::write(top.join("package.json"), "{}\n").unwrap();
    scratch
}

/// The builtin pack that allows workers.
fn parallel_pack() -> Pack {
    manifest::builtin()
        .unwrap()
        .iter()
        .find(|p| p.mutation.parallel.is_some())
        .expect("a builtin pack allows workers")
        .clone()
}

/// The pack's shared folder and its first own cache folder.
fn shared() -> (String, String) {
    let spec = parallel_pack().mutation.parallel.unwrap().shared.unwrap();
    (spec.dir, spec.own_dirs[0].clone())
}

fn packs() -> Vec<Pack> {
    let mut pack = parallel_pack();
    pack.syntax_check = Some("./check syntax".into());
    vec![pack]
}

fn mutants(top: &Path) -> Vec<Mutant> {
    let mutants = builtin(&parallel_pack().id)
        .unwrap()
        .generate(vec![Input {
            file: "src/value.ts".into(),
            bytes: fs::read(top.join("src/value.ts")).unwrap(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(mutants.len() >= 6, "{mutants:?}");
    mutants
}

fn paths() -> Vec<String> {
    ["check", "marker", "package.json", "src/value.ts"]
        .map(String::from)
        .to_vec()
}

fn sequential(top: &Path, packs: &[Pack], mutants: &mut [Mutant], deadline: Instant) {
    let mut runner = CommandRunner {
        switched: None,
        top,
        command: "./check",
        related: BTreeMap::new(),
        packs,
        log: None,
        setup_error: None,
        killing_file: None,
        syntax_check: None,
        rechecks: Default::default(),
        decided_by: None,
        stopped_at: None,
        classic: Classic::default(),
        passed_tests: BTreeMap::new(),
    };
    adlc_mutator::run(
        top,
        &top.join("state"),
        mutants,
        deadline,
        Duration::from_secs(20),
        &mut runner,
    )
    .unwrap();
}

fn workers(
    top: &Path,
    packs: &[Pack],
    paths: &[String],
    mutants: &mut [Mutant],
    deadline: Instant,
    crash: Option<usize>,
) -> usize {
    let related = BTreeMap::new();
    let passed: BTreeMap<String, Arc<BTreeSet<String>>> = BTreeMap::new();
    parallel::run(
        &Batch {
            top,
            state: &top.join("state"),
            logs: &top.join("logs"),
            command: "./check",
            related: &related,
            passed_tests: &passed,
            packs,
            deadline,
            timeout: Duration::from_secs(20),
            workers: 3,
            paths,
            sequential: &BTreeSet::new(),
            crash,
        },
        mutants,
    )
    .unwrap()
}

/// Every file under `top` outside the state and log folders, with its bytes and time.
fn files(top: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    fn walk(dir: &Path, into: &mut BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap();
            if name == "state" || name == "logs" {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                into.insert(path.clone(), (Vec::new(), meta.modified().unwrap()));
                walk(&path, into);
            } else {
                into.insert(
                    path.clone(),
                    (fs::read(&path).unwrap(), meta.modified().unwrap()),
                );
            }
        }
    }
    let mut map = BTreeMap::new();
    walk(top, &mut map);
    map
}

/// No worker copy and no record of one is left.
fn assert_no_copies(top: &Path) {
    let state = top.join("state");
    assert!(!state.join(parallel::RECORD).exists());
    let parent = parallel::run_parent(&state);
    let left = fs::read_dir(&parent).map_or(0, Iterator::count);
    assert_eq!(left, 0, "worker copies left in {}", parent.display());
}

/// The parts of a mutant that a verdict decides.
fn verdicts(mutants: &[Mutant]) -> Vec<Value> {
    mutants
        .iter()
        .map(|m| {
            json!({"id":m.id,"outcome":m.outcome,"command":m.command,"tests":m.tests,
                "killingFile":m.killing_file,"stoppedAt":m.stopped_at,"syntaxCheck":m.syntax_check})
        })
        .collect()
}

fn several_cores() -> bool {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get) >= 2
}

fn sequential_verdicts(label: &str) -> Vec<Value> {
    let scratch = tree(label, "");
    let mut expected = mutants(&scratch.path);
    sequential(
        &scratch.path,
        &packs(),
        &mut expected,
        Instant::now() + Duration::from_secs(120),
    );
    let verdicts = verdicts(&expected);
    assert!(verdicts.iter().any(|v| v["outcome"] == "killed"));
    assert!(verdicts.iter().any(|v| v["outcome"] == "survived"));
    verdicts
}

#[test]
fn workers_decide_the_same_verdicts_as_the_sequential_loop_and_never_write_the_builders_tree() {
    let expected = sequential_verdicts("parallel-equal-seq");
    let scratch = tree("parallel-equal", "");
    let top = &scratch.path;
    let packs = packs();
    let mut mutants = mutants(top);
    let before = files(top);
    let deadline = Instant::now() + Duration::from_secs(120);
    let decided = workers(top, &packs, &paths(), &mut mutants, deadline, None);
    assert_eq!(files(top), before, "workers wrote the builder's tree");
    assert!(!top.join("state/restore.json").exists());
    assert_no_copies(top);
    if several_cores() {
        assert_eq!(decided, mutants.len());
    }
    // The saved result holds the workers' verdicts.
    let saved: Value =
        serde_json::from_slice(&fs::read(top.join("state/result.json")).unwrap_or_default())
            .unwrap_or_default();
    if decided > 0 {
        assert_eq!(saved["mutants"], serde_json::to_value(&mutants).unwrap());
    }
    sequential(top, &packs, &mut mutants, deadline);
    assert_eq!(verdicts(&mutants), expected);
}

#[test]
fn a_crashed_worker_leaves_its_mutant_to_the_others_and_the_sequential_loop() {
    let expected = sequential_verdicts("parallel-crash-seq");
    let scratch = tree("parallel-crash", "");
    let top = &scratch.path;
    let packs = packs();
    let mut mutants = mutants(top);
    let before = files(top);
    let deadline = Instant::now() + Duration::from_secs(120);
    let decided = workers(top, &packs, &paths(), &mut mutants, deadline, Some(0));
    assert_eq!(files(top), before);
    assert_no_copies(top);
    assert!(
        mutants
            .iter()
            .all(|m| ["pending", "killed", "survived"].contains(&m.outcome.as_str()))
    );
    assert_eq!(
        mutants.iter().filter(|m| m.outcome != "pending").count(),
        decided
    );
    sequential(top, &packs, &mut mutants, deadline);
    assert_eq!(verdicts(&mutants), expected);
}

#[test]
fn a_cut_batch_leaves_no_mutated_file_and_the_next_call_finishes_with_the_same_verdicts() {
    let expected = sequential_verdicts("parallel-cut-seq");
    let scratch = tree("parallel-cut", "sleep 1\n");
    let top = &scratch.path;
    let packs = packs();
    let mut mutants = mutants(top);
    let before = files(top);
    // Each copy's check and each mutant take about a second, so the time runs out mid-batch.
    let decided = workers(
        top,
        &packs,
        &paths(),
        &mut mutants,
        Instant::now() + Duration::from_millis(2500),
        None,
    );
    assert_eq!(
        files(top),
        before,
        "a cut batch left a change in the builder's tree"
    );
    assert_no_copies(top);
    assert!(decided < mutants.len());
    assert!(mutants.iter().any(|m| m.outcome == "pending"));
    // A cut mutant stays pending; none times out against a shortened limit.
    assert!(mutants.iter().all(|m| m.outcome != "timeout"));
    // An interrupted call can leave a worker copy with a mutant and its journal behind.
    let parent = parallel::run_parent(&top.join("state"));
    let left = parent.join("0123456789abcdef/0");
    fs::create_dir_all(left.join("tree/src")).unwrap();
    fs::create_dir_all(left.join("state")).unwrap();
    fs::write(
        left.join("tree/src/value.ts"),
        SOURCE.replace("a > 3", "a >= 3"),
    )
    .unwrap();
    fs::write(left.join("state/restore.json"), "{}").unwrap();
    fs::write(
        top.join("state").join(parallel::RECORD),
        json!({"root": parent.join("0123456789abcdef")}).to_string(),
    )
    .unwrap();
    assert!(left.exists());
    let deadline = Instant::now() + Duration::from_secs(120);
    workers(top, &packs, &paths(), &mut mutants, deadline, None);
    assert_no_copies(top);
    assert_eq!(files(top), before);
    sequential(top, &packs, &mut mutants, deadline);
    assert_eq!(verdicts(&mutants), expected);
}

#[test]
fn a_copy_that_does_not_pass_unmutated_decides_nothing() {
    let scratch = tree("parallel-broken-copy", "");
    let top = &scratch.path;
    let packs = packs();
    let mut mutants = mutants(top);
    let original = mutants.clone();
    // Without the marker, the copy's unmutated tests fail.
    let paths = paths()
        .into_iter()
        .filter(|path| path != "marker")
        .collect::<Vec<_>>();
    let deadline = Instant::now() + Duration::from_secs(120);
    assert_eq!(
        workers(top, &packs, &paths, &mut mutants, deadline, None),
        0
    );
    assert_eq!(mutants, original);
    assert_no_copies(top);
}

#[test]
fn a_write_into_the_shared_modules_folder_discards_the_workers_verdicts() {
    let scratch = tree(
        "parallel-shared-write",
        &format!("touch {}/pkg/written-$$\n", shared().0),
    );
    let top = &scratch.path;
    let packs = packs();
    let mut mutants = mutants(top);
    let original = mutants.clone();
    let deadline = Instant::now() + Duration::from_secs(120);
    assert_eq!(
        workers(top, &packs, &paths(), &mut mutants, deadline, None),
        0
    );
    assert_eq!(mutants, original);
    let saved: Value =
        serde_json::from_slice(&fs::read(top.join("state/result.json")).unwrap_or_default())
            .unwrap_or_default();
    if several_cores() {
        assert_eq!(saved["mutants"], serde_json::to_value(&original).unwrap());
    }
}

#[test]
fn a_worker_gets_its_own_cache_folders_and_links_to_the_shared_packages() {
    let scratch = tree("parallel-links", "");
    let top = &scratch.path;
    let (shared, own) = shared();
    let modules = parallel::shared_folders(top, &paths(), &packs());
    assert_eq!(modules.len(), 1);
    assert_eq!(modules[0].at, shared);
    let copy = top.join("copy");
    parallel::copy(top, &copy, &paths(), &modules).unwrap();
    let pkg = fs::symlink_metadata(copy.join(&shared).join("pkg")).unwrap();
    assert!(pkg.file_type().is_symlink());
    let cache = fs::symlink_metadata(copy.join(&shared).join(&own)).unwrap();
    assert!(cache.is_dir() && !cache.file_type().is_symlink());
    assert_eq!(
        fs::read_dir(copy.join(&shared).join(&own)).unwrap().count(),
        0
    );
    assert_eq!(
        fs::read_to_string(copy.join("src/value.ts")).unwrap(),
        SOURCE
    );
}

#[test]
fn a_test_that_changes_its_worker_copy_voids_that_verdict() {
    let scratch = tree("parallel-copy-write", "touch made-by-test\n");
    let top = &scratch.path;
    let packs = packs();
    let mut mutants = mutants(top);
    let original = mutants.clone();
    let before = files(top);
    let deadline = Instant::now() + Duration::from_secs(120);
    assert_eq!(
        workers(top, &packs, &paths(), &mut mutants, deadline, None),
        0
    );
    assert_eq!(mutants, original);
    assert_eq!(files(top), before);
    assert_no_copies(top);
}

#[test]
fn a_parent_folder_that_others_can_enter_is_refused_not_reused() {
    let scratch = tree("parallel-open-parent", "");
    let top = &scratch.path;
    let parent = parallel::run_parent(&top.join("state"));
    fs::create_dir_all(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    let packs = packs();
    let mut mutants = mutants(top);
    let original = mutants.clone();
    let deadline = Instant::now() + Duration::from_secs(120);
    let decided = workers(top, &packs, &paths(), &mut mutants, deadline, None);
    fs::remove_dir_all(&parent).unwrap();
    assert_eq!(decided, 0);
    assert_eq!(mutants, original);
}

#[test]
fn a_listed_path_that_leaves_the_copy_is_not_copied() {
    let scratch = tree("parallel-plain-paths", "");
    let top = &scratch.path;
    let copy = top.join("nested/copy");
    let mut paths = paths();
    paths.extend(["../outside".into(), "/abs".into(), "src/./value.ts".into()]);
    parallel::copy(top, &copy, &paths, &[]).unwrap();
    assert!(!top.join("nested/outside").exists());
    assert_eq!(
        fs::read_to_string(copy.join("src/value.ts")).unwrap(),
        SOURCE
    );
}

#[test]
fn a_kill_under_load_counts_only_when_it_fails_again_alone() {
    let expected = sequential_verdicts("parallel-load-seq");
    // Two runs at the same time fail: the second cannot take the lock folder. Only a
    // run alone shows the mutant's own verdict.
    let contended = "mkdir {lock} 2>/dev/null || exit 1\nn=$(od -An -N1 -tu1 /dev/urandom)\nsleep 0.0$((n % 9 + 1))\nrmdir {lock}\n";
    for round in 0..3 {
        let scratch = tree(&format!("parallel-load-{round}"), contended);
        let top = &scratch.path;
        let packs = packs();
        let mut mutants = mutants(top);
        let before = files(top);
        let deadline = Instant::now() + Duration::from_secs(120);
        workers(top, &packs, &paths(), &mut mutants, deadline, None);
        assert_eq!(files(top), before);
        assert_no_copies(top);
        sequential(top, &packs, &mut mutants, deadline);
        assert_eq!(verdicts(&mutants), expected, "round {round}");
    }
}

#[test]
fn a_tracked_link_that_leaves_the_tree_keeps_every_mutant_on_the_sequential_path() {
    let scratch = tree("parallel-link-out", "");
    let top = &scratch.path;
    std::os::unix::fs::symlink("../../outside", top.join("src/out")).unwrap();
    let packs = packs();
    let mut mutants = mutants(top);
    let original = mutants.clone();
    let mut paths = paths();
    paths.push("src/out".into());
    let deadline = Instant::now() + Duration::from_secs(120);
    assert_eq!(
        workers(top, &packs, &paths, &mut mutants, deadline, None),
        0
    );
    assert_eq!(mutants, original);
    assert_no_copies(top);
    let copy = top.join("copy");
    assert!(parallel::copy(top, &copy, &paths, &[]).is_err());
    assert!(fs::symlink_metadata(copy.join("src/out")).is_err());
}

#[test]
fn a_tracked_link_inside_the_tree_is_copied_as_a_link() {
    let scratch = tree("parallel-link-in", "");
    let top = &scratch.path;
    std::os::unix::fs::symlink("value.ts", top.join("src/alias.ts")).unwrap();
    std::os::unix::fs::symlink("../src/./value.ts", top.join("src/again.ts")).unwrap();
    let mut paths = paths();
    paths.extend(["src/alias.ts".into(), "src/again.ts".into()]);
    let copy = top.join("copy");
    parallel::copy(top, &copy, &paths, &[]).unwrap();
    assert_eq!(
        fs::read_to_string(copy.join("src/alias.ts")).unwrap(),
        SOURCE
    );
    assert_eq!(
        fs::read_to_string(copy.join("src/again.ts")).unwrap(),
        SOURCE
    );
    for (path, target) in [("src/x", "/etc"), ("x", ".."), ("src/x", "../../y")] {
        std::fs::remove_dir_all(&copy).unwrap();
        let link = top.join(path);
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(target, &link).unwrap();
        assert!(
            parallel::copy(top, &copy, &[path.to_owned()], &[]).is_err(),
            "{path} -> {target}"
        );
        fs::remove_file(&link).unwrap();
    }
}
