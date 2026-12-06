//! The owner's page-confirmed install of a release or of the main branch, with fake `gh`, `cargo` and
//! installed core programs.
use crate::update::test_hooks;
use crate::{engine::Engine, steps, testutil};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const MAIN: &str = "1111111111111111111111111111111111111111";
const MOVED: &str = "2222222222222222222222222222222222222222";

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
    let gh = format!(
        r#"#!/bin/sh
FIX='{fix}'
echo "$*" >> "$FIX/gh.log"
if [ "$1" = api ]; then
  case "$2" in
    */releases/tags/*) f="$FIX/release-${{2##*/}}.json"; if [ -f "$f" ]; then cat "$f"; exit 0; fi; echo "HTTP 404: Not Found" >&2; exit 1;;
    */releases\?per_page=20) cat "$FIX/releases.json"; exit 0;;
    */commits/main) cat "$FIX/commit-main.json"; exit 0;;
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
{{ echo "pwd=$(pwd)"; echo "wrapper=${{RUSTC_WRAPPER:-none}}"; echo "home=$CARGO_HOME"; echo "toolchain=$RUSTUP_TOOLCHAIN"; }} > "$FIX/cargo.env"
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
    let name = asset_name("0.2.0");
    let sum = crate::update::sha256_file(&fix.join("assets").join(&name))
        .ok()
        .unwrap();
    std::fs::write(fix.join("assets/SHA256SUMS"), format!("{sum}  {name}\n")).unwrap();
}

fn set_main(fix: &Path, sha: &str) {
    std::fs::write(
        fix.join("commit-main.json"),
        json!({"sha":sha,"commit":{"committer":{"date":"2026-11-30T10:00:00Z"}}}).to_string(),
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
            .contains("Show confirmPage unchanged"),
        "{prompt}"
    );
    // Asking installs nothing.
    assert_eq!(f.installed(), "adlc-next 0.1.0");
    // A question form, an agent relay and an unrelated session do not confirm.
    let repo = crate::git::discover(&f.top).unwrap();
    let form = crate::approve::chat(
        &repo,
        &json!({"session":"owner","tool":"question","input":prompt["confirmPrompt"]["args"],"answers":[[super::YES]]}),
    );
    assert!(
        form["text"]
            .as_str()
            .unwrap()
            .starts_with("Nothing was confirmed"),
        "{form}"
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
    let done = f.click(&prompt, super::YES);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["installed"], true, "{done}");
    assert_eq!(done["doctor"], "passed", "{done}");
    let said = done["text"].as_str().unwrap();
    assert!(said.contains("Installed adlc-next 0.2.0"), "{said}");
    assert!(said.contains(crate::update::RESTART_NOTICE), "{said}");
    assert_eq!(f.installed(), "adlc-next 0.2.0");
    // The page acts once.
    let replay = f.click(&prompt, super::YES);
    assert_ne!(replay["ok"], json!(true), "{replay}");
}

#[test]
fn the_newest_release_is_resolved_and_shown_before_the_click() {
    let Some(f) = fixture("core-update-newest") else {
        return;
    };
    let prompt = f.ask(json!({"target":"release"}));
    assert_eq!(prompt["ok"], true, "{prompt}");
    assert!(shown(&prompt).contains("release v0.2.0"), "{prompt}");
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
fn a_failed_build_reports_that_nothing_changed() {
    let Some(f) = fixture("core-update-build-fail") else {
        return;
    };
    let prompt = f.ask(json!({"target":"main"}));
    std::fs::write(f.fix.join("build-fail"), "").unwrap();
    let refused = f.click(&prompt, super::YES);
    assert_eq!(refused["refusal"]["code"], "update-failed", "{refused}");
    let text = refused["text"].as_str().unwrap();
    assert!(text.contains("could not compile adlc-core"), "{text}");
    assert!(text.contains("did not change"), "{text}");
    assert_eq!(f.installed(), "adlc-next 0.1.0");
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
        (json!({"target":"release","tag":"v0.0.9"}), "update-older"),
        (json!({"target":"release","tag":"v9.9.9"}), "update-failed"),
    ] {
        let reply = f.ask(params.clone());
        assert_eq!(reply["refusal"]["code"], code, "{params}: {reply}");
        assert!(reply.get("confirmPage").is_none(), "{reply}");
    }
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

#[test]
fn agent_shell_calls_cannot_update_the_core_without_a_run() {
    let Some(f) = fixture("core-update-guard") else {
        return;
    };
    for command in [
        "adlc-next update".to_owned(),
        "adlc-next update v0.2.0".to_owned(),
        "sh -c 'adlc-next update main'".to_owned(),
        format!("cp /tmp/other {}", f.exe.display()),
        format!("mv /tmp/other {}", f.exe.display()),
        format!("echo x > {}", f.exe.display()),
        "npm install -g @mentimeter/adlc-next".to_owned(),
    ] {
        let reply = f.tool("owner", "bash", json!({"command":command}));
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["next"].as_str().unwrap().contains("update-core"),
            "{command}: {reply}"
        );
    }
    for command in ["adlc-next update --help", "adlc-next help update"] {
        let reply = f.tool("owner", "bash", json!({"command":command}));
        assert_eq!(reply["decision"], "allow", "{command}: {reply}");
    }
}

