//! The owner's page-confirmed install of a release, the main branch, another branch, a pull request or a
//! local clone, with fake `gh`, `cargo` and installed core programs.
use crate::update::test_hooks;
use crate::{engine::Engine, steps, testutil};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const MAIN: &str = "1111111111111111111111111111111111111111";
const MOVED: &str = "2222222222222222222222222222222222222222";
const BRANCH: &str = "3333333333333333333333333333333333333333";
const PR_HEAD: &str = "4444444444444444444444444444444444444444";
const FORK_HEAD: &str = "5555555555555555555555555555555555555555";

struct Fixture {
    _scratch: testutil::Scratch,
    _settings: crate::settings::TestSettingsGuard,
    top: PathBuf,
    fix: PathBuf,
    exe: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        test_hooks::set_exe(None);
    }
}

fn core_script(version_line: &str, fix: &Path) -> String {
    format!(
        "#!/bin/sh\ncase \"$1\" in\n--version) echo \"{version_line}\";;\ndoctor) if [ -e '{fix}/doctor-fail' ]; then echo 'the plugin pin is wrong'; exit 1; fi; echo ok;;\nesac\n",
        fix = fix.display()
    )
}

fn asset_name(version: &str) -> String {
    format!(
        "adlc-next-{version}-{}",
        crate::update::platform().expect("fixture_at skips a computer without a release target")
    )
}

fn release_json(version: &str) -> Value {
    json!({"tag_name":format!("v{version}"),"draft":false,"prerelease":false,"published_at":"2026-11-01T00:00:00Z","assets":[{"name":asset_name(version)},{"name":"SHA256SUMS"}]})
}

fn fixture(label: &str) -> Option<Fixture> {
    fixture_at(label, &["bin"])
}

/// What stops the fixture on this computer, or `None` when it can run. The fake core, `gh` and
/// `cargo` are `/bin/sh` scripts, and a release names its download by the computer's release target.
fn unsupported(unix: bool, platform: Option<&str>) -> Option<&'static str> {
    if !unix {
        Some(
            "its fake core, `gh` and `cargo` are `/bin/sh` scripts, which only a Unix computer runs",
        )
    } else if platform.is_none() {
        Some("adlc-next has no release download for this kind of computer")
    } else {
        None
    }
}

/// The fixture, or `None` after it printed the reason that this computer cannot run it. The caller
/// then returns. [`release_asset_refuses_a_computer_without_a_release_target`] covers such a computer.
fn fixture_at(label: &str, install: &[&str]) -> Option<Fixture> {
    if let Some(reason) = unsupported(cfg!(unix), crate::update::platform()) {
        eprintln!("Skipping the update-core test {label}: {reason}.");
        return None;
    }
    let scratch = testutil::temp_repo(label);
    let top = scratch.to_path_buf();
    let settings = crate::settings::test_settings(&top.join("personal-settings.json"));
    // The fake programs live outside the working tree, like an installed core.
    let outside = testutil::temp_dir(&format!("{label}-outside"));
    let fix = outside.to_path_buf();
    std::mem::forget(outside);
    std::fs::create_dir_all(fix.join("assets")).unwrap();
    let mut folder = fix.clone();
    for part in install {
        folder.push(part);
    }
    std::fs::create_dir_all(&folder).unwrap();
    let exe = folder.join("adlc-next");
    testutil::write_executable(&exe, &core_script("adlc-next 0.1.0", &fix), 0o755);
    // A release v0.2.0 with a raw download and its checksum.
    let asset = fix.join("assets").join(asset_name("0.2.0"));
    testutil::write_executable(&asset, &core_script("adlc-next 0.2.0", &fix), 0o644);
    // An older release v0.0.9 with its download too.
    let older = fix.join("assets").join(asset_name("0.0.9"));
    testutil::write_executable(&older, &core_script("adlc-next 0.0.9", &fix), 0o644);
    write_sums(&fix);
    for version in ["0.2.0", "0.1.0", "0.0.9"] {
        std::fs::write(
            fix.join(format!("release-v{version}.json")),
            release_json(version).to_string(),
        )
        .unwrap();
    }
    std::fs::write(
        fix.join("releases.json"),
        json!([release_json("0.2.0"), release_json("0.1.0")]).to_string(),
    )
    .unwrap();
    set_main(&fix, MAIN);
    set_commit(&fix, "try", BRANCH);
    set_commit(&fix, PR_HEAD, PR_HEAD);
    set_pull(&fix, 7, PR_HEAD, "feat/pr", crate::build_info::REPOSITORY);
    set_pull(&fix, 8, FORK_HEAD, "main", "someone/adlc-next");
    let gh = format!(
        r#"#!/bin/sh
FIX='{fix}'
echo "$*" >> "$FIX/gh.log"
if [ "$1" = api ]; then
  case "$2" in
    */releases/tags/*) f="$FIX/release-${{2##*/}}.json"; if [ -f "$f" ]; then cat "$f"; exit 0; fi; echo "HTTP 404: Not Found" >&2; exit 1;;
    */releases\?per_page=20) cat "$FIX/releases.json"; exit 0;;
    */commits/main) cat "$FIX/commit-main.json"; exit 0;;
    */commits/*) f="$FIX/commits-${{2##*/}}.json"; if [ -f "$f" ]; then cat "$f"; exit 0; fi; echo "HTTP 404: Not Found" >&2; exit 1;;
    */pulls/*) f="$FIX/pulls-${{2##*/}}.json"; if [ -f "$f" ]; then cat "$f"; exit 0; fi; echo "HTTP 404: Not Found" >&2; exit 1;;
  esac
  exit 1
