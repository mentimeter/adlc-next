//! Runner results at `build` (contract §11.1, "Runner results at `build`").
//!
//! A pack can name test runner commands that report each test file themselves. When a
//! `build` test command has such a form, the core appends the reporter arguments of the
//! pack and reads the results file that the runner writes. This module finds the form of a
//! command and decides which frozen test files each command must prove.
use crate::{
    freeze::FrozenFile,
    manifest::{Pack, RunnerForm},
    mutation::related::{literal, match_prefix, matches_words},
    static_commands, test_proof,
};
use adlc_ticket::program::{Word, words};
use std::{collections::BTreeMap, path::Path};

/// The placeholder for the results file in the arguments of a runner form.
const RESULTS: &str = "{results}";

/// How the core asks one test command for runner results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ask {
    /// The words between the command and the runner arguments. `--` for an npm script.
    separator: Vec<String>,
    /// The arguments of the form. One of them holds [`RESULTS`].
    args: Vec<String>,
    /// The format of the results file.
    pub format: String,
    /// The frozen test files that the runner must report.
    files: Vec<String>,
}

impl Ask {
    /// The arguments that follow the configured command, with `results` as the results file.
    pub(crate) fn args(&self, results: &Path) -> Vec<String> {
        let results = results.to_string_lossy();
        self.separator
            .iter()
            .cloned()
            .chain(self.args.iter().map(|arg| arg.replace(RESULTS, &results)))
            .collect()
    }

    /// `command` and then the arguments, as one command text. Each argument is a literal
    /// word. `None` when an argument cannot be written as one.
    pub(crate) fn command(&self, command: &str, results: &Path) -> Option<String> {
        let mut text = command.trim_end().to_string();
        for arg in self.args(results) {
            text.push(' ');
            text.push_str(&literal(&arg)?);
        }
        Some(text)
    }

    /// The arguments as the refusal shows them, with the placeholder for the file.
    pub(crate) fn shown(&self) -> String {
        self.args.join(" ")
    }
}

/// Whether a word of a command sets an option that the form sets itself. `--name`,
/// `--name=value` and `--name.key=value` set the option `--name`.
fn refused(form: &RunnerForm, word: &str) -> bool {
    word == "--"
        || form.refuse_args.iter().any(|option| {
            word.strip_prefix(option.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['=', '.']))
        })
}

/// The form of the words `args` when they are a plain runner command of `pack`: nothing or
/// one of the pack's prefixes, then the words of a form, then arguments that set none of
/// the options of the form. Without `prefixes`, the runner must be the first word.
fn plain<'a>(pack: &'a Pack, args: &[Word], prefixes: bool) -> Option<&'a RunnerForm> {
    let runners = &pack.test.runners;
    let starts: Vec<usize> = std::iter::once(0)
        .chain(
            runners
                .prefixes
                .iter()
                .filter(|prefix| {
                    prefixes
                        && args
                            .get(..prefix.len())
                            .is_some_and(|words| match_prefix(words, prefix).is_some())
                })
                .map(Vec::len),
        )
        .collect();
    runners.forms.iter().find(|form| {
        starts.iter().any(|start| {
            let end = start + form.words.len();
            args.get(*start..end)
                .is_some_and(|words| matches_words(words, &form.words))
                && args[end..].iter().all(|word| !refused(form, &word.text))
        })
    })
}

/// The words of `command` after its variable assignments.
fn program_words(command: &str) -> Option<Vec<Word>> {
    let mut all = words(command).ok()?;
    let program = all.iter().position(|word| !word.assignment_ok)?;
    Some(all.split_off(program))
}

/// Whether the text of a package script is plain words. The package manager gives the text
/// to a shell, so any other character can change what the appended arguments mean.
fn plain_script(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, ' ' | '-' | '_' | '.' | '/' | '=' | ':' | '@' | ',' | '+')
        })
}

