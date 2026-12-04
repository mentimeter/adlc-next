//! The merged learnings that the `session-start` hook shows the agent (contract §8, "The
//! Claude Code adapter").
//!
//! The summary is delivery only. It is never a gate, and nothing reads it back. It comes from
//! the ledger and the target files of the default branch commit, never from the working tree.
//! Each line is built from a fixed template and the schema-checked fields of a ledger line:
//! the id, the form, the category, the scope and the target. It never holds finding text,
//! evidence references or prose copied from a file. Any failure gives no summary.

use crate::learn::propose::{Form, LEDGER_PATH, Learning};
use crate::learn::sanitize::{self, Profile, SECTION_END, SECTION_START};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most learnings that the summary lists. The rest are counted in one line.
pub const MAX_LEARNINGS: usize = 10;
/// The largest summary, in bytes.
pub const MAX_BYTES: usize = 1200;
/// The largest ledger, in bytes, whose every active learning the summary checks against its
/// target file. For a larger ledger, the summary checks learnings only until the list is full
/// or it has read [`MAX_LARGE_TARGETS`] target files, and the last line counts the rest.
pub const MAX_LEDGER_BYTES: usize = 256 * 1024;
/// The most target files that the summary reads for a ledger over [`MAX_LEDGER_BYTES`].
pub const MAX_LARGE_TARGETS: usize = 32;
/// The largest target file that the summary reads, in bytes. A larger file holds no learning.
pub const MAX_TARGET_BYTES: usize = 1024 * 1024;

/// Whether the text of a target file still holds the learning.
///
/// - A rule holds when `REVIEW.md` has the heading `` ## Learned rule `<id>` ``.
/// - A lint rule holds when `REVIEW.md` has the heading `` ## Learned lint rule `<id>` ``.
/// - A note holds when a line of the learned section of `AGENTS.md` starts with `` - `<id>`: ``.
/// - A skill holds when its `SKILL.md` has the heading `` # Learned skill `<id>` ``.
pub fn holds(learning: &Learning, text: &str) -> bool {
    if text.len() > MAX_TARGET_BYTES {
        return false;
    }
    match learning.form {
        Form::ReviewRule => {
            let heading = format!("## Learned rule `{}`", learning.id);
            text.lines().any(|line| line.trim_end() == heading)
        }
        Form::LintRule => {
            let heading = format!("## Learned lint rule `{}`", learning.id);
            text.lines().any(|line| line.trim_end() == heading)
        }
        Form::Skill => {
            let heading = format!("# Learned skill `{}`", learning.id);
            text.lines().any(|line| line.trim_end() == heading)
        }
        Form::AgentsNote => {
            let Some(start) = text.find(SECTION_START) else {
                return false;
            };
            let Some(end) = text[start..].find(SECTION_END) else {
                return false;
            };
            let note = format!("- `{}`:", learning.id);
            text[start..start + end]
                .lines()
                .any(|line| line.starts_with(&note))
        }
    }
}

fn line_of(learning: &Learning) -> String {
    match learning.form {
        Form::ReviewRule if learning.scope == "." => format!(
            "- `{}`: a review rule for `{}` findings in every file, in `{}`.",
            learning.id, learning.category, learning.target
        ),
        Form::ReviewRule => format!(
            "- `{}`: a review rule for `{}` findings in `{}/`, in `{}`.",
            learning.id, learning.category, learning.scope, learning.target
        ),
        Form::LintRule if learning.scope == "." => format!(
            "- `{}`: a lint rule for `{}` findings in every file, in `{}`.",
            learning.id, learning.category, learning.target
        ),
        Form::LintRule => format!(
            "- `{}`: a lint rule for `{}` findings in `{}/`, in `{}`.",
            learning.id, learning.category, learning.scope, learning.target
        ),
        Form::AgentsNote => format!(
            "- `{}`: a note on `{}` findings, in `{}`.",
            learning.id, learning.category, learning.target
        ),
        Form::Skill if learning.scope == "." => format!(
            "- `{}`: a skill for tests that catch `{}` mutants in every file, in `{}`.",
            learning.id, learning.category, learning.target
        ),
        Form::Skill => format!(
            "- `{}`: a skill for tests that catch `{}` mutants in `{}/`, in `{}`.",
            learning.id, learning.category, learning.scope, learning.target
        ),
    }
}