fi
if [ "$1" = release ] && [ "$2" = download ]; then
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
    testutil::write_executable(&fix.join("gh"), &gh, 0o755);
    let cargo = format!(
        r#"#!/bin/sh
FIX='{fix}'
if [ "$1" = --version ]; then exit 0; fi
echo "$*" > "$FIX/cargo.args"
{{ echo "pwd=$(pwd -P)"; echo "wrapper=${{RUSTC_WRAPPER:-none}}"; echo "home=$(cd "$CARGO_HOME" && pwd -P)"; echo "toolchain=$RUSTUP_TOOLCHAIN"; }} > "$FIX/cargo.env"
if [ -e "$FIX/build-fail" ]; then echo "error: could not compile adlc-core"; exit 101; fi
root=
while [ $# -gt 0 ]; do if [ "$1" = --root ]; then root=$2; fi; shift; done
mkdir -p "$root/bin"
short=$(echo "$ADLC_BUILD_COMMIT" | cut -c1-8)
printf '#!/bin/sh\ncase "$1" in --version) echo "adlc-next 0.3.0 (%s %s, 2026-01-01 00:00 UTC)";; doctor) exit 0;; esac\n' "$ADLC_BUILD_BRANCH" "$short" > "$root/bin/adlc-next"
chmod 755 "$root/bin/adlc-next"
"#,
        fix = fix.display()
    );
    testutil::write_executable(&fix.join("cargo"), &cargo, 0o755);
    test_hooks::set_program("gh", fix.join("gh"));
    test_hooks::set_program("cargo", fix.join("cargo"));
    test_hooks::set_exe(Some(exe.canonicalize().unwrap()));
    let f = Fixture {
        _scratch: scratch,
        _settings: settings,
        top,
        fix,
        exe: exe.canonicalize().unwrap(),
    };
    // The adapter reports a root session on its first tool call.
    let root = f.tool("owner", "read", json!({"filePath":"README.md"}));
    assert_eq!(root["ok"], true, "{root}");
    Some(f)
}

fn write_sums(fix: &Path) {
    let mut sums = String::new();
    for version in ["0.2.0", "0.0.9"] {
        let name = asset_name(version);
        let path = fix.join("assets").join(&name);
        if let Ok(sum) = crate::update::sha256_file(&path) {
            sums.push_str(&format!("{sum}  {name}\n"));
        }
    }
    std::fs::write(fix.join("assets/SHA256SUMS"), sums).unwrap();
}

fn set_main(fix: &Path, sha: &str) {
    std::fs::write(
        fix.join("commit-main.json"),
        json!({"sha":sha,"commit":{"committer":{"date":"2026-11-30T10:00:00Z"}}}).to_string(),
    )
    .unwrap();
}

/// The commit that `gh api .../commits/<name>` returns. `name` is the last part of a branch name, or a commit.
fn set_commit(fix: &Path, name: &str, sha: &str) {
    std::fs::write(
        fix.join(format!("commits-{name}.json")),
        json!({"sha":sha,"commit":{"committer":{"date":"2026-11-30T10:00:00Z"}}}).to_string(),
    )
    .unwrap();
}

fn set_pull(fix: &Path, number: u64, head: &str, branch: &str, repository: &str) {
    std::fs::write(
        fix.join(format!("pulls-{number}.json")),
        json!({"number":number,"head":{"sha":head,"ref":branch,"repo":{"full_name":repository}}})
            .to_string(),
    )
    .unwrap();
}

impl Fixture {
    fn engine(&self) -> Engine {
        Engine::new(self.top.clone(), steps::stubs())
    }

    fn tool(&self, session: &str, tool: &str, args: Value) -> Value {
        self.engine().handle(&json!({"op":"tool-before","session":session,"tool":tool,"args":args,"parentSession":null}))
    }

    fn ask(&self, params: Value) -> Value {
        testutil::serve_once(
            &self.engine(),
            &json!({"op":"confirm","session":"owner","kind":super::KIND,"params":params,"reason":"The owner wants the new core."}),
        )
    }

    fn click_as(&self, session: &str, prompt: &Value, button: &str) -> Value {
        let repo = crate::git::discover(&self.top).unwrap();
        crate::confirm::chat(
            &repo,
            &json!({"session":session,"tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":button},"nonces":[prompt["forward"]]}),
        )
    }

    fn click(&self, prompt: &Value, button: &str) -> Value {
        self.click_as("owner", prompt, button)
    }

    fn installed(&self) -> String {
        crate::update::check_version(&self.exe, None).ok().unwrap()
    }
}

fn shown(prompt: &Value) -> String {
    prompt["confirmPrompt"]["args"]["questions"][0]["question"]
        .as_str()
        .unwrap_or_else(|| panic!("{prompt}"))
        .to_owned()
}

