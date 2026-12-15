//! The files that a check command runs, for the review of changed Appendix checks.
//!
//! The scan is lexical, like the eval-folder scan. In each simple command it
//! reads:
//!
//! - the program word, when it names a path, such as `./scripts/check.sh`;
//! - the script operand of a known interpreter, such as `sh scripts/check.sh`;
//! - the file operand of `source` and `.`.
//!
//! The working folders come from the eval-folder scan, so `cd` and `pushd`
//! count. A word that the scan cannot read, such as a variable in a program
//! word, or an interpreter that reads its script from standard input, makes the
//! files unknown.

use crate::broad::{Piece, pieces};
use crate::eval_folders::{fold, folders};
use std::path::{Path, PathBuf};

/// The files that a command runs.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunFiles {
    /// Each path the command may run, joined to each folder it may run from.
    pub paths: Vec<PathBuf>,
    /// Why the scan cannot name every file the command runs, if it cannot.
    pub unknown: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Shell,
    Python,
    Node,
    Ruby,
    Perl,
    Php,
    Lua,
}

impl Family {
    fn of(name: &str) -> Option<Self> {
        match name {
            "sh" | "bash" | "dash" | "zsh" | "ksh" | "mksh" | "ash" | "busybox" => {
                Some(Self::Shell)
            }
            "node" | "nodejs" => Some(Self::Node),
            "ruby" => Some(Self::Ruby),
            "perl" => Some(Self::Perl),
            "php" => Some(Self::Php),
            "lua" | "luajit" => Some(Self::Lua),
            name if name.starts_with("python")
                && name["python".len()..]
                    .bytes()
                    .all(|b| b.is_ascii_digit() || b == b'.') =>
            {
                Some(Self::Python)
            }
            _ => None,
        }
    }

    /// Options whose code or module comes from the command line, not a file.
    fn code(self, option: &str) -> bool {
        match self {
            Self::Shell => option == "-c",
            Self::Python => matches!(option, "-c" | "-m"),
            Self::Node => matches!(option, "-e" | "-p" | "--eval" | "--print"),
            Self::Ruby | Self::Lua => option == "-e",
            Self::Perl => matches!(option, "-e" | "-E"),
            Self::Php => option == "-r",
        }
    }

    /// Options that read standard input as the script.
    fn stdin(self, option: &str) -> bool {
        self == Self::Shell && option == "-s"
    }

    /// Options that take a value. `Some(true)` when the value is a file that runs.
    fn value(self, option: &str) -> Option<bool> {
        let file = match self {
            Self::Shell => match option {
                "-o" | "+o" | "-O" | "+O" => false,
                "--rcfile" | "--init-file" => true,
                _ => return None,
            },
            Self::Python => match option {
                "-W" | "-X" | "--check-hash-based-pycs" => false,
                _ => return None,
            },
            Self::Node => match option {
                "-r" | "--require" | "--import" | "--loader" | "--experimental-loader" => true,
                "-C" | "--conditions" | "--input-type" | "--title" => false,
                _ => return None,
            },
            Self::Ruby => match option {
                "-r" => true,
                "-I" | "-E" | "-C" => false,
                _ => return None,
            },
            Self::Perl => match option {
                "-I" | "-M" | "-m" => false,
                _ => return None,
            },
            Self::Php => match option {
                "-f" | "-z" => true,
                "-c" | "-d" => false,
                _ => return None,
            },
            Self::Lua => match option {
                "-l" => false,
                _ => return None,
            },
        };
        Some(file)
    }
}

/// What the scan expects from the next word of a simple command.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// The program, after assignments and wrappers.
    Program,
    /// The value of a wrapper option, such as `nice -n 5`.
    WrapperValue,
    /// The duration operand of `timeout`.
    Duration,
    /// The options and script operand of an interpreter.
    Script(Family),
    /// An option value. With `true`, the value is a file that runs.
    Value(Family, bool),
    /// The file operand of `source` or `.`.
    Sourced,
    /// Arguments that run nothing the scan reads.
    Rest,
}

