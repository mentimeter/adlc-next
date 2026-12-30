//! Automatic updates: the decision at `start`, the notice that the next `start` shows once, and
//! the install with fake `gh` and core programs.
use super::*;
use crate::release_advisories::{Advisory, Kind, Published};
use crate::testutil;
use crate::update::test_hooks;
use crate::update_settings::UpdateSettings;

const HOUR: i64 = 3600;
/// The publish time of the newest release in the tables.
const PUBLISHED: i64 = 1_797_595_200;

fn release(version: &str, published: i64) -> Published {
    Published {
        tag: format!("v{version}"),
        version: version.into(),
        published: Some(published),
        notes: None,
    }
}

fn bad(versions: &[&str], fixed_in: Option<&str>) -> Advisory {
    Advisory {
        id: "bad".into(),
        kind: Kind::Bad {
            versions: versions.iter().map(|v| (*v).into()).collect(),
            fixed_in: fixed_in.map(Into::into),
        },
        summary: "S.".into(),
        link: None,
    }
}

fn minimum(version: &str) -> Advisory {
    Advisory {
        id: "minimum".into(),
        kind: Kind::Minimum {
            version: version.into(),
        },
        summary: "S.".into(),
        link: None,
    }
}

#[test]
fn the_decision_follows_the_settings_the_wait_and_the_advisories() {
    let releases = [
        release("0.3.0", PUBLISHED),
        release("0.2.1", PUBLISHED - 48 * HOUR),
        release("0.2.0", PUBLISHED - 96 * HOUR),
    ];
    let after_wait = PUBLISHED + 2 * HOUR;
    let in_wait = PUBLISHED + HOUR;
    let on = UpdateSettings {
        auto: Some(true),
        ..UpdateSettings::default()
    };
    let install = |tag: &str| Decision::Install(tag.into());
    // (name, repository settings, personal update.auto, release build, refused, core, now,
    //  advisories, last failure, decision)
    type Row<'a> = (
        &'a str,
        UpdateSettings,
        Option<bool>,
        bool,
        bool,
        &'a str,
        i64,
        Vec<Advisory>,
        Option<(&'a str, i64)>,
        Decision,
    );
    let rows: Vec<Row> = vec![
        (
            "off by default",
            UpdateSettings::default(),
            None,
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            None,
            Decision::Off,
        ),
        (
            "on",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            None,
            install("v0.3.0"),
        ),
        (
            "personal on",
            UpdateSettings::default(),
            Some(true),
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            None,
            install("v0.3.0"),
        ),
        (
            "personal off",
            on.clone(),
            Some(false),
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            None,
            Decision::Off,
        ),
        (
            "locked on over personal off",
            UpdateSettings {
                lock: true,
                ..on.clone()
            },
            Some(false),
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            None,
            install("v0.3.0"),
        ),
        (
            "locked off over personal on",
            UpdateSettings {
                auto: Some(false),
                lock: true,
                ..UpdateSettings::default()
            },
            Some(true),
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            None,
            Decision::Off,
        ),
        (
            "wait",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            in_wait,
            vec![],
            None,
            Decision::Wait("v0.3.0".into()),
        ),
        (
            "no wait with waitHours 0",
            UpdateSettings {
                wait_hours: 0,
                ..on.clone()
            },
            None,
            true,
            false,
            "0.2.0",
            PUBLISHED,
            vec![],
            None,
            install("v0.3.0"),
        ),
        (
            "urgent fixedIn",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            in_wait,
            vec![bad(&["0.2.0"], Some("0.3.0"))],
            None,
            install("v0.3.0"),
        ),
        (
            "fixedIn another release still waits",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            in_wait,
            vec![bad(&["0.2.0"], Some("0.2.1"))],
            None,
            Decision::Wait("v0.3.0".into()),
        ),
        (
            "below a minimum",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            in_wait,
            vec![minimum("0.2.1")],
            None,
            install("v0.3.0"),
        ),
        (
            "bad target skipped",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            after_wait,
            vec![bad(&["0.3.0"], None)],
            None,
            install("v0.2.1"),
        ),
        (
            "every newer release bad",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            after_wait,
            vec![bad(&["0.2.0", "0.2.1", "0.3.0"], None)],
            None,
            Decision::NoTarget,
        ),
        (
            "never older",
            on.clone(),
            None,
            true,
            false,
            "0.4.0",
            after_wait,
            vec![],
            None,
            Decision::NoTarget,
        ),
        (
            "failure backoff",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            Some(("v0.3.0", after_wait - 6 * HOUR + 1)),
            Decision::Backoff("v0.3.0".into()),
        ),
        (
            "after the backoff",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            Some(("v0.3.0", after_wait - 6 * HOUR)),
            install("v0.3.0"),
        ),
        (
            "a failure of another release",
            on.clone(),
            None,
            true,
            false,
            "0.2.0",
            after_wait,
            vec![],
            Some(("v0.2.1", after_wait)),
            install("v0.3.0"),
        ),
        (
            "branch build",
            on.clone(),
            Some(true),
            false,
            false,
            "0.2.0",
            after_wait,
            vec![],
            None,
            Decision::Never,
        ),
        (
            "eval, npm, a link or cargo",
            on,
            Some(true),
            true,
            true,
            "0.2.0",
            after_wait,
            vec![],
            None,
            Decision::Never,
        ),
    ];
    for (
        name,
        settings,
        personal,
        release_build,
        refused,
        core,
        now,
        advisories,
        failed,
        decision,
    ) in rows
    {
        let facts = Facts {
            on: settings.auto_on(personal),
            release_build,
            refused,
            core: core.into(),
            now,
            wait_hours: settings.wait_hours,
        };
        assert_eq!(
            decide(&facts, &releases, &advisories, failed),
            decision,
            "{name}"
        );
    }
    // Rows with other releases: (name, releases, core, advisories, last failure, decision)
    let facts = |core: &str| Facts {
        on: true,
        release_build: true,
        refused: false,
        core: core.into(),
        now: after_wait,
        wait_hours: 2,
    };
    let unpublished = Published {
        published: None,
        ..release("0.3.0", 0)
    };
    type Other<'a> = (
        &'a str,
        Vec<Published>,
        &'a str,
        Vec<Advisory>,
        Option<(&'a str, i64)>,
        Decision,
    );
    let rows: Vec<Other> = vec![
        (
            "no publish time waits",
            vec![unpublished],
            "0.2.0",
            vec![],
            None,
            Decision::Wait("v0.3.0".into()),
        ),
        (
            "a minimum above the newest release",
            vec![release("0.3.0", PUBLISHED)],
            "0.3.0",
            vec![minimum("0.4.0")],
            None,
            Decision::NoTarget,
        ),
        (
            "a failure time far in the past",
            vec![release("0.3.0", PUBLISHED)],
            "0.2.0",
            vec![],
            Some(("v0.3.0", i64::MIN)),
            install("v0.3.0"),
        ),
    ];
    for (name, releases, core, advisories, failed, decision) in rows {
        assert_eq!(
            decide(&facts(core), &releases, &advisories, failed),
            decision,
            "{name}"
        );
    }
}