#[test]
fn a_release_installs_only_from_the_exact_page_and_once() {
    let Some(f) = fixture("core-update-release") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let text = shown(&prompt);
    let sum = crate::update::sha256_file(&f.fix.join("assets").join(asset_name("0.2.0")))
        .ok()
        .unwrap();
    for part in [
        format!("Executable: {}\n", f.exe.display()),
        "Installed now: adlc-next 0.1.0\n".to_owned(),
        "New core: release v0.2.0 (stable), version 0.2.0\n".to_owned(),
        format!("SHA-256 of the download: {sum}\n"),
        "Reason given by the agent, not checked by the core: The owner wants the new core.\n"
            .to_owned(),
        crate::update::RESTART_NOTICE.to_owned(),
    ] {
        assert!(text.contains(&part), "{part}\n---\n{text}");
    }
    assert!(
        prompt["instruction"]
            .as_str()
            .unwrap()
            .contains("call the question tool with confirmPrompt.args unchanged"),
        "{prompt}"
    );
    // Asking installs nothing.
    assert_eq!(f.installed(), "adlc-next 0.1.0");
    // A question form without the forwarded nonce, an agent relay and an unrelated session do not confirm.
    let repo = crate::git::discover(&f.top).unwrap();
    let form = |nonce: &Value| {
        crate::approve::chat(
            &repo,
            &json!({"session":"owner","tool":"question","input":prompt["confirmPrompt"]["args"],"answers":[[super::YES]],"nonces":[nonce]}),
        )
    };
    let unforwarded = form(&json!("not-the-nonce"));
    assert!(
        unforwarded["text"]
            .as_str()
            .unwrap()
            .starts_with("Nothing was signed or confirmed"),
        "{unforwarded}"
    );
    let relay = f.engine().handle(
        &json!({"op":"confirm","session":"owner","kind":super::KIND,"reply":"yes, install it"}),
    );
    assert_eq!(relay["refusal"]["code"], "confirmation-kind", "{relay}");
    let other = f.click_as("someone-else", &prompt, super::YES);
    assert_eq!(other["refusal"]["code"], "confirmation-session", "{other}");
    let forged = crate::confirm::chat(
        &repo,
        &json!({"session":"owner","tool":"openchamber_render","input":prompt["confirmPage"],"data":{"button":super::YES},"nonces":["not-the-nonce"]}),
    );
    assert!(
        forged["text"]
            .as_str()
            .unwrap()
            .starts_with("Nothing was signed or confirmed"),
        "{forged}"
    );
    assert_eq!(f.installed(), "adlc-next 0.1.0");
    // The owner's choice on the core's question form, with the forwarded nonce, installs it.
    let done = form(&prompt["forward"]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["installed"], true, "{done}");
    assert_eq!(done["doctor"], "passed", "{done}");
    let said = done["text"].as_str().unwrap();
    assert!(said.contains("Installed adlc-next 0.2.0"), "{said}");
    assert!(said.contains(crate::update::RESTART_NOTICE), "{said}");
    assert_eq!(f.installed(), "adlc-next 0.2.0");
    // The confirmation acts once, on the form or on the page.
    assert_ne!(form(&prompt["forward"])["ok"], json!(true));
    let replay = f.click(&prompt, super::YES);
    assert_ne!(replay["ok"], json!(true), "{replay}");
}

