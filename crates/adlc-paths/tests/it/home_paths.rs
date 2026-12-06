//! A shell expands a leading `~` and `$HOME` before it opens a file. The protected-file scan
//! must name the same writes for those spellings as for the absolute path, and must call a
//! write to a path with any other expansion unproven. All paths are synthetic.

use adlc_paths::decide::{
    ProtectedWrite, protected_file_write_with_home, protected_folder_write_with_home,
};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

struct Home {
    _scratch: adlc_conformance::fixture::Scratch,
    root: PathBuf,
    home: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        let scratch = adlc_conformance::target_scratch!(name);
        let base = scratch.path.canonicalize().unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        for dir in [
            root.join("src"),
            home.join(".claude/adlc-next"),
            home.join(".config/adlc"),
            home.join("notes"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        Home {
            _scratch: scratch,
            root,
            home,
        }
    }

    fn folder(&self, command: &str) -> Option<ProtectedWrite> {
        protected_folder_write_with_home(
            &self.root,
            Some(&self.home),
            &self.home.join(".claude/adlc-next"),
            "bash",
            &json!({ "command": command }),
        )
    }

    fn settings(&self, home: Option<&Path>, command: &str) -> Option<ProtectedWrite> {
        protected_file_write_with_home(
            &self.root,
            home,
            &self.home.join(".config/adlc/settings.json"),
            "bash",
            &json!({ "command": command }),
        )
    }
}

/// The spellings of the home folder that a shell expands.
const FORMS: [&str; 5] = ["~", "~/", "$HOME/", "${HOME}/", "\"$HOME\"/"];

/// A path below the home folder in one spelling. `~` alone is a word of its own, so the
/// line enters the home folder first.
fn spelled(form: &str, below: &str) -> (String, String) {
    if form == "~" {
        ("cd ~ && ".into(), below.into())
    } else {
        (String::new(), format!("{form}{below}"))
    }
}

#[test]
fn every_home_spelling_of_a_write_to_the_hook_folder_is_named() {
    let home = Home::new("home-spellings-hook-folder");
    for form in FORMS {
        let (enter, hook) = spelled(form, ".claude/adlc-next/hook.mjs");
        let (_, folder) = spelled(form, ".claude/adlc-next");
        for command in [
            format!("{enter}echo x > {hook}"),
            format!("{enter}cp /tmp/x {hook}"),
            format!("{enter}mv /tmp/x {hook}"),
            format!("{enter}rm -rf {folder}"),
        ] {
            assert_eq!(
                home.folder(&command),
                Some(ProtectedWrite::Named),
                "{command}"
            );
        }
    }
    let absolute = home.home.join(".claude/adlc-next/hook.mjs");
    assert_eq!(
        home.folder(&format!("echo x > '{}'", absolute.display())),
        Some(ProtectedWrite::Named)
    );
}

#[test]
fn every_home_spelling_of_a_read_or_an_unrelated_write_stays_allowed() {
    let home = Home::new("home-spellings-near-miss");
    for form in FORMS {
        let (enter, hook) = spelled(form, ".claude/adlc-next/hook.mjs");
        let (_, notes) = spelled(form, "notes/a.txt");
        let (_, scratch) = spelled(form, "notes");
        for command in [
            format!("{enter}cat {hook}"),
            format!("{enter}echo x > {notes}"),
            format!("{enter}cp /tmp/x {notes}"),
            format!("{enter}mv /tmp/x {notes}"),
            format!("{enter}rm -rf {scratch}"),
        ] {
            assert_eq!(home.folder(&command), None, "{command}");
        }
    }
}

#[test]
fn every_home_spelling_of_a_write_to_the_personal_settings_file_is_named() {
    let home = Home::new("home-spellings-settings");
    for form in FORMS {
        let (enter, settings) = spelled(form, ".config/adlc/settings.json");
        let (_, folder) = spelled(form, ".config/adlc");
        let (_, notes) = spelled(form, "notes/settings.json");
        for command in [
            format!("{enter}echo '{{}}' > {settings}"),
            format!("{enter}cp /tmp/x {settings}"),
            format!("{enter}mv /tmp/x {settings}"),
            format!("{enter}rm -rf {folder}"),
        ] {
            assert_eq!(
                home.settings(Some(&home.home), &command),
                Some(ProtectedWrite::Named),
                "{command}"
            );
        }
        for command in [
            format!("{enter}cat {settings}"),
            format!("{enter}echo '{{}}' > {notes}"),
        ] {
            assert_eq!(home.settings(Some(&home.home), &command), None, "{command}");
        }
    }
}

#[test]
fn a_write_to_a_path_with_an_unresolved_expansion_is_unproven() {
    let home = Home::new("home-spellings-unresolved");
    for command in [
        "echo x > $DEST/hook.mjs",
        "echo x > \"${CONFIG_DIR}\"/hook.mjs",
        "cp /tmp/x $DEST",
        "mv /tmp/x \"$DEST/hook.mjs\"",
        "rm -rf ${DEST:-/tmp}",
        "echo x > ~other/.claude/adlc-next/hook.mjs",
        "dd if=/tmp/x of=$DEST",
        // The line sets HOME first, so the scan does not expand it.
        "HOME=/tmp; echo x > ~/.claude/adlc-next/hook.mjs",
        "export HOME=/tmp && rm -rf $HOME/.claude",
    ] {
        assert_eq!(
            home.folder(command),
            Some(ProtectedWrite::Unproven),
            "{command}"
        );
    }
    // Without a known home folder, `~` is not resolved either.
    assert_eq!(
        home.settings(None, "echo '{}' > ~/.config/adlc/settings.json"),
        Some(ProtectedWrite::Unproven)
    );
    // Reads, and expansions outside the write targets, stay allowed.
    for command in [
        "cat $DEST/hook.mjs",
        "echo $DEST > src/out.txt",
        "grep -r x $DEST > src/out.txt",
        "ls ~other",
        "echo '$DEST' > src/out.txt",
    ] {
        assert_eq!(home.folder(command), None, "{command}");
    }
}