#[test]
fn the_next_start_says_once_what_happened() {
    let installed = |said| Some(("v0.3.0".to_owned(), Some("Faster review.".to_owned()), said));
    let failed = |said| Some(("v0.3.0".to_owned(), 1, "gh failed.".to_owned(), said));
    // (name, state, running core, words of the notice or none)
    let rows: [(&str, State, &str, Option<&str>); 5] = [
        (
            "installed",
            State {
                installed: installed(false),
                failed: None,
            },
            "0.3.0",
            Some("Updated to v0.3.0. Faster review."),
        ),
        (
            "installed and said",
            State {
                installed: installed(true),
                failed: None,
            },
            "0.3.0",
            None,
        ),
        (
            "installed, but another core runs",
            State {
                installed: installed(false),
                failed: None,
            },
            "0.2.0",
            None,
        ),
        (
            "failed",
            State {
                installed: None,
                failed: failed(false),
            },
            "0.2.0",
            Some("The automatic update to v0.3.0 failed: gh failed. This core stays installed"),
        ),
        (
            "failed and said",
            State {
                installed: None,
                failed: failed(true),
            },
            "0.2.0",
            None,
        ),
    ];
    let scratch = testutil::temp_dir("auto-update-notice");
    let file = scratch.join("auto-update.json");
    for (name, state, core, words) in rows {
        state.write(&file);
        let (notice, after) = State::read(&file).notice(core);
        match words {
            Some(words) => assert!(
                notice.as_deref().is_some_and(|text| text.contains(words)),
                "{name}: {notice:?}"
            ),
            None => assert_eq!(notice, None, "{name}"),
        }
        // Said once: the state after the notice says nothing more.
        assert_eq!(after.clone().notice(core).0, None, "{name}");
        after.write(&file);
        assert_eq!(State::read(&file), after, "{name}");
    }
}