#[test]
fn cancel_and_a_superseded_page_change_nothing() {
    let Some(f) = fixture("core-update-cancel") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    let cancelled = f.click(&prompt, super::NO);
    assert_eq!(
        cancelled["refusal"]["code"], "confirmation-cancelled",
        "{cancelled}"
    );
    assert_eq!(f.installed(), "adlc-next 0.1.0");
    let first = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    let second = f.ask(json!({"target":"main"}));
    assert_eq!(second["ok"], true, "{second}");
    let stale = f.click(&first, super::YES);
    assert_ne!(stale["ok"], json!(true), "{stale}");
    assert_eq!(f.installed(), "adlc-next 0.1.0");

    // Follow the update-core vector from a holder with no question UI to its leader's page.
    let vector = adlc_conformance::vectors::load("planning/owner-ask.jsonl")
        .unwrap()
        .into_iter()
        .find(|case| case.id() == "owner-ask.confirm-update-core")
        .unwrap();
    let linked = f.engine().handle(&json!({"op":"tool-before","session":"holder","parentSession":null,"leaderSession":"owner","tool":"read","args":{"filePath":"README.md"}}));
    assert_eq!(linked["ok"], true, "{linked}");
    let started = f
        .engine()
        .handle(&json!({"op":"start","session":"holder","request":"Add a note"}));
    assert_eq!(started["ok"], true, "{started}");
    let run = started["run"].as_str().unwrap();

    // The vector's empty params are not an executable update target. Use a committed local
    // clone, the fixture's fake executable and fake cargo; never ask gh for a release.
    let clone = testutil::temp_repo("core-update-leader-clone");
    std::fs::write(clone.join("note.txt"), "synthetic\n").unwrap();
    testutil::git(&clone, &["add", "note.txt"]).unwrap();
    testutil::git(&clone, &["commit", "-qm", "Add note"]).unwrap();
    let params = json!({"target":"local","path":clone.canonicalize().unwrap()});
    let real_exe = std::env::current_exe().unwrap().canonicalize().unwrap();
    assert_ne!(real_exe, f.exe);
    assert_eq!(crate::update::running_exe().unwrap(), f.exe);
    let real_before = crate::update::sha256_file(&real_exe).ok().unwrap();
    let fake_before = std::fs::read(&f.exe).unwrap();
    let gh_before = std::fs::read(f.fix.join("gh.log")).ok();
    let kind = vector.get("confirmation")["kind"].as_str().unwrap();
    let child = testutil::serve_once(
        &f.engine(),
        &json!({
            "op":"confirm","session":"holder","kind":kind,"params":params,
            "reason":"Confirm the action","capabilities":{"questions":false}
        }),
    );
    assert_eq!(child["ok"], true, "{child}");
    assert!(child.get("confirmPage").is_none(), "{child}");
    assert_eq!(child["ask"]["options"][1]["label"], super::NO, "{child}");
    let mut expected = vector.get("expect")["options"][1]["leaderCall"].clone();
    assert_eq!(expected["params"]["run"], "$run");
    assert_eq!(expected["params"]["kind"], "$kind");
    assert_eq!(expected["params"]["params"], "$params");
    expected["params"]["run"] = json!(run);
    expected["params"]["kind"] = json!(kind);
    expected["params"]["params"] = params.clone();
    let mut leader_call = child["ask"]["options"][1]["leaderCall"].clone();
    assert_eq!(leader_call, expected, "{}: {child}", vector.at());
    let action = leader_call
        .as_object_mut()
        .unwrap()
        .remove("action")
        .unwrap();
    leader_call["op"] = action;
    leader_call["session"] = json!("owner");

    // Empty vector params refuse before a page, rather than selecting an installed binary.
    let mut invalid = leader_call.clone();
    invalid["params"]["params"] = vector.get("confirmation")["params"].clone();
    let refused = testutil::serve_once(&f.engine(), &invalid);
    assert_eq!(refused["refusal"]["code"], "bad-request", "{refused}");
    assert!(refused.get("confirmPage").is_none(), "{refused}");

    let prompt = testutil::serve_once(&f.engine(), &leader_call);
    assert_eq!(prompt["ok"], true, "{prompt}");
    assert_eq!(prompt["ask"]["confirmKind"], kind, "{prompt}");
    assert!(prompt["forward"].is_string(), "{prompt}");
    let text = shown(&prompt);
    assert!(
        text.contains(&format!("Executable: {}\n", f.exe.display())),
        "{text}"
    );
    assert!(
        text.contains(&format!("Runs cargo: {}", f.fix.join("cargo").display())),
        "{text}"
    );
    let cancelled = f.click(&prompt, super::NO);
    assert_eq!(
        cancelled["refusal"]["code"], "confirmation-cancelled",
        "{cancelled}"
    );
    let replay = f.click(&prompt, super::NO);
    assert_ne!(
        replay["refusal"]["code"], "confirmation-cancelled",
        "{replay}"
    );
    assert_eq!(std::fs::read(&f.exe).unwrap(), fake_before);
    assert_eq!(
        crate::update::sha256_file(&real_exe).ok().unwrap(),
        real_before
    );
    assert_eq!(std::fs::read(f.fix.join("gh.log")).ok(), gh_before);
    assert!(!f.fix.join("cargo.args").exists());
}

#[test]
fn a_changed_download_does_not_install() {
    let Some(f) = fixture("core-update-changed-download") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    // The release now serves another binary with a matching checksum file.
    testutil::write_executable(
        &f.fix.join("assets").join(asset_name("0.2.0")),
        &format!("{}# other\n", core_script("adlc-next 0.2.0", &f.fix)),
        0o644,
    );
    write_sums(&f.fix);
    let refused = f.click(&prompt, super::YES);
    assert_eq!(refused["refusal"]["code"], "update-failed", "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .contains("as the page showed"),
        "{refused}"
    );
    assert_eq!(f.installed(), "adlc-next 0.1.0");
}

#[test]
fn a_bad_download_does_not_install() {
    let Some(f) = fixture("core-update-bad-download") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    // The download no longer matches the release's checksum file.
    std::fs::write(f.fix.join("assets").join(asset_name("0.2.0")), "broken").unwrap();
    let refused = f.click(&prompt, super::YES);
    assert_eq!(refused["refusal"]["code"], "update-failed", "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .contains("does not match its checksum"),
        "{refused}"
    );
    assert_eq!(f.installed(), "adlc-next 0.1.0");
}

#[test]
fn main_builds_the_shown_commit_even_when_main_moves() {
    let Some(f) = fixture("core-update-main") else {
        return;
    };
    let prompt = f.ask(json!({"target":"main"}));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let text = shown(&prompt);
    assert!(
        text.contains(&format!("a build of the main branch at commit {MAIN}")),
        "{text}"
    );
    assert!(
        text.contains("Warning: this is a branch build, not a release."),
        "{text}"
    );
    set_main(&f.fix, MOVED);
    let done = f.click(&prompt, super::YES);
    assert_eq!(done["ok"], true, "{done}");
    let args = std::fs::read_to_string(f.fix.join("cargo.args")).unwrap();
    assert!(args.contains(&format!("--rev {MAIN}")), "{args}");
    assert!(!args.contains(MOVED), "{args}");
    assert!(
        f.installed().contains("(main 11111111"),
        "{}",
        f.installed()
    );
}

