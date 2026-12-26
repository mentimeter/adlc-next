//! The stages and the verdict rules of the switched build, with scripts in place of a
//! build tool (contract, "Mutation: switched build").
use super::{incremental::Rechecks, switched::*, *};
use adlc_mutator::{Reach, Site, SwitchAbsence, SwitchVars};
use std::os::unix::fs::PermissionsExt;

const RELATED: &str = "./runner test --kept";
const SELECTED: &str = "./runner test --all";
const KEY: &str = "this-key";

/// A repository with a scripted runner and syntax check, a state folder beside it and a
/// folder of control files that change what the scripts do.
struct World {
    _scratch: adlc_conformance::fixture::Scratch,
    top: PathBuf,
    state: PathBuf,
    control: PathBuf,
    pack: Pack,
    mutants: Vec<Mutant>,
    /// The most time that the stages of one key may use. `None` sets no limit.
    cap: std::cell::Cell<Option<Duration>>,
}

fn script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The runner reads the switch folder and the switch name from the first line of the
/// switched source. On the builder's tree that line is absent, and every test passes.
///
/// | Test | Unit | Reaches | Fails with the active mutant |
/// |---|---|---|---|
/// | `alpha` | `one` | 1, 3, 6 | 1, and 3 unless it runs alone |
/// | `beta` | `one` | 4 | 4 |
/// | `gamma` | `two` | 4, 6, 7, 8 | 6 |
///
/// Mutant 7 prints the failed line of a test that the baseline does not name. Mutant 8 hangs.
///
/// With the control file `by-test`, each record line names its test, as the Rust switch does.
/// Words after `--exact` run only the tests with those exact names. Other words after `--`
/// run each test whose name holds one of them, as a test runner's filter does.
/// `prefix` adds `alpha_two` to `one`: it reaches nothing, and fails with mutant 5, which
/// `alpha` reaches. `child` makes `one` start a program that reaches 4 under the thread name
/// `main`, and `thread` makes `gamma` reach 6 from a thread without a name. `should-panic`
/// makes `beta` a test that must panic, which reaches 11 too. `quiet-alpha` makes `alpha`
/// print no result line when it runs by an exact name with a switch on.
///
/// While workers run, the active file holds `workers` and the runner reads its worker's
/// value from the variable. `stray` makes it ignore that variable, as a program with a
/// cleared environment and no parent with the variable would. `survivor` makes `alpha`
/// reach 2, which never fails. `load-fails` makes `alpha` fail in a worker's run among the
/// others whenever a switch is on. `write-copy` makes such a run write a file into the copy.
/// The file `raw` logs `<file>|<active>|<threads>|<words>`.
///
/// With the switch off, `alpha-fails-off` makes `alpha` fail in every run, `alpha-flaky` makes
/// it fail in the next run only, and `whole-alpha-fails` makes it fail in the whole command.
const RUNNER: &str = r#"control="CONTROL"
dir=$(sed -n '1s/^\/\/ dir=\([^ ]*\) name=.*/\1/p' source.rs)
name=$(sed -n '1s/^\/\/ dir=[^ ]* name=\(.*\)$/\1/p' source.rs)
active=""; unit=""
if [ -n "$dir" ]; then active=$(cat "$dir/active"); eval "unit=\${$name-none}"; fi
raw="$active"
if [ "$raw" = workers ]; then
  eval "found=\${${name}_ON+x}"
  if [ -f "$control/stray" ] || [ -z "$found" ]; then active=""; printf 'x\n' >> "$dir/stray"
  else eval "active=\${${name}_ON}"; fi
fi
if [ -n "$dir" ]; then printf '%s|%s|%s|%s\n' "$raw" "$active" "${TEST_THREADS-}" "$*" >> "$control/raw"; fi
if [ "$raw" = workers ] && [ -f "$control/write-copy" ]; then : > written-by-a-test; fi
named=$(env | grep -c '^ADLC_SWITCH_')
printf '%s|%s|%s|%s\n' "$active" "$unit" "$named" "$*" >> "$control/calls"
# The unit that the unit file names during this call. Two calls at once leave `overlap`.
seen=""; if [ -n "$dir" ] && [ -f "$dir/unit" ]; then seen=$(cat "$dir/unit"); fi
printf '%s|%s|%s\n' "$active" "$seen" "$*" >> "$control/unit-files"
if mkdir "$control/lock" 2>/dev/null; then trap 'rmdir "$control/lock"' EXIT; else : > "$control/overlap"; fi
if [ -f "$control/slow-units" ] && [ -n "$dir" ]; then sleep 0.2; fi
# A process with a cleared environment: the switch reads its unit from the unit file.
cleared() {
  token=$(cat "$dir/unit" 2>/dev/null)
  case "$token" in ''|*[!0-9]*) token=none ;; esac
  printf '%s\t\t%s\n' "$1" "$2" >> "$dir/reach/$token"
}
case " $* " in
  *" list "*)
    if [ -f "$control/slow-build" ]; then touch "$control/slow-build-started"; while [ ! -f "$control/slow-build-release" ]; do sleep 0.02; done; fi
    if [ -f "$control/broken" ]; then exit 1; fi
    printf '%s\n' 'not json' \
      '{"executable":"/bin/one","target":{"kind":["test"],"name":"one"},"profile":{"test":true}}' \
      '{"executable":"/bin/two","target":{"kind":["test"],"name":"two"},"profile":{"test":true}}' \
      '{"executable":"/bin/tool","target":{"kind":["bin"],"name":"tool"},"profile":{"test":false}}'
    exit 0 ;;
esac
one=1; two=1; whole=1; rest=0
case " $* " in *" --unit "*) one=0; two=0; whole=0 ;; esac
case " $* " in *" --rest "*) one=0; two=0; whole=0; rest=1 ;; esac
case " $* " in *" --unit one "*) one=1 ;; esac
case " $* " in *" --unit two "*) two=1 ;; esac
exact=""; filter=""
# Join the words first: bash, the macOS `sh`, strips `${*##...}` from each word on its own.
words="$*"
case " $words " in
  *" --exact "*) exact="${words##*--exact }" ;;
  *" -- "*) filter="${words##*-- }" ;;
esac
failed=0
t() {
  tname=$1; on=$2; bad=$3; shift 3
  if [ "$on" != 1 ]; then return 0; fi
  if [ -n "$exact" ]; then
    case " $exact " in *" $tname "*) ;; *) return 0 ;; esac
  fi
  if [ -n "$filter" ]; then
    hit=0
    for word in $filter; do case "$tname" in *"$word"*) hit=1 ;; esac; done
    if [ "$hit" = 0 ]; then return 0; fi
  fi
  if [ "$active" = 0 ]; then
    for n in "$@"; do
      if [ -f "$control/by-test" ]; then printf '%s\t%s\t/bin/%s\n' "$n" "$tname" "$tname"
      else printf '%s /bin/%s\n' "$n" "$tname"; fi >> "$dir/reach/$unit"
    done
  fi
  label=$tname
  if [ "$tname" = beta ] && [ -f "$control/should-panic" ]; then label="beta - should panic"; fi
  if [ "$tname" = alpha ] && [ -n "$exact" ] && [ -n "$active" ] && [ "$active" != 0 ] && [ -f "$control/quiet-alpha" ]; then return 0; fi
  if [ "$bad" = 1 ]; then printf 'test %s ... FAILED\n' "$label"; failed=1
  else printf 'test %s ... ok\n' "$label"; fi
}
alpha=0; beta=0; gamma=0
if [ "$active" = 1 ]; then alpha=1; fi
if [ "$active" = 0 ] && [ -f "$control/alpha-fails-off" ]; then alpha=1; fi
if [ "$active" = 0 ] && [ -f "$control/alpha-flaky" ]; then alpha=1; rm -f "$control/alpha-flaky"; fi
if [ "$active" = 0 ] && [ "$whole" = 1 ] && [ -f "$control/whole-alpha-fails" ]; then alpha=1; fi
if [ "$raw" = workers ] && [ -n "$active" ] && [ "$active" != 0 ] && [ -f "$control/load-fails" ]; then alpha=1; fi
if [ "$active" = 3 ] && [ -z "$exact" ]; then alpha=1; fi
if [ "$active" = 4 ]; then beta=1; fi
if [ "$active" = 6 ]; then gamma=1; fi
if [ "$exact" = gamma ] && [ -n "$dir" ] && [ -z "$active" ] && [ -f "$control/gamma-needs-others" ]; then gamma=1; fi
if [ "$active" = 2 ] && [ -f "$control/cleared" ]; then alpha=1; fi
alpha_two=0
if [ "$active" = 5 ]; then alpha_two=1; fi
if [ -f "$control/prefix" ]; then t alpha $one $alpha 1 3 5 6
elif [ -f "$control/survivor" ]; then t alpha $one $alpha 1 2 3 6
else t alpha $one $alpha 1 3 6; fi
if [ -f "$control/prefix" ]; then t alpha_two $one $alpha_two; fi
if [ -f "$control/should-panic" ]; then t beta $one $beta 4 11; else t beta $one $beta 4; fi
t gamma $two $gamma 4 6 7 8
if [ "$active" = 0 ] && [ -n "$dir" ]; then
  # `alpha` starts a program with a cleared environment that reaches mutant 2.
  if [ "$one" = 1 ] && [ -f "$control/cleared" ]; then cleared 2 /bin/child; fi
  # A program that `one` left running reaches mutant 11 while `two` runs alone.
  if [ "$two" = 1 ] && [ "$one" = 0 ] && [ -f "$control/orphan-next" ]; then cleared 11 /bin/orphan; fi
  # A program that `one` left running reaches mutant 5 after the units ran.
  if [ "$rest" = 1 ] && [ -f "$control/late" ]; then cleared 5 /bin/orphan; fi
  if [ "$one" = 1 ] && [ -f "$control/child" ]; then printf '4\tmain\t/bin/child\n' >> "$dir/reach/$unit"; fi
  if [ "$two" = 1 ] && [ -f "$control/thread" ]; then printf '6\t\t/bin/two\n' >> "$dir/reach/$unit"; fi
fi
if [ "$whole" = 1 ] || [ "$rest" = 1 ]; then others=1; else others=0; fi
if [ "$others" = 1 ] && [ -z "$exact" ] && [ -f "$control/doc" ]; then
  if [ "$active" = 0 ]; then printf '10 /tmp/doc-program\n' >> "$dir/reach/$unit"; fi
  if [ "$active" = 10 ]; then printf 'test doc ... FAILED\n'; failed=1; else printf 'test doc ... ok\n'; fi
fi
if [ "$active" = 7 ]; then printf 'test delta ... FAILED\n'; failed=1; fi
if [ "$active" = 8 ]; then touch "$control/hang-started"; while [ ! -f "$control/hang-release" ]; do sleep 0.02; done; fi
if [ "$active" = 0 ]; then
  if [ "$one" = 1 ] && [ -f "$control/orphan" ]; then printf '9 /bin/child\n' >> "$dir/reach/none"; fi
  if [ "$two" = 1 ] && [ "$one" = 0 ] && [ -f "$control/broken-line" ]; then printf 'no number\n' >> "$dir/reach/$unit"; fi
  if [ "$whole" = 1 ] && [ -f "$control/whole-fails" ]; then exit 1; fi
  if [ "$rest" = 1 ] && [ -f "$control/rest-fails" ]; then exit 1; fi
  if [ "$two" = 1 ] && [ "$one" = 0 ] && [ -f "$control/unit-two-fails" ]; then exit 1; fi
  if [ "$one" = 1 ] && [ "$two" = 0 ] && [ -f "$control/unit-one-fails" ]; then exit 1; fi
fi
if [ "$failed" = 1 ]; then exit 101; fi
exit 0"#;

/// The syntax check prints the saved errors and fails. Without them it passes. It repairs
/// the build unless `errors-forever` is set.
const CHECK: &str = r#"control="CONTROL"
printf 'check|%s\n' "$*" >> "$control/calls"
if [ -f "$control/errors" ]; then
  cat "$control/errors"
  if [ ! -f "$control/errors-forever" ]; then rm -f "$control/errors" "$control/broken"; fi
  exit 1
fi
exit 0"#;