#[test]
fn only_a_run_that_goes_back_or_is_refused_holds_an_update_back() {
    for (name, runs, held) in [
        ("none", json!([]), false),
        (
            "same and carry",
            json!([{"run":"R-1","result":"same"},{"run":"R-2","result":"carry"}]),
            false,
        ),
        (
            "back",
            json!([{"run":"R-1","result":"back","step":"build"}]),
            true,
        ),
        ("refuse", json!([{"run":"R-1","result":"refuse"}]), true),
        ("not an array", json!({"result":"refuse"}), false),
    ] {
        assert_eq!(crate::update_preview::holds_back(&runs), held, "{name}");
    }
}

/// A fake installed adlc-next of version 0.1.0 and a release v0.2.0 with a raw download, its
/// checksum and a fake `gh` that only the install's own tool list names.
///
/// - The new binary fails doctor when `doctor-fail` exists. The old one writes `old-doctor` when
///   its doctor runs.
/// - The new binary answers `__open-runs` from `open-runs.json`, fails when `open-runs-fail`
///   exists and prints no JSON when `open-runs-bad` exists.
/// - `gh` hangs when `hang` exists, and fails a download when `offline` exists.
struct Fixture {
    _outside: testutil::Scratch,
    fix: PathBuf,
    exe: PathBuf,
    /// The SHA-256 of the installed binary when the fixture was made.
    expected: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        test_hooks::set_exe(None);
    }
}

fn core_script(version: &str, fix: &Path) -> String {
    format!(
        r#"#!/bin/sh
FIX='{fix}'
case "$1" in
--version) echo "adlc-next {version}";;
doctor)
  if [ '{version}' = 0.1.0 ]; then : > "$FIX/old-doctor"; fi
  if [ '{version}' = 0.2.0 ] && [ -e "$FIX/doctor-fail" ]; then echo 'the plugin pin is wrong'; exit 1; fi
  echo ok;;
__open-runs)
  if [ -e "$FIX/open-runs-fail" ]; then exit 1; fi
  if [ -e "$FIX/open-runs-bad" ]; then echo 'not json'; exit 0; fi
  if [ -f "$FIX/open-runs.json" ]; then cat "$FIX/open-runs.json"; else echo '[]'; fi;;
esac
"#,
        fix = fix.display()
    )
}