/// The files that `command` runs, read from the folder `start`.
pub fn run_files(start: &Path, command: &str) -> RunFiles {
    let mut scan = Scan::default();
    let pieces = pieces(command);
    for (at, piece) in pieces.iter().enumerate() {
        let word = match *piece {
            Piece::Boundary => {
                scan.end();
                if let Some(quote) = scan.quote.as_mut() {
                    quote.boundary = true;
                }
                continue;
            }
            Piece::Quote => {
                scan.quote_mark();
                continue;
            }
            Piece::Redirect => {
                scan.redirect_next = true;
                continue;
            }
            Piece::Word(word) => word,
        };
        scan.previous = word.to_string();
        if std::mem::take(&mut scan.redirect_next) {
            continue;
        }
        if word.bytes().all(|b| b.is_ascii_digit())
            && matches!(pieces.get(at + 1), Some(Piece::Redirect))
        {
            continue;
        }
        // A quoted word with a space reads as several words. Then the scan
        // cannot name the file.
        let split = at > 0
            && matches!(pieces[at - 1], Piece::Quote)
            && matches!(pieces.get(at + 1), Some(Piece::Word(_)));
        scan.word(word, split);
    }
    scan.end();
    let mut result = scan.result;
    if scan.words.is_empty() {
        return result;
    }
    let found = folders(start.to_path_buf(), &[command.to_string()]);
    for word in &scan.words {
        let path = Path::new(word);
        if path.is_absolute() || crate::shell::has_drive(word) {
            push(&mut result.paths, fold(path));
            continue;
        }
        if found.unknown {
            result.unknown.get_or_insert(format!(
                "it runs `{word}` from a folder the core cannot name"
            ));
        }
        for folder in &found.folders {
            push(&mut result.paths, fold(&folder.join(path)));
        }
    }
    result
}

/// The state of a quote: what the scan expected when it opened.
struct Quote {
    expect: Expect,
    needs_script: bool,
    /// The quote holds a nested shell's code, after `-c`.
    code: bool,
    /// The quote holds a command boundary, such as `$(…)`.
    boundary: bool,
}

struct Scan {
    result: RunFiles,
    words: Vec<String>,
    expect: Expect,
    wrapper: &'static str,
    previous: String,
    redirect_next: bool,
    /// An interpreter has no script yet.
    needs_script: bool,
    quote: Option<Quote>,
    /// The next word starts a nested shell's code.
    code_start: bool,
}

impl Default for Scan {
    fn default() -> Self {
        Self {
            result: RunFiles::default(),
            words: Vec::new(),
            expect: Expect::Program,
            wrapper: "",
            previous: String::new(),
            redirect_next: false,
            needs_script: false,
            quote: None,
            code_start: false,
        }
    }
}

impl Scan {
    fn unknown(&mut self, why: String) {
        self.result.unknown.get_or_insert(why);
    }

    /// The end of a simple command.
    fn end(&mut self) {
        if self.needs_script {
            self.unknown("an interpreter in it reads its script from standard input".into());
        }
        self.expect = Expect::Program;
        self.wrapper = "";
        self.needs_script = false;
        self.redirect_next = false;
        self.previous.clear();
    }

    fn quote_mark(&mut self) {
        match self.quote.take() {
            None => {
                let code = self.previous == "-c";
                self.quote = Some(Quote {
                    expect: self.expect,
                    needs_script: self.needs_script,
                    code,
                    boundary: false,
                });
                if code {
                    // A nested shell's code starts a new command.
                    self.expect = Expect::Program;
                    self.needs_script = false;
                    self.code_start = true;
                }
            }
            Some(quote) if quote.code => {
                self.end();
                self.expect = Expect::Rest;
            }
            Some(quote) => {
                // Commands inside the quote do not change the outer command.
                if quote.boundary {
                    self.end();
                    self.expect = quote.expect;
                    self.needs_script = quote.needs_script;
                }
            }
        }
        self.previous.clear();
    }

