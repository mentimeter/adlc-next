//! The verb table of the command line. Help, the table tests and shell completion read it.
//!
//! The parser in [`crate::cli`] keeps its own checks, refusals and exit codes. A test in this
//! module fails when the parser names a verb or flag that the table does not hold, or the reverse.

/// Where the candidates for a value come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum Values {
    /// Free text: completion offers nothing.
    Free,
    /// A fixed list.
    Fixed(&'static [&'static str]),
    /// The runs in this repository: each id, and the run's folder name when it is readable.
    /// `--run` also takes a run's handle or code.
    Runs,
    /// The steps of this branch's run.
    Steps,
    /// The open question ids of this branch's run.
    Questions,
    /// The options of the question named by the previous word.
    QuestionOptions,
    /// Signals, steps of this branch's run and `reviewer.<id>`.
    WhyTargets,
    /// The setting keys.
    SettingKeys,
    /// The values of the setting named by the previous word.
    SettingValues,
    /// The conformance areas.
    Areas,
    /// The row numbers of the dashboard.
    DashboardRows,
}

/// A flag of a verb, with the values it takes, if any.
#[derive(Debug)]
pub struct Flag {
    pub name: &'static str,
    pub value: Option<Values>,
    /// A flag of a form that only the owner runs, in their own clone. Completion offers
    /// it only after the person types `-`.
    pub owner: bool,
    /// A flag that must come before the free text, right after the first argument.
    /// Completion does not offer it once the text has started.
    pub before_text: bool,
}

/// One verb of the command line.
#[derive(Debug)]
pub struct Verb {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub flags: &'static [Flag],
    /// The values of each positional argument, in order. Later arguments are free text.
    pub args: &'static [Values],
    /// The verb's lines in `--help`. Empty for a hidden verb.
    pub help: &'static str,
}

impl Verb {
    pub fn hidden(&self) -> bool {
        self.help.is_empty()
    }

    pub fn flag(&self, name: &str) -> Option<&Flag> {
        self.flags.iter().find(|flag| flag.name == name)
    }
}

const fn flag(name: &'static str) -> Flag {
    Flag {
        name,
        value: None,
        owner: false,
        before_text: false,
    }
}

/// The older name of `done --test-report`. The parser still takes it; help and completion
/// name only the new flag.
pub(crate) const OLD_TEST_REPORT_FLAG: &str = "--frozen-test-wrong";
/// The older name of `done --triage-reply`. The parser still takes it; help and completion
/// name only the new flag.
pub(crate) const OLD_JUDGE_REPLY_FLAG: &str = "--judge-reply";

const fn valued(name: &'static str, value: Values) -> Flag {
    Flag {
        name,
        value: Some(value),
        owner: false,
        before_text: false,
    }
}

/// A flag of the owner's form of a verb: see [`Flag::owner`].
const fn owner(flag: Flag) -> Flag {
    Flag {
        owner: true,
        ..flag
    }
}

/// A flag that must come before the free text: see [`Flag::before_text`].
const fn before_text(flag: Flag) -> Flag {
    Flag {
        before_text: true,
        ..flag
    }
}

/// The hidden verb that the shell scripts call on Tab.
/// The harness names that `setup` and `disable` take.
const HARNESSES: Values = Values::Fixed(&["claude-code", "opencode"]);

pub const COMPLETE_VERB: &str = "__complete";

/// The hidden verb that an older core's `adlc-next update` runs on the new build: it prints
/// what the new build does with each open run of the repository.
pub use adlc::update_preview::OPEN_RUNS_VERB;

/// The hidden verb that `start` runs as a process of its own to install a newer release after
/// its reply.
pub use adlc::auto_update::VERB as AUTO_UPDATE_VERB;

/// The hidden verb that a build runs on a kept copy of an older build: it takes one request of
/// the MCP server and prints the reply (`__forward mcp`).
pub use adlc::kept_forward::FORWARD_VERB;

/// The shells that `completion` prints a script for.
pub const SHELLS: &[&str] = &["zsh", "bash", "fish"];

/// Options that come before the verb.
pub const GLOBAL: &[Flag] = &[
    valued("--session", Values::Free),
    valued("--run", Values::Runs),
    flag("--help"),
    flag("--version"),
];