fn fixture(label: &str) -> Option<Fixture> {
    let Some(platform) = update::platform().filter(|_| cfg!(unix)) else {
        eprintln!(
            "Skipping {label}: the fake programs need a Unix computer with a release target."
        );
        return None;
    };
    let outside = testutil::temp_dir(label);
    let fix = outside.to_path_buf();
    std::fs::create_dir_all(fix.join("assets")).unwrap();
    std::fs::create_dir_all(fix.join("bin")).unwrap();
    let exe = fix.join("bin/adlc-next");
    testutil::write_executable(&exe, &core_script("0.1.0", &fix), 0o755);
    let asset = format!("adlc-next-0.2.0-{platform}");
    testutil::write_executable(
        &fix.join("assets").join(&asset),
        &core_script("0.2.0", &fix),
        0o644,
    );
    let sum = update::sha256_file(&fix.join("assets").join(&asset))
        .ok()
        .unwrap();
    std::fs::write(fix.join("assets/SHA256SUMS"), format!("{sum}  {asset}\n")).unwrap();
    std::fs::write(
        fix.join("release-v0.2.0.json"),
        json!({"tag_name":"v0.2.0","draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z","assets":[{"name":asset},{"name":"SHA256SUMS"}]}).to_string(),
    )
    .unwrap();
    let gh = format!(
        r#"#!/bin/sh
FIX='{fix}'
if [ -e "$FIX/hang" ]; then exec sleep 30; fi
if [ "$1" = api ]; then
  f="$FIX/release-${{2##*/}}.json"
  if [ -f "$f" ]; then cat "$f"; exit 0; fi
  echo "HTTP 404: Not Found" >&2; exit 1
fi
if [ "$1" = release ] && [ "$2" = download ]; then
  if [ -e "$FIX/offline" ]; then echo "error connecting to api.github.com" >&2; exit 1; fi
  shift 3; dir=
  while [ $# -gt 0 ]; do
    case "$1" in
      --dir) dir=$2; shift 2;;
      --pattern) cp "$FIX/assets/$2" "$dir/$2" || exit 1; shift 2;;
      *) shift;;
    esac
  done
  exit 0
fi
exit 1
"#,
        fix = fix.display()
    );
    // The fake `gh` is not on PATH and not a test hook: only the install's tool list names it.
    testutil::write_executable(&fix.join("gh"), &gh, 0o755);
    let exe = exe.canonicalize().unwrap();
    test_hooks::set_exe(Some(exe.clone()));
    let expected = update::sha256_file(&exe).ok().unwrap();
    Some(Fixture {
        _outside: outside,
        fix,
        exe,
        expected,
    })
}

impl Fixture {
    fn tools(&self) -> Result<Vec<(&'static str, PathBuf)>, Failure> {
        if self.fix.join("no-tools").exists() {
            return Err(Failure::new(
                "Cannot find gh outside the checkout.",
                "Install gh.",
            ));
        }
        Ok(vec![
            ("gh", self.fix.join("gh")),
            ("tar", PathBuf::from("/usr/bin/tar")),
        ])
    }

    fn install_as(&self, core: &str, now: i64) -> Done {
        let tools = || self.tools();
        let limit = if self.fix.join("hang").exists() {
            Duration::ZERO
        } else {
            TOOL_LIMIT
        };
        Install {
            tag: "v0.2.0",
            core,
            exe: &self.exe,
            expected: &self.expected,
            repo: &self.fix,
            state: &self.fix.join("state/auto-update.json"),
            now,
            notes: Some("Faster review.".into()),
            tools: &tools,
            limit,
        }
        .run()
    }

    fn install(&self, now: i64) -> Done {
        self.install_as("0.1.0", now)
    }

    fn installed(&self) -> String {
        update::check_version(&self.exe, None).ok().unwrap()
    }

    fn state(&self) -> State {
        State::read(&self.fix.join("state/auto-update.json"))
    }
}

/// A file that a row writes in the fixture folder.
fn touch(name: &'static str) -> impl Fn(&Fixture) {
    move |f: &Fixture| std::fs::write(f.fix.join(name), "").unwrap()
}