/// How the core asks `command` for the runner results of `pack`, or `None` when the
/// command has no form that the core knows.
///
/// - A command that runs the runner itself asks with the arguments of the form.
/// - A command that runs a package script asks through the package manager, when the text of
///   the script at the run base is a plain runner command and the working tree holds the
///   same text.
pub(crate) fn ask(top: &Path, base: &str, pack: &Pack, command: &str) -> Option<Ask> {
    if pack.test.runners.forms.is_empty() {
        return None;
    }
    let found = |form: &RunnerForm, separator: &[&str]| Ask {
        separator: separator.iter().map(|word| (*word).to_string()).collect(),
        args: form.args.clone(),
        format: form.results.clone(),
        files: form.files.clone(),
    };
    let args = program_words(command)?;
    let Some(script) = test_proof::script_of(command) else {
        return plain(pack, &args, true).map(|form| found(form, &[]));
    };
    let texts = static_commands::script_texts(top, base, &script.file, &script.name)?;
    match (&texts.base, &texts.working) {
        // `pnpm vitest run` runs the program `vitest` when the package has no script of
        // that name. The runner must follow the manager with no option between them.
        (None, None)
            if script.bare
                && !script.folder_option
                && args.get(1).is_some_and(|word| word.text == script.name) =>
        {
            plain(pack, &args[1..], false).map(|form| found(form, &[]))
        }
        (Some(before), Some(after)) if texts.in_base && before == after => {
            let separator = script.pass_through()?;
            if !plain_script(before) {
                return None;
            }
            let script = program_words(before)?;
            plain(pack, &script, true).map(|form| found(form, separator))
        }
        _ => None,
    }
}

/// One frozen test file that a runner command must report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Required {
    pub path: String,
    /// The indexes of the test commands that cover the file and that the core asks.
    pub runs: Vec<usize>,
}

/// The frozen test files that no test command proves, and the commands that cover them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Unproven {
    pub files: Vec<String>,
    pub commands: Vec<String>,
}

/// What `build` asks of its test commands, and what it cannot prove.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// For each test command, in run order: how the core asks it for runner results.
    pub asks: Vec<Option<Ask>>,
    pub required: Vec<Required>,
    pub unproven: Unproven,
}