/// Every verb, in help order.
pub const VERBS: &[Verb] = &[
    Verb {
        name: "start",
        aliases: &[],
        flags: &[
            valued("--grant", Values::Free),
            valued("--artifacts", Values::Fixed(&["off", "complex", "most", "every"])),
            valued("--diagram", Values::Fixed(&["off", "complex", "most", "every"])),
            valued("--model", Values::Free),
            valued("--set", Values::Free),
            valued("--context-file", Values::Free),
            valued("--request-kind", Values::Fixed(&["no-change"])),
            valued("--handoff", Values::Free),
            valued("--parent", Values::Free),
        ],
        args: &[Values::Free],
        help: "  start [--grant ID] [--artifacts LEVEL] [--diagram LEVEL] [--model [ROLE=]MODEL]… [--set KEY=VALUE]… [--context-file PATH] [--request-kind no-change] [--handoff ID] [--parent BRANCH] [<request…>]
                          begin a run, with an optional grant; --artifacts sets
                          the pull request artifacts level and --diagram the
                          plan diagram level for this run only; --model sets
                          the model of planner, builder or fixer for this run
                          only, the planner when no role is named, and picks
                          the latest full model that matches; --set KEY=VALUE sets a setting for this
                          run only, and models.ROLE=MODEL is --model;
                          --context-file
                          names a file with the agent's context of the chat:
                          the agreed plan, decisions with the owner's answers,
                          constraints, links and open questions;
                          --request-kind no-change says the request names no
                          change, so ADLC asks what the run should change;
                          --handoff
                          starts from the request and context that a long chat
                          saved for a fresh session; --parent starts the run
                          on an unmerged parent branch and certifies only the
                          commits after its tip;
                          with no request, check existing commits. From the
                          default or a merged branch, hand off to a worktree at
                          origin's default tip when possible",
    },
    Verb {
        name: "next",
        aliases: &[],
        flags: &[valued("--set", Values::Free)],
        args: &[],
        help: "  next [--set KEY=VALUE]… show the open step again; --set changes a
                          setting for this run only, or KEY=normal removes
                          the run's value",
    },
    Verb {
        name: "done",
        aliases: &[],
        flags: &[
            valued("--step", Values::Steps),
            valued("--test-report", Values::Free),
            valued("--description", Values::Free),
            valued("--items", Values::Free),
            valued("--triage-reply", Values::Free),
        ],
        args: &[],
        help: "  done [--step ID] [--test-report REPORT] [--description TEXT] [--items IDS] [--triage-reply ID=PATH]…
                          report the open step finished; at build, --test-report
                          reports a failing test outside the change and asks the owner;
                          at a feedback round build, --items lists the picked item ids
                          that the builder left for the owner;
                          at pull-request, --description checks the description and
                          saves it as the body file; --triage-reply reads a packet reply
                          from a file",
    },
    Verb {
        name: "answer",
        aliases: &[],
        // The remote form is the owner's, in their own clone.
        flags: &[
            before_text(valued("--reply", Values::Free)),
            owner(flag("--remote")),
            owner(valued("--run", Values::Free)),
            owner(valued("--generation", Values::Free)),
            owner(valued("--answers", Values::Free)),
            owner(valued("--key", Values::Free)),
        ],
        args: &[Values::Questions, Values::QuestionOptions],
        help: "  answer <qid> [--reply WORDS] [<text…>]
                          submit the owner's answer; --reply takes the owner's exact words only
  answer --remote --run ID --generation G --answers N QID retry|stop [--key PATH]
                          sign an answer to a handover on another machine, in a person's terminal",
    },
    Verb {
        name: "status",
        aliases: &[],
        flags: &[flag("--json")],
        args: &[],
        help: "  status [--json]         where the run is and who is waiting",
    },
    Verb {
        name: "rebase",
        aliases: &[],
        flags: &[],
        args: &[],
        help: "  rebase                  move a run before approval onto the newest default branch",
    },
    Verb {
        name: "move",
        aliases: &[],
        flags: &[valued("--run", Values::Runs)],
        args: &[],
        help: "  move [--run ID]         move an approved run onto the newest default branch,
                          in a separate worktree, in a person's terminal",
    },
    Verb {
        name: "restack",
        aliases: &[],
        flags: &[],
        args: &[],
        help: "  restack                 after the parent branch merged, move a stacked run's
                          own commits onto the default branch and retarget its
                          pull request, in a person's terminal",
    },
    Verb {
        name: "dashboard",
        aliases: &["dash"],
        flags: &[
            flag("--web"),
            flag("--cli"),
            flag("--once"),
            flag("--json"),
            flag("--all"),
            flag("--ascii"),
            valued("--port", Values::Free),
            flag("--no-open"),
            flag("--serve"),
            valued("--open", Values::DashboardRows),
        ],
        args: &[],
        help: "  dashboard | dash [--web | --cli | --once | --json] [--serve] [--all] [--ascii]
                   [--port N] [--no-open] [--open N]
                          open the web dashboard in your browser; --cli shows the
                          live terminal view, --once a table; --serve prints one JSON
                          line {url, token} and exits when its input closes",
    },
    Verb {
        name: "runs",
        aliases: &[],
        flags: &[],
        args: &[],
        help: "  runs                    list every open run in this repository as JSON",
    },
    Verb {
        name: "why",
        aliases: &[],
        flags: &[flag("--json")],
        args: &[Values::WhyTargets],
        help: "  why [--json] [signal, step or reviewer.<id>]  why a signal, step or reviewer applies",
    },
    Verb {
        name: "serve",
        aliases: &[],
        flags: &[],
        args: &[],
        help: "  serve                   JSON Lines on stdin and stdout, for harness plugins",
    },
    Verb {
        name: "hook",
        aliases: &[],
        flags: &[],
        args: &[Values::Fixed(&["session-start", "pre-tool-use", "post-tool-use", "stop"])],
        help: "  hook <event>            one Claude Code hook, JSON on stdin: session-start, pre-tool-use, post-tool-use or stop",
    },
    Verb {
        name: "mcp",
        aliases: &[],
        flags: &[],
        args: &[],
        help: "  mcp                     the MCP server that Claude Code starts, with the adlc_next tool",
    },
    Verb {
        name: "approve",
        aliases: &[],
        flags: &[
            valued("--run", Values::Runs),
            flag("--without-team-review"),
            valued("--waive", Values::Steps),
            flag("--chat"),
            valued("--remote", Values::Free),
            valued("--key", Values::Free),
        ],
        args: &[],
        help: "  approve [--run ID] [--without-team-review]
                          approve the covered plan in a person's terminal
  approve [--run ID] --waive STEP
                          waive a step that did not run, in a person's terminal
  approve --chat          for harness plugins: sign a plan the person approved in the chat prompt
  approve --remote BRANCH --run ID [--key PATH]
                          sign an approval for a run on another machine, in a person's terminal",
    },
    Verb {
        name: "grant",
        aliases: &[],
        flags: &[
            valued("--scope", Values::Free),
            valued("--expires", Values::Fixed(&["8h", "1d", "7d", "30d"])),
            flag("--standing"),
        ],
        args: &[],
        help: "  grant --scope GATES|all --expires DURATION [--standing]
                          let runs settle the named grant gates, in a person's terminal",
    },
    Verb {
        name: "stop",
        aliases: &[],
        flags: &[
            valued("--run", Values::Runs),
            flag("--json"),
            flag("--remote"),
            valued("--key", Values::Free),
        ],
        args: &[],
        help: "  stop [--run ID] [--json]  stop an open run in a person's terminal
  stop --remote --run ID [--key PATH]
                          sign a stop for a run on another machine, in a person's terminal",
    },
    Verb {
        name: "resume",
        aliases: &[],
        flags: &[valued("--run", Values::Runs)],
        args: &[],
        help: "  resume [--run ID]       resume a stopped run at its stopped step, in a person's terminal",
    },
    Verb {
        name: "archive",
        aliases: &[],
        flags: &[
            flag("--remote"),
            valued("--run", Values::Free),
            valued("--key", Values::Free),
        ],
        args: &[],
        help: "  archive --remote --run ID [--key PATH]
                          sign an archive of a stopped run on another machine, in a person's terminal",
    },
    Verb {
        name: "delegate",
        aliases: &[],
        flags: &[
            flag("--remote"),
            valued("--run", Values::Free),
            valued("--key", Values::Free),
        ],
        args: &[],
        help: "  delegate --remote --run ID [--key PATH]
                          delegate the signer key of an express or policy run on another machine,
                          in a person's terminal",
    },
    Verb {
        name: "countersign",
        aliases: &[],
        flags: &[
            flag("--remote"),
            valued("--run", Values::Free),
            valued("--key", Values::Free),
        ],
        args: &[],
        help: "  countersign --remote --run ID [--key PATH]
                          countersign the certificate of a finished run for the gate, in a
                          person's terminal",
    },
    Verb {
        name: "report",
        aliases: &[],
        flags: &[valued("--run", Values::Runs)],
        args: &[],
        help: "  report [--run ID]       print a scrubbed diagnostic bundle",
    },
    Verb {
        name: "artifacts",
        aliases: &[],
        flags: &[valued("--run", Values::Runs), flag("--publish"), flag("--yes")],
        args: &[],
        help: "  artifacts [--run ID]    write the run's pull request pages again into its run folder, from its records
  artifacts --publish [--run ID] [--yes]
                          also publish them on the run's pull request, then ask before the ADLC block of
                          its description links the run report (--yes: without asking)",
    },
    Verb {
        name: "feedback",
        aliases: &[],
        flags: &[valued("--run", Values::Runs)],
        args: &[],
        help: "  feedback [--run ID]     list the pull request's CI failures, comments and bot findings, and the run's unfixed review findings",
    },
    Verb {
        name: "reopen",
        aliases: &[],
        flags: &[
            valued("--run", Values::Runs),
            flag("--remote"),
            valued("--head", Values::Free),
            valued("--key", Values::Free),
        ],
        args: &[],
        help: "  reopen [--run ID] ITEM...
                          reopen a finished run to address feedback items, in a person's terminal
  reopen --remote --run ID [--head COMMIT] ITEM... [--key PATH]
                          sign a reopen for a run on another machine, in a person's terminal",
    },
    Verb {
        name: "repin",
        aliases: &[],
        flags: &[
            valued("--run", Values::Runs),
            flag("--remote"),
            valued("--routes", Values::Free),
            valued("--address", Values::Free),
            valued("--key", Values::Free),
        ],
        args: &[],
        help: "  repin [--run ID] --address NAME=ADDRESS...
                          accept a run's changed proxy address as its new route pin,
                          in the owner's own terminal
  repin --remote --run ID --routes DIGEST --address NAME=ADDRESS... [--key PATH]
                          sign a re-pin for a run on another machine, in the owner's own terminal",
    },
    Verb {
        name: "learn",
        aliases: &[],
        flags: &[
            valued("--days", Values::Free),
            valued("--runs", Values::Free),
            flag("--open-pr"),
            flag("--retire"),
            valued("--statement", Values::Free),
            valued("--head", Values::Free),
        ],
        args: &[Values::Fixed(&["report", "propose", "export", "verify"])],
        help: "  learn report [--days N] [--runs N]
                          count recurring finding fingerprints in merged, certified runs (read-only)
  learn propose [--days N] [--runs N] [--open-pr] [--statement FILE]
                          propose lint rules, review rules and agent notes from approved runs; a dry run unless --open-pr
  learn propose --retire [--open-pr] [--statement FILE]
                          propose to retire learnings that no longer earn their keep; a dry run unless --open-pr
  learn export            print the merged learnings of the default branch as portable JSON (read-only)
  learn verify --statement FILE --head REV
                          check that a learn statement binds the learn pull request at REV (read-only)",
    },
    Verb {
        name: "stats",
        aliases: &[],
        flags: &[
            flag("--json"),
            flag("--records"),
            valued("--by", Values::Fixed(&["step", "model", "month", "version"])),
        ],
        args: &[],
        help: "  stats [--json]          show cost and items per judgment check, and time and repeats per step, in this repository's runs (read-only)
  stats --records [--by step|model|month|version] [--json]
                          show the run stats that the committed run records hold, from the git history (read-only)",
    },
    Verb {
        name: "verify",
        aliases: &[],
        flags: &[
            valued("--chain", Values::Free),
            valued("--mode", Values::Fixed(&["off", "warn", "enforce"])),
            valued("--repo", Values::Free),
            flag("--allow-eval"),
            valued("--base", Values::Free),
            valued("--head", Values::Free),
            valued("--pr", Values::Free),
            valued("--remote", Values::Free),
        ],
        args: &[],
        help: "  verify --chain TICKET [--mode warn|enforce] [--repo owner/name] [--allow-eval]
                          check one statement chain's links and identities
  verify --base REF --head REF --pr N [--repo owner/name]
         [--mode off|warn|enforce] [--remote origin] [--allow-eval]
                          check the pull request with trusted-base policy",
    },
    Verb {
        name: "conformance",
        aliases: &[],
        flags: &[],
        args: &[Values::Areas],
        help: "  conformance <area>      JSON Lines for glob, tool-before, signing, local-signature, signals, statements, scrub, substitute, run-tests or mutate",
    },
    Verb {
        name: "review-eval",
        aliases: &[],
        flags: &[
            valued("--base", Values::Free),
            valued("--head", Values::Free),
            valued("--trials", Values::Free),
            valued("--max-cost", Values::Free),
            flag("--json"),
        ],
        args: &[],
        help: "  review-eval --base REV [--head REV] [--trials N] [--max-cost USD] [--json]
                          compare review with the base and head team rules",
    },
    Verb {
        name: "measure",
        aliases: &[],
        flags: &[
            valued("--pack", Values::Free),
            valued("--practice", Values::Free),
            valued("--results", Values::Free),
            valued("--base", Values::Free),
            valued("--last", Values::Free),
            valued("--set", Values::Free),
            valued("--target", Values::Free),
            valued("--added", Values::Free),
        ],
        args: &[Values::Fixed(&["verdict", "try", "replay"])],
        help: "  measure verdict --pack FILE [--practice ID] --results DIR [--set KEY=VALUE]… [--target TARGET]… [--added TARGET]…
                          apply the thresholds of a pack's practice to result files in DIR/<trial>/<side>.json
                          and print the verdict and one line per group; --set tries another threshold;
                          exits 0 for pass, 1 for fail and 3 for inconclusive
  measure try [--base REV] [--practice ID] [--set KEY=VALUE]… [--target TARGET]… [--added TARGET]…
                          run the measurement of the working tree's practice for the change since REV (default:
                          the run base of start), on both sides, and print the verdict; it signs and stores
                          nothing and is not evidence
  measure replay [--last N] [--practice ID] [--set KEY=VALUE]…
                          apply other thresholds to the stored measurements of the newest N runs (default 20)
                          that this clone holds, and print how many verdicts stay and which ones flip",
    },
    Verb {
        name: "doctor",
        aliases: &[],
        flags: &[
            flag("--run-static-checks"),
            flag("--run-base-tests"),
            valued("--scope", Values::Free),
        ],
        args: &[],
        help: "  doctor                  install the OpenCode plugin, report skill and shell completion; check signing and gh
  doctor --run-static-checks  also run the repository's own static check commands once and check their output
  doctor --run-base-tests  also run the test command once on HEAD, before a run, and record the tests that already fail
  doctor --run-base-tests --scope PATH  run only the test command that build selects for a change to PATH (repeat for more)",
    },
    Verb {
        name: "setup",
        aliases: &[],
        flags: &[flag("--project"), flag("--detect")],
        args: &[HARNESSES, HARNESSES],
        help: "  setup                   connect adlc-next to the agent harnesses it finds (OpenCode, Claude Code);
                          in a terminal it asks for each one. To set up a repository, use init
  setup claude-code|opencode  set up the named harnesses only
  setup --project         also add the Claude Code hooks to this repository's .claude/settings.json
                          and the MCP server to its .mcp.json
  setup --detect          print the harnesses it finds and their state as JSON; change nothing",
    },
    Verb {
        name: "disable",
        aliases: &[],
        flags: &[],
        args: &[HARNESSES, HARNESSES],
        help: "  disable [claude-code|opencode]  remove the adapters of the harnesses that are set up, or of the named
                          ones, and keep them off until setup",
    },
    Verb {
        name: "uninstall",
        aliases: &[],
        flags: &[],
        args: &[],
        help: "  uninstall               remove the integration and optionally the binary",
    },
    Verb {
        name: "init",
        aliases: &[],
        flags: &[
            flag("--learn-ci"),
            flag("--unsigned"),
            flag("--verify-ci"),
            flag("--apply-proposals"),
            valued("--agent-checks", Values::Free),
            valued("--agent-models", Values::Free),
        ],
        args: &[],
        help: "  init [--learn-ci [--unsigned]] [--verify-ci] [--apply-proposals] [--agent-checks <file>] [--agent-models <file>]
                          add missing repository test, signing and rule pack settings;
                          --learn-ci also adds the weekly learn job to CI, which signs its learn
                          statements unless --unsigned; --verify-ci also adds a CI job that
                          checks each pull request's certificate with the newest public release;
                          --apply-proposals applies the detected signal and repository check
                          proposals and writes the Storybook practice; --agent-checks checks the
                          agent's repositoryChecks proposals in <file> and proposes the valid ones;
                          --agent-models checks the agent's available models and families in
                          <file> and proposes models.families",
    },
    Verb {
        name: "settings",
        aliases: &[],
        flags: &[],
        args: &[
            Values::Fixed(&["set", "unset"]),
            Values::SettingKeys,
            Values::SettingValues,
        ],
        help: "  settings [set <key> <value> | unset <key>]
                          show settings, change a personal choice, or return it to
                          its default",
    },
    Verb {
        name: "update",
        aliases: &[],
        // The remote form is the owner's, in their own clone.
        flags: &[
            flag("--yes"),
            owner(flag("--remote")),
            owner(valued("--run", Values::Free)),
            owner(valued("--target", Values::Fixed(&adlc_signals::remote::TARGETS))),
            owner(flag("--downgrade")),
            owner(valued("--key", Values::Free)),
        ],
        args: &[Values::Free],
        help: "  update [v<version> | <branch>] [--yes]
                          install a release, or build a branch; without a terminal or with --yes it asks nothing
  update --remote --run ID --target TARGET v<version> [--downgrade] [--key PATH]
                          sign a release install for a run's machine elsewhere, in a person's terminal",
    },
    Verb {
        name: "completion",
        aliases: &[],
        flags: &[],
        args: &[Values::Fixed(SHELLS)],
        help: "  completion zsh|bash|fish  print the shell completion script",
    },
    Verb {
        name: OPEN_RUNS_VERB,
        aliases: &[],
        flags: &[],
        args: &[],
        help: "",
    },
    Verb {
        name: AUTO_UPDATE_VERB,
        aliases: &[],
        flags: &[],
        args: &[Values::Free],
        help: "",
    },
    Verb {
        name: FORWARD_VERB,
        aliases: &[],
        flags: &[],
        args: &[Values::Fixed(&["mcp"])],
        help: "",
    },
    Verb {
        name: COMPLETE_VERB,
        aliases: &[],
        flags: &[],
        args: &[],
        help: "",
    },
];