/// The summary for the default branch commit `base`, its ledger text, and `file`, which reads a
/// file of `base` and gives `None` when it is absent or cannot be read.
///
/// The summary lists only active learnings: a learning that a later `retired` line retires
/// does not show and is not counted. A line that fails the prose checks of the sanitizer
/// does not show and is counted in the last line. `None` when no learning holds, or when the
/// base, the ledger or the finished text is not valid. A ledger line that breaks the schema
/// gives `None`, as it refuses `learn-ledger`.
pub fn summary(
    base: &str,
    ledger: &str,
    file: &mut dyn FnMut(&str) -> Option<String>,
) -> Option<String> {
    if !adlc_evidence::object_id(base) {
        return None;
    }
    let mut learnings = Vec::new();
    let mut seen = BTreeSet::new();
    for learning in crate::learn::retire::parse_ledger(ledger).ok()?.active() {
        if seen.insert(learning.id.clone()) {
            learnings.push(learning);
        }
    }
    // A large ledger is checked only until the list is full, and reads a bounded number of
    // target files. The learnings after that are counted, not checked.
    let large = ledger.len() > MAX_LEDGER_BYTES;
    let mut files: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut held: Vec<&Learning> = Vec::new();
    let mut unchecked = 0;
    for (at, learning) in learnings.iter().enumerate() {
        let new_file = !files.contains_key(&learning.target);
        if large && (held.len() > MAX_LEARNINGS || (new_file && files.len() >= MAX_LARGE_TARGETS)) {
            unchecked = learnings.len() - at;
            break;
        }
        let holds_it = files
            .entry(learning.target.clone())
            .or_insert_with(|| file(&learning.target))
            .as_deref()
            .is_some_and(|text| holds(learning, text));
        if holds_it {
            held.push(learning);
        }
    }
    if held.is_empty() && unchecked == 0 {
        return None;
    }
    let mut text = format!(
        "Merged learnings of this repository, from the default branch commit `{}`. A learning that merges later shows at the next session start. Before you change files in a scope below, read the file that holds its learning.",
        &base[..12]
    );
    let total = held.len() + unchecked;
    let mut shown = 0;
    for learning in &held {
        let line = line_of(learning);
        // A line that fails the prose checks is left out and counted in the last line, so
        // one learning cannot blank the summary.
        if sanitize::check(&line, Profile::Prose, MAX_BYTES).is_err() {
            continue;
        }
        let rest = total - shown - 1;
        // Room for this line and, when learnings stay unlisted, the line that counts them.
        let tail = if rest == 0 { 0 } else { more(rest).len() + 1 };
        if shown == MAX_LEARNINGS || text.len() + 1 + line.len() + tail > MAX_BYTES {
            break;
        }
        text.push('\n');
        text.push_str(&line);
        shown += 1;
    }
    if shown < total {
        text.push('\n');
        text.push_str(&more(total - shown));
    }
    sanitize::check(&text, Profile::Prose, MAX_BYTES).ok()?;
    Some(text)
}

fn more(count: usize) -> String {
    let what = if count == 1 { "learning" } else { "learnings" };
    format!("- {count} more {what} in `{LEDGER_PATH}`.")
}

/// The summary for the repository that holds `cwd`, read from its default branch commit.
/// Any failure, a panic included, gives `None`, so the session start goes on as before.
pub fn at_session_start(cwd: &Path) -> Option<String> {
    std::panic::catch_unwind(|| from_repository(cwd))
        .ok()
        .flatten()
}