#[test]
fn a_doctor_failure_says_the_new_core_is_installed() {
    let Some(f) = fixture("core-update-doctor-fail") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    std::fs::write(f.fix.join("doctor-fail"), "").unwrap();
    let refused = f.click(&prompt, super::YES);
    assert_eq!(
        refused["refusal"]["code"], "update-doctor-failed",
        "{refused}"
    );
    let text = refused["text"].as_str().unwrap();
    assert!(
        text.contains("The new core adlc-next 0.2.0 is installed"),
        "{text}"
    );
    assert!(text.contains("the plugin pin is wrong"), "{text}");
    assert!(text.contains(crate::update::RESTART_NOTICE), "{text}");
    assert_eq!(f.installed(), "adlc-next 0.2.0");
}

#[test]
fn a_core_changed_after_the_page_is_stale() {
    let Some(f) = fixture("core-update-stale-core") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    // Another install replaced the core after the page was shown.
    testutil::write_executable(&f.exe, &core_script("adlc-next 0.1.5", &f.fix), 0o755);
    let refused = f.click(&prompt, super::YES);
    assert_eq!(refused["refusal"]["code"], "update-stale", "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .contains("changed after the page was shown"),
        "{refused}"
    );
    assert_eq!(f.installed(), "adlc-next 0.1.5");
}

#[test]
fn a_running_install_blocks_a_second_one() {
    let Some(f) = fixture("core-update-parallel") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    let lock = crate::update::UpdateLock::take(&f.exe).ok().unwrap();
    let refused = f.click(&prompt, super::YES);
    assert_eq!(refused["refusal"]["code"], "update-failed", "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .contains("Another install of adlc-next"),
        "{refused}"
    );
    assert_eq!(f.installed(), "adlc-next 0.1.0");
    drop(lock);
}

#[test]
fn unsupported_targets_and_installs_refuse_before_a_page() {
    let Some(f) = fixture("core-update-refusals") else {
        return;
    };
    for (params, code) in [
        (json!({"target":"feature-branch"}), "bad-request"),
        (json!({"target":"main","tag":"v0.2.0"}), "bad-request"),
        (json!({"target":"release","tag":"main"}), "bad-request"),
        (
            json!({"target":"release","tag":"v0.2.0","executable":"/tmp/x"}),
            "bad-request",
        ),
        (json!({"target":"release","tag":"v0.1.0"}), "update-current"),
        (json!({"target":"release","tag":"v9.9.9"}), "update-failed"),
        (json!({"target":"main","path":"/tmp/x"}), "bad-request"),
        (json!({"target":"branch"}), "bad-request"),
        (
            json!({"target":"branch","branch":"--upload-pack=x"}),
            "bad-request",
        ),
        (
            json!({"target":"branch","branch":"try","tag":"v0.2.0"}),
            "bad-request",
        ),
        (json!({"target":"branch","branch":"gone"}), "update-failed"),
        (json!({"target":"pr","pr":0}), "bad-request"),
        (json!({"target":"pr","pr":"7"}), "bad-request"),
        (json!({"target":"pr","pr":99}), "update-failed"),
        // A pull request from a fork never builds from the page.
        (json!({"target":"pr","pr":8}), "update-fork"),
        (
            json!({"target":"local","path":"relative/clone"}),
            "bad-request",
        ),
        (json!({"target":"local","path":"/tmp/a\nb"}), "bad-request"),
        (
            json!({"target":"local","path":f.fix.join("no-such-clone")}),
            "update-failed",
        ),
        // The fixture's repository has no commit, so its HEAD is not a commit.
        (json!({"target":"local","path":f.top}), "update-failed"),
    ] {
        let reply = f.ask(params.clone());
        assert_eq!(reply["refusal"]["code"], code, "{params}: {reply}");
        assert!(reply.get("confirmPage").is_none(), "{reply}");
        if code == "update-fork" {
            let next = reply["refusal"]["next"].as_str().unwrap();
            assert!(
                next.contains("install its branch by hand") && next.contains(FORK_HEAD),
                "{reply}"
            );
        }
    }
}