impl World {
    fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let scratch =
            adlc_conformance::fixture::Scratch::new(&root.join("target/tmp"), name).unwrap();
        let top = scratch.path.join("repo");
        let control = scratch.path.join("control");
        fs::create_dir_all(&top).unwrap();
        fs::create_dir_all(&control).unwrap();
        fs::create_dir_all(top.join(".adlc/changes/run")).unwrap();
        fs::write(top.join(".adlc/changes/run/ticket.json"), "{}").unwrap();
        adlc_conformance::test_env::init_repo(&top);
        let place = |text: &str| text.replace("CONTROL", control.to_str().unwrap());
        script(&top.join("runner"), &place(RUNNER));
        script(&top.join("check"), &place(CHECK));
        let source =
            "fn main() {\n    let _ = 1;\n    let _ = 2;\n    let _ = 3;\n    let _ = 4;\n}\n";
        fs::write(top.join("source.rs"), source).unwrap();
        let mutants = builtin("rust")
            .unwrap()
            .generate(vec![Input {
                file: "source.rs".into(),
                bytes: source.into(),
                lines: None,
            }])
            .unwrap()
            .mutants;
        assert_eq!(mutants.len(), 11);
        let packs = manifest::builtin().unwrap();
        let mut pack = packs.iter().find(|p| p.id == "rust").unwrap().clone();
        pack.syntax_check = Some("./check".into());
        Self {
            state: scratch.path.join("state"),
            _scratch: scratch,
            top,
            control,
            pack,
            mutants,
            cap: std::cell::Cell::new(None),
        }
    }

    fn set(&self, name: &str) {
        fs::write(self.control.join(name), "").unwrap();
    }

    fn clear(&self, name: &str) {
        let _ = fs::remove_file(self.control.join(name));
    }

    /// The calls of the scripts so far, as `<active>|<unit>|<named variables>|<words>`. On
    /// the copy, a call without the variable of the switch has the unit `none`. On the
    /// builder's tree, the first two parts are empty.
    fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.control.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn prepare(&self, key: &str, record: &mut Value, budget: Duration) -> Stages {
        self.prepare_with(key, record, budget, SELECTED, &prepared())
    }

    fn prepare_with(
        &self,
        key: &str,
        record: &mut Value,
        budget: Duration,
        selected: &str,
        prepared: &related::Prepared,
    ) -> Stages {
        self.prepare_as(key, record, budget, selected, prepared, false)
    }

    /// A call that only uses a saved ready build of [`KEY`].
    fn reuse(&self, record: &mut Value, selected: &str) -> Stages {
        self.prepare_as(
            KEY,
            record,
            Duration::from_secs(60),
            selected,
            &prepared(),
            true,
        )
    }

    fn prepare_as(
        &self,
        key: &str,
        record: &mut Value,
        budget: Duration,
        selected: &str,
        prepared: &related::Prepared,
        reuse_only: bool,
    ) -> Stages {
        let (dir, lease) = copy_dir(&self.top, &self.state);
        let kept = lease.is_some();
        let kept_fresh = lease.as_ref().is_some_and(|lease| lease.fresh);
        prepare(
            &Prepare {
                top: &self.top,
                state: &self.state,
                dir: &dir,
                kept,
                kept_fresh,
                key,
                deadline: adlc_base::clock::now() + budget,
                selected,
                packs: std::slice::from_ref(&self.pack),
                reuse_only,
                cap: self.cap.get(),
            },
            prepared,
            &self.mutants,
            record,
            &mut render,
        )
        .unwrap()
    }

    /// The switched folder of this call, without a kept folder lease.
    fn switched_dir(&self) -> PathBuf {
        copy_dir(&self.top, &self.state).0
    }

    /// A ready build of [`KEY`].
    fn ready(&self) -> Value {
        let mut record = Value::Null;
        assert_eq!(
            self.prepare(KEY, &mut record, Duration::from_secs(60)),
            Stages::Done
        );
        assert_eq!(record["status"], "ready", "{record}");
        record
    }

    /// Runs the mutants with the given numbers. The others are not pending.
    fn run(
        &self,
        record: &Value,
        numbers: &[usize],
        limit: Duration,
        budget: Duration,
    ) -> Vec<Value> {
        self.run_prepared(record, numbers, limit, budget, &prepared())
    }

    fn run_prepared(
        &self,
        record: &Value,
        numbers: &[usize],
        limit: Duration,
        budget: Duration,
        prepared: &related::Prepared,
    ) -> Vec<Value> {
        let mut mutants = self.mutants.clone();
        for (index, mutant) in mutants.iter_mut().enumerate() {
            if !numbers.contains(&(index + 1)) {
                mutant.outcome = "invalid".into();
            }
        }
        let deadline = adlc_base::clock::now() + budget;
        let dir = self.switched_dir();
        let mut runner = CommandRunner {
            switched: Build::new(&dir, prepared, SELECTED, &mutants, KEY, record),
            top: &self.top,
            command: SELECTED,
            related: prepared.related.clone(),
            packs: std::slice::from_ref(&self.pack),
            log: None,
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: Rechecks {
                limit,
                deadline: Some(deadline),
                ..Default::default()
            },
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::new(),
        };
        adlc_mutator::run(
            &self.top,
            &self.state.join("loop"),
            &mut mutants,
            deadline,
            limit,
            &mut runner,
        )
        .unwrap();
        let switch_files = prepared.switch.keys().cloned().collect::<BTreeSet<_>>();
        super::assign_classic_reasons(
            &mut mutants,
            &switch_files,
            &prepared.no_switch_files,
            record,
        );
        numbers
            .iter()
            .map(|number| serde_json::to_value(&mutants[number - 1]).unwrap())
            .collect()
    }
}

impl World {
    /// Runs the mutants with the given numbers in `workers` workers of the switched build,
    /// then the sequential loop. Returns the mutants and how many the workers decided.
    fn run_workers(
        &self,
        record: &Value,
        numbers: &[usize],
        workers: usize,
        budget: Duration,
    ) -> (Vec<Value>, usize) {
        let limit = Duration::from_secs(30);
        let mut mutants = self.mutants.clone();
        for (index, mutant) in mutants.iter_mut().enumerate() {
            if !numbers.contains(&(index + 1)) {
                mutant.outcome = "invalid".into();
            }
        }
        let prepared = prepared();
        let deadline = adlc_base::clock::now() + budget;
        let dir = self.switched_dir();
        let build = Build::new(&dir, &prepared, SELECTED, &mutants, KEY, record).unwrap();
        let packs = std::slice::from_ref(&self.pack);
        let logs = self.state.join("logs");
        let decided = switched_workers::run(
            &switched_workers::Batch {
                top: &self.top,
                state: &self.state.join("loop"),
                logs: &logs,
                command: SELECTED,
                related: &prepared.related,
                packs,
                deadline,
                timeout: limit,
                workers,
                cores: 4,
            },
            &build,
            &mut mutants,
        )
        .unwrap();
        // The workers leave the switch off for the sequential loop.
        assert_eq!(
            fs::read_to_string(build.layout.switch.join("active")).unwrap(),
            ""
        );
        let mut runner = CommandRunner {
            switched: Some(build),
            top: &self.top,
            command: SELECTED,
            related: prepared.related.clone(),
            packs,
            log: None,
            setup_error: None,
            killing_file: None,
            syntax_check: None,
            rechecks: Rechecks {
                limit,
                deadline: Some(deadline),
                ..Default::default()
            },
            decided_by: None,
            killing_test: None,
            stopped_at: None,
            classic: Classic::default(),
            passed_tests: BTreeMap::new(),
        };
        adlc_mutator::run(
            &self.top,
            &self.state.join("loop"),
            &mut mutants,
            deadline,
            limit,
            &mut runner,
        )
        .unwrap();
        let switch_files = prepared.switch.keys().cloned().collect::<BTreeSet<_>>();
        super::assign_classic_reasons(
            &mut mutants,
            &switch_files,
            &prepared.no_switch_files,
            record,
        );
        let mutants = numbers
            .iter()
            .map(|number| serde_json::to_value(&mutants[number - 1]).unwrap())
            .collect();
        (mutants, decided)
    }

    /// The runs on the copy so far, as `(<active file>, <active>, <threads>, <words>)`.
    fn raw(&self) -> Vec<(String, String, String, String)> {
        fs::read_to_string(self.control.join("raw"))
            .unwrap_or_default()
            .lines()
            .map(|line| {
                let mut parts = line.splitn(4, '|').map(str::to_owned);
                let mut part = || parts.next().unwrap();
                (part(), part(), part(), part())
            })
            .collect()
    }
}

/// The verdict of each mutant, without its time.
fn verdicts(mutants: &[Value]) -> Vec<Value> {
    mutants
        .iter()
        .map(|m| {
            json!({"id": m["id"], "outcome": m["outcome"], "path": m["path"], "reach": m["reach"],
                "stoppedAt": m["stoppedAt"], "command": m["command"]})
        })
        .collect()
}

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

fn form() -> manifest::Switch {
    manifest::Switch {
        env: vec![("SWITCHED_DIR".into(), "{dir}".into())],
        list: words("list"),
        units: [("test".to_owned(), words("--unit {name}"))].into(),
        rest: words("--rest"),
        check_args: words("--short"),
        check_error: ": error".into(),
        check_command: None,
        files: None,
        workers: Some(manifest::SwitchWorkers {
            threads: Some("TEST_THREADS".into()),
        }),
    }
}

fn prepared() -> related::Prepared {
    related::Prepared {
        kept: BTreeMap::new(),
        no_switch: None,
        no_switch_files: BTreeSet::new(),
        coverage: BTreeMap::new(),
        switch: [("source.rs".to_owned(), form())].into(),
        related: [("source.rs".to_owned(), RELATED.to_owned())].into(),
        plans: [(
            "source.rs".to_owned(),
            related::Planned {
                command: RELATED.into(),
                require_test: false,
                same_build: vec![],
                recheck: None,
                dependents: None,
                keep: words("--kept"),
                coverage: None,
                switch: Some(form()),
                prefix: vec![],
                build: None,
                file_word: None,
            },
        )]
        .into(),
    }
}

/// A switched text that the scripts can read: the folder and the name on line 1, then one
/// line for each switch.
fn render(
    _: &str,
    _: &[u8],
    mutants: &[(usize, &Mutant)],
    vars: &SwitchVars,
) -> Result<adlc_mutator::Switched, PackError> {
    let mut text = format!("// dir={} name={}\n", vars.dir, vars.name);
    let mut sites = Vec::new();
    for (index, (number, mutant)) in mutants.iter().enumerate() {
        text.push_str(&format!("// switch {number}\n"));
        sites.push(Site {
            id: mutant.id.clone(),
            number: *number,
            lines: (index + 2, index + 2),
            columns: (1, format!("// switch {number}").len() + 1),
        });
    }
    Ok(adlc_mutator::Switched {
        bytes: text.into_bytes(),
        sites,
        left_out: Vec::new(),
        left_out_reasons: BTreeMap::new(),
    })
}

fn name_of(record: &Value) -> String {
    record["name"].as_str().unwrap().to_owned()
}

