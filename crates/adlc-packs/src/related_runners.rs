//! Conservative test-file arguments for direct runner commands.
use std::path::{Component, Path};

use crate::mutation::related::{literal, render_prefix};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Runner {
    Node,
    Rspec,
    Rails,
    Playwright,
}

/// Add test files to a recognized direct runner command, or return `None`.
///
/// The files are repository-relative paths and the command must run at the repository
/// root. Playwright needs [`with_test_files_in`] because it matches regular expressions
/// against absolute paths, not literal relative paths.
pub fn with_test_files(command: &str, files: &[String]) -> Option<String> {
    construct(None, command, files)
}

/// As [`with_test_files`], with the absolute working directory of the command.
/// This also supports Playwright on Unix. The caller must run the result in `top`.
/// Playwright can still run dependency-project tests or match source maps by its own config.
pub fn with_test_files_in(top: &Path, command: &str, files: &[String]) -> Option<String> {
    construct(Some(top), command, files)
}

/// Construct one direct Ruby command per Minitest file, or return `None`.
///
/// The caller must first establish that the original script and selected files are
/// Minitest tests, not launchers. A file name alone does not prove this. Commands run
/// at the repository root. Only `test/` files ending in `_test.rb` and direct `ruby`
/// commands with a `-Itest` load path are accepted.
pub fn with_minitest_files(command: &str, files: &[String]) -> Option<Vec<String>> {
    if files.is_empty()
        || command.chars().any(|c| c.is_control() && c != '\t')
        || !files.iter().all(|file| minitest_file(file))
    {
        return None;
    }
    let words = crate::command::parse(command).ok()?;
    let start = words.iter().position(|word| !word.assignment_ok)?;
    if words.get(start)?.text != "ruby" || words.len() <= start + 2 {
        return None;
    }
    let original = words.last()?.text.as_str();
    let original = original.strip_prefix("./").unwrap_or(original);
    if !minitest_file(original) {
        return None;
    }

    let mut has_test_path = false;
    let mut options = words[start + 1..words.len() - 1].iter();
    while let Some(word) = options.next() {
        if matches!(word.text.as_str(), "-w" | "-W0" | "-W1" | "-W2") {
            continue;
        }
        let path = if word.text == "-I" {
            options.next()?.text.as_str()
        } else {
            word.text.strip_prefix("-I")?
        };
        if !ruby_load_path(path) {
            return None;
        }
        has_test_path |= path.strip_prefix("./").unwrap_or(path) == "test";
    }
    if !has_test_path {
        return None;
    }

    let prefix = render_prefix(&words[..words.len() - 1], start)?.join(" ");
    files
        .iter()
        .map(|file| {
            let result = format!("{prefix} {}", literal(&format!("./{file}"))?);
            crate::command::parse(&result).ok()?;
            Some(result)
        })
        .collect()
}

fn minitest_file(file: &str) -> bool {
    file.starts_with("test/") && file.ends_with("_test.rb") && valid_file(Runner::Rails, file)
}

fn ruby_load_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with(['/', '-'])
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c))
        && path.split('/').all(|part| !part.is_empty() && part != "..")
}

fn construct(top: Option<&Path>, command: &str, files: &[String]) -> Option<String> {
    if files.is_empty() || command.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    let words = crate::command::parse(command).ok()?;
    let start = words.iter().position(|word| !word.assignment_ok)?;
    let args: Vec<&str> = words[start..]
        .iter()
        .map(|word| word.text.as_str())
        .collect();
    let (runner, tail) = runner(&args)?;
    if !options(runner, tail) || !files.iter().all(|file| valid_file(runner, file)) {
        return None;
    }

    let mut result = command.trim_end().to_owned();
    for file in files {
        let argument = match runner {
            Runner::Playwright => playwright_pattern(top?, file)?,
            _ => format!("./{file}"),
        };
        result.push(' ');
        result.push_str(&literal(&argument)?);
    }
    crate::command::parse(&result).ok()?;
    Some(result)
}