/// Decide which frozen test files the runner results must prove.
///
/// A frozen test file counts when a pack whose `testFiles` match it names runner forms, and
/// no such pack names a result format in `chosen` or in its manifest. `runs` are the selected
/// test commands, each with the paths of its scopes, or `None` for `test.command`.
///
/// - A command covers the file when it is `test.command` or its scope paths match the file.
/// - The core asks a covering command when it has a form of the pack and the form's `files`
///   match the file. The file is then required.
/// - A file with covering commands and none that the core asks is unproven.
pub(crate) fn plan(
    top: &Path,
    base: &str,
    packs: &[Pack],
    chosen: &BTreeMap<String, String>,
    frozen: &[FrozenFile],
    runs: &[(&str, Option<Vec<&str>>)],
) -> Plan {
    let mut plan = Plan {
        asks: vec![None; runs.len()],
        ..Plan::default()
    };
    // The form of each command, per pack, found once.
    let mut known: BTreeMap<(usize, usize), Option<Ask>> = BTreeMap::new();
    for file in frozen.iter().filter(|file| file.sha256 != "deleted") {
        let own: Vec<(usize, &Pack)> = packs
            .iter()
            .enumerate()
            .filter(|(_, pack)| pack.is_test(&file.path))
            .collect();
        if own
            .iter()
            .any(|(_, pack)| chosen.contains_key(&pack.id) || pack.test.results.is_some())
        {
            continue;
        }
        let Some((at, pack)) = own
            .into_iter()
            .find(|(_, pack)| !pack.test.runners.forms.is_empty())
        else {
            continue;
        };
        let covering: Vec<usize> = runs
            .iter()
            .enumerate()
            .filter(|(_, (_, scope))| {
                scope.as_ref().is_none_or(|scope| {
                    scope
                        .iter()
                        .any(|pattern| adlc_paths::glob::matches(pattern, &file.path))
                })
            })
            .map(|(index, _)| index)
            .collect();
        if covering.is_empty() {
            continue;
        }
        let mut asked = Vec::new();
        for index in &covering {
            let ask = known
                .entry((at, *index))
                .or_insert_with(|| ask(top, base, pack, runs[*index].0));
            if let Some(ask) = ask
                && adlc_paths::glob::any_match(&ask.files, &file.path)
            {
                plan.asks[*index].get_or_insert_with(|| ask.clone());
                asked.push(*index);
            }
        }
        if asked.is_empty() {
            plan.unproven.files.push(file.path.clone());
            for index in covering {
                let command = runs[index].0.to_string();
                if !plan.unproven.commands.contains(&command) {
                    plan.unproven.commands.push(command);
                }
            }
        } else {
            plan.required.push(Required {
                path: file.path.clone(),
                runs: asked,
            });
        }
    }
    plan.unproven.files.sort();
    plan.unproven.files.dedup();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typescript() -> &'static Pack {
        crate::manifest::builtin()
            .unwrap()
            .iter()
            .find(|pack| pack.id == "typescript")
            .unwrap()
    }

    fn form(command: &str) -> Option<String> {
        let args = program_words(command)?;
        plain(typescript(), &args, true).map(|form| form.words.join(" "))
    }

    #[test]
    fn a_plain_runner_command_has_a_form() {
        for (command, runner) in [
            ("vitest run", "vitest run"),
            ("CI=1 vitest run", "vitest run"),
            ("./node_modules/.bin/vitest run", "vitest run"),
            ("npx vitest run", "vitest run"),
            ("npx --no-install vitest run --coverage", "vitest run"),
            ("pnpm exec vitest run src", "vitest run"),
            ("pnpm --dir apps/web exec -- vitest run", "vitest run"),
            ("pnpm -C apps/web exec vitest run", "vitest run"),
            ("yarn exec -- vitest run", "vitest run"),
            ("node node_modules/.bin/vitest run", "vitest run"),
            ("bunx vitest run", "vitest run"),
            ("jest", "jest"),
            ("npx jest --ci --runInBand", "jest"),
            ("npm exec -- jest", "jest"),
            ("jest --config jest.config.js src/a.test.js", "jest"),
            ("jest --reporters=default", "jest"),
        ] {
            assert_eq!(form(command).as_deref(), Some(runner), "{command}");
        }
    }

    #[test]
    fn a_command_that_the_core_does_not_know_has_no_form() {
        for command in [
            // Not the runner, or not its run command.
            "vitest",
            "vitest related src/a.ts",
            "vitest watch",
            "cargo test",
            "node scripts/test.mjs",
            "sh -c 'vitest run'",
            "turbo run test",
            // The command sets the reporter or the output file itself.
            "vitest run --reporter=junit",
            "vitest run --reporter junit",
            "vitest run --outputFile=out.json",
            "vitest run --outputFile.junit=out.xml",
            "jest --json",
            "jest --json --outputFile=out.json",
            "jest --outputFile out.json",
            // The words after `--` are no options, so appended options would be operands.
            "vitest run -- src",
            "jest -- src",
            // A prefix that the pack does not list. `yarn exec` without `--` reads the
            // options itself.
            "yarn exec vitest run",
            "yarn exec jest",
            "time vitest run",
            "npm exec vitest run",
            // A manager before the runner needs the package scripts, which `ask` reads.
            "pnpm vitest run",
            "yarn jest",
        ] {
            assert_eq!(form(command), None, "{command}");
        }
        // `--reporters` is another option of jest than `--json`.
        assert!(!refused(&typescript().test.runners.forms[1], "--jsonify"));
        assert!(refused(&typescript().test.runners.forms[0], "--reporter"));
        assert!(!refused(&typescript().test.runners.forms[0], "--reporters"));
    }

    #[test]
    fn a_script_text_with_shell_syntax_is_not_plain() {
        for text in ["vitest run", "CI=1 vitest run --coverage", "jest --ci"] {
            assert!(plain_script(text), "{text}");
        }
        for text in [
            "",
            "tsc && vitest run",
            "vitest run; true",
            "vitest run | tee log",
            "vitest run > out",
            "vitest run $EXTRA",
            "vitest run \"a b\"",
            "vitest run #",
            "vitest run\n",
        ] {
            assert!(!plain_script(text), "{text:?}");
        }
    }

    #[test]
    fn the_arguments_name_the_results_file_and_stay_literal_words() {
        let ask = Ask {
            separator: vec!["--".into()],
            args: vec!["--json".into(), "--outputFile={results}".into()],
            format: "jest-json".into(),
            files: Vec::new(),
        };
        let results = Path::new("/tmp/results dir/test.results");
        assert_eq!(
            ask.args(results),
            ["--", "--json", "--outputFile=/tmp/results dir/test.results"]
        );
        let command = ask.command("npm test ", results).unwrap();
        assert_eq!(
            crate::command::words(&command),
            [
                "npm",
                "test",
                "--",
                "--json",
                "--outputFile=/tmp/results dir/test.results"
            ]
        );
        assert_eq!(ask.shown(), "--json --outputFile={results}");
    }

    fn frozen(path: &str) -> FrozenFile {
        FrozenFile {
            path: path.into(),
            sha256: "00".into(),
            modules: None,
        }
    }

    #[test]
    fn plan_requires_the_files_that_a_known_command_covers() {
        let top = Path::new("/nonexistent");
        let packs = crate::manifest::builtin().unwrap();
        let files = [
            frozen("web/src/a.test.ts"),
            frozen("web/src/__tests__/helper.ts"),
            frozen("api/src/b.spec.js"),
            frozen("tests/passing.rs"),
            FrozenFile {
                path: "web/src/gone.test.ts".into(),
                sha256: "deleted".into(),
                modules: None,
            },
        ];
        // One scope runs vitest, the other a command that the core does not know.
        let runs = [
            ("npx vitest run", Some(vec!["web/**"])),
            ("node scripts/test.mjs", Some(vec!["api/**"])),
        ];
        let plan = plan(top, "HEAD", packs, &BTreeMap::new(), &files, &runs);
        assert!(plan.asks[0].is_some() && plan.asks[1].is_none());
        assert_eq!(
            plan.required,
            [Required {
                path: "web/src/a.test.ts".into(),
                runs: vec![0]
            }]
        );
        // The helper has no test name, and the other command has no known form.
        assert_eq!(
            plan.unproven,
            Unproven {
                files: vec![
                    "api/src/b.spec.js".into(),
                    "web/src/__tests__/helper.ts".into()
                ],
                commands: vec!["npx vitest run".into(), "node scripts/test.mjs".into()],
            }
        );
        // `test.command` covers every file.
        let plan = super::plan(
            top,
            "HEAD",
            packs,
            &BTreeMap::new(),
            &files,
            &[("jest", None)],
        );
        let required: Vec<&str> = plan.required.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(required, ["web/src/a.test.ts", "api/src/b.spec.js"]);
        assert_eq!(plan.unproven.files, ["web/src/__tests__/helper.ts"]);
        // A repository that names a result format for the pack keeps that rule alone.
        let chosen = BTreeMap::from([("typescript".to_string(), "junit".to_string())]);
        let plan = super::plan(top, "HEAD", packs, &chosen, &files, &[("jest", None)]);
        assert!(plan.asks[0].is_none() && plan.required.is_empty());
        assert_eq!(plan.unproven, Unproven::default());
        // A run without a frozen test of the pack asks nothing.
        let plan = super::plan(
            top,
            "HEAD",
            packs,
            &BTreeMap::new(),
            &[frozen("tests/passing.rs")],
            &[("jest", None)],
        );
        assert!(plan.asks[0].is_none() && plan.required.is_empty());
        assert_eq!(plan.unproven, Unproven::default());
    }
}