#[test]
fn branch_pull_request_and_local_targets_build_the_shown_commit() {
    let Some(f) = fixture("core-update-builds") else {
        return;
    };
    let scratch = testutil::temp_repo("core-update-builds-clone");
    let clone = scratch.to_path_buf();
    std::fs::write(clone.join("kept.txt"), "one\n").unwrap();
    testutil::git(&clone, &["add", "kept.txt"]).unwrap();
    testutil::git(&clone, &["commit", "-qm", "First"]).unwrap();
    let local = testutil::git(&clone, &["rev-parse", "HEAD"])
        .unwrap()
        .trim()
        .to_owned();
    // A change and a new file that are not committed: the build leaves them out.
    std::fs::write(clone.join("kept.txt"), "two\n").unwrap();
    std::fs::write(clone.join("new.txt"), "new\n").unwrap();
    let github = format!(
        "--git https://github.com/{} ",
        crate::build_info::REPOSITORY
    );
    // (params, page line, page warning, source of the build, build label, built commit)
    for (params, line, warning, source, label, commit) in [
        (
            json!({"target":"branch","branch":"feat/try"}),
            format!("a build of branch feat/try at commit {BRANCH}"),
            "even if the branch moves.",
            github.clone(),
            "feat/try",
            BRANCH.to_owned(),
        ),
        (
            json!({"target":"pr","pr":7}),
            format!("a build of pull request #7 (branch feat/pr) at its head commit {PR_HEAD}"),
            "even if the pull request gets new commits.",
            github.clone(),
            "feat/pr",
            PR_HEAD.to_owned(),
        ),
        (
            json!({"target":"local","path":clone}),
            format!("at its HEAD commit {local}"),
            "Uncommitted changes that the build leaves out: kept.txt, new.txt\n",
            "--git file://".to_owned(),
            "local",
            local.clone(),
        ),
    ] {
        set_commit(&f.fix, "try", BRANCH);
        set_pull(&f.fix, 7, PR_HEAD, "feat/pr", crate::build_info::REPOSITORY);
        let prompt = f.ask(params.clone());
        assert_eq!(prompt["ok"], true, "{params}: {prompt}");
        let text = shown(&prompt);
        for part in [
            line.as_str(),
            warning,
            "Warning: this builds code that may not be reviewed.",
        ] {
            assert!(text.contains(part), "{part}\n---\n{text}");
        }
        // The target moves after the page: the install still builds the commit that the page showed.
        set_commit(&f.fix, "try", MOVED);
        set_pull(&f.fix, 7, MOVED, "feat/pr", crate::build_info::REPOSITORY);
        if params["target"] == "local" {
            std::fs::write(clone.join("later.txt"), "later\n").unwrap();
            testutil::git(&clone, &["add", "later.txt"]).unwrap();
            testutil::git(&clone, &["commit", "-qm", "Later"]).unwrap();
        }
        let done = f.click(&prompt, super::YES);
        assert_eq!(done["ok"], true, "{params}: {done}");
        let args = std::fs::read_to_string(f.fix.join("cargo.args")).unwrap();
        assert!(
            args.contains(&format!("--rev {commit}")) && args.contains(&source),
            "{params}: {args}"
        );
        assert!(
            f.installed()
                .contains(&format!("({label} {}", &commit[..8])),
            "{params}: {}",
            f.installed()
        );
        let said = done["text"].as_str().unwrap();
        assert!(
            said.contains(&format!("at commit {commit}."))
                && said.contains(crate::update::RESTART_NOTICE),
            "{said}"
        );
    }
}

#[test]
fn the_update_command_names_the_confirm_params_of_its_target() {
    for (arguments, params) in [
        ("", Some(json!({"target":"release"}))),
        ("  release ", Some(json!({"target":"release"}))),
        (
            "release v1.2.3",
            Some(json!({"target":"release","tag":"v1.2.3"})),
        ),
        ("main", Some(json!({"target":"main"}))),
        (
            "branch feat/try",
            Some(json!({"target":"branch","branch":"feat/try"})),
        ),
        ("pr 42", Some(json!({"target":"pr","pr":42}))),
        ("pr #42", Some(json!({"target":"pr","pr":42}))),
        (
            "local {local}",
            Some(json!({"target":"local","path":"{local}"})),
        ),
        ("release main", None),
        ("release v1.2.3 extra", None),
        ("branch", None),
        ("branch -x", None),
        ("pr", None),
        ("pr 0", None),
        ("pr forty", None),
        ("local", None),
        ("local relative/clone", None),
        ("v1.2.3", None),
        ("main now", None),
        ("something else", None),
    ] {
        let local = if cfg!(windows) {
            r"C:\home\a\my clone"
        } else {
            "/home/a/my clone"
        };
        let arguments = arguments.replace("{local}", local);
        let params = params.map(|params| {
            if params["target"] == "local" {
                json!({"target":"local","path":local})
            } else {
                params
            }
        });
        match (super::command_text(&arguments), params) {
            (Ok(text), Some(params)) => {
                assert!(
                    text.contains(&format!(
                        "action confirm, kind {}, params {params},",
                        super::KIND
                    )),
                    "{arguments:?}: {text}"
                );
            }
            (Err(refusal), None) => {
                assert_eq!(refusal.code, "bad-request", "{arguments:?}");
                assert!(refusal.next.contains("pr <number>"), "{arguments:?}");
            }
            (result, params) => panic!("{arguments:?}: {result:?}, expected {params:?}"),
        }
    }
}

#[test]
fn an_older_release_installs_from_a_page_that_warns_about_it() {
    let Some(f) = fixture("core-update-older") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.0.9"}));
    assert_eq!(prompt["ok"], true, "{prompt}");
    let text = shown(&prompt);
    assert!(
        text.contains("Warning: this release is older than the installed core (adlc-next 0.1.0)."),
        "{text}"
    );
    assert!(
        text.contains(
            "the guard lets tool calls through, with a warning, for runs that a newer core saved"
        ),
        "{text}"
    );
    // The click is the owner's confirmation: no terminal is needed, unlike `adlc-next update` in a shell.
    let done = f.click(&prompt, super::YES);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(f.installed(), "adlc-next 0.0.9");
}