fn runner<'a>(args: &'a [&'a str]) -> Option<(Runner, &'a [&'a str])> {
    let (args, wrapper) = match args {
        ["bundle", "exec", rest @ ..] => (rest, "bundle"),
        ["npx", "--no-install", rest @ ..] | ["npx", rest @ ..] => (rest, "node"),
        ["npm", "exec", "--no", "--", rest @ ..] => (rest, "node"),
        ["pnpm", "exec", rest @ ..] => (rest, "node"),
        ["bunx", "--no-install", rest @ ..] => (rest, "node"),
        _ => (args, ""),
    };
    match args {
        ["node", rest @ ..] if wrapper.is_empty() => Some((Runner::Node, rest)),
        ["rspec" | "bin/rspec" | "./bin/rspec", rest @ ..]
            if wrapper.is_empty() || wrapper == "bundle" =>
        {
            Some((Runner::Rspec, rest))
        }
        ["rails" | "bin/rails" | "./bin/rails", "test", rest @ ..]
            if wrapper.is_empty() || wrapper == "bundle" =>
        {
            Some((Runner::Rails, rest))
        }
        [program, "test", rest @ ..]
            if is_playwright(program) && (wrapper.is_empty() || wrapper == "node") =>
        {
            Some((Runner::Playwright, rest))
        }
        _ => None,
    }
}

/// A bare `playwright`, or the executable a package manager links into a `.bin` directory.
fn is_playwright(program: &str) -> bool {
    let parts: Vec<&str> = program
        .strip_prefix("./")
        .unwrap_or(program)
        .split('/')
        .collect();
    match parts.as_slice() {
        ["playwright"] => true,
        [dir, ".bin", "playwright"] => !dir.is_empty() && *dir != "." && *dir != "..",
        _ => false,
    }
}

fn options(runner: Runner, args: &[&str]) -> bool {
    let (flags, values): (&[&str], &[&str]) = match runner {
        Runner::Node => (
            &[
                "--test",
                "--experimental-test-coverage",
                "--test-force-exit",
                "--enable-source-maps",
            ],
            &[
                "--import",
                "--require",
                "-r",
                "--loader",
                "--test-concurrency",
                "--test-timeout",
                "--test-reporter",
                "--test-reporter-destination",
                "--test-global-setup",
            ],
        ),
        Runner::Rspec => (
            &[
                "--color",
                "--colour",
                "--no-color",
                "--no-colour",
                "--fail-fast",
                "--backtrace",
            ],
            &[
                "--require",
                "-r",
                "--format",
                "-f",
                "--out",
                "-o",
                "--order",
                "--seed",
                "--options",
                "-O",
                "--default-path",
                "-I",
            ],
        ),
        Runner::Rails => (
            &["--verbose", "-v", "--fail-fast", "--backtrace"],
            &["--environment", "-e", "--seed"],
        ),
        Runner::Playwright => (
            &[
                "--headed",
                "--debug",
                "--forbid-only",
                "--fully-parallel",
                "--no-deps",
                "--quiet",
            ],
            &[
                "--config",
                "-c",
                "--project",
                "--workers",
                "-j",
                "--retries",
                "--repeat-each",
                "--timeout",
                "--global-timeout",
                "--reporter",
                "--output",
                "--browser",
                "--trace",
            ],
        ),
    };
    if runner == Runner::Node && args.iter().filter(|arg| **arg == "--test").count() != 1 {
        return false;
    }
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if flags.contains(arg) {
            continue;
        }
        if values.contains(arg) {
            if iter
                .next()
                .is_none_or(|value| value.is_empty() || value.starts_with('-'))
            {
                return false;
            }
        } else if !arg.split_once('=').is_some_and(|(name, value)| {
            values.contains(&name) && !value.is_empty() && !value.chars().any(char::is_control)
        }) {
            return false;
        }
    }
    true
}

fn valid_file(runner: Runner, file: &str) -> bool {
    if file.is_empty()
        || file.starts_with('/')
        || file
            .chars()
            .any(|c| c.is_control() || "\\:*?[]{}!()".contains(c))
        || file
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    match runner {
        Runner::Rspec | Runner::Rails => file.ends_with(".rb"),
        Runner::Node => [".js", ".mjs", ".cjs", ".ts", ".mts", ".cts"]
            .iter()
            .any(|ext| file.ends_with(ext)),
        Runner::Playwright => [".js", ".mjs", ".cjs", ".ts", ".mts", ".cts", ".jsx", ".tsx"]
            .iter()
            .any(|ext| file.ends_with(ext)),
    }
}