    fn file(&mut self, word: &str, split: bool) {
        if split || unreadable(word) {
            self.unknown(format!("the core cannot read the file name `{word}`"));
        } else {
            self.words.push(word.to_string());
        }
    }

    fn word(&mut self, word: &str, split: bool) {
        // The first word of a nested shell's code is not a split file name.
        let split = split && !std::mem::take(&mut self.code_start);
        match self.expect {
            Expect::Program => self.program(word, split),
            Expect::WrapperValue => {
                self.expect = if self.wrapper == "timeout" {
                    Expect::Duration
                } else {
                    Expect::Program
                };
            }
            Expect::Duration => {
                if word.starts_with('-') {
                    if matches!(word, "-s" | "-k" | "--signal" | "--kill-after") {
                        self.expect = Expect::WrapperValue;
                    }
                    return;
                }
                // The program follows the duration.
                self.wrapper = "";
                self.expect = Expect::Program;
            }
            Expect::Sourced => {
                self.file(word, split);
                self.expect = Expect::Rest;
            }
            Expect::Value(family, runs) => {
                if runs {
                    self.file(word, split);
                }
                self.expect = Expect::Script(family);
            }
            Expect::Script(family) => self.interpreter_word(family, word, split),
            Expect::Rest => {}
        }
    }

    fn program(&mut self, word: &str, split: bool) {
        if word.contains('=') && !word.starts_with(['=', '-']) {
            return;
        }
        let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
        if matches!(
            name,
            "command" | "builtin" | "exec" | "then" | "do" | "else" | "!" | "time" | "nohup"
        ) {
            return;
        }
        if let Some(wrapper) = ["env", "nice", "timeout"].into_iter().find(|w| *w == name) {
            self.wrapper = wrapper;
            if wrapper == "timeout" {
                self.expect = Expect::Duration;
            }
            return;
        }
        if word.starts_with('-') && !self.wrapper.is_empty() {
            if matches!(
                (self.wrapper, word),
                ("env", "-u" | "-C" | "--unset" | "--chdir") | ("nice", "-n")
            ) {
                self.expect = Expect::WrapperValue;
            } else if self.wrapper == "env" && word.starts_with("-S") {
                self.unknown("`env -S` splits its program text".into());
            }
            return;
        }
        self.wrapper = "";
        if split || unreadable(word) {
            self.unknown(format!("the core cannot read the program `{word}`"));
            self.expect = Expect::Rest;
            return;
        }
        if word.contains(['/', '\\']) {
            self.file(word, split);
        }
        self.expect = match Family::of(name) {
            Some(family) => {
                self.needs_script = true;
                Expect::Script(family)
            }
            None if matches!(name, "source" | ".") => Expect::Sourced,
            None => Expect::Rest,
        };
    }

    fn interpreter_word(&mut self, family: Family, word: &str, split: bool) {
        if word == "--" {
            return;
        }
        if word == "-" {
            // `-` names standard input as the script.
            self.expect = Expect::Rest;
            return;
        }
        if let Some(option) = word.strip_prefix("--") {
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (format!("--{name}"), Some(value)),
                None => (word.to_string(), None),
            };
            if family.code(&name) {
                self.needs_script = false;
                self.expect = Expect::Rest;
            } else if let Some(runs) = family.value(&name) {
                match value {
                    Some(value) if runs => self.file(value, split),
                    Some(_) => {}
                    None => self.expect = Expect::Value(family, runs),
                }
            }
            return;
        }
        if word.len() > 1 && word.starts_with(['-', '+']) {
            let sign = &word[..1];
            for (index, letter) in word[1..].char_indices() {
                let option = format!("{sign}{letter}");
                if family.code(&option) {
                    self.needs_script = false;
                    self.expect = Expect::Rest;
                    return;
                }
                if family.stdin(&option) {
                    self.expect = Expect::Rest;
                    return;
                }
                if let Some(runs) = family.value(&option) {
                    if family == Family::Php && option == "-f" {
                        // `php -f` names the script itself.
                        self.needs_script = false;
                    }
                    let rest = &word[1 + index + letter.len_utf8()..];
                    if rest.is_empty() {
                        self.expect = Expect::Value(family, runs);
                    } else if runs {
                        self.file(rest, split);
                    }
                    return;
                }
            }
            return;
        }
        self.needs_script = false;
        self.file(word, split);
        self.expect = Expect::Rest;
    }
}