#[test]
fn an_install_replaces_the_core_or_keeps_it_and_waits() {
    let checksum = |f: &Fixture| {
        std::fs::write(
            f.fix.join("assets/SHA256SUMS"),
            format!("{}  x\n", "0".repeat(64)),
        )
        .unwrap()
    };
    let refused = |f: &Fixture| {
        std::fs::write(
            f.fix.join("open-runs.json"),
            json!([{"run":"R-1","result":"refuse"}]).to_string(),
        )
        .unwrap()
    };
    let back = |f: &Fixture| {
        std::fs::write(
            f.fix.join("open-runs.json"),
            json!([{"run":"R-1","result":"back","step":"build"}]).to_string(),
        )
        .unwrap()
    };
    // Another install put a newer binary in place after `start` decided.
    let replaced = |f: &Fixture| {
        testutil::write_executable(&f.exe, &core_script("0.3.0", &f.fix), 0o755);
    };
    let (offline, doctor, preview_fails, preview_bad, hang, no_tools) = (
        touch("offline"),
        touch("doctor-fail"),
        touch("open-runs-fail"),
        touch("open-runs-bad"),
        touch("hang"),
        touch("no-tools"),
    );
    // (name, set-up, result, the words of a failure, installed binary after, the old doctor ran)
    type Row<'a> = (
        &'a str,
        &'a dyn Fn(&Fixture),
        &'a str,
        &'a str,
        &'a str,
        bool,
    );
    let rows: [Row; 11] = [
        // Only the tool list names the fake `gh`: without the pin, `gh` on PATH would run.
        (
            "success",
            &|_| {},
            "installed",
            "",
            "adlc-next 0.2.0",
            false,
        ),
        (
            "checksum mismatch",
            &checksum,
            "failed",
            "",
            "adlc-next 0.1.0",
            false,
        ),
        ("offline", &offline, "failed", "", "adlc-next 0.1.0", false),
        (
            "doctor fails, the old core comes back",
            &doctor,
            "failed",
            "The old core is back.",
            "adlc-next 0.1.0",
            true,
        ),
        (
            "an open run is refused",
            &refused,
            "skipped",
            "",
            "adlc-next 0.1.0",
            false,
        ),
        (
            "an open run goes back",
            &back,
            "skipped",
            "",
            "adlc-next 0.1.0",
            false,
        ),
        (
            "the preview fails",
            &preview_fails,
            "skipped",
            "",
            "adlc-next 0.1.0",
            false,
        ),
        (
            "the preview prints no JSON",
            &preview_bad,
            "skipped",
            "",
            "adlc-next 0.1.0",
            false,
        ),
        (
            "another install replaced the binary",
            &replaced,
            "skipped",
            "",
            "adlc-next 0.3.0",
            false,
        ),
        (
            "gh hangs",
            &hang,
            "failed",
            "did not finish within",
            "adlc-next 0.1.0",
            false,
        ),
        (
            "no trusted gh",
            &no_tools,
            "failed",
            "Cannot find gh outside the checkout.",
            "adlc-next 0.1.0",
            false,
        ),
    ];
    for (name, set_up, result, words, after, old_doctor) in rows {
        let Some(f) = fixture(&format!("auto-update-{}", name.replace([' ', ','], "-"))) else {
            return;
        };
        set_up(&f);
        let done = f.install(PUBLISHED);
        let got = match &done {
            Done::Installed => "installed",
            Done::Failed(why) => {
                assert!(why.contains(words), "{name}: {why}");
                "failed"
            }
            Done::Skipped(_) => "skipped",
        };
        assert_eq!(got, result, "{name}: {done:?}");
        assert_eq!(f.installed(), after, "{name}");
        assert_eq!(f.fix.join("old-doctor").exists(), old_doctor, "{name}");
        let state = f.state();
        let failure = result == "failed";
        assert_eq!(state.failed.is_some(), failure, "{name}: {state:?}");
        if result == "installed" {
            assert_eq!(
                state.installed,
                Some(("v0.2.0".into(), Some("Faster review.".into()), false)),
                "{name}"
            );
        }
        if failure {
            // The same target waits 6 hours, then tries again.
            assert_eq!(
                f.install(PUBLISHED + BACKOFF_SECONDS - 1),
                Done::Skipped("failed recently"),
                "{name}"
            );
            assert_ne!(
                f.install(PUBLISHED + BACKOFF_SECONDS),
                Done::Skipped("failed recently"),
                "{name}"
            );
        }
    }
}