fn playwright_pattern(top: &Path, file: &str) -> Option<String> {
    if cfg!(windows)
        || !top.is_absolute()
        || top
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return None;
    }
    let top = top.to_str()?;
    if top
        .chars()
        .chain(file.chars())
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return None;
    }
    let path = format!("{}/{file}", top.trim_end_matches('/'));
    let mut pattern = String::from("/^");
    for c in path.chars() {
        if "\\^$.*+?()[]{}|".contains(c) {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    // `$` also matches before a final line break in JavaScript.
    pattern.push_str("$(?![\\s\\S])/");
    Some(pattern)
}

#[cfg(test)]
mod tests {
    use super::{with_minitest_files, with_test_files, with_test_files_in};
    use std::path::Path;

    #[test]
    fn related_runners_select_files_or_refuse_ambiguous_commands() {
        let cases: &[(&str, &str, &[&str], Option<&str>)] = &[
            (
                "node",
                "node --test",
                &["test/a.test.js", "test/b.test.js"],
                Some("node --test ./test/a.test.js ./test/b.test.js"),
            ),
            (
                "node settings",
                "MODE=ci node --import ./setup.mjs --test --test-reporter=spec",
                &["test/a test.js"],
                Some(
                    "MODE=ci node --import ./setup.mjs --test --test-reporter=spec './test/a test.js'",
                ),
            ),
            (
                "quoted filename",
                "node --test",
                &["test/user's.test.js"],
                Some("node --test './test/user'\"'\"'s.test.js'"),
            ),
            (
                "option-looking filename",
                "node --test",
                &["-test.js"],
                Some("node --test ./-test.js"),
            ),
            (
                "rspec settings",
                "bundle exec rspec --format documentation --seed=42",
                &["spec/a_spec.rb"],
                Some("bundle exec rspec --format documentation --seed=42 ./spec/a_spec.rb"),
            ),
            (
                "rspec binstub",
                "./bin/rspec",
                &["spec/a_spec.rb", "spec/b_spec.rb"],
                Some("./bin/rspec ./spec/a_spec.rb ./spec/b_spec.rb"),
            ),
            (
                "rails minitest",
                "bundle exec rails test --environment test",
                &["test/a_test.rb", "test/b_test.rb"],
                Some("bundle exec rails test --environment test ./test/a_test.rb ./test/b_test.rb"),
            ),
            (
                "npm exec playwright",
                "npm exec --no -- playwright test",
                &["ui/a.spec.ts"],
                Some("npm exec --no -- playwright test '/^/repo/ui/a\\.spec\\.ts$(?![\\s\\S])/'"),
            ),
            (
                "npx playwright",
                "npx --no-install playwright test",
                &["ui/a.spec.ts"],
                Some("npx --no-install playwright test '/^/repo/ui/a\\.spec\\.ts$(?![\\s\\S])/'"),
            ),
            (
                "bunx playwright",
                "bunx --no-install playwright test",
                &["ui/a.spec.ts"],
                Some("bunx --no-install playwright test '/^/repo/ui/a\\.spec\\.ts$(?![\\s\\S])/'"),
            ),
            (
                "playwright",
                "pnpm exec playwright test --project chromium --config=ui.config.ts",
                &["ui/a.spec.ts", "ui/b.spec.ts"],
                Some(
                    "pnpm exec playwright test --project chromium --config=ui.config.ts '/^/repo/ui/a\\.spec\\.ts$(?![\\s\\S])/' '/^/repo/ui/b\\.spec\\.ts$(?![\\s\\S])/'",
                ),
            ),
            ("empty files", "node --test", &[], None),
            ("script", "npm test", &["test/a.test.js"], None),
            (
                "single-command API refuses ruby",
                "ruby -Itest test/a_test.rb",
                &["test/b_test.rb"],
                None,
            ),
            (
                "node without test",
                "node --version",
                &["test/a.test.js"],
                None,
            ),
            (
                "existing selection",
                "rspec spec",
                &["spec/a_spec.rb"],
                None,
            ),
            (
                "node selection",
                "node --test test/a.test.js",
                &["test/b.test.js"],
                None,
            ),
            (
                "playwright selection",
                "playwright test old.spec.ts",
                &["ui/a.spec.ts"],
                None,
            ),
            (
                "unknown option",
                "rspec --unknown value",
                &["spec/a_spec.rb"],
                None,
            ),
            (
                "missing value",
                "playwright test --project",
                &["ui/a.spec.ts"],
                None,
            ),
            (
                "option consumes option",
                "playwright test --project --headed",
                &["ui/a.spec.ts"],
                None,
            ),
            (
                "name filter",
                "node --test --test-name-pattern example",
                &["test/a.test.js"],
                None,
            ),
            ("separator", "rspec --", &["spec/a_spec.rb"], None),
            ("shell", "node --test && other", &["test/a.test.js"], None),
            ("unsafe file glob", "node --test", &["test/*.test.js"], None),
            ("unsafe file bracket", "rspec", &["spec/a[1].rb"], None),
            ("unsafe file colon", "rspec", &["spec/a.rb:4"], None),
            (
                "path traversal",
                "node --test",
                &["test/../a.test.js"],
                None,
            ),
            ("absolute file", "node --test", &["/test/a.test.js"], None),
            ("control file", "node --test", &["test/a\0.test.js"], None),
            ("wrong extension", "node --test", &["test/data.json"], None),
            (
                "wrong wrapper",
                "bundle exec playwright test",
                &["ui/a.spec.ts"],
                None,
            ),
        ];
        for (name, command, files, expected) in cases {
            let files: Vec<String> = files.iter().map(|file| (*file).into()).collect();
            let actual = with_test_files_in(Path::new("/repo"), command, &files);
            #[cfg(windows)]
            if command.contains("playwright") && expected.is_some() {
                assert_eq!(actual, None, "{name}");
                continue;
            }
            assert_eq!(actual.as_deref(), *expected, "{name}");
        }
        // Name, command, selected files, expected commands.
        type RubyCase<'a> = (&'a str, &'a str, &'a [&'a str], Option<&'a [&'a str]>);
        let ruby_cases: &[RubyCase] = &[
            (
                "one Ruby process per file",
                "ruby -Itest test/old_test.rb",
                &["test/a_test.rb", "test/nested/b_test.rb"],
                Some(&[
                    "ruby -Itest ./test/a_test.rb",
                    "ruby -Itest ./test/nested/b_test.rb",
                ]),
            ),
            (
                "environment and Ruby settings",
                "MODE='test env' ruby -w -I lib -I test ./test/old_test.rb",
                &["test/a test_test.rb"],
                Some(&["MODE='test env' ruby -w -I lib -I test './test/a test_test.rb'"]),
            ),
            (
                "attached load paths and warning level",
                "ruby -Ilib -I./test -W0 test/old_test.rb",
                &["test/a_test.rb"],
                Some(&["ruby -Ilib -I./test -W0 ./test/a_test.rb"]),
            ),
            ("no files", "ruby -Itest test/old_test.rb", &[], None),
            (
                "launcher",
                "ruby -Itest test/run.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "non-test script",
                "ruby -Itest tools/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "non-test file",
                "ruby -Itest test/old_test.rb",
                &["test/helper.rb"],
                None,
            ),
            (
                "file outside test folder",
                "ruby -Itest test/old_test.rb",
                &["other/a_test.rb"],
                None,
            ),
            (
                "no test load path",
                "ruby -Ilib test/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "multiple script arguments",
                "ruby -Itest test/old_test.rb test/other_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "script arguments",
                "ruby -Itest test/old_test.rb --seed 1",
                &["test/a_test.rb"],
                None,
            ),
            (
                "inline code",
                "ruby -Itest -e test/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "preloaded script",
                "ruby -Itest -rtest/helper test/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "directory change",
                "ruby -Itest -Cdir test/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "unsafe load path",
                "ruby -Itest -I../other test/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "path list",
                "ruby -Itest:lib test/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "unsafe selected path",
                "ruby -Itest test/old_test.rb",
                &["test/../a_test.rb"],
                None,
            ),
            (
                "glob selected path",
                "ruby -Itest test/old_test.rb",
                &["test/*_test.rb"],
                None,
            ),
            (
                "wrapped ruby",
                "bundle exec ruby -Itest test/old_test.rb",
                &["test/a_test.rb"],
                None,
            ),
            (
                "shell command",
                "ruby -Itest test/old_test.rb && other",
                &["test/a_test.rb"],
                None,
            ),
        ];
        for (name, command, files, expected) in ruby_cases {
            let files: Vec<String> = files.iter().map(|file| (*file).into()).collect();
            let actual = with_minitest_files(command, &files);
            assert_eq!(
                actual.as_deref(),
                expected
                    .map(|items| items
                        .iter()
                        .map(|item| (*item).to_owned())
                        .collect::<Vec<_>>())
                    .as_deref(),
                "{name}"
            );
        }

        let node_files = vec!["test/a.test.js".to_owned()];
        assert_eq!(
            with_test_files("node --test", &node_files).as_deref(),
            Some("node --test ./test/a.test.js")
        );
        let files = vec!["ui/a.spec.ts".to_owned()];
        assert_eq!(with_test_files("playwright test", &files), None);
        assert_eq!(
            with_test_files_in(Path::new("relative"), "playwright test", &files),
            None
        );
    }
}