fn push(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.contains(&path) {
        paths.push(path);
    }
}

fn unreadable(word: &str) -> bool {
    word.is_empty() || word.contains(['$', '`', '*', '?', '[', '{', '~'])
}

// The expected paths use `/` separators.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn scan(command: &str) -> RunFiles {
        run_files(Path::new("/work/repo"), command)
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn program_paths_and_interpreter_scripts_run() {
        for (command, expected) in [
            ("sh scripts/check.sh", "/work/repo/scripts/check.sh"),
            ("./scripts/check.sh --fast", "/work/repo/scripts/check.sh"),
            (
                "bash -eu scripts/check.sh a b",
                "/work/repo/scripts/check.sh",
            ),
            (
                "bash -euo pipefail scripts/check.sh",
                "/work/repo/scripts/check.sh",
            ),
            (
                "python3 -W ignore tools/check.py src/a.rs",
                "/work/repo/tools/check.py",
            ),
            ("python3.12 -u tools/check.py", "/work/repo/tools/check.py"),
            ("node --require ./setup.js -e 1", "/work/repo/setup.js"),
            (
                "env FOO=1 nice -n 5 perl tools/x.pl",
                "/work/repo/tools/x.pl",
            ),
            ("timeout -s KILL 30 sh x.sh", "/work/repo/x.sh"),
            (
                "cargo build && . scripts/env.sh",
                "/work/repo/scripts/env.sh",
            ),
            ("sh -c 'sh scripts/inner.sh'", "/work/repo/scripts/inner.sh"),
            ("FOO=1 /work/repo/bin/check", "/work/repo/bin/check"),
            ("php -f tools/x.php", "/work/repo/tools/x.php"),
        ] {
            let found = scan(command);
            assert_eq!(found.paths, paths(&[expected]), "{command}");
            assert_eq!(found.unknown, None, "{command}");
        }
    }

    #[test]
    fn plain_programs_and_inline_code_run_no_file() {
        for command in [
            "cargo test",
            "grep -q 'fn main' src/main.rs",
            "python3 -c 'import sys' src/a.py",
            "python3 -m pytest tests",
            "node -e 'require(1)' src/a.js",
            "test \"$(grep -c x src/a.rs)\" = 1",
            "sh -c 'cargo test'",
        ] {
            assert_eq!(scan(command), RunFiles::default(), "{command}");
        }
    }

    #[test]
    fn cd_moves_the_script() {
        let found = scan("cd tools && sh check.sh");
        assert_eq!(
            found.paths,
            paths(&["/work/repo/check.sh", "/work/repo/tools/check.sh"])
        );
        assert_eq!(found.unknown, None);
    }

    #[test]
    fn unreadable_files_are_unknown() {
        for command in [
            "sh \"$SCRIPT\"",
            "$RUNNER check",
            "cat scripts/x.sh | sh",
            "bash < scripts/x.sh",
            "bash -s < scripts/x.sh",
            "sh 'scripts/my check.sh'",
            "cd \"$DIR\" && sh check.sh",
            "env -S 'sh x.sh'",
            "sh scripts/*.sh",
        ] {
            assert!(scan(command).unknown.is_some(), "{command}");
        }
    }
}