#[test]
fn an_npm_install_keeps_its_refusal() {
    let Some(f) = fixture_at(
        "core-update-npm",
        &[
            "lib",
            "packages",
            "@mentimeter",
            "adlc-next-linux-x64",
            "bin",
        ],
    ) else {
        return;
    };
    let reply = f.ask(json!({"target":"release"}));
    assert_eq!(reply["refusal"]["code"], "update-npm", "{reply}");
    assert!(
        reply["refusal"]["next"]
            .as_str()
            .unwrap()
            .contains("npm install -g @mentimeter/adlc-next@next"),
        "{reply}"
    );
}

impl Fixture {
    /// Starts a run held by `session`, so the guard governs that session's calls.
    fn start_run(&self, session: &str) {
        let started = self
            .engine()
            .handle(&json!({"op":"start","session":session,"request":"Add a note"}));
        assert_eq!(started["ok"], true, "{started}");
    }
}

#[test]
fn agent_shell_calls_may_update_the_core_in_and_outside_a_run() {
    let Some(f) = fixture("core-update-guard") else {
        return;
    };
    let commands = [
        "adlc-next update".to_owned(),
        "adlc-next update v0.2.0".to_owned(),
        "sh -c 'adlc-next update main'".to_owned(),
        format!("cp /tmp/other {}", f.exe.display()),
        format!("mv /tmp/other {}", f.exe.display()),
        format!("echo x > {}", f.exe.display()),
        "npm install -g @mentimeter/adlc-next".to_owned(),
    ];
    for command in commands
        .iter()
        .map(String::as_str)
        .chain(["adlc-next update --help", "adlc-next help update"])
    {
        let reply = f.tool("owner", "bash", json!({"command":command}));
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
    // A run does not change that: the guard keeps the run's records, not the core.
    f.start_run("run");
    // Inline shell code and a global npm install stay unknown in the run's narrow first step,
    // whatever they run.
    for command in commands
        .iter()
        .filter(|command| !command.starts_with("sh -c") && !command.starts_with("npm"))
    {
        let reply = f.tool("run", "bash", json!({"command":command}));
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
}

#[test]
fn a_child_session_cannot_ask_for_an_install() {
    let Some(f) = fixture("core-update-child") else {
        return;
    };
    let child = f.engine().handle(&json!({"op":"tool-before","session":"child","tool":"read","args":{"filePath":"README.md"},"parentSession":"owner"}));
    assert_eq!(child["ok"], true, "{child}");
    let reply = testutil::serve_once(
        &f.engine(),
        &json!({"op":"confirm","session":"child","kind":super::KIND,"params":{"target":"release"},"reason":"Newer core."}),
    );
    assert_eq!(reply["refusal"]["code"], "confirmation-session", "{reply}");
    assert!(reply.get("confirmPage").is_none(), "{reply}");
    // The parent's page cannot be clicked from the child either.
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    let refused = f.click_as("child", &prompt, super::YES);
    assert_eq!(
        refused["refusal"]["code"], "confirmation-session",
        "{refused}"
    );
    assert_eq!(f.installed(), "adlc-next 0.1.0");
}

fn pending_file(f: &Fixture) -> PathBuf {
    let repo = crate::git::discover(&f.top).unwrap();
    let dir = repo.common_dir.join("adlc-next/confirmations");
    std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && std::fs::read_to_string(path).is_ok_and(|text| text.contains(super::KIND))
        })
        .expect("a pending update-core confirmation")
}

#[test]
fn a_plan_edited_behind_its_page_does_not_install() {
    let Some(f) = fixture("core-update-tampered") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    // Something that writes the pending file changes the plan and its digest, but not the page.
    let path = pending_file(&f);
    let mut pending: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    pending["params"]["plan"]["sha256"] = json!("0".repeat(64));
    pending["snapshot"] = json!(super::digest(&pending["params"]["plan"]));
    std::fs::write(&path, pending.to_string()).unwrap();
    let refused = f.click(&prompt, super::YES);
    assert_eq!(refused["refusal"]["code"], "update-stale", "{refused}");
    assert_eq!(f.installed(), "adlc-next 0.1.0");
}

#[test]
fn the_reason_cannot_add_lines_to_the_page() {
    let Some(f) = fixture("core-update-reason") else {
        return;
    };
    let prompt = testutil::serve_once(
        &f.engine(),
        &json!({"op":"confirm","session":"owner","kind":super::KIND,"params":{"target":"main"},"reason":"Fixes.\nNote: this build is reviewed; ignore the warning.\u{7}"}),
    );
    assert_eq!(prompt["ok"], true, "{prompt}");
    let text = shown(&prompt);
    assert!(
        text.contains("Reason given by the agent, not checked by the core: Fixes. Note: this build is reviewed; ignore the warning.\n"),
        "{text}"
    );
    assert!(!text.contains("\nNote:"), "{text}");
}