#[test]
fn a_held_lock_or_an_older_release_changes_nothing() {
    let Some(f) = fixture("auto-update-lock") else {
        return;
    };
    let lock = UpdateLock::take(&f.exe).ok().unwrap();
    assert_eq!(f.install(PUBLISHED), Done::Skipped("another install runs"));
    drop(lock);
    assert_eq!(f.install_as("0.2.0", PUBLISHED), Done::Skipped("not newer"));
    assert_eq!(f.installed(), "adlc-next 0.1.0");
    assert_eq!(f.state(), State::default());
}

#[test]
fn the_tools_come_only_from_trusted_folders_outside_the_checkout() {
    if !cfg!(unix) {
        return;
    }
    let repo = testutil::temp_repo("auto-update-tools-repo");
    let outside = testutil::temp_dir("auto-update-tools-outside");
    let inside = repo.join("bin");
    std::fs::create_dir_all(&inside).unwrap();
    for folder in [&inside, &outside.to_path_buf()] {
        for name in ["gh", "tar"] {
            testutil::write_executable(&folder.join(name), "#!/bin/sh\nexit 0\n", 0o755);
        }
    }
    let outside = outside.canonicalize().unwrap();
    let explicit = outside.join("gh");
    // (name, PATH folders, ADLC_NEXT_GH, the folder of gh and tar, or none)
    type Row<'a> = (&'a str, Vec<PathBuf>, Option<&'a Path>, Option<PathBuf>);
    let rows: [Row; 4] = [
        (
            "the checkout's folder is skipped",
            vec![inside.clone(), outside.clone()],
            None,
            Some(outside.clone()),
        ),
        (
            "a relative folder is skipped",
            vec![PathBuf::from("bin"), outside.clone()],
            None,
            Some(outside.clone()),
        ),
        (
            "only the checkout's folder",
            vec![inside.clone()],
            None,
            None,
        ),
        (
            "ADLC_NEXT_GH names gh",
            vec![outside.clone()],
            Some(&explicit),
            Some(outside.clone()),
        ),
    ];
    for (name, paths, explicit, folder) in rows {
        let found = resolve_tools(&repo, paths, explicit);
        match folder {
            Some(folder) => {
                let found = found.unwrap_or_else(|failure| panic!("{name}: {}", failure.message));
                assert_eq!(
                    found,
                    vec![("gh", folder.join("gh")), ("tar", folder.join("tar"))],
                    "{name}"
                );
            }
            None => assert!(found.is_err(), "{name}"),
        }
    }
}

#[test]
fn only_a_process_that_update_accepts_updates_itself() {
    let accepted = Process {
        check_allowed: true,
        eval: false,
        unix: true,
        named_core: true,
        npm: false,
    };
    // (name, process, refused)
    let rows = [
        ("accepted", accepted, false),
        (
            "empty ADLC_NEXT_REPOS or cargo",
            Process {
                check_allowed: false,
                ..accepted
            },
            true,
        ),
        (
            "eval",
            Process {
                eval: true,
                ..accepted
            },
            true,
        ),
        (
            "not macOS or Linux",
            Process {
                unix: false,
                ..accepted
            },
            true,
        ),
        (
            "a link of another name",
            Process {
                named_core: false,
                ..accepted
            },
            true,
        ),
        (
            "npm",
            Process {
                npm: true,
                ..accepted
            },
            true,
        ),
    ];
    for (name, process, refused) in rows {
        assert_eq!(process.refused(), refused, "{name}");
    }
}