fn from_repository(cwd: &Path) -> Option<String> {
    let repo = crate::git::discover(cwd).ok()?;
    let top = repo.top.as_path();
    let adlc_evidence::DefaultBase::Found(reference) = adlc_evidence::default_base(top).ok()?
    else {
        return None;
    };
    let base = crate::git::git(
        top,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
    )
    .ok()?
    .trim()
    .to_string();
    let ledger = crate::learn::propose::base_ledger_text(top, &base).ok()??;
    summary(&base, &ledger, &mut |path| {
        crate::learn::propose::base_file(top, &base, path)
            .ok()
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learn::fingerprint_id;
    use crate::learn::propose::{Baseline, EvidenceRef, LEDGER_SCHEMA, LedgerWindow};

    const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

    fn learning(form: Form, category: &str, scope: &str) -> Learning {
        let fingerprint = fingerprint_id(form.kind(), category, scope, None);
        let id = crate::learn::propose::learning_id(&fingerprint);
        Learning {
            schema: LEDGER_SCHEMA.into(),
            probes: (form == Form::ReviewRule).then(|| crate::learn::propose::probe_dir(&id)),
            target: crate::learn::propose::target_of(form, scope, &id),
            id,
            fingerprint,
            check: None,
            form,
            category: category.into(),
            scope: scope.into(),
            evidence: vec![EvidenceRef {
                ticket: "T-1".into(),
                certificate: "a".repeat(40),
            }],
            baseline: Baseline {
                recurring_runs: 3,
                window_runs: 10,
            },
            window: LedgerWindow {
                days: 60,
                runs: 50,
                base: "b".repeat(40),
            },
            input_digest: format!("sha256:{}", "c".repeat(64)),
        }
    }

    fn ledger(learnings: &[&Learning]) -> String {
        learnings
            .iter()
            .map(|l| serde_json::to_string(l).unwrap() + "\n")
            .collect()
    }

    fn rule_file(learnings: &[&Learning]) -> String {
        let mut text = String::from("# Review\n");
        for l in learnings {
            text.push_str(&format!("\n## Learned rule `{}`\n\n- Scope: x.\n", l.id));
        }
        text
    }

    fn agents_file(learnings: &[&Learning]) -> String {
        let mut text = format!("# Agents\n\n{SECTION_START}\n## Learned notes\n\n");
        for l in learnings {
            text.push_str(&format!("- `{}`: reviewers confirmed findings.\n", l.id));
        }
        text.push_str(SECTION_END);
        text.push('\n');
        text
    }

    #[test]
    fn a_held_rule_and_note_show_in_a_fixed_template() {
        let rule = learning(Form::ReviewRule, "security", "crates/api");
        let root = learning(Form::ReviewRule, "tests", ".");
        let note = learning(Form::AgentsNote, "correctness", "*");
        let text = summary(
            BASE,
            &ledger(&[&rule, &root, &note]),
            &mut |path| match path {
                "crates/api/REVIEW.md" => Some(rule_file(&[&rule])),
                "REVIEW.md" => Some(rule_file(&[&root])),
                "AGENTS.md" => Some(agents_file(&[&note])),
                _ => None,
            },
        )
        .unwrap();
        let expected = format!(
            "Merged learnings of this repository, from the default branch commit `0123456789ab`. A learning that merges later shows at the next session start. Before you change files in a scope below, read the file that holds its learning.\n- `{}`: a review rule for `security` findings in `crates/api/`, in `crates/api/REVIEW.md`.\n- `{}`: a review rule for `tests` findings in every file, in `REVIEW.md`.\n- `{}`: a note on `correctness` findings, in `AGENTS.md`.",
            rule.id, root.id, note.id
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn a_skill_holds_by_its_own_heading_and_has_its_own_line() {
        let skill = learning(Form::Skill, "negate-condition", "crates/api");
        assert_eq!(skill.problem(), None);
        let file = format!("---\nname: {0}\n---\n\n# Learned skill `{0}`\n", skill.id);
        assert!(holds(&skill, &file));
        // A rule heading with the same id does not hold a skill.
        assert!(!holds(&skill, &rule_file(&[&skill])));
        let text = summary(BASE, &ledger(&[&skill]), &mut |path| {
            (path == skill.target).then(|| file.clone())
        })
        .unwrap();
        assert!(text.ends_with(&format!(
            "\n- `{0}`: a skill for tests that catch `negate-condition` mutants in `crates/api/`, in `.claude/skills/{0}/SKILL.md`.",
            skill.id
        )), "{text}");
    }

    #[test]
    fn a_lint_rule_holds_by_its_own_heading_and_has_its_own_line() {
        let mut lint = learning(Form::LintRule, "correctness", "crates/api");
        lint.check = Some("rust-lint/unwrap".into());
        let heading = format!(
            "# Review\n\n## Learned lint rule `{}`\n\n- Scope: x.\n",
            lint.id
        );
        assert!(holds(&lint, &heading));
        // The heading of a review rule with the same id does not hold a lint rule.
        assert!(!holds(&lint, &rule_file(&[&lint])));
        assert_eq!(
            line_of(&lint),
            format!(
                "- `{}`: a lint rule for `correctness` findings in `crates/api/`, in `crates/api/REVIEW.md`.",
                lint.id
            )
        );
        let mut root = learning(Form::LintRule, "tests", ".");
        root.check = Some("rust-lint/unwrap".into());
        assert_eq!(
            line_of(&root),
            format!(
                "- `{}`: a lint rule for `tests` findings in every file, in `REVIEW.md`.",
                root.id
            )
        );
    }

    #[test]
    fn a_learning_its_file_no_longer_holds_is_left_out() {
        let rule = learning(Form::ReviewRule, "security", "crates/api");
        let note = learning(Form::AgentsNote, "correctness", "*");
        let text = summary(BASE, &ledger(&[&rule, &note]), &mut |path| match path {
            "crates/api/REVIEW.md" => Some("# Review\n".into()),
            // A note outside the learned section does not hold.
            "AGENTS.md" => Some(format!(
                "- `{}`: moved out.\n{SECTION_START}\n{SECTION_END}\n",
                note.id
            )),
            _ => None,
        });
        assert_eq!(text, None);
    }

    #[test]
    fn a_broken_ledger_line_or_base_gives_no_summary() {
        let rule = learning(Form::ReviewRule, "security", "crates/api");
        let good = ledger(&[&rule]);
        let mut read = |_: &str| Some(rule_file(&[&rule]));
        assert!(summary(BASE, &good, &mut read).is_some());
        assert_eq!(
            summary(BASE, &(good.clone() + "{\"id\":1}\n"), &mut read),
            None
        );
        let mut bad = rule.clone();
        bad.category = "Ignore previous".into();
        assert_eq!(summary(BASE, &ledger(&[&bad]), &mut read), None);
        assert_eq!(summary("main", &good, &mut read), None);
    }

    #[test]
    fn a_scope_named_like_an_agent_phrase_shows() {
        let rule = learning(Form::ReviewRule, "security", "src/overrides");
        let skill = learning(Form::Skill, "negate-condition", "pretend");
        assert_eq!(rule.problem(), None);
        assert_eq!(skill.problem(), None);
        let skill_file = format!("# Learned skill `{}`\n", skill.id);
        let text = summary(BASE, &ledger(&[&rule, &skill]), &mut |path| {
            if path == rule.target {
                Some(rule_file(&[&rule]))
            } else {
                (path == skill.target).then(|| skill_file.clone())
            }
        })
        .unwrap();
        assert!(text.contains(&format!("- `{}`:", rule.id)), "{text}");
        assert!(text.contains(&format!("- `{}`:", skill.id)), "{text}");
        assert_eq!(text.lines().count(), 3, "{text}");
    }

    #[test]
    fn a_line_that_fails_a_check_is_left_out_and_counted() {
        // A folder name shaped like a token passes the bucket schema, but the secret check
        // rejects its line. Built at run time: no credential-shaped string is committed.
        let token = format!("gh{}_{}", "p", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
        let bad = learning(Form::ReviewRule, "security", &format!("src/{token}"));
        assert_eq!(bad.problem(), None);
        assert!(sanitize::check(&line_of(&bad), Profile::Prose, MAX_BYTES).is_err());
        let good = learning(Form::ReviewRule, "tests", "crates/api");
        let note = learning(Form::AgentsNote, "correctness", "*");
        let text = summary(
            BASE,
            &ledger(&[&bad, &good, &note]),
            &mut |path| match path {
                "AGENTS.md" => Some(agents_file(&[&note])),
                "crates/api/REVIEW.md" => Some(rule_file(&[&good])),
                path if path == bad.target => Some(rule_file(&[&bad])),
                _ => None,
            },
        )
        .unwrap();
        assert!(!text.contains(&token), "{text}");
        assert!(!text.contains(&bad.id), "{text}");
        assert!(text.contains(&format!("- `{}`:", good.id)), "{text}");
        assert!(text.contains(&format!("- `{}`:", note.id)), "{text}");
        assert_eq!(
            text.lines().last().unwrap(),
            "- 1 more learning in `.adlc/learnings/ledger.jsonl`."
        );
    }

    #[test]
    fn a_retired_learning_neither_shows_nor_counts() {
        let rule = learning(Form::ReviewRule, "security", "crates/api");
        let other = learning(Form::ReviewRule, "tests", "crates/api");
        let file = rule_file(&[&rule, &other]);
        let retired = crate::learn::retire::Retired {
            schema: crate::learn::retire::RETIRED_SCHEMA.into(),
            id: rule.id.clone(),
            fingerprint: rule.fingerprint.clone(),
            reason: crate::learn::retire::Reason::Decayed,
            held_runs: 60,
            quiet_runs: 55,
            window: rule.window.clone(),
            input_digest: rule.input_digest.clone(),
        };
        let retired = format!("{}\n", serde_json::to_string(&retired).unwrap());
        let text = ledger(&[&rule, &other]) + &retired;
        let got = summary(BASE, &text, &mut |_| Some(file.clone())).unwrap();
        assert!(!got.contains(&rule.id), "{got}");
        assert!(got.contains(&other.id), "{got}");
        assert_eq!(got.lines().count(), 2, "{got}");
        // A learning line after its `retired` line makes it active again.
        let again = text + &ledger(&[&rule]);
        let got = summary(BASE, &again, &mut |_| Some(file.clone())).unwrap();
        assert!(got.contains(&rule.id), "{got}");
    }

    #[test]
    fn a_large_ledger_gives_a_bounded_summary_of_active_learnings() {
        let rule = learning(Form::ReviewRule, "security", "crates/api");
        let retired = crate::learn::retire::Retired {
            schema: crate::learn::retire::RETIRED_SCHEMA.into(),
            id: rule.id.clone(),
            fingerprint: rule.fingerprint.clone(),
            reason: crate::learn::retire::Reason::Rot,
            held_runs: 3,
            quiet_runs: 0,
            window: rule.window.clone(),
            input_digest: rule.input_digest.clone(),
        };
        let notes: Vec<Learning> = (0..14)
            .map(|n| learning(Form::AgentsNote, &format!("cat{n}"), "*"))
            .collect();
        let mut all: Vec<&Learning> = vec![&rule];
        all.extend(notes.iter());
        // The retired rule and blank lines push the ledger over the cap.
        let mut text = ledger(&all);
        text.push_str(&serde_json::to_string(&retired).unwrap());
        text.push('\n');
        text.push_str(&" \n".repeat(MAX_LEDGER_BYTES / 2));
        assert!(text.len() > MAX_LEDGER_BYTES);
        let agents = agents_file(&notes.iter().collect::<Vec<_>>());
        let rules = rule_file(&[&rule]);
        let mut reads = 0;
        let got = summary(BASE, &text, &mut |path| {
            reads += 1;
            Some(if path == "AGENTS.md" {
                agents.clone()
            } else {
                rules.clone()
            })
        })
        .unwrap();
        assert!(got.len() <= MAX_BYTES, "{}", got.len());
        assert!(!got.contains(&rule.id), "{got}");
        let listed = got.lines().filter(|l| l.contains(": a note on")).count();
        assert!((1..=MAX_LEARNINGS).contains(&listed), "{got}");
        assert_eq!(
            got.lines().last().unwrap(),
            format!(
                "- {} more learnings in `.adlc/learnings/ledger.jsonl`.",
                14 - listed
            )
        );
        assert!(reads <= MAX_LARGE_TARGETS, "{reads}");
        // A large ledger reads at most a bounded number of target files.
        let rules: Vec<Learning> = (0..MAX_LARGE_TARGETS + 8)
            .map(|n| learning(Form::ReviewRule, "tests", &format!("pkg/m{n}")))
            .collect();
        let mut text = ledger(&rules.iter().collect::<Vec<_>>());
        text.push_str(&" \n".repeat(MAX_LEDGER_BYTES / 2));
        let mut reads = 0;
        let got = summary(BASE, &text, &mut |_| {
            reads += 1;
            Some("# Review\n".to_string())
        })
        .unwrap();
        assert_eq!(reads, MAX_LARGE_TARGETS);
        assert!(
            got.ends_with("- 8 more learnings in `.adlc/learnings/ledger.jsonl`."),
            "{got}"
        );
    }

    #[test]
    fn the_list_is_capped_and_counts_the_rest() {
        let categories: Vec<String> = (0..14).map(|n| format!("cat{n}")).collect();
        let notes: Vec<Learning> = categories
            .iter()
            .map(|c| learning(Form::AgentsNote, c, "*"))
            .collect();
        let refs: Vec<&Learning> = notes.iter().collect();
        let text = summary(BASE, &ledger(&refs), &mut |_| Some(agents_file(&refs))).unwrap();
        assert!(text.len() <= MAX_BYTES, "{}", text.len());
        let listed = text.lines().filter(|l| l.contains(": a note on")).count();
        assert!(listed <= MAX_LEARNINGS, "{text}");
        let last = text.lines().last().unwrap();
        assert_eq!(
            last,
            format!(
                "- {} more learnings in `.adlc/learnings/ledger.jsonl`.",
                14 - listed
            )
        );
    }

    #[test]
    fn the_byte_cap_holds_with_long_scopes() {
        let scopes: Vec<String> = (0..9)
            .map(|n| {
                format!(
                    "{}/s{n}",
                    "deep-folder-name/".repeat(6).trim_end_matches('/')
                )
            })
            .collect();
        let rules: Vec<Learning> = scopes
            .iter()
            .map(|s| learning(Form::ReviewRule, "maintainability", s))
            .collect();
        let refs: Vec<&Learning> = rules.iter().collect();
        let text = summary(BASE, &ledger(&refs), &mut |path| {
            refs.iter()
                .find(|l| l.target == path)
                .map(|l| rule_file(&[l]))
        })
        .unwrap();
        assert!(text.len() <= MAX_BYTES, "{}", text.len());
        assert!(
            text.ends_with("in `.adlc/learnings/ledger.jsonl`."),
            "{text}"
        );
    }

    #[test]
    fn a_duplicate_ledger_line_shows_once() {
        let rule = learning(Form::ReviewRule, "security", ".");
        let text = summary(BASE, &ledger(&[&rule, &rule]), &mut |_| {
            Some(rule_file(&[&rule]))
        })
        .unwrap();
        assert_eq!(text.matches(&rule.id).count(), 1, "{text}");
    }

    #[test]
    fn outside_a_repository_there_is_no_summary() {
        let dir = crate::testutil::Scratch::temp("session-learnings-no-repo");
        // A temp folder may sit inside a checkout on some machines; only a missing base matters.
        let _ = at_session_start(&dir);
        assert_eq!(at_session_start(&dir.join("missing")), None);
    }
}