/// The verb that `word` names, by name or alias.
pub fn find(word: &str) -> Option<&'static Verb> {
    VERBS
        .iter()
        .find(|verb| verb.name == word || verb.aliases.contains(&word))
}

/// The text of `--help`.
pub fn help() -> String {
    let mut text = String::from(
        "Usage: adlc-next [--session S] [--run ID] <verb>\n       adlc-next -V | --version\n\nVerbs:\n",
    );
    for verb in VERBS.iter().filter(|verb| !verb.hidden()) {
        text.push_str(verb.help);
        text.push('\n');
    }
    text.push_str("\nThe session defaults to `cli`, or to ADLC_NEXT_SESSION under the Claude Code hooks, or to OPENCODE_SESSION_ID on agent verbs in an OpenCode shell whose session has a record in this repository. A local --run takes a run id, or a run's handle (ABC-12, #242, t-k7q2mp), code or folder name. Exit codes: 0 ok, 1 refused, 2 usage.");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// String literals in `source` that look like long flags.
    fn flag_literals(source: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for (start, _) in source.match_indices("\"--") {
            let rest = &source[start + 1..];
            let Some(end) = rest.find('"') else { continue };
            let word = &rest[..end];
            if word.len() > 2
                && word[2..]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-')
            {
                found.insert(word.to_string());
            }
        }
        found
    }

    /// The verbs that the parser dispatches on: match arms of `match verb.as_str()`,
    /// `verb == "x"` tests and `matches!(verb.as_str(), …)` lists in `cli::run`.
    fn parser_verbs(source: &str) -> BTreeSet<String> {
        let body = source
            .split("fn run(args: Vec<String>)")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("cli::run exists");
        let mut verbs = BTreeSet::new();
        let mut take = |text: &str| {
            for part in text.split('|') {
                let part = part.trim();
                if let Some(word) = part.strip_prefix('"').and_then(|p| p.split('"').next())
                    && !word.is_empty()
                    && !word.starts_with('-')
                {
                    verbs.insert(word.to_string());
                }
            }
        };
        let mut in_match = false;
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("match verb.as_str()") {
                in_match = true;
                continue;
            }
            if in_match && line.starts_with("        \"") {
                take(
                    trimmed
                        .split(" if ")
                        .next()
                        .unwrap_or_default()
                        .split("=>")
                        .next()
                        .unwrap_or_default(),
                );
            }
            if let Some(rest) = trimmed.split("verb == ").nth(1) {
                take(rest.split(['{', ')']).next().unwrap_or_default());
            }
            if let Some(rest) = trimmed.split("matches!(verb.as_str(), ").nth(1) {
                take(rest.split(')').next().unwrap_or_default());
            }
        }
        verbs
    }

    #[test]
    fn every_parser_verb_is_in_the_table_and_back() {
        let parsed = parser_verbs(include_str!("cli.rs"));
        // `help` is an option word, handled before the verb.
        let mut table: BTreeSet<String> = VERBS
            .iter()
            .flat_map(|verb| std::iter::once(verb.name).chain(verb.aliases.iter().copied()))
            .map(str::to_string)
            .collect();
        // `confirm` is parsed only to explain that it is a tool action, not a verb.
        table.insert("confirm".into());
        assert_eq!(parsed, table, "the parser and the verb table disagree");
    }

    #[test]
    fn every_parser_flag_is_in_the_table_and_back() {
        let mut parsed = flag_literals(include_str!("cli.rs"));
        parsed.extend(flag_literals(include_str!("../../adlc-models/src/call.rs")));
        parsed.extend(flag_literals(include_str!("../../adlc-gate/src/cli.rs")));
        parsed.extend(flag_literals(include_str!("../../adlc/src/review_eval.rs")));
        parsed.extend(flag_literals(include_str!(
            "../../adlc/src/measure_verb.rs"
        )));
        let table: BTreeSet<String> = VERBS
            .iter()
            .flat_map(|verb| verb.flags.iter())
            .chain(GLOBAL.iter())
            .map(|flag| flag.name.to_string())
            .collect();
        let missing: Vec<_> = parsed.difference(&table).collect();
        assert!(
            missing.is_empty(),
            "flags missing from the table: {missing:?}"
        );
        let refused: Vec<_> = table.difference(&parsed).collect();
        assert!(
            refused.is_empty(),
            "table flags the parser does not read: {refused:?}"
        );
    }

    #[test]
    fn the_core_verb_list_matches_the_table() {
        let table: BTreeSet<String> = VERBS
            .iter()
            .flat_map(|verb| std::iter::once(verb.name).chain(verb.aliases.iter().copied()))
            .map(str::to_string)
            .collect();
        let core: BTreeSet<String> = adlc::cli_support::cli_verbs()
            .iter()
            .map(|verb| (*verb).to_string())
            .collect();
        assert_eq!(core, table);
    }

    #[test]
    fn the_verb_table_lists_every_hook_event() {
        let verb = find("hook").unwrap();
        let names: Vec<_> = adlc::claude_code::EVENTS
            .iter()
            .map(|(name, _)| *name)
            .collect();
        assert!(matches!(verb.args, [Values::Fixed(listed)] if *listed == names.as_slice()));
    }

    #[test]
    fn help_names_each_visible_verb_and_its_flags() {
        for verb in VERBS.iter().filter(|verb| !verb.hidden()) {
            assert!(
                verb.help.trim_start().starts_with(verb.name),
                "{} help starts with another word",
                verb.name
            );
            for flag in verb.flags {
                assert!(
                    verb.help.contains(flag.name),
                    "{} help does not name {}",
                    verb.name,
                    flag.name
                );
            }
        }
        assert!(!help().contains(COMPLETE_VERB));
        let update = find("update").unwrap();
        let yes = update.flag("--yes").expect("update has a --yes flag");
        assert!(!yes.owner && yes.value.is_none());
        assert!(update.help.contains("--yes"), "{}", update.help);
    }
}