#[test]
fn the_stages_copy_build_measure_and_save_each_part() {
    let world = World::new("switched-stages");
    let record = world.ready();
    let name = name_of(&record);
    // The name is the prefix and 16 random hexadecimal digits.
    let digits = name.strip_prefix(NAME_PREFIX).unwrap();
    assert!(
        digits.len() == 16 && digits.bytes().all(|b| b.is_ascii_hexdigit()),
        "{name}"
    );
    // The copy holds the Git-visible files without the run data, and the switched source.
    let copy = world.state.join("switched/src");
    assert!(copy.join("runner").is_file() && copy.join("check").is_file());
    assert!(!copy.join(".adlc").exists());
    let switched = fs::read_to_string(copy.join("source.rs")).unwrap();
    assert!(switched.starts_with(&format!(
        "// dir={} name={name}\n// switch 1\n",
        world.state.join("switched").join(&name).display()
    )));
    // The builder's tree keeps its source.
    assert!(
        fs::read_to_string(world.top.join("source.rs"))
            .unwrap()
            .starts_with("fn main()")
    );
    assert_eq!(record["numbers"].as_object().unwrap().len(), 11);
    assert_eq!(record["numbers"][&world.mutants[0].id], 1);
    let saved = &record["commands"][RELATED];
    assert_eq!(
        saved["units"],
        json!([["--unit", "one"], ["--unit", "two"]])
    );
    assert_eq!(saved["baseline"]["passed"], true);
    assert_eq!(saved["baseline"]["wholeCommand"], false);
    assert_eq!(
        saved["baseline"]["passedTests"],
        json!(["alpha", "beta", "gamma"])
    );
    assert_eq!(saved["baseline"]["reached"], json!([1, 3, 4, 6, 7, 8]));
    let units = saved["reach"]["units"].as_array().unwrap();
    assert_eq!(units[0]["reached"], json!([1, 3, 4, 6]));
    assert_eq!(units[1]["reached"], json!([4, 6, 7, 8]));
    assert!(units.iter().all(|unit| unit["passed"] == true));
    assert_eq!(saved["reach"]["unattributed"], json!([]));
    assert_eq!(saved["reach"]["outside"], json!([]));
    assert_eq!(saved["reach"]["complete"], true);
    // The build has no record. Each unit records as its own number, and the tests that are
    // no unit record as `0`. Each record run has the switch off. The whole command does not
    // run, because every part of it passed alone.
    assert_eq!(
        world.calls(),
        [
            "|none|0|test list --kept",
            "0|1|1|test --unit one --kept",
            "0|2|1|test --unit two --kept",
            "0|0|1|test --rest --kept",
        ]
    );
    // The switch is off between the runs, and the stages are saved in the state folder.
    assert_eq!(
        fs::read_to_string(world.state.join("switched").join(&name).join("active")).unwrap(),
        ""
    );
    assert_eq!(load_record(&world.state, KEY), record);
    assert_eq!(load_record(&world.state, "other-key"), Value::Null);
    // The record holds the time of each stage, which together are the time of the stages.
    let stage_ms = record["stageMs"].as_object().unwrap();
    assert_eq!(
        stage_ms.keys().collect::<Vec<_>>(),
        ["baseline", "build", "copy", "reach", "testMap"]
    );
    assert!(
        stage_ms.values().filter_map(Value::as_u64).sum::<u64>() <= record["ms"].as_u64().unwrap(),
        "{record}"
    );
    // Each mutant runs only the units that reach it.
    let plans = plans(&prepared(), SELECTED, &world.mutants, KEY, &record);
    let plan = |number: usize| &plans[&world.mutants[number - 1].id];
    assert_eq!(
        plan(1).reach.command.as_deref(),
        Some("./runner test --unit one --kept")
    );
    assert_eq!(
        plan(4).reach.command.as_deref(),
        Some("./runner test --unit one --unit two --kept")
    );
    assert_eq!(
        plan(7).reach.command.as_deref(),
        Some("./runner test --unit two --kept")
    );
    assert_eq!(
        (plan(2).reach.command.as_deref(), plan(2).reach.units),
        (None, 0)
    );
    assert!(
        plans
            .values()
            .all(|plan| plan.reach.complete && plan.full == RELATED)
    );
    assert!(
        super::switched::plans(&prepared(), SELECTED, &world.mutants, "other-key", &record)
            .is_empty()
    );
    // A ready build of the same key runs nothing more.
    let mut again = record.clone();
    assert_eq!(
        world.prepare(KEY, &mut again, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(world.calls().len(), 4);
    assert_eq!(again, record);
}

#[test]
fn a_call_cut_in_the_build_goes_on_from_the_saved_stage() {
    let world = World::new("switched-cut");
    world.set("slow-build");
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let _advance = crate::test_advance::AdvanceAfter::new(
        &clock,
        world.control.join("slow-build-started"),
        Duration::from_secs(2),
    );
    let mut record = Value::Null;
    // The budget leaves room for the copy under load, and still cuts the build.
    let stages = world.prepare(KEY, &mut record, Duration::from_secs(2));
    assert_eq!(
        stages,
        Stages::Cut {
            stage: "the compile of the switched copy".into(),
            advanced: true
        }
    );
    drop(_advance);
    // The copy and the name are saved. The build is not.
    assert_eq!(record["status"], "building");
    assert_eq!(record["copied"], true);
    assert_eq!(record["commands"][RELATED]["cuts"], 1);
    assert!(record["commands"][RELATED]["units"].is_null());
    let name = name_of(&record);
    let source = world.state.join("switched/src/source.rs");
    let written = fs::metadata(&source).unwrap().modified().unwrap();
    assert_eq!(world.calls(), ["|none|0|test list --kept"]);
    // The next call reads the saved stages, keeps the name and the copy, and builds again.
    world.clear("slow-build");
    let mut resumed = load_record(&world.state, KEY);
    assert_eq!(resumed, record);
    assert_eq!(
        world.prepare(KEY, &mut resumed, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(resumed["status"], "ready");
    assert_eq!(name_of(&resumed), name);
    assert_eq!(fs::metadata(&source).unwrap().modified().unwrap(), written);
    assert_eq!(
        world.calls(),
        [
            "|none|0|test list --kept",
            "|none|0|test list --kept",
            "0|1|1|test --unit one --kept",
            "0|2|1|test --unit two --kept",
            "0|0|1|test --rest --kept",
        ]
    );
    // A call without time in the reach map keeps the units that it finished.
    let world = World::new("switched-cut-reach");
    let mut record = world.ready();
    record["status"] = json!("building");
    record["commands"][RELATED]
        .as_object_mut()
        .unwrap()
        .remove("baseline");
    let reach = &mut record["commands"][RELATED]["reach"];
    reach.as_object_mut().unwrap().remove("measured");
    reach["units"].as_array_mut().unwrap().pop();
    let before = world.calls().len();
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(world.calls()[before..], ["0|2|1|test --unit two --kept"]);
    assert_eq!(record["commands"][RELATED]["reach"]["complete"], true);
}

#[test]
fn a_build_that_is_cut_too_often_runs_the_classic_way() {
    let world = World::new("switched-cut-often");
    world.set("slow-build");
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let mut record = Value::Null;
    for call in 1..=MAX_CUTS {
        // The first call also makes and checks the copy. On a loaded runner that can use up a
        // short budget before the build starts, and a cut before the build does not count.
        // The build waits for a release, and the manual clock moves past the budget.
        let budget = Duration::from_millis(if call == 1 { 2000 } else { 300 });
        let marker = world.control.join("slow-build-started");
        let _ = fs::remove_file(&marker);
        let _advance = crate::test_advance::AdvanceAfter::new(&clock, marker, budget);
        let stages = world.prepare(KEY, &mut record, budget);
        drop(_advance);
        assert!(
            matches!(stages, Stages::Cut { .. }),
            "call {call}: {record}"
        );
        assert_eq!(
            record["commands"][RELATED]["cuts"], call,
            "call {call}: {record}"
        );
    }
    let marker = world.control.join("slow-build-started");
    let _ = fs::remove_file(&marker);
    let _advance =
        crate::test_advance::AdvanceAfter::new(&clock, marker, Duration::from_millis(300));
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_millis(300)),
        Stages::Done
    );
    drop(_advance);
    assert_eq!(record["status"], "unavailable");
    assert!(
        record["note"]
            .as_str()
            .unwrap()
            .contains(&format!("did not finish in {} calls", MAX_CUTS + 1)),
        "{record}"
    );
    // No mutant has a plan, so each one runs the classic way and records that path.
    assert!(plans(&prepared(), SELECTED, &world.mutants, KEY, &record).is_empty());
    let ran = world.run(
        &record,
        &[1],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert_eq!(
        (&ran[0]["outcome"], &ran[0]["path"]),
        (&json!("survived"), &json!("classic"))
    );
    assert_eq!(ran[0]["classicReason"], "build-not-used", "{}", ran[0]);
    assert!(ran[0].get("reach").is_none());
    // A later call does not build again.
    let calls = world.calls().len();
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(world.calls().len(), calls);
    // The stages of one key use at most the cap over all calls, here 1 second. The build
    // takes 4 seconds, so it stops at the cap, also with time left in the call. The record
    // says why, and the stages do not run again.
    let world = World::new("switched-capped");
    world.set("slow-build");
    world.cap.set(Some(Duration::from_secs(1)));
    let mut record = Value::Null;
    let marker = world.control.join("slow-build-started");
    let _ = fs::remove_file(&marker);
    let _advance = crate::test_advance::AdvanceAfter::new(&clock, marker, Duration::from_secs(1));
    let began = adlc_base::clock::now();
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    drop(_advance);
    assert!(
        adlc_base::clock::since(began) < Duration::from_secs(4),
        "{record}"
    );
    assert_eq!(record["status"], "unavailable", "{record}");
    assert_eq!(record["tried"], true, "{record}");
    assert!(
        record["note"]
            .as_str()
            .unwrap()
            .contains("may use at most 1 s, one step budget"),
        "{record}"
    );
    assert!(record["ms"].as_u64().unwrap() >= 1000, "{record}");
    // The copy and the build together used the cap.
    let stages = ["copy", "build"].map(|stage| record["stageMs"][stage].as_u64().unwrap());
    assert!(
        stages[1] > 0 && stages.iter().sum::<u64>() >= 900,
        "{record}"
    );
    let calls = world.calls().len();
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(world.calls().len(), calls);
    // A file with no switch form for the selected command has no path and says why.
    let mut plain = prepared();
    plain.switch.clear();
    plain.kept.clear();
    let ran = world.run_prepared(
        &record,
        &[1],
        Duration::from_secs(60),
        Duration::from_secs(60),
        &plain,
    );
    assert!(ran[0].get("path").is_none(), "{}", ran[0]);
    assert_eq!(ran[0]["classicReason"], "no-switch-form", "{}", ran[0]);
}

#[test]
fn mutants_on_the_lines_of_a_build_error_lose_their_switch() {
    let world = World::new("switched-drop");
    world.set("broken");
    // The third switch is on line 4 of the switched file. A warning names no error.
    fs::write(
        world.control.join("errors"),
        "source.rs:4:1: error[E1]: bad switch\nsource.rs:5:1: warning: unused\nerror: could not build\n",
    )
    .unwrap();
    let record = world.ready();
    let dropped = &world.mutants[2].id;
    assert_eq!(
        record["dropped"],
        json!({dropped: "does not compile behind a switch (switched copy source.rs:4)"})
    );
    assert_eq!(record["checks"], 2);
    assert!(record["numbers"].get(dropped).is_none());
    assert_eq!(record["numbers"].as_object().unwrap().len(), 10);
    let switched = fs::read_to_string(world.state.join("switched/src/source.rs")).unwrap();
    assert!(!switched.contains("// switch 3\n") && switched.contains("// switch 4\n"));
    // The build fails, the check names the line, the second check passes, the build passes.
    assert_eq!(
        world.calls()[..4],
        [
            "|none|0|test list --kept",
            "check|--short",
            "check|--short",
            "|none|0|test list --kept",
        ]
    );
    // The dropped mutant has no plan. It runs the classic way, and the full command decides.
    let plans = plans(&prepared(), SELECTED, &world.mutants, KEY, &record);
    assert!(!plans.contains_key(dropped) && plans.len() == 10);
    let ran = world.run(
        &record,
        &[3],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert_eq!(ran[0]["path"], "classic");
    assert_eq!(ran[0]["classicReason"], "dropped-by-syntax-check");
    assert_eq!(ran[0]["command"], RELATED);
    assert_eq!(ran[0]["tests"], "related");
}

#[test]
fn a_copy_that_still_does_not_build_runs_the_classic_way() {
    // Each check names the first switch that is left. The checks have a bound.
    let world = World::new("switched-drop-bound");
    world.set("broken");
    world.set("errors-forever");
    fs::write(world.control.join("errors"), "source.rs:2:9: error: bad\n").unwrap();
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "unavailable");
    assert_eq!(record["checks"], MAX_CHECKS);
    assert!(
        record["note"]
            .as_str()
            .unwrap()
            .contains("after 4 syntax checks"),
        "{record}"
    );
    assert_eq!(
        world
            .calls()
            .iter()
            .filter(|call| call.starts_with("check|"))
            .count(),
        4
    );
    assert!(plans(&prepared(), SELECTED, &world.mutants, KEY, &record).is_empty());
    // An error on a line without a switch drops nothing.
    let world = World::new("switched-drop-other");
    world.set("broken");
    fs::write(world.control.join("errors"), "other.rs:2:9: error: bad\n").unwrap();
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "unavailable");
    assert!(
        record["note"].as_str().unwrap().contains(
            "no switch is on a reported line. The check printed:\nother.rs:2:9: error: bad"
        )
    );
    assert!(record["dropped"].is_null());
    // A copy that passes the check and does not build is not used.
    let world = World::new("switched-drop-none");
    world.set("broken");
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "unavailable");
    assert!(
        record["note"]
            .as_str()
            .unwrap()
            .contains("passes the syntax check but does not build")
    );
}

#[test]
fn a_baseline_that_fails_on_the_copy_runs_the_classic_way() {
    // The tests that are no unit fail alone, so the whole command must pass. It passes.
    let world = World::new("switched-baseline-whole");
    world.set("rest-fails");
    let record = world.ready();
    let saved = &record["commands"][RELATED];
    assert_eq!(saved["reach"]["rest"]["passed"], false);
    assert_eq!(saved["baseline"]["wholeCommand"], true);
    assert_eq!(
        saved["baseline"]["passedTests"],
        json!(["alpha", "beta", "gamma"])
    );
    assert_eq!(saved["reach"]["complete"], true);
    assert_eq!(world.calls()[4], "0|0|1|test --kept");
    // Here the whole command fails too.
    let world = World::new("switched-baseline");
    world.set("rest-fails");
    world.set("whole-fails");
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "unavailable");
    assert!(
        record["note"]
            .as_str()
            .unwrap()
            .contains("does not pass on the switched copy with the switch off"),
        "{record}"
    );
    // Every mutant runs the classic way.
    assert_eq!(world.calls().len(), 5);
    let ran = world.run(
        &record,
        &[1, 2],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert!(ran.iter().all(|mutant| mutant["path"] == "classic"
        && mutant["command"] == RELATED
        && mutant["classicReason"] == "build-not-used"));
    // The summary says why the switched build is not used.
    let text = super::switched::summary(&json!({"switched": record, "mutants": ran}));
    assert!(
        text.starts_with(" Switched build: 0 decided by the tests that reach the mutant, 0 by the whole command on the switched build, 2 the classic way, ")
            && text.contains("Switched build not used: `./runner test --kept` does not pass"),
        "{text}"
    );
    assert_eq!(
        super::switched::summary(&json!({"switched": null, "mutants": []})),
        ""
    );
}

#[test]
fn the_reach_map_stops_at_the_first_unit_that_fails_alone() {
    let world = World::new("switched-early-stop");
    world.set("unit-one-fails");
    let record = world.ready();
    let saved = &record["commands"][RELATED];
    assert_eq!(saved["reach"]["stoppedAt"], json!(["--unit", "one"]));
    assert_eq!(saved["reach"]["units"].as_array().unwrap().len(), 1);
    assert_eq!(saved["reach"]["units"][0]["passed"], false);
    assert!(saved["reach"]["units"][0]["reached"].is_null());
    assert!(saved["reach"]["rest"].is_null());
    assert_eq!(saved["reach"]["complete"], false);
    // The whole command passed, so it is the baseline.
    assert_eq!(saved["baseline"]["wholeCommand"], true);
    assert_eq!(
        saved["baseline"]["passedTests"],
        json!(["alpha", "beta", "gamma"])
    );
    // Unit two and the `rest` run did not run. The whole command ran next.
    assert_eq!(
        world.calls(),
        [
            "|none|0|test list --kept",
            "0|1|1|test --unit one --kept",
            "0|0|1|test --kept",
        ]
    );
    // No record is complete, so no mutant can survive without a run.
    let planned = plans(&prepared(), SELECTED, &world.mutants, KEY, &record);
    assert!(!planned.is_empty());
    assert!(
        planned
            .values()
            .all(|plan| !plan.reach.complete && plan.reach.command.is_none())
    );
    // When the whole command fails too, the switched build is not used, and nothing else
    // runs on the copy.
    let world = World::new("switched-early-stop-whole");
    world.set("unit-one-fails");
    world.set("whole-fails");
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "unavailable", "{record}");
    assert!(
        record["note"]
            .as_str()
            .unwrap()
            .contains("does not pass on the switched copy with the switch off"),
        "{record}"
    );
    assert_eq!(
        world.calls(),
        [
            "|none|0|test list --kept",
            "0|1|1|test --unit one --kept",
            "0|0|1|test --kept",
        ]
    );
    assert!(plans(&prepared(), SELECTED, &world.mutants, KEY, &record).is_empty());
    // A later call does not start the stages again.
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(world.calls().len(), 3);
}