#[cfg(unix)]
#[test]
fn a_link_on_path_to_the_executable_is_protected() {
    let Some(f) = fixture("core-update-links") else {
        return;
    };
    let links = testutil::temp_dir("core-update-links-path");
    std::os::unix::fs::symlink(&f.exe, links.join("adlc-next")).unwrap();
    let other = testutil::temp_dir("core-update-links-other");
    testutil::write_executable(&other.join("adlc-next"), "#!/bin/sh\n", 0o755);
    let search = std::env::join_paths([other.to_path_buf(), links.to_path_buf()]).unwrap();
    let paths = super::protected_paths(&f.exe, None, Some(search));
    assert_eq!(paths, vec![f.exe.clone(), links.join("adlc-next")]);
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

#[test]
fn writes_to_the_core_by_home_folder_and_by_other_writers_are_denied() {
    let home = Path::new("/home/owner");
    let exe = PathBuf::from("/home/owner/.local/bin/adlc-next");
    let paths = vec![exe.clone()];
    for command in [
        "install -m 755 target/release/adlc-next ~/.local/bin/adlc-next",
        "cp x $HOME/.local/bin/adlc-next",
        "cp x ${HOME}/.local/bin/",
        "curl -fsSL -o ~/.local/bin/adlc-next https://example.com/core",
        "dd if=x of=/home/owner/.local/bin/adlc-next",
        "tar -xzf core.tar.gz -C ~/.local/bin",
        "gh release download v1 -O ~/.local/bin/adlc-next --clobber",
        "rsync -a build/ ~/.local/bin/",
        "cat x > ~/.local/bin/adlc-next",
        "echo x >>'/home/owner/.local/bin/adlc-next'",
        "cp /tmp/x \"$HOME\"/.local/bin/adlc-next",
        "cp /tmp/x \"${HOME}\"/.local/bin/adlc-next",
        "cd ~ && cp /tmp/x .local/bin/adlc-next",
        "cd; cp /tmp/x .local/bin/",
        "cd \"$HOME\" && mv /tmp/x .local/bin/a",
        "cd /somewhere && cp /tmp/x ./adlc-next",
        "cd /somewhere && sed -i s/a/b/ 'adlc-next'",
    ] {
        assert!(super::writes_core(command, &paths, Some(home)), "{command}");
    }
    for command in [
        "~/.local/bin/adlc-next status",
        "'/home/owner/.local/bin/adlc-next' settings set worktree.mode off",
        "~/.local/bin/adlc-next status > status.txt",
        "cp a b",
        "ls ~/.local/bin",
        // A repository folder or a run folder that only contains the name is not the core.
        "cd /home/owner/work/adlc-next && sed -n 10,20p docs/contract.md",
        "cd /home/owner/work/adlc-next && sed -i s/a/b/ .git/adlc-next/runs/T-x/notes.md",
        "cd /home/owner/work/adlc-next && gh api repos/o/adlc-next/pulls/3/files",
        "cd adlc-next; cp a b",
    ] {
        assert!(
            !super::writes_core(command, &paths, Some(home)),
            "{command}"
        );
    }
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
    assert!(!Path::new(pwd).starts_with(&f.top), "{env}");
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
/// changes after its check is refused and the installed core stays.
#[cfg(unix)]
#[test]
fn a_checked_swap_installs_only_the_signed_bytes() {
    use sha2::{Digest, Sha256};
    let scratch = testutil::temp_repo("checked-swap");
    let dir = scratch.to_path_buf();
    let target = dir.join("adlc-next");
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
    std::fs::write(&new, "signed").unwrap();
    crate::update::swap_checked(&new, &target, &signed).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"signed");
}

#[test]
fn a_program_run_from_the_core_folder_is_not_a_write_to_the_core() {
    let home = Path::new("/home/owner");
    let paths = vec![PathBuf::from("/usr/local/bin/adlc-next")];
    for command in [
        "cd /work/repo && adlc-next doctor --help 2>&1 | sed -n 40,120p; /usr/local/bin/node --version",
        "/usr/local/bin/node --version; sed -n 1,5p notes.md",
        "sed -n 1p a.txt; /usr/local/bin/python3 --version",
        "/usr/local/bin/git --version && cp a b",
        "cp a b || /usr/local/bin/git --version",
        "/usr/local/bin/node --version | tee version.txt",
        "cp a b &\n/usr/local/bin/node --version",
        // Running the core after a `cd` is not a write to it.
        "cd /work/repo && adlc-next doctor --help 2>&1 | sed -n 40,120p",
        "cd /work/repo; ./adlc-next status | tee status.txt",
    ] {
        assert_eq!(
            super::core_write(command, &paths, Some(home)),
            None,
            "{command}"
        );
    }
    // The same holds below the home folder.
    let paths = vec![PathBuf::from("/home/owner/.local/bin/adlc-next")];
    for command in [
        "~/.local/bin/rustc --version; sed -n 1p x",
        "$HOME/.local/bin/rustc --version && cp a b",
    ] {
        assert_eq!(
            super::core_write(command, &paths, Some(home)),
            None,
            "{command}"
        );
    }
}

#[test]
fn every_write_form_into_the_core_folder_stays_denied() {
    let home = Path::new("/home/owner");
    let paths = vec![PathBuf::from("/usr/local/bin/adlc-next")];
    for command in [
        // Plain writes to the executable and its folder.
        "cp x /usr/local/bin/adlc-next",
        "mv x /usr/local/bin/adlc-next",
        "install -m 755 x /usr/local/bin/adlc-next",
        "install -m 755 target/release/adlc-next /usr/local/bin/",
        "ln -sf /tmp/x /usr/local/bin/adlc-next",
        "ln -s adlc-next /usr/local/bin/node2",
        "cp ./adlc-next /usr/local/bin/",
        "cp x /usr/local/bin/node",
        "cp x /usr/local/bin/./adlc-next",
        "cp x /usr/local/bin/*",
        "tee /usr/local/bin/adlc-next < x",
        "echo x > /usr/local/bin/adlc-next",
        "echo x >> /usr/local/bin/adlc-next",
        "cargo install --path . --root /usr/local --force && cp ~/.cargo/bin/adlc-next /usr/local/bin/",
        "tar -xzf core.tar.gz -C /usr/local/bin",
        // Through wrappers.
        "sudo cp x /usr/local/bin/adlc-next",
        "sudo install x /usr/local/bin/",
        "sudo tee /usr/local/bin/adlc-next < x",
        "sudo sh -c 'cat x > /usr/local/bin/adlc-next'",
        "env -i cp x /usr/local/bin/adlc-next",
        "env PATH=/usr/bin mv x /usr/local/bin/adlc-next",
        "sh -c 'cp x /usr/local/bin/adlc-next'",
        "bash -c \"mv x /usr/local/bin/adlc-next\"",
        "doas ln -sf x /usr/local/bin/adlc-next",
        "nohup cp x /usr/local/bin/adlc-next &",
        "timeout 60 install x /usr/local/bin/adlc-next",
        // A program run from the folder does not hide a write in the same line.
        "/usr/local/bin/node --version; cp x /usr/local/bin/adlc-next",
        "/usr/local/bin/node --version && cp ./adlc-next /usr/local/bin/",
        "/usr/local/bin/node --version | tee /usr/local/bin/adlc-next",
        "/usr/local/bin/node --version > /usr/local/bin/adlc-next",
        "/usr/local/bin/cp x /usr/local/bin/adlc-next",
        "/usr/local/bin/install x /usr/local/bin/",
        "/usr/local/bin/node --version; cd /usr/local/bin && cp /tmp/x .",
        // After a `cd`, a write that names the core keeps counting next to a run of the core.
        "cd /usr/local/bin && cp /tmp/x adlc-next",
        "cd /tmp; adlc-next status; cp y adlc-next",
        "cd /tmp && ./adlc-next --version; mv y ./adlc-next",
        r"cd /tmp && cp y \;adlc-next",
        "cd /tmp && cp y 'a;'adlc-next",
        // A program word that is the core, or may be, keeps counting.
        "/usr/local/bin/adlc-next --version; cp a b",
        "/usr/local/bin/ADLC-NEXT --version; cp a b",
        "/usr/local/bin/adlc-next.old --version; cp a b",
        "/usr/local/bin/../bin/node --version; cp a b",
        "/usr/local/bin/n* --version; cp a b",
        "cp a b; \"/usr/local/bin/node\" --version",
        "FOO=1 /usr/local/bin/node --version; cp a b",
        "sudo /usr/local/bin/node --version; cp a b",
        // An operator inside an argument does not start a command.
        r"cp a x\; /usr/local/bin/node",
        "cp a \"x;\" /usr/local/bin/node",
        "cp a $x; /usr/local/bin/node",
    ] {
        assert!(super::writes_core(command, &paths, Some(home)), "{command}");
    }
}

#[test]
fn a_core_write_denial_names_the_part_that_matched() {
    let home = Path::new("/home/owner");
    let paths = vec![PathBuf::from("/usr/local/bin/adlc-next")];
    for (command, part) in [
        (
            "cp x /usr/local/bin/adlc-next",
            "It names `/usr/local/bin/adlc-next` with the writing program `cp`.",
        ),
        (
            "/usr/local/bin/node --version; sudo install x /usr/local/bin/",
            "It names `/usr/local/bin/` with the writing program `install`.",
        ),
        (
            "echo x > /usr/local/bin/adlc-next",
            "It redirects output into `/usr/local/bin/adlc-next`.",
        ),
        (
            "cd /tmp && cp x ./adlc-next",
            "After `cd` or `pushd`, it names the core's folder or file with the writing program `cp`.",
        ),
    ] {
        assert_eq!(
            super::core_write(command, &paths, Some(home)).as_deref(),
            Some(part),
            "{command}"
        );
    }
}

#[test]
fn the_guard_allows_another_program_from_the_core_folder_and_names_what_it_refuses() {
    let Some(f) = fixture("core-update-folder-program") else {
        return;
    };
    let folder = f.exe.parent().unwrap().display().to_string();
    let allowed = format!(
        "cd /tmp && adlc-next doctor --help 2>&1 | sed -n 40,120p; {folder}/node --version"
    );
    let reply = f.tool("owner", "bash", json!({"command": allowed}));
    assert_eq!(reply["decision"], "allow", "{allowed}: {reply}");
    for (command, part) in [
        (
            format!("{folder}/node --version; cp x {}", f.exe.display()),
            format!(
                "It names `{}` with the writing program `cp`.",
                f.exe.display()
            ),
        ),
        (
            format!("sudo cp ./adlc-next {folder}/"),
            format!("It names `{folder}/` with the writing program `cp`."),
        ),
    ] {
        let reply = f.tool("owner", "bash", json!({"command": command}));
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert_eq!(
            reply["reason"],
            format!("Updating adlc-next is reserved for the owner. {part}"),
            "{command}: {reply}"
        );
    }
    // The update verb and package installs keep their denial through wrappers.
    for command in [
        "adlc-next update",
        "env adlc-next update v1.2.3",
        "sudo adlc-next update",
        "sh -c 'adlc-next update main'",
        "sudo sh -c 'adlc-next update'",
        "env -i sh -c 'adlc-next update'",
        "cargo install --locked --git https://github.com/mentimeter/adlc-next adlc-core",
        "sudo cargo install adlc-core",
        "env CARGO_HOME=/tmp cargo install --path crates/adlc-core --force",
        "sh -c 'cargo install adlc-core'",
    ] {
        let reply = f.tool("owner", "bash", json!({"command": command}));
        assert_eq!(reply["decision"], "deny", "{command}: {reply}");
        assert!(
            reply["reason"]
                .as_str()
                .unwrap()
                .starts_with("Updating adlc-next is reserved for the owner."),
            "{command}: {reply}"
        );
    }
}

#[test]
fn the_fixture_skips_only_a_computer_that_cannot_run_it() {
    let linux = Some("x86_64-unknown-linux-musl");
    assert_eq!(unsupported(true, linux), None);
    assert!(unsupported(false, linux).is_some_and(|reason| reason.contains("/bin/sh")));
    assert!(unsupported(true, None).is_some_and(|reason| reason.contains("no release download")));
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