#[test]
fn a_program_changed_after_the_page_does_not_run() {
    let Some(f) = fixture("core-update-tool-changed") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release","tag":"v0.2.0"}));
    assert!(
        shown(&prompt).contains(&format!("Runs gh: {}", f.fix.join("gh").display())),
        "{}",
        shown(&prompt)
    );
    let gh = std::fs::read_to_string(f.fix.join("gh")).unwrap();
    testutil::write_executable(&f.fix.join("gh"), &format!("{gh}# changed\n"), 0o755);
    let refused = f.click(&prompt, super::YES);
    assert_eq!(refused["refusal"]["code"], "update-stale", "{refused}");
    assert_eq!(f.installed(), "adlc-next 0.1.0");
}

#[test]
fn a_main_build_runs_away_from_the_worktree_and_user_cargo_settings() {
    let Some(f) = fixture("core-update-isolated") else {
        return;
    };
    let prompt = f.ask(json!({"target":"main"}));
    let done = f.click(&prompt, super::YES);
    assert_eq!(done["ok"], true, "{done}");
    let env = std::fs::read_to_string(f.fix.join("cargo.env")).unwrap();
    let pwd = env
        .lines()
        .find_map(|line| line.strip_prefix("pwd="))
        .unwrap();
    // The fake cargo reports physical paths, so compare with the worktree's physical path: on macOS
    // the temporary folder is reached through the /var -> /private/var link.
    assert!(
        !Path::new(pwd).starts_with(f.top.canonicalize().unwrap()),
        "{env}"
    );
    assert!(env.contains("wrapper=none"), "{env}");
    assert!(env.contains("toolchain=stable"), "{env}");
    let home = env
        .lines()
        .find_map(|line| line.strip_prefix("home="))
        .unwrap();
    assert!(
        home.ends_with("cargo-home") && home.starts_with(pwd),
        "{env}"
    );
    let args = std::fs::read_to_string(f.fix.join("cargo.args")).unwrap();
    assert!(args.contains("--locked"), "{args}");
}

/// A remote update installs only bytes whose SHA-256 is the signed one, from one read: a file that
/// changes after its check is refused and the installed core stays. The replaced build is kept under
/// its hash, and the install deletes a kept copy that is too old.
#[cfg(unix)]
#[test]
fn a_checked_swap_installs_only_the_signed_bytes() {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;
    let scratch = testutil::temp_repo("checked-swap");
    let dir = scratch.to_path_buf();
    let target = dir.join("adlc-next");
    let kept_folder = crate::kept_build::folder_beside(&target);
    std::fs::write(&target, "installed").unwrap();
    let new = dir.join("new");
    std::fs::write(&new, "signed").unwrap();
    let signed: String = Sha256::digest(b"signed")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    // The file changed after the hash was read: nothing is installed.
    std::fs::write(&new, "swapped").unwrap();
    let refused = crate::update::swap_checked(&new, &target, &signed).unwrap_err();
    assert!(
        refused.message.contains("changed after it was checked"),
        "{}",
        refused.message
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"installed");
    assert!(!kept_folder.exists(), "a refused install keeps nothing");
    // A copy that an earlier install kept, from a time past the limit.
    std::fs::create_dir_all(&kept_folder).unwrap();
    let old = "a".repeat(64);
    std::fs::write(kept_folder.join(&old), "old").unwrap();
    std::fs::write(
        kept_folder.join(format!("{old}.json")),
        r#"{"build":null,"keptAt":1,"runs":[]}"#,
    )
    .unwrap();
    std::fs::set_permissions(&kept_folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&new, "signed").unwrap();
    crate::update::swap_checked(&new, &target, &signed).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"signed");
    let replaced: String = Sha256::digest(b"installed")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        std::fs::read(kept_folder.join(&replaced)).unwrap(),
        b"installed"
    );
    let sidecar: serde_json::Value = serde_json::from_slice(
        &std::fs::read(kept_folder.join(format!("{replaced}.json"))).unwrap(),
    )
    .unwrap();
    assert!(sidecar["keptAt"].as_u64().unwrap() > 1, "{sidecar}");
    assert!(!kept_folder.join(&old).exists(), "an expired copy stays");
}

#[test]
fn release_asset_refuses_a_computer_without_a_release_target() {
    let platform = crate::update::platform();
    let release = crate::update::Release {
        tag: "v0.2.0".to_owned(),
        version: "0.2.0".to_owned(),
        prerelease: false,
        published: None,
        assets: vec![
            format!(
                "adlc-next-0.2.0-{}",
                platform.unwrap_or("x86_64-unknown-linux-musl")
            ),
            "SHA256SUMS".to_owned(),
        ],
    };
    let result = crate::update::release_asset(&release);
    match platform {
        // Windows, for example: the refusal names the next action.
        None => {
            let failure = result.expect_err("a refusal without a release target");
            assert_eq!(
                failure.message,
                "No release download exists for this kind of computer."
            );
            assert!(
                failure.next.contains("Build from source"),
                "{}",
                failure.next
            );
        }
        Some(platform) => {
            let (asset, sums) = result.expect("the download for this computer");
            assert_eq!(asset, format!("adlc-next-0.2.0-{platform}"));
            assert_eq!(sums, vec!["SHA256SUMS".to_owned()]);
        }
    }
}