#[test]
fn a_unit_whose_tests_fail_once_runs_them_again_and_keeps_its_reach_map() {
    let world = World::new("switched-retry-passes");
    world.set("alpha-flaky");
    let record = world.ready();
    let saved = &record["commands"][RELATED];
    let one = &saved["reach"]["units"][0];
    assert_eq!(one["passed"], true, "{record}");
    assert_eq!(one["retried"], json!(["alpha"]), "{record}");
    assert_eq!(one["passedTests"], json!(["alpha", "beta"]), "{record}");
    assert!(one["failure"].is_null(), "{record}");
    assert!(saved["reach"]["stoppedAt"].is_null(), "{record}");
    // The units are the baseline, so the whole command does not run.
    assert_eq!(saved["baseline"]["wholeCommand"], false, "{record}");
    let calls = world.calls();
    assert_eq!(
        calls[1..3],
        [
            "0|1|1|test --unit one --kept",
            "0|1|1|test --unit one --kept -- --exact alpha",
        ],
        "{calls:?}"
    );
    assert!(
        !calls.iter().any(|call| call == "0|0|1|test --kept"),
        "{calls:?}"
    );
}

#[test]
fn a_unit_whose_tests_fail_again_records_them_and_skips_the_whole_command() {
    let mut world = World::new("switched-retry-fails");
    world.set("alpha-fails-off");
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "unavailable", "{record}");
    let note = record["note"].as_str().unwrap();
    assert!(note.contains("Failed tests: alpha."), "{note}");
    let unit = &record["commands"][RELATED]["reach"]["units"][0];
    assert_eq!(unit["passed"], false, "{record}");
    assert_eq!(unit["failure"]["exit"], 101, "{record}");
    assert_eq!(unit["failure"]["failedTests"], json!(["alpha"]), "{record}");
    assert!(
        unit["failure"]["tail"]
            .as_str()
            .unwrap()
            .ends_with("test alpha ... FAILED\ntest beta ... ok"),
        "{record}"
    );
    assert_eq!(
        unit["failure"]["retry"]["failedTests"],
        json!(["alpha"]),
        "{record}"
    );
    let calls = [
        "|none|0|test list --kept",
        "0|1|1|test --unit one --kept",
        "0|1|1|test --unit one --kept -- --exact alpha",
    ];
    assert_eq!(world.calls(), calls);
    // The saved record is what the state folder holds.
    assert_eq!(load_record(&world.state, KEY), record);
    // A later call with the same key builds nothing again, also when a decided mutant
    // changes the switched text.
    world.mutants[0].outcome = "invalid".into();
    let mut again = load_record(&world.state, KEY);
    assert_eq!(
        world.prepare(KEY, &mut again, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(world.calls(), calls);
    assert_eq!(again, record);
    // A new key builds again.
    let mut fresh = load_record(&world.state, "other-key");
    world.prepare("other-key", &mut fresh, Duration::from_secs(60));
    assert!(world.calls().len() > calls.len());
}

#[test]
fn a_whole_command_baseline_that_fails_names_its_failed_tests() {
    let world = World::new("switched-baseline-failed-tests");
    world.set("unit-one-fails");
    world.set("whole-alpha-fails");
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "unavailable", "{record}");
    let saved = &record["commands"][RELATED];
    // The unit failed without a failed-test line, so it has no test to run again.
    assert_eq!(saved["reach"]["units"][0]["failure"]["exit"], 1, "{record}");
    assert!(saved["reach"]["units"][0]["retried"].is_null(), "{record}");
    assert_eq!(
        saved["baselineFailure"]["failedTests"],
        json!(["alpha"]),
        "{record}"
    );
    let note = record["note"].as_str().unwrap();
    assert!(
        note.contains("does not pass on the switched copy with the switch off")
            && note.ends_with("Failed tests: alpha."),
        "{note}"
    );
}

#[test]
fn the_copy_holds_the_tracked_settings_and_no_run_data() {
    let world = World::new("switched-settings");
    // Tests can read the repository settings, so the copy holds the files of `.adlc/` that
    // Git tracks. The run's own files are not tracked, so they stay out.
    fs::write(world.top.join(".adlc/config.json"), "{}\n").unwrap();
    adlc_conformance::test_env::git_in(&world.top, &["add", ".adlc/config.json"]).unwrap();
    // An untracked file in `.adlc/`, as run data is, beside the tracked settings.
    fs::write(world.top.join(".adlc/local.json"), "{}\n").unwrap();
    world.ready();
    assert!(!world.state.join("switched/src/.adlc/local.json").exists());
    let copy = world.state.join("switched/src");
    assert_eq!(
        fs::read_to_string(copy.join(".adlc/config.json")).unwrap(),
        "{}\n"
    );
    assert!(!copy.join(".adlc/changes").exists());
    // The copy is a Git repository of its own, so tests that find the clone of their folder
    // see it.
    assert!(copy.join(".git/HEAD").is_file());
    assert!(copy.join(".git/objects").is_dir());
    assert!(!copy.join(".git/objects/info/alternates").exists());
    assert!(!copy.join(".git/commondir").exists());
    // A run's state is in the Git folder. The write guard and some test runners treat every
    // path under a Git folder as Git's own, so there the copy and its build are in the system
    // temporary folder, in a folder that only the owner can enter.
    let mut world = World::new("switched-git-state");
    world.state = world.top.join(".git/adlc-next/runs/run/mutation");
    let root = crate::kept_folder::root_for(&world.top);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(work_dir(&world.state));
    let dir = root.join(crate::kept_folder::SWITCHED_DIR);
    let record = world.ready();
    // scratch: allow: compares the path of the step's folder; the test removes it at its end.
    let temp = std::env::temp_dir().canonicalize().unwrap();
    assert!(root.starts_with(&temp), "{}", root.display());
    assert!(
        root.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(crate::kept_folder::PREFIX)),
        "{}",
        root.display()
    );
    assert!(!work_dir(&world.state).exists());
    assert!(
        !dir.components().any(|part| part.as_os_str() == ".git"),
        "{}",
        dir.display()
    );
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!world.state.join("switched").exists());
    // The kept folder names its checkout, for the guard and the cleanup, and the run folder
    // records its switched folder.
    let owner: Value =
        serde_json::from_slice(&fs::read(root.join(super::switched_folder::OWNER_FILE)).unwrap())
            .unwrap();
    assert_eq!(
        owner,
        json!({"top": world.top.canonicalize().unwrap()}),
        "{owner}"
    );
    let run_dir = world.state.parent().unwrap().to_path_buf();
    let recorded: Value =
        serde_json::from_slice(&fs::read(run_dir.join(super::switched_folder::RECORD)).unwrap())
            .unwrap();
    assert_eq!(recorded["path"], json!(dir), "{recorded}");
    assert!(
        fs::read_to_string(dir.join("src/source.rs"))
            .unwrap()
            .starts_with(&format!(
                "// dir={} name=",
                dir.join(name_of(&record)).display()
            ))
    );
    // A second call of the checkout reuses the kept copy and build, in the same folder.
    fs::create_dir_all(dir.join("build")).unwrap();
    fs::write(dir.join("build/kept"), "built").unwrap();
    let runner_time = fs::metadata(dir.join("src/runner"))
        .unwrap()
        .modified()
        .unwrap();
    let mut next = Value::Null;
    assert_eq!(
        world.prepare("next-key", &mut next, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(next["status"], "ready", "{next}");
    assert_eq!(crate::kept_folder::root_for(&world.top), root);
    assert!(dir.join("src/source.rs").is_file());
    assert!(dir.join("build/kept").is_file());
    assert_eq!(
        fs::metadata(dir.join("src/runner"))
            .unwrap()
            .modified()
            .unwrap(),
        runner_time
    );
    assert!(!work_dir(&world.state).exists());
    // A concurrent call of the same checkout while the lock is held gets a cold folder of
    // its own and leaves the kept folder as it is.
    let held = crate::kept_folder::acquire(&world.top).unwrap();
    let (cold, cold_lease) = copy_dir(&world.top, &world.state);
    assert_eq!(cold, work_dir(&world.state));
    assert!(cold_lease.is_none());
    let mut busy = Value::Null;
    assert_eq!(
        world.prepare("busy-key", &mut busy, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(busy["status"], "ready", "{busy}");
    assert!(work_dir(&world.state).join("src").is_dir());
    assert!(!dir.join(name_of(&busy)).exists());
    drop(held);
    adlc_conformance::test_env::wait_until_lock_free(&root.join(crate::kept_folder::LOCK_FILE));
    assert_eq!(
        copy_dir(&world.top, &world.state).0,
        dir,
        "the kept folder is used again"
    );
    let _ = fs::remove_dir_all(work_dir(&world.state));
    // A folder that is not the core's own is made again, empty and private, before the
    // build uses it: one that others can enter, and one without the core's owner file, such
    // as a folder that an agent made first with a planted build.
    let mut other = Value::Null;
    for (case, change) in [
        ("others can enter it", 0o755),
        ("an agent made it first", 0o700),
    ] {
        fs::set_permissions(&root, fs::Permissions::from_mode(change)).unwrap();
        if change == 0o700 {
            fs::remove_file(root.join(super::switched_folder::OWNER_FILE)).unwrap();
        }
        fs::create_dir_all(dir.join("build/planted")).unwrap();
        other = Value::Null;
        assert_eq!(
            world.prepare("other-key", &mut other, Duration::from_secs(60)),
            Stages::Done,
            "{case}"
        );
        assert!(!dir.join("build/planted").exists(), "{case}");
        assert_eq!(
            fs::metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700,
            "{case}"
        );
        assert!(
            root.join(super::switched_folder::OWNER_FILE).is_file(),
            "{case}"
        );
    }
    // A stopped or passed run removes the run-scoped switch folders and keeps the copy and
    // the build.
    fs::write(dir.join(name_of(&other)).join("active"), "1").unwrap();
    fs::create_dir_all(dir.join("build")).unwrap();
    fs::write(dir.join("build/kept"), "built").unwrap();
    super::switched_folder::remove(&run_dir);
    assert!(!dir.join(name_of(&other)).exists());
    assert!(dir.join("src/source.rs").is_file());
    assert!(dir.join("build/kept").is_file());
    assert!(!run_dir.join(super::switched_folder::RECORD).exists());
    // A mutation call removes the kept folder of a checkout that is gone.
    fs::remove_dir_all(&world.top).unwrap();
    crate::kept_folder::sweep();
    assert!(!root.exists(), "{}", root.display());
}

#[test]
fn a_link_at_the_kept_switched_folder_is_replaced_without_touching_its_target() {
    let mut world = World::new("switched-link");
    world.state = world.top.join(".git/adlc-next/runs/run/mutation");
    let root = crate::kept_folder::root_for(&world.top);
    let _ = fs::remove_dir_all(&root);
    drop(crate::kept_folder::acquire(&world.top).unwrap());
    adlc_conformance::test_env::wait_until_lock_free(&root.join(crate::kept_folder::LOCK_FILE));
    let elsewhere = world._scratch.path.join("elsewhere");
    fs::create_dir_all(elsewhere.join("src")).unwrap();
    fs::write(elsewhere.join("src/keep.txt"), "keep").unwrap();
    let dir = root.join(crate::kept_folder::SWITCHED_DIR);
    std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
    let mut record = Value::Null;
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(record["status"], "ready", "{record}");
    assert!(
        elsewhere.join("src/keep.txt").is_file(),
        "the link target is untouched"
    );
    let meta = fs::symlink_metadata(&dir).unwrap();
    assert!(meta.is_dir() && !meta.file_type().is_symlink(), "{meta:?}");
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_report_without_a_test_unit_makes_the_whole_command_decide() {
    let world = World::new("switched-orphan");
    // A process without the variable reports mutant 9. A program that no unit run shows
    // reports mutant 10 in the whole command.
    world.set("orphan");
    world.set("doc");
    let record = world.ready();
    let reach = &record["commands"][RELATED]["reach"];
    assert_eq!(reach["unattributed"], json!([9]));
    assert_eq!(reach["outside"], json!([10]));
    assert_eq!(reach["complete"], true);
    let plans = plans(&prepared(), SELECTED, &world.mutants, KEY, &record);
    let plan = |number: usize| &plans[&world.mutants[number - 1].id];
    assert!(!plan(9).reach.complete && !plan(10).reach.complete);
    assert!(plan(1).reach.complete && plan(11).reach.complete);
    let before = world.calls().len();
    let ran = world.run(
        &record,
        &[9, 10],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert_eq!(ran[0]["outcome"], "survived");
    assert_eq!(ran[0]["path"], "switch-whole");
    // The test that reaches mutant 10 cannot run alone, so its failure is no proof here.
    assert_eq!(ran[1]["outcome"], "survived");
    assert_eq!(ran[1]["path"], "classic");
    assert_eq!(ran[1]["reach"], json!({"units":0,"complete":false}));
    assert_eq!(
        world.calls()[before..],
        [
            "9|none|0|test --kept",
            "10|none|0|test --kept",
            "10|none|0|test --kept -- --exact doc",
            "||0|test --kept",
        ]
    );
}

#[test]
fn a_reach_file_with_a_broken_line_is_not_complete() {
    let world = World::new("switched-broken-line");
    world.set("broken-line");
    let record = world.ready();
    let reach = &record["commands"][RELATED]["reach"];
    assert_eq!(reach["units"][0]["passed"], true);
    assert_eq!(reach["units"][1]["passed"], false);
    assert_eq!(reach["complete"], false);
    assert!(reach["outside"].is_null());
    let plans = plans(&prepared(), SELECTED, &world.mutants, KEY, &record);
    assert!(plans.values().all(|plan| !plan.reach.complete));
}

#[test]
fn only_a_baseline_test_that_fails_alone_with_the_switch_on_and_passes_alone_with_it_off_is_a_kill()
{
    let world = World::new("switched-kill");
    world.set("gamma-needs-others");
    let record = world.ready();
    let before = world.calls().len();
    let ran = world.run(
        &record,
        &[1, 3, 4, 6, 7],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let facts = ran
        .iter()
        .map(|mutant| {
            (
                mutant["outcome"].as_str().unwrap(),
                mutant["path"].as_str().unwrap(),
                mutant["reach"]["command"].as_str().unwrap(),
                mutant["stoppedAt"].as_str(),
            )
        })
        .collect::<Vec<_>>();
    let one = "./runner test --unit one --kept";
    let both = "./runner test --unit one --unit two --kept";
    assert_eq!(
        facts,
        [
            // `alpha` fails with the switch on, again alone, and passes alone with it off.
            ("killed", "switch", one, Some("test alpha ... FAILED")),
            // `alpha` passes alone with the switch on. The classic run decides.
            ("survived", "classic", one, None),
            // `beta` kills mutant 4 in the command of both units that reach it.
            ("killed", "switch", both, Some("test beta ... FAILED")),
            // `gamma` also fails alone with the switch off. The classic run decides.
            ("survived", "classic", both, None),
            // The failed line names no test of the baseline. The classic run decides.
            (
                "survived",
                "classic",
                "./runner test --unit two --kept",
                None
            ),
        ]
    );
    // Each mutant keeps the full command and its test selection.
    assert!(
        ran.iter()
            .all(|mutant| mutant["command"] == RELATED && mutant["tests"] == "related")
    );
    assert!(ran.iter().all(|mutant| mutant["reach"]["complete"] == true));
    let calls = world.calls()[before..].to_vec();
    assert_eq!(
        calls,
        [
            "1|none|0|test --unit one --kept",
            "1|none|0|test --unit one --kept -- --exact alpha",
            "|none|0|test --unit one --kept -- --exact alpha",
            "3|none|0|test --unit one --kept",
            "3|none|0|test --unit one --kept -- --exact alpha",
            "||0|test --kept",
            "4|none|0|test --unit one --unit two --kept",
            "4|none|0|test --unit one --unit two --kept -- --exact beta",
            "|none|0|test --unit one --unit two --kept -- --exact beta",
            "6|none|0|test --unit one --unit two --kept",
            "6|none|0|test --unit one --unit two --kept -- --exact gamma",
            "|none|0|test --unit one --unit two --kept -- --exact gamma",
            "||0|test --kept",
            "7|none|0|test --unit two --kept",
            "||0|test --kept",
        ]
    );
    // The switch is off after the mutants.
    let active = world
        .state
        .join("switched")
        .join(name_of(&record))
        .join("active");
    assert_eq!(fs::read_to_string(active).unwrap(), "");
}

#[test]
fn a_run_that_proves_nothing_goes_the_classic_way() {
    let world = World::new("switched-unclear");
    let record = world.ready();
    let clock = adlc_base::clock::Manual::new();
    let _clock = clock.install();
    let marker = world.control.join("hang-started");
    // Mutant 8 hangs on the copy. With its full limit, the classic run decides.
    let before = world.calls().len();
    let _advance =
        crate::test_advance::AdvanceAfter::new(&clock, marker.clone(), Duration::from_secs(1));
    let ran = world.run(
        &record,
        &[8],
        Duration::from_secs(1),
        Duration::from_secs(60),
    );
    drop(_advance);
    assert_eq!(ran[0]["path"], "classic");
    assert_eq!(ran[0]["classicReason"], "verdict-undecided", "{}", ran[0]);
    assert_eq!(ran[0]["outcome"], "survived");
    assert_eq!(
        world.calls()[before..],
        ["8|none|0|test --unit two --kept", "||0|test --kept"]
    );
    // With less than its full limit, it stays pending and nothing else runs.
    let _ = fs::remove_file(&marker);
    let _advance = crate::test_advance::AdvanceAfter::new(&clock, marker, Duration::from_secs(1));
    let before = world.calls().len();
    let ran = world.run(
        &record,
        &[8],
        Duration::from_secs(60),
        Duration::from_secs(1),
    );
    drop(_advance);
    assert_eq!(ran[0]["outcome"], "pending");
    assert!(ran[0].get("path").is_none());
    assert!(ran[0].get("classicReason").is_none(), "{}", ran[0]);
    assert_eq!(world.calls()[before..], ["8|none|0|test --unit two --kept"]);
    let active = world
        .state
        .join("switched")
        .join(name_of(&record))
        .join("active");
    assert_eq!(fs::read_to_string(active).unwrap(), "");
    // A carried mutant without a saved reason gets no new classic reason.
    let prepared = prepared();
    let mut carried = world.mutants.clone();
    carried[0].outcome = "killed".into();
    carried[0].carried = true;
    let switch_files = prepared.switch.keys().cloned().collect::<BTreeSet<_>>();
    super::assign_classic_reasons(
        &mut carried,
        &switch_files,
        &prepared.no_switch_files,
        &Value::Null,
    );
    assert!(
        carried[0].classic_reason.is_none(),
        "{:?}",
        carried[0].classic_reason
    );
}

#[test]
fn the_switch_name_is_new_for_each_build_and_absent_from_mutant_runs() {
    let world = World::new("switched-name");
    let first = world.ready();
    // Only a record run has the variable of the switch. A run with the switch on has none.
    world.run(
        &first,
        &[1],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    for call in world.calls() {
        let mut parts = call.split('|');
        let (active, _, named) = (parts.next().unwrap(), parts.next(), parts.next().unwrap());
        assert_eq!(named == "1", active == "0", "{call}");
    }
    // Another cache key gets another name. The folder of the earlier name is removed.
    let mut second = Value::Null;
    assert_eq!(
        world.prepare("next-key", &mut second, Duration::from_secs(60)),
        Stages::Done
    );
    assert_ne!(name_of(&first), name_of(&second));
    assert!(!world.state.join("switched").join(name_of(&first)).exists());
    assert!(
        world
            .state
            .join("switched")
            .join(name_of(&second))
            .join("active")
            .is_file()
    );
    let source = fs::read_to_string(world.state.join("switched/src/source.rs")).unwrap();
    assert!(source.contains(&name_of(&second)) && !source.contains(&name_of(&first)));
    // A saved name that is no switch name is not used.
    let mut forged = json!({"key": KEY, "status": "building", "name": "PATH"});
    assert_eq!(
        world.prepare(KEY, &mut forged, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(forged["status"], "unavailable");
}

#[test]
fn a_saved_outcome_of_the_switched_build_needs_that_build() {
    let world = World::new("switched-saved");
    let record = world.ready();
    let id = &world.mutants[0].id;
    let result = json!({"key": KEY, "switched": record});
    for path in ["switch", "switch-whole"] {
        for outcome in ["killed", "survived"] {
            let saved = json!({"id": id, "outcome": outcome, "path": path});
            assert!(related::verified_kill(&result, &saved), "{saved}");
            // Another key, a build that is not ready and a mutant without a switch give no
            // evidence.
            let mut other = result.clone();
            other["key"] = json!("other-key");
            assert!(!related::verified_kill(&other, &saved));
            let mut building = result.clone();
            building["switched"]["status"] = json!("building");
            assert!(!related::verified_kill(&building, &saved));
            let mut dropped = result.clone();
            dropped["switched"]["numbers"]
                .as_object_mut()
                .unwrap()
                .remove(id);
            assert!(!related::verified_kill(&dropped, &saved));
            assert!(!related::verified_kill(&json!({"key": KEY}), &saved));
            // A carried kill was proved under its own key.
            let mut carried = saved.clone();
            carried["carried"] = json!(true);
            assert!(related::verified_kill(&json!({"key": KEY}), &carried));
        }
    }
    // A classic outcome needs no switched build.
    assert!(related::verified_kill(
        &json!({"key": KEY}),
        &json!({"id": id, "outcome": "survived", "path": "classic", "tests": "selected"})
    ));
}

#[test]
fn error_lines_name_the_file_and_line_before_the_marker() {
    let copy = Path::new("/state/switched/src");
    let lines = error_lines(
        "src/a.rs:12:5: error[E0308]: mismatched types\n  ./b/c.rs:7:1: error: bad\n/state/switched/src/d.rs:3:9: error: bad\nsrc/a.rs:9:1: warning: unused\nerror: could not compile\nnot:a:line: error\n\u{1b}[1msrc/e.rs:4:2\u{1b}[0m: \u{1b}[1m\u{1b}[31merror\u{1b}[0m: coloured\n",
        ": error",
        copy,
    );
    assert_eq!(
        lines.into_iter().collect::<Vec<_>>(),
        [
            ("b/c.rs".to_owned(), 7),
            ("d.rs".to_owned(), 3),
            ("src/a.rs".to_owned(), 12),
            ("src/e.rs".to_owned(), 4),
        ]
    );
}

/// The plan of mutant `number` of `world`.
fn plan_of(world: &World, record: &Value, number: usize) -> Plan {
    plans(&prepared(), SELECTED, &world.mutants, KEY, record)[&world.mutants[number - 1].id].clone()
}

#[test]
fn each_test_that_reaches_a_mutant_is_recorded_and_only_those_tests_run() {
    let world = World::new("switched-by-test");
    world.set("by-test");
    let record = world.ready();
    // The test map is read from the records of the unit runs. It runs nothing more.
    assert_eq!(world.calls().len(), 4);
    assert_eq!(
        record["commands"][RELATED]["testMap"],
        json!({
            "complete": true,
            "select": ["--", "--exact", "{test}"],
            "tests": {
                "1": ["alpha"], "3": ["alpha"], "4": ["beta", "gamma"],
                "6": ["alpha", "gamma"], "7": ["gamma"], "8": ["gamma"],
            },
            "unattributed": [],
        })
    );
    // Each mutant runs only the tests that reach it, by their exact names, in the units
    // that hold them. A test runs alone after the command of those units.
    let plan = plan_of(&world, &record, 4);
    assert_eq!(
        plan.reach,
        Reach {
            units: 2,
            tests: Some(2),
            complete: true,
            command: Some(
                "./runner test --unit one --unit two --kept -- --exact beta gamma".into()
            ),
        }
    );
    assert_eq!(plan.tests, ["beta", "gamma"]);
    assert_eq!(plan.alone, "./runner test --unit one --unit two --kept");
    assert_eq!(plan.full, RELATED);
    let before = world.calls().len();
    let ran = world.run(
        &record,
        &[1, 3, 4, 6],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    let facts = ran
        .iter()
        .map(|mutant| {
            (
                mutant["outcome"].as_str().unwrap(),
                mutant["path"].as_str().unwrap(),
                mutant["reach"]["tests"].as_u64(),
                mutant["stoppedAt"].as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        facts,
        [
            ("killed", "switch", Some(1), Some("test alpha ... FAILED")),
            // `alpha` alone passes with mutant 3, so the single test lets it survive.
            ("survived", "switch", Some(1), None),
            ("killed", "switch", Some(2), Some("test beta ... FAILED")),
            ("killed", "switch", Some(2), Some("test gamma ... FAILED")),
        ]
    );
    assert!(
        ran.iter()
            .all(|mutant| mutant["command"] == RELATED && mutant["tests"] == "related")
    );
    // The kill rule is the same: the failed test alone with the switch on, then off.
    assert_eq!(
        world.calls()[before..],
        [
            "1|none|0|test --unit one --kept -- --exact alpha",
            "1|none|0|test --unit one --kept -- --exact alpha",
            "|none|0|test --unit one --kept -- --exact alpha",
            "3|none|0|test --unit one --kept -- --exact alpha",
            "4|none|0|test --unit one --unit two --kept -- --exact beta gamma",
            "4|none|0|test --unit one --unit two --kept -- --exact beta",
            "|none|0|test --unit one --unit two --kept -- --exact beta",
            "6|none|0|test --unit one --unit two --kept -- --exact alpha gamma",
            "6|none|0|test --unit one --unit two --kept -- --exact gamma",
            "|none|0|test --unit one --unit two --kept -- --exact gamma",
        ]
    );
    let text = super::switched::summary(&json!({"switched": record, "mutants": ran}));
    assert!(
        text.contains("4 of them ran only the single tests that reach the mutant."),
        "{text}"
    );
}

#[test]
fn a_mutant_that_no_test_reaches_survives_without_a_run() {
    let world = World::new("switched-unreached");
    let record = world.ready();
    let before = world.calls().len();
    let ran = world.run(
        &record,
        &[2],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert_eq!(ran[0]["outcome"], "survived", "{}", ran[0]);
    assert_eq!(ran[0]["path"], "switch", "{}", ran[0]);
    assert_eq!(
        ran[0]["reach"],
        json!({"units":0,"complete":true}),
        "{}",
        ran[0]
    );
    // No command ran: a rebuild and a test run take far longer.
    assert_eq!(world.calls().len(), before);
}

#[test]
fn mutants_without_a_switch_absence_keep_their_classic_reason() {
    for (absence, code, index) in [
        (SwitchAbsence::OutsideCode, "outside-code", 1usize),
        (SwitchAbsence::NoSwitch, "noswitch", 4usize),
    ] {
        let mut world = World::new(&format!("switched-absence-{code}"));
        world.mutants[index].wrap = None;
        world.mutants[index].switch_absence = Some(absence);
        let record = world.ready();
        assert_eq!(record["status"], "ready", "{record}");
        assert!(record["dropped"].is_null(), "{record}");
        let id = world.mutants[index].id.clone();
        assert!(record["numbers"].get(&id).is_none(), "{record}");
        let ran = world.run(
            &record,
            &[index + 1],
            Duration::from_secs(60),
            Duration::from_secs(60),
        );
        assert_eq!(ran[0]["path"], "classic", "{}", ran[0]);
        assert_eq!(ran[0]["classicReason"], code, "{}", ran[0]);
        assert_eq!(ran[0]["command"], RELATED, "{}", ran[0]);
        assert_eq!(ran[0]["tests"], "related", "{}", ran[0]);
        assert!(ran[0].get("reach").is_none(), "{}", ran[0]);
    }
}

#[test]
fn a_child_with_a_cleared_environment_keeps_its_unit_and_the_unit_decides() {
    let world = World::new("switched-cleared");
    world.set("cleared");
    let record = world.ready();
    let reach = &record["commands"][RELATED]["reach"];
    assert_eq!(reach["complete"], true, "{reach}");
    let plan = plan_of(&world, &record, 2);
    assert_eq!(
        plan.reach,
        Reach {
            units: 1,
            tests: None,
            complete: true,
            command: Some("./runner test --unit one --kept".into()),
        }
    );
    let ran = world.run(
        &record,
        &[2],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert_eq!(ran[0]["outcome"], "killed", "{}", ran[0]);
    assert_eq!(ran[0]["path"], "switch", "{}", ran[0]);
    assert_eq!(ran[0]["command"], RELATED, "{}", ran[0]);
    assert_eq!(ran[0]["tests"], "related", "{}", ran[0]);
    assert_eq!(ran[0]["stoppedAt"], "test alpha ... FAILED", "{}", ran[0]);
}

#[test]
fn a_thread_that_a_test_starts_keeps_its_reach_and_the_unit_runs() {
    let world = World::new("switched-thread");
    world.set("thread");
    let record = world.ready();
    let reach = &record["commands"][RELATED]["reach"];
    assert_eq!(reach["complete"], true, "{reach}");
    let plan = plan_of(&world, &record, 6);
    assert_eq!(
        plan.reach,
        Reach {
            units: 2,
            tests: None,
            complete: true,
            command: Some("./runner test --unit one --unit two --kept".into()),
        }
    );
    let ran = world.run(
        &record,
        &[6],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert_eq!(ran[0]["outcome"], "killed", "{}", ran[0]);
    assert_eq!(ran[0]["path"], "switch", "{}", ran[0]);
    assert_eq!(ran[0]["stoppedAt"], "test gamma ... FAILED", "{}", ran[0]);
    assert_eq!(ran[0]["reach"]["units"], 2, "{}", ran[0]);
    assert_eq!(ran[0]["reach"]["complete"], true, "{}", ran[0]);
}

#[test]
fn a_test_that_panics_in_setup_keeps_its_reach() {
    let world = World::new("switched-should-panic");
    world.set("should-panic");
    world.set("by-test");
    let record = world.ready();
    let plan = plan_of(&world, &record, 11);
    assert_eq!(plan.reach.tests, Some(1), "{plan:?}");
    assert_eq!(
        plan.reach.command.as_deref(),
        Some("./runner test --unit one --kept -- --exact beta")
    );
    let ran = world.run(
        &record,
        &[11],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    // The test panics on purpose after it reached the switch. Its run is no failure of the
    // baseline, and the single test lets the mutant survive.
    assert_eq!(ran[0]["outcome"], "survived", "{}", ran[0]);
    assert_eq!(ran[0]["path"], "switch", "{}", ran[0]);
    assert_eq!(ran[0]["reach"]["tests"], 1, "{}", ran[0]);
}

#[test]
fn a_test_whose_name_starts_another_name_runs_alone() {
    let world = World::new("switched-prefix");
    world.set("prefix");
    world.set("by-test");
    let record = world.ready();
    let plan = plan_of(&world, &record, 5);
    assert_eq!(
        plan.reach,
        Reach {
            units: 1,
            tests: Some(1),
            complete: true,
            command: Some("./runner test --unit one --kept -- --exact alpha".into()),
        }
    );
    assert_eq!(plan.tests, ["alpha"]);
    let before = world.calls().len();
    let ran = world.run(
        &record,
        &[5],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    assert_eq!(ran[0]["outcome"], "survived", "{}", ran[0]);
    assert_eq!(ran[0]["path"], "switch", "{}", ran[0]);
    for call in &world.calls()[before..] {
        assert!(!call.contains("alpha_two"), "{call}");
    }
}

#[test]
fn switched_workers_decide_the_same_verdicts_as_one_worker() {
    let world = World::new("switched-workers-same");
    world.set("by-test");
    world.set("survivor");
    let record = world.ready();
    let numbers = [1, 2, 4, 6, 7];
    let one = world.run(
        &record,
        &numbers,
        Duration::from_secs(30),
        Duration::from_secs(60),
    );
    let _ = fs::remove_file(world.control.join("raw"));
    let (workers, decided) = world.run_workers(&record, &numbers, 2, Duration::from_secs(60));
    assert_eq!(verdicts(&workers), verdicts(&one));
    // 1, 4 and 6 are kills and 2 survives on the switched build. 7 goes the classic way,
    // after the workers.
    let outcomes = workers[..4]
        .iter()
        .map(|m| m["outcome"].clone())
        .collect::<Vec<_>>();
    assert_eq!(outcomes, ["killed", "survived", "killed", "killed"]);
    assert_eq!(workers[4]["path"], "classic", "{}", workers[4]);
    assert_eq!(decided, 4);
    let raw = world.raw();
    // Among the others, each worker reads its own value from the variable, with half of the
    // cores for its test threads.
    for number in ["1", "2", "4", "6"] {
        assert!(
            raw.iter()
                .any(|(file, active, threads, _)| file == "workers"
                    && active == number
                    && threads == "2"),
            "{raw:?}"
        );
    }
    // A kill counts after the same run alone, where the active file holds the mutant and no
    // cap applies, as in the sequential loop. A survivor needs no such run.
    for number in ["1", "4", "6"] {
        assert!(
            raw.iter().any(|(file, active, threads, _)| file == number
                && active == number
                && threads.is_empty()),
            "{raw:?}"
        );
    }
    assert!(!raw.iter().any(|(file, ..)| file == "2"), "{raw:?}");
}

#[test]
fn a_switched_kill_under_load_counts_only_when_it_fails_again_alone() {
    let world = World::new("switched-workers-load");
    world.set("by-test");
    world.set("survivor");
    let record = world.ready();
    let numbers = [1, 2, 4];
    let one = world.run(
        &record,
        &numbers,
        Duration::from_secs(30),
        Duration::from_secs(60),
    );
    // Among the others, `alpha` fails with any mutant, so mutant 2 looks killed there.
    world.set("load-fails");
    let _ = fs::remove_file(world.control.join("raw"));
    let (workers, _) = world.run_workers(&record, &numbers, 2, Duration::from_secs(60));
    assert_eq!(verdicts(&workers), verdicts(&one));
    assert_eq!(workers[1]["outcome"], "survived", "{}", workers[1]);
    let raw = world.raw();
    assert!(
        raw.iter()
            .any(|(file, active, ..)| file == "workers" && active == "2"),
        "{raw:?}"
    );
    // The run alone did not fail, so the worker kept nothing, and the mutant ran again.
    assert!(raw.iter().any(|(file, ..)| file == "2"), "{raw:?}");
}

#[test]
fn a_process_without_its_workers_value_makes_each_mutant_run_alone() {
    let world = World::new("switched-workers-stray");
    world.set("by-test");
    world.set("survivor");
    let record = world.ready();
    let numbers = [1, 2, 4, 6];
    let one = world.run(
        &record,
        &numbers,
        Duration::from_secs(30),
        Duration::from_secs(60),
    );
    // A program that a test starts finds no worker's value. It runs the original code and
    // says so in the stray file.
    world.set("stray");
    let _ = fs::remove_file(world.control.join("raw"));
    let (workers, decided) = world.run_workers(&record, &numbers, 2, Duration::from_secs(60));
    assert_eq!(verdicts(&workers), verdicts(&one));
    assert_eq!(decided, 4);
    let raw = world.raw();
    // Each verdict comes from a run alone, with the mutant in the active file. The survivor
    // too: a run among the others proved nothing.
    for number in ["1", "2", "4", "6"] {
        assert!(
            raw.iter()
                .any(|(file, active, ..)| file == number && active == number),
            "{raw:?}"
        );
    }
    assert!(
        raw.iter()
            .any(|(file, active, ..)| file == "workers" && active.is_empty())
    );
}

#[test]
fn workers_share_the_cores_and_need_two_mutants() {
    // The setting, the eligible mutants and the cores each limit the workers; the cores are
    // shared among them for the test threads.
    assert_eq!(switched_workers::sizes(8, 10, 4), (4, 1));
    assert_eq!(switched_workers::sizes(2, 10, 8), (2, 4));
    assert_eq!(switched_workers::sizes(4, 3, 16), (3, 5));
    assert_eq!(switched_workers::sizes(4, 1, 16), (1, 16));
    assert_eq!(config::auto_workers(1), 1);
    assert_eq!(config::auto_workers(4), 2);
    assert_eq!(config::auto_workers(64), 8);
    // One eligible mutant runs no worker: the sequential loop decides it.
    let world = World::new("switched-workers-one");
    let record = world.ready();
    let (_, decided) = world.run_workers(&record, &[1], 4, Duration::from_secs(60));
    assert_eq!(decided, 0);
    assert!(!world.raw().iter().any(|(file, ..)| file == "workers"));
}

#[test]
fn a_test_that_writes_into_the_shared_copy_discards_the_workers_verdicts() {
    let world = World::new("switched-workers-write");
    world.set("by-test");
    let record = world.ready();
    let numbers = [1, 4, 6];
    let one = world.run(
        &record,
        &numbers,
        Duration::from_secs(30),
        Duration::from_secs(60),
    );
    world.set("write-copy");
    let _ = fs::remove_file(world.control.join("raw"));
    let (workers, decided) = world.run_workers(&record, &numbers, 2, Duration::from_secs(60));
    // A run among the others wrote into the copy, so the workers keep nothing and the
    // sequential loop decides every mutant again.
    assert!(world.state.join("switched/src/written-by-a-test").is_file());
    assert_eq!(decided, 0);
    assert_eq!(verdicts(&workers), verdicts(&one));
}

/// The calls of the runner with the unit that the unit file named during each, as
/// `<active>|<unit file>|<words>`.
fn unit_files(world: &World) -> Vec<String> {
    fs::read_to_string(world.control.join("unit-files"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_program_that_a_unit_left_running_adds_reach_only_to_a_later_unit() {
    // A program that `one` left running reaches mutant 11 while `two` runs alone. The line
    // belongs to `two`, so `two` runs for mutant 11. The record of `one` stays as it was.
    let world = World::new("switched-orphan-next");
    world.set("orphan-next");
    let record = world.ready();
    let reach = &record["commands"][RELATED]["reach"];
    let units = reach["units"].as_array().unwrap();
    assert!(!ids(&units[0]["reached"]).unwrap().contains(&11), "{reach}");
    assert!(ids(&units[1]["reached"]).unwrap().contains(&11), "{reach}");
    assert_eq!(reach["complete"], true);
    let plan = plan_of(&world, &record, 11);
    assert_eq!(
        plan.reach,
        Reach {
            units: 1,
            tests: None,
            complete: true,
            command: Some("./runner test --unit two --kept".into()),
        }
    );
    let ran = world.run(
        &record,
        &[11],
        Duration::from_secs(60),
        Duration::from_secs(60),
    );
    // `two` passes with mutant 11, so it survives by the run of the unit, never without one.
    assert_eq!(ran[0]["outcome"], "survived");
    assert_eq!(ran[0]["path"], "switch");
    assert_eq!(ran[0]["reach"]["units"], 1);
}

#[test]
fn the_reach_map_runs_one_unit_at_a_time_and_names_only_that_unit() {
    let world = World::new("switched-serial");
    world.set("slow-units");
    let record = world.ready();
    let name = name_of(&record);
    // No two runs on the copy overlapped, though each took a while.
    assert!(!world.control.join("overlap").exists());
    // The unit file named the unit during its run alone, and no unit in any other run.
    let seen = unit_files(&world)
        .into_iter()
        .filter(|call| !call.starts_with("|"))
        .collect::<Vec<_>>();
    let unit_runs = seen
        .iter()
        .filter(|call| call.contains("--unit"))
        .collect::<Vec<_>>();
    assert_eq!(
        unit_runs,
        ["0|1|test --unit one --kept", "0|2|test --unit two --kept"]
    );
    assert!(
        seen.iter()
            .filter(|call| !call.contains("--unit"))
            .all(|call| call.split('|').nth(1) == Some("")),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|call| call == "0||test --rest --kept"),
        "{seen:?}"
    );
    // After the map, the file names no unit, so a later process writes to `none`.
    let unit = world.state.join("switched").join(&name).join("unit");
    assert_eq!(fs::read_to_string(unit).unwrap(), "");
}

/// The calls of a build of [`KEY`] from the start: the build, each unit alone and the rest.
const BUILD_CALLS: [&str; 4] = [
    "|none|0|test list --kept",
    "0|1|1|test --unit one --kept",
    "0|2|1|test --unit two --kept",
    "0|0|1|test --rest --kept",
];

/// Prepares [`KEY`] from `record` and checks that every stage ran again under a new name.
fn built_again(world: &World, mut record: Value, why: &str) -> Value {
    let name = record["name"].as_str().map(str::to_owned);
    let before = world.calls().len();
    assert_eq!(
        world.prepare(KEY, &mut record, Duration::from_secs(60)),
        Stages::Done,
        "{why}"
    );
    assert_eq!(record["status"], "ready", "{why}: {record}");
    assert_eq!(world.calls()[before..], BUILD_CALLS, "{why}");
    assert_ne!(record["name"].as_str().map(str::to_owned), name, "{why}");
    record
}

#[test]
fn a_later_call_with_the_same_inputs_reuses_the_reach_map() {
    let world = World::new("switched-reuse");
    let record = world.ready();
    assert!(
        record["inputs"]
            .as_str()
            .is_some_and(|inputs| inputs.len() == 64)
    );
    let built = world.calls().len();
    // A test run left a file in the copy and the switch on.
    let copy = world.state.join("switched/src");
    fs::write(copy.join("left-by-a-test"), "").unwrap();
    let active = world
        .state
        .join("switched")
        .join(name_of(&record))
        .join("active");
    fs::write(&active, "3").unwrap();
    // A later call reads the saved record and runs no stage again.
    let mut saved = load_record(&world.state, KEY);
    assert_eq!(
        world.prepare(KEY, &mut saved, Duration::from_secs(60)),
        Stages::Done
    );
    assert_eq!(saved, record);
    assert_eq!(world.calls().len(), built);
    // The copy is as the stages measured it, with the switch off.
    assert!(!copy.join("left-by-a-test").exists());
    assert_eq!(fs::read_to_string(&active).unwrap(), "");
}

#[test]
fn any_change_to_an_input_of_the_reach_map_builds_it_again() {
    // A new test source.
    let world = World::new("switched-input-new-test");
    world.ready();
    fs::write(world.top.join("added_test.rs"), "// a test\n").unwrap();
    built_again(&world, load_record(&world.state, KEY), "a new test source");
    // A changed test source.
    let world = World::new("switched-input-test");
    world.ready();
    let runner = world.top.join("runner");
    let text = fs::read_to_string(&runner).unwrap();
    script(
        &runner,
        &format!("{}\n# changed", text.trim_start_matches("#!/bin/sh\n")),
    );
    built_again(
        &world,
        load_record(&world.state, KEY),
        "a changed test source",
    );
    // A test source that loses its executable bit.
    let world = World::new("switched-input-mode");
    world.ready();
    fs::set_permissions(world.top.join("check"), fs::Permissions::from_mode(0o644)).unwrap();
    let mut record = load_record(&world.state, KEY);
    let before = world.calls().len();
    world.prepare(KEY, &mut record, Duration::from_secs(60));
    assert_ne!(world.calls().len(), before, "a changed executable bit");
    // A changed mutated file.
    let world = World::new("switched-input-source");
    world.ready();
    fs::write(world.top.join("source.rs"), "fn main() {}\n").unwrap();
    built_again(
        &world,
        load_record(&world.state, KEY),
        "a changed mutated file",
    );
    // Another selected test command.
    let world = World::new("switched-input-command");
    world.ready();
    let mut record = load_record(&world.state, KEY);
    let before = world.calls().len();
    world.prepare_with(
        KEY,
        &mut record,
        Duration::from_secs(60),
        "./runner test --other",
        &prepared(),
    );
    assert_eq!(world.calls()[before..], BUILD_CALLS, "another test command");
    // Another switch form, here other words that list the units.
    let world = World::new("switched-input-form");
    world.ready();
    let mut other = prepared();
    for form in other.switch.values_mut() {
        form.rest = words("--rest --all");
    }
    for plan in other.plans.values_mut() {
        plan.switch.as_mut().unwrap().rest = words("--rest --all");
    }
    let mut record = load_record(&world.state, KEY);
    let before = world.calls().len();
    world.prepare_with(KEY, &mut record, Duration::from_secs(60), SELECTED, &other);
    assert_eq!(
        world.calls()[before..],
        [
            "|none|0|test list --kept",
            "0|1|1|test --unit one --kept",
            "0|2|1|test --unit two --kept",
            "0|0|1|test --rest --all --kept",
        ],
        "another switch form"
    );
    // Other mutants behind the switches.
    let mut world = World::new("switched-input-mutants");
    world.ready();
    world.mutants.pop();
    built_again(&world, load_record(&world.state, KEY), "other mutants");
}

#[test]
fn a_saved_record_that_cannot_be_read_or_checked_is_built_again() {
    let edit = |name: &str, change: &dyn Fn(&World, &mut Value)| {
        let world = World::new(name);
        let mut record = world.ready();
        change(&world, &mut record);
        built_again(&world, record, name);
    };
    // A record that cannot be read is no record.
    let world = World::new("switched-record-broken");
    world.ready();
    fs::write(world.state.join("switched.json"), "{not json").unwrap();
    assert_eq!(load_record(&world.state, KEY), Value::Null);
    built_again(&world, Value::Null, "a broken record");
    // A record of other inputs, or of a core that saved none.
    edit("switched-record-inputs", &|_, record| {
        record["inputs"] = json!("0".repeat(64));
    });
    edit("switched-record-old", &|_, record| {
        record.as_object_mut().unwrap().remove("inputs");
    });
    // A record whose switch numbers are not those of the switched text.
    edit("switched-record-numbers", &|_, record| {
        record["numbers"] = json!({});
    });
    // A copy whose file of the tree or whose switched file was written after the stages.
    edit("switched-record-copy", &|world, _| {
        fs::write(
            world.state.join("switched/src/runner"),
            "#!/bin/sh\nexit 0\n",
        )
        .unwrap();
    });
    edit("switched-record-switched", &|world, _| {
        fs::write(world.state.join("switched/src/source.rs"), "// other\n").unwrap();
    });
    edit("switched-record-removed", &|world, _| {
        fs::remove_file(world.state.join("switched/src/check")).unwrap();
    });
    // A record whose switch folder is gone.
    edit("switched-record-folder", &|world, record| {
        fs::remove_dir_all(world.state.join("switched").join(name_of(record))).unwrap();
    });
}

#[test]
fn the_classic_baseline_is_owed_unless_the_switched_build_decides_every_mutant() {
    let world = World::new("switched-classic-owed");
    let record = world.ready();
    let dir = world.switched_dir();
    let build = Build::new(&dir, &prepared(), SELECTED, &world.mutants, KEY, &record).unwrap();
    let (planned, unplanned): (Vec<Mutant>, Vec<Mutant>) = world
        .mutants
        .iter()
        .cloned()
        .partition(|mutant| build.plans.contains_key(&mutant.id));
    assert!(!planned.is_empty());
    // Every pending mutant has a plan: the switched build may decide them all.
    assert!(switched_decides_all(Some(&build), &planned));
    // Without a build, the classic baseline is owed.
    assert!(!switched_decides_all(None, &planned));
    // A pending mutant without a plan runs the classic way.
    if let Some(extra) = unplanned.first() {
        let mut mutants = planned.clone();
        mutants.push(extra.clone());
        assert!(!switched_decides_all(Some(&build), &mutants));
    }
    let with = |outcome: &str, path: Option<adlc_mutator::DecidedBy>, carried: bool| {
        let mut mutants = planned.clone();
        mutants[0].outcome = outcome.into();
        mutants[0].path = path;
        mutants[0].carried = carried;
        switched_decides_all(Some(&build), &mutants)
    };
    use adlc_mutator::DecidedBy::{Classic, Switch, SwitchWhole};
    // An outcome of the switched build under this key needs no classic baseline.
    assert!(with("killed", Some(Switch), false));
    assert!(with("survived", Some(SwitchWhole), false));
    // A carried kill, a classic outcome or an outcome without a path needs it.
    assert!(!with("killed", Some(Switch), true));
    assert!(!with("killed", None, true));
    assert!(!with("killed", Some(Classic), false));
    assert!(!with("timeout", None, false));
    // A mutant that does not apply never runs.
    assert!(with("invalid", None, false));
}

/// The prepared plans of a selected command that has no related command: the file keeps its
/// switch form, and the selected command is its full command.
fn selected_only() -> related::Prepared {
    related::Prepared {
        kept: BTreeMap::new(),
        no_switch: None,
        no_switch_files: BTreeSet::new(),
        coverage: BTreeMap::new(),
        switch: [("source.rs".to_owned(), form())].into(),
        related: BTreeMap::new(),
        plans: BTreeMap::new(),
    }
}

#[test]
fn a_selected_command_without_a_related_command_runs_only_the_units_that_reach_a_mutant() {
    let world = World::new("switched-selected-only");
    let mut record = Value::Null;
    let only = selected_only();
    assert_eq!(
        world.prepare_with(KEY, &mut record, Duration::from_secs(60), SELECTED, &only),
        Stages::Done
    );
    assert_eq!(record["status"], "ready", "{record}");
    assert!(record["commands"][SELECTED].is_object(), "{record}");
    let plans = plans(&only, SELECTED, &world.mutants, KEY, &record);
    assert_eq!(plans.len(), world.mutants.len());
    assert!(plans.values().any(|plan| plan.reach.units > 0));
    for plan in plans.values() {
        // The mutant keeps the selected command as its full command.
        assert_eq!(plan.full, SELECTED);
        assert!(plan.reach.complete, "{plan:?}");
        if plan.reach.units > 0 {
            // Its run is the selected command with the words of the reaching units.
            let command = plan.reach.command.as_deref().unwrap();
            assert!(
                command.starts_with(&format!("{SELECTED} --unit ")),
                "{command}"
            );
        }
    }
}

#[test]
fn a_call_that_only_reuses_uses_a_ready_record_of_the_same_inputs_and_builds_nothing() {
    // Without a saved record, nothing runs and nothing is written.
    let world = World::new("switched-reuse-only-none");
    let mut record = Value::Null;
    assert_eq!(world.reuse(&mut record, SELECTED), Stages::Done);
    assert!(record.is_null());
    assert!(world.calls().is_empty());
    assert!(!world.state.exists());
    // A ready record of the same inputs is used, on a checked copy with the switch off.
    let world = World::new("switched-reuse-only-same");
    let ready = world.ready();
    let built = world.calls().len();
    let copy = world.state.join("switched/src");
    fs::write(copy.join("left-by-a-test"), "").unwrap();
    let active = world
        .state
        .join("switched")
        .join(name_of(&ready))
        .join("active");
    fs::write(&active, "3").unwrap();
    let mut record = load_record(&world.state, KEY);
    assert_eq!(world.reuse(&mut record, SELECTED), Stages::Done);
    assert_eq!(record, ready);
    assert_eq!(world.calls().len(), built);
    assert!(!copy.join("left-by-a-test").exists());
    assert_eq!(fs::read_to_string(&active).unwrap(), "");
    // Other inputs on an unchanged copy: here another selected command. Nothing is used,
    // nothing runs, and the saved record stays.
    let world = World::new("switched-reuse-only-command");
    let ready = world.ready();
    let built = world.calls().len();
    let mut record = load_record(&world.state, KEY);
    assert_eq!(
        world.reuse(&mut record, "./runner test --other"),
        Stages::Done
    );
    assert!(record.is_null(), "{record}");
    assert_eq!(world.calls().len(), built);
    assert_eq!(load_record(&world.state, KEY), ready);
    // A record that is not ready is not used, and no stage goes on.
    let world = World::new("switched-reuse-only-building");
    let mut saved = world.ready();
    saved["status"] = json!("building");
    let built = world.calls().len();
    let mut record = saved.clone();
    assert_eq!(world.reuse(&mut record, SELECTED), Stages::Done);
    assert!(record.is_null(), "{record}");
    assert_eq!(world.calls().len(), built);
    // A copy that differs from the record is not used. The saved record then starts over
    // at the next call that builds, under a new name.
    let world = World::new("switched-reuse-only-copy");
    let ready = world.ready();
    let built = world.calls().len();
    fs::write(world.state.join("switched/src/source.rs"), "// other\n").unwrap();
    let mut record = load_record(&world.state, KEY);
    assert_eq!(world.reuse(&mut record, SELECTED), Stages::Done);
    assert!(record.is_null(), "{record}");
    assert_eq!(world.calls().len(), built);
    let saved = load_record(&world.state, KEY);
    assert_eq!(saved["status"], "building", "{saved}");
    let again = built_again(&world, saved, "a copy that differs from the record");
    assert_ne!(again["name"], ready["name"]);
    // A saved record whose inputs differ, or that has none, or whose switch folder is gone,
    // or whose mutants are not those of this call: nothing is used and nothing runs.
    let unused = |name: &str, change: &dyn Fn(&mut World, &mut Value)| {
        let mut world = World::new(name);
        let mut record = world.ready();
        change(&mut world, &mut record);
        let built = world.calls().len();
        assert_eq!(world.reuse(&mut record, SELECTED), Stages::Done, "{name}");
        assert!(record.is_null(), "{name}: {record}");
        assert_eq!(world.calls().len(), built, "{name}");
    };
    unused("switched-reuse-only-inputs", &|_, record| {
        record["inputs"] = json!("0".repeat(64));
    });
    unused("switched-reuse-only-old", &|_, record| {
        record.as_object_mut().unwrap().remove("inputs");
    });
    unused("switched-reuse-only-key", &|_, record| {
        record["key"] = json!("other-key");
    });
    unused("switched-reuse-only-folder", &|world, record| {
        fs::remove_dir_all(world.state.join("switched").join(name_of(record))).unwrap();
    });
    unused("switched-reuse-only-mutants", &|world, _| {
        world.mutants.pop();
    });
    // A new test source in the tree: other inputs, and a copy without that file.
    let world = World::new("switched-reuse-only-tree");
    world.ready();
    let built = world.calls().len();
    fs::write(world.top.join("added_test.rs"), "// a test\n").unwrap();
    let mut record = load_record(&world.state, KEY);
    assert_eq!(world.reuse(&mut record, SELECTED), Stages::Done);
    assert!(record.is_null(), "{record}");
    assert_eq!(world.calls().len(), built);
}

#[test]
fn a_reply_without_switched_looks_for_a_saved_build_only_where_it_can_be() {
    let world = World::new("switched-saved-folder");
    let folder = one_off_switched(&world.top).unwrap();
    // No saved record: no folder to use.
    assert_eq!(saved_switched(&world.top, &Value::Null), None);
    // A saved record of the one-off key is used only when the request does not name
    // `switched`.
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("switched.json"),
        json!({"key": "one-off", "status": "ready"}).to_string(),
    )
    .unwrap();
    assert_eq!(
        saved_switched(&world.top, &Value::Null),
        Some(folder.clone())
    );
    assert_eq!(saved_switched(&world.top, &json!(false)), None);
    // A folder that cannot be worked out holds no saved build, and is no error: a
    // repository at the root of the file system, or one whose path does not resolve.
    assert_eq!(saved_switched(Path::new("/"), &Value::Null), None);
    assert_eq!(
        saved_switched(&world.top.join("missing"), &Value::Null),
        None
    );
    assert!(one_off_switched(Path::new("/")).is_err());
    fs::remove_dir_all(&folder).unwrap();
}
