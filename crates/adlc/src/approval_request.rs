//! The chat approval prompt's question, and the changes file of a repeat approval.
//!
//! The question explains itself: the owner reads why the prompt appears without any
//! other text. The first approval shows a short summary of the plan. A repeat approval
//! says why it reopened and links a changes file that ADLC writes (contract §7.2,
//! "Packet field: `approvalPrompt`").
use crate::{approve, git::Repo, refusal::Refusal, signals::LateCause, state};
use adlc_signals::{FileChange, SignalId};
use adlc_ticket::approval::{self, Covered};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The most changed paths that a question lists. The changes file lists all of them.
const LISTED_PATHS: usize = 5;
/// The most changed lines that the changes file shows for one file.
const PATCH_LINES: usize = 400;
/// The most cells of the line comparison. A larger change counts as all lines changed.
const COMPARE_CELLS: usize = 4_000_000;

/// The approval prompt of the covered plan.
pub(crate) struct Request {
    /// The owner decision from which the form is built.
    pub ask: Value,
    /// The arguments of the `question` call.
    pub args: Value,
    /// The prompt's own id. A repeat approval has an id other than the first approval's.
    pub id: String,
    /// The file that opens for the owner: the spec, or the changes file of a repeat.
    pub open: PathBuf,
}

/// How many approvals of this run are signed already.
fn earlier_approvals(st: &state::RunState) -> usize {
    st.answers
        .iter()
        .filter(|answer| answer.question.starts_with("approval-") && answer.text == "approve")
        .count()
}

/// Builds the prompt for the open approval question of `covered`. A repeat approval also
/// writes its changes file.
pub(crate) fn build(
    repo: &Repo,
    st: &state::RunState,
    covered: &Covered,
) -> Result<Request, Refusal> {
    let spec = approve::spec_path(repo, st.folder());
    let earlier = earlier_approvals(st);
    let number = earlier + 1;
    let id = format!("approval-{}-{number}", &covered.hash()[7..19]);
    let question_id = format!("approval-{}", &covered.hash()[7..19]);
    let open_question = st
        .questions
        .iter()
        .find(|q| q.id == question_id)
        .ok_or_else(|| {
            Refusal::new(
                "approval-stale",
                "The current plan has no open approval question.",
                "Call next to see the current plan.",
            )
        })?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let keep_plan = crate::reopen::round_plan_revision_at_build(&dir);
    let request = |text: &str, open: PathBuf| {
        let ask = crate::engine::owner_ask::approval_with(
            open_question,
            text,
            &st.run,
            crate::recommended::asks(st),
            keep_plan,
        );
        let args = crate::engine::owner_ask::approval_prompt(&ask);
        Request {
            ask,
            args,
            id: id.clone(),
            open,
        }
    };
    if earlier == 0 {
        let question = first_question(repo, st, covered, &spec);
        return Ok(request(&question, spec));
    }
    let reopen = Reopen::read(repo, st, covered)?;
    let changes = dir.join(format!("approval-{number}-changes.md"));
    write_if_changed(&changes, &reopen.file())?;
    let question = format!(
        "{}\n\n{} | {}",
        reopen.question(),
        approve::link("See changes", &changes),
        approve::link("See full spec", &spec)
    );
    Ok(request(&question, changes))
}

fn write_if_changed(path: &Path, text: &str) -> Result<(), Refusal> {
    if std::fs::read_to_string(path).is_ok_and(|saved| saved == text) {
        return Ok(());
    }
    std::fs::write(path, text).map_err(|error| {
        Refusal::new(
            "state-io",
            format!("Cannot write {}: {error}.", path.display()),
            "Make the run folder writable, then call next.",
        )
    })
}

/// The first approval's question: the title, the intent and the done-when checks, so the
/// owner decides from the prompt alone. ADLC writes it, so it does not depend on the
/// agent to post the reply text above the prompt.
fn first_question(repo: &Repo, st: &state::RunState, covered: &Covered, spec: &Path) -> String {
    let title = crate::planning::plan_title(&repo.top, &st.run);
    let mut parts = plan_summary(title.as_deref(), &covered.intent, &covered.done_when);
    if let Some(work) = st.retroactive.as_ref()
        && let Some(line) =
            crate::retroactive::owner::push_line(&work["owner"], work["runner"].as_str())
    {
        parts.push(line);
    }
    let is_test = crate::signals::test_path_matcher().ok();
    let kind_of = |entry: &str| {
        if is_test.as_ref().is_some_and(|is_test| is_test(entry)) {
            Some(Kind::Test)
        } else {
            support_file(entry)
        }
    };
    let scope: Vec<String> = [
        scope_line(&crate::human_gates::planned_paths(repo, st), kind_of),
        planned_signals_line(&crate::signals::planned_approval_signals(repo, st)),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !scope.is_empty() {
        parts.push(format!("### Scope\n{}", scope.join("\n\n")));
    }
    parts.push(approve::link("See full spec", spec));
    parts.join("\n\n")
}

/// The title as a heading, the whole intent and every done-when check. The owner signs this
/// plan, so the prompt never cuts the text and never leaves a check out. The outcomes that the
/// planner added beyond the request come in their own list, so the owner sees what they did
/// not ask for.
fn plan_summary(title: Option<&str>, intent: &str, done_when: &str) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
        parts.push(format!("## {title}"));
    }
    let intent = intent.trim();
    if !intent.is_empty() {
        parts.push(intent.to_string());
    }
    let (asked, added) = adlc_ticket::approval::split_added(done_when).unwrap_or_else(|| {
        let asked = adlc_ticket::spec::items(done_when)
            .into_iter()
            .map(|(_, text)| text)
            .collect();
        (asked, Vec::new())
    });
    let added_heading = format!("### {}", adlc_ticket::approval::ADDED_BY_PLANNER);
    for (heading, items) in [("### Done when", asked), (added_heading.as_str(), added)] {
        if !items.is_empty() {
            let lines: Vec<_> = items.iter().map(|text| format!("- {text}")).collect();
            parts.push(format!("{heading}\n{}", lines.join("\n")));
        }
    }
    parts
}

/// A kind of non-critical file. The scope line counts these apart from the code that changes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Test,
    Story,
    Snapshot,
    Mock,
    Fixture,
}

impl Kind {
    /// The order in which the line counts the kinds.
    const ALL: [Kind; 5] = [
        Kind::Test,
        Kind::Story,
        Kind::Snapshot,
        Kind::Mock,
        Kind::Fixture,
    ];

    /// The singular and the plural word.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Kind::Test => ("test", "tests"),
            Kind::Story => ("story", "stories"),
            Kind::Snapshot => ("snapshot", "snapshots"),
            Kind::Mock => ("mock", "mocks"),
            Kind::Fixture => ("fixture", "fixtures"),
        }
    }
}

/// The kind of non-critical file that a scope entry names by common naming, or `None` for
/// code that changes. The first kind that matches wins, so no entry counts twice. A
/// `fixtures` or `__snapshots__` folder alone does not make a test: its files are fixtures or
/// snapshots.
fn support_file(entry: &str) -> Option<Kind> {
    let name = entry
        .rsplit('/')
        .next()
        .unwrap_or(entry)
        .to_ascii_lowercase();
    let in_folder = |names: &[&str]| entry.split('/').any(|part| names.contains(&part));
    let without_own_folders = entry
        .split('/')
        .filter(|part| !matches!(*part, "fixtures" | "__fixtures__" | "__snapshots__"))
        .collect::<Vec<_>>()
        .join("/");
    if adlc_signals::test_like(&without_own_folders) {
        Some(Kind::Test)
    } else if [".stories.", ".story."]
        .iter()
        .any(|mark| name.contains(mark))
        || in_folder(&["stories"])
    {
        Some(Kind::Story)
    } else if name.contains(".snap") || in_folder(&["__snapshots__"]) {
        Some(Kind::Snapshot)
    } else if in_folder(&["__mocks__"]) {
        Some(Kind::Mock)
    } else if in_folder(&["fixtures", "__fixtures__"]) {
        Some(Kind::Fixture)
    } else {
        None
    }
}

const ROOT: &str = "the repository root";

/// The most areas that the scope line names.
const LISTED_AREAS: usize = 3;

const GLOB_CHARS: [char; 3] = ['*', '?', '['];

fn is_glob(entry: &str) -> bool {
    entry.contains(GLOB_CHARS)
}

/// The folder before the first glob character of an entry.
fn glob_folder(entry: &str) -> &str {
    let end = entry.find(GLOB_CHARS).unwrap_or(entry.len());
    let folder = entry[..end]
        .rfind('/')
        .map_or("", |slash| entry[..slash].trim_matches('/'));
    if folder.is_empty() { ROOT } else { folder }
}

/// The first two folders of a path, one folder when there is only one, or the root.
fn area(entry: &str) -> String {
    let parts: Vec<&str> = entry.split('/').filter(|part| !part.is_empty()).collect();
    let folders = &parts[..parts.len().saturating_sub(1)];
    if folders.is_empty() {
        ROOT.to_string()
    } else {
        folders[..folders.len().min(2)].join("/")
    }
}

/// `a`, `a and b`, `a, b and c`.
fn join_words(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

fn count_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Names for areas, largest first and then by name. At most three, then `<n> more areas`.
/// `with_counts` adds each area's entry count.
fn area_names(counts: &BTreeMap<String, usize>, with_counts: bool) -> Vec<String> {
    let mut sorted: Vec<(&String, &usize)> = counts.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let mut names: Vec<String> = sorted
        .iter()
        .take(LISTED_AREAS)
        .map(|(name, count)| {
            if with_counts {
                format!("`{name}` ({count})")
            } else {
                format!("`{name}`")
            }
        })
        .collect();
    if sorted.len() > LISTED_AREAS {
        names.push(count_of(
            sorted.len() - LISTED_AREAS,
            "more area",
            "more areas",
        ));
    }
    names
}

/// The plan's scope as one line of a fixed shape, so the owner sees how big the change is and
/// where it lands, and the prompt stays short for any scope. Tests and other non-critical
/// files (see `kind_of`) are counted apart from the code. `None` without entries.
fn scope_line(scope: &[String], kind_of: impl Fn(&str) -> Option<Kind>) -> Option<String> {
    if scope.is_empty() {
        return None;
    }
    if scope.iter().any(|entry| entry == ".") {
        return Some("Can change any file in the repository.".to_string());
    }
    let mut main_files: Vec<&str> = vec![];
    let mut roots: BTreeMap<String, usize> = BTreeMap::new();
    let mut counts = [0usize; Kind::ALL.len()];
    let mut kind_globs: Vec<(Kind, &str)> = vec![];
    for entry in scope {
        match (kind_of(entry), is_glob(entry)) {
            (None, false) => main_files.push(entry),
            (None, true) => *roots.entry(glob_folder(entry).to_string()).or_default() += 1,
            (Some(kind), false) => {
                if let Some(at) = Kind::ALL.iter().position(|k| *k == kind) {
                    counts[at] += 1;
                }
            }
            (Some(kind), true) => kind_globs.push((kind, glob_folder(entry))),
        }
    }
    let own_folder = if roots.len() == 1 {
        roots.keys().next().cloned()
    } else {
        None
    };
    let mut tail: Vec<String> = vec![];
    let mut its: Vec<String> = vec![];
    for (at, kind) in Kind::ALL.iter().enumerate() {
        let (one, many) = kind.words();
        if counts[at] > 0 {
            tail.push(count_of(counts[at], one, many));
        }
        let mut folders: BTreeSet<&str> = kind_globs
            .iter()
            .filter(|(k, _)| k == kind)
            .map(|(_, folder)| *folder)
            .collect();
        if own_folder.as_deref().is_some_and(|own| folders.remove(own)) {
            its.push(many.to_string());
        }
        // Folders other than the main glob's own are counted past one, so the line keeps a
        // fixed length for any number of globs.
        match folders.into_iter().collect::<Vec<_>>().as_slice() {
            [] => {}
            [folder] => tail.push(format!("any {one} under `{folder}`")),
            several => tail.push(format!("any {one} under {} folders", several.len())),
        }
    }
    if !its.is_empty() {
        tail.insert(0, format!("its {}", join_words(&its)));
    }
    let plus = if tail.is_empty() {
        String::new()
    } else {
        format!(", plus {}", join_words(&tail))
    };
    if !roots.is_empty() {
        let mut places = area_names(&roots, false);
        if !main_files.is_empty() {
            places.push(count_of(main_files.len(), "other file", "other files"));
        }
        return Some(format!(
            "Can change any file under {}{plus}.",
            join_words(&places)
        ));
    }
    match main_files.as_slice() {
        [] => Some(format!("Changes {}, no product code.", join_words(&tail))),
        [only] => {
            let name = only
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(only);
            Some(format!("Changes `{name}` in `{}`{plus}.", area(only)))
        }
        files => {
            let mut areas: BTreeMap<String, usize> = BTreeMap::new();
            for file in files {
                *areas.entry(area(file)).or_default() += 1;
            }
            let total = files.len();
            if let (1, Some(name)) = (areas.len(), areas.keys().next()) {
                Some(format!("Changes {total} files in `{name}`{plus}."))
            } else {
                Some(format!(
                    "Changes {total} files in {} areas: {}{plus}.",
                    areas.len(),
                    join_words(&area_names(&areas, true))
                ))
            }
        }
    }
}

/// The most paths that one signal lists in the planned-signals line.
const LISTED_PLANNED: usize = 3;

/// What a path that raises `id` is, in plain words: the singular and the plural.
fn plain_kind(id: SignalId) -> (&'static str, &'static str) {
    match id {
        SignalId::InstructionChange => ("an instruction document", "instruction documents"),
        SignalId::OwnershipChange => ("a CODEOWNERS file", "CODEOWNERS files"),
        SignalId::SensitiveCode => ("a sensitive-code path", "sensitive-code paths"),
        SignalId::GatePolicyChange => (
            "a file that sets adlc-next's own rules",
            "files that set adlc-next's own rules",
        ),
        _ => ("a path that needs approval", "paths that need approval"),
    }
}

/// One line for the first approval: the planned files that raise a signal which the approval
/// records. `None` when no planned file does. Approving records those signals, so the build
/// can edit the files without a second approval. Trust-root hits are left out of the line.
fn planned_signals_line(hits: &[(String, SignalId)]) -> Option<String> {
    let mut groups: Vec<(SignalId, Vec<&str>)> = vec![];
    for (path, id) in hits {
        if *id == SignalId::TrustRootChange {
            continue;
        }
        match groups.iter_mut().find(|(seen, _)| seen == id) {
            Some((_, paths)) if !paths.contains(&path.as_str()) => paths.push(path),
            Some(_) => {}
            None => groups.push((*id, vec![path])),
        }
    }
    if groups.is_empty() {
        return None;
    }
    let phrases: Vec<String> = groups
        .iter()
        .map(|(id, paths)| {
            let listed: Vec<String> = paths
                .iter()
                .take(LISTED_PLANNED)
                .map(|path| format!("`{path}`"))
                .collect();
            let more = paths.len().saturating_sub(LISTED_PLANNED);
            let (one, many) = plain_kind(*id);
            let kind = if paths.len() == 1 { one } else { many };
            let extra = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            format!("{}{extra}, {kind}", listed.join(", "))
        })
        .collect();
    Some(format!(
        "This plan edits {}. Approving covers that.",
        phrases.join("; ")
    ))
}

/// Why a signal asks a person again, in plain words.
fn plain_reason(id: SignalId) -> &'static str {
    match id {
        SignalId::TrustRootChange => {
            "Files that steer agents and the gate, such as those under `.adlc/`, need a person again."
        }
        SignalId::InstructionChange => "An instruction document needs a person again.",
        SignalId::SensitiveCode => "Code that guards access or secrets needs a person again.",
        SignalId::OwnershipChange => {
            "A CODEOWNERS file decides who must review changes, so it needs a person again."
        }
        SignalId::GatePolicyChange => {
            "A file that sets adlc-next's own rules needs a person again."
        }
        _ => "This signal needs a person again.",
    }
}

/// One changed file: its line counts, the commit that changed it last and its diff.
struct Edit {
    path: String,
    counts: String,
    commit: Option<String>,
    patch: String,
}

impl Edit {
    fn read(repo: &Repo, base: Option<&str>, file: &FileChange) -> Self {
        let (counts, patch) = if file.binary {
            ("changed (binary file)".to_string(), String::new())
        } else {
            let ops = line_ops(
                file.old.as_deref().unwrap_or_default(),
                file.new.as_deref().unwrap_or_default(),
            );
            let count = |keep: fn(&Op) -> bool| ops.iter().filter(|op| keep(op)).count();
            (
                format!(
                    "+{} −{}",
                    count(|op| matches!(op, Op::Add(_))),
                    count(|op| matches!(op, Op::Del(_)))
                ),
                hunks(&ops),
            )
        };
        let range = base.map_or_else(|| "HEAD".to_string(), |base| format!("{base}..HEAD"));
        let commit = crate::git::git(
            &repo.top,
            &["log", "-1", "--format=%h", &range, "--", &file.path],
        )
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
        Self {
            path: file.path.clone(),
            counts,
            commit,
            patch,
        }
    }

    fn location(&self) -> String {
        self.commit.as_ref().map_or_else(
            || "not committed yet".to_string(),
            |commit| format!("in commit `{commit}`"),
        )
    }

    fn bullet(&self) -> String {
        format!("- `{}` {} {}", self.path, self.counts, self.location())
    }
}

/// A signal that reopened the approval, with the files that raised it.
struct Cause {
    id: SignalId,
    reason: String,
    edits: Vec<Edit>,
}

/// The feedback round records that a round plan approval reads (contract §6, "Plan revision
/// in a feedback round"). ADLC derives every line from records; the planner writes no
/// summary for the prompt.
#[derive(Debug, Clone, Default, PartialEq)]
struct FeedbackRound {
    number: u64,
    needs: Vec<String>,
    test_first: Vec<String>,
    items: Vec<(String, String, String)>,
    done_when: Vec<String>,
    other_parts: Vec<String>,
    keep_plan: bool,
}

impl FeedbackRound {
    fn read(dir: &Path, previous: Option<&Covered>, covered: &Covered) -> Option<Self> {
        let round = crate::reopen::latest_round(dir)?;
        round.get("planRevision")?;
        let revision = &round["planRevision"];
        let needs: Vec<String> = revision["needs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|need| need.as_str().map(str::to_owned))
            .collect();
        let test_first: Vec<String> = revision["testFirst"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|path| path.as_str().map(str::to_owned))
            .collect();
        let items: Vec<(String, String, String)> = round["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let id = item["id"].as_str()?.to_owned();
                let author = item["author"].as_str().unwrap_or("unknown").to_owned();
                let group = item["group"].as_str().unwrap_or_default().to_owned();
                Some((id, author, group))
            })
            .collect();
        let (done_when, other_parts) = previous.map_or_else(
            || (Vec::new(), Vec::new()),
            |previous| plan_change_lines(previous, covered),
        );
        Some(Self {
            number: round["round"].as_u64().unwrap_or(0),
            needs,
            test_first,
            items,
            done_when,
            other_parts,
            keep_plan: crate::reopen::round_plan_revision_at_build(dir),
        })
    }

    /// The record bullets in the order of the issue: needs, changed test-first tests,
    /// picked items, plan changes and what each choice does.
    fn bullets(&self) -> Vec<String> {
        let mut bullets = Vec::new();
        for need in &self.needs {
            bullets.push(format!("- {need}"));
        }
        for path in &self.test_first {
            bullets.push(format!(
                "- Test-first test `{path}` changed or was deleted in the round. The round does not run `test-first` again for it."
            ));
        }
        for (id, author, group) in &self.items {
            let group = if group.is_empty() {
                String::new()
            } else {
                format!(" in {group}")
            };
            bullets.push(format!("- `{id}` by {author}{group}"));
        }
        for line in &self.done_when {
            bullets.push(format!("- {line}"));
        }
        for line in &self.other_parts {
            bullets.push(format!("- {line}"));
        }
        bullets.push(
            "- `Approve`: sign the revised plan with your git signing key and go on to the round's build.".into(),
        );
        bullets
            .push("- `Change`: ask the planner to edit the plan, then you approve again.".into());
        if self.keep_plan {
            bullets.push(format!(
                "- `{}`: restore the plan files to the last approved plan, sign nothing and open `build` again.",
                crate::plan_route::KEEP_PLAN
            ));
        }
        bullets
    }
}

/// The `Done when` changes in full and the changed-line counts of the other covered parts.
fn plan_change_lines(previous: &Covered, covered: &Covered) -> (Vec<String>, Vec<String>) {
    let old = adlc_ticket::spec::items(&previous.done_when);
    let new = adlc_ticket::spec::items(&covered.done_when);
    let old_texts: Vec<&str> = old.iter().map(|(_, text)| text.as_str()).collect();
    let new_texts: Vec<&str> = new.iter().map(|(_, text)| text.as_str()).collect();
    let mut done_when = Vec::new();
    let count = old_texts.len().max(new_texts.len());
    for index in 0..count {
        match (old_texts.get(index), new_texts.get(index)) {
            (Some(before), Some(after)) if before != after => {
                done_when.push(format!(
                    "Changed `Done when` check: {after} (was: {before})"
                ));
            }
            (None, Some(after)) => {
                done_when.push(format!("Added `Done when` check: {after}"));
            }
            (Some(before), None) => {
                done_when.push(format!("Removed `Done when` check: {before}"));
            }
            _ => {}
        }
    }
    let fields: [(&str, &str, &str); 7] = [
        ("Intent", &previous.intent, &covered.intent),
        (
            "Behavior choices",
            &previous.behavior_choices,
            &covered.behavior_choices,
        ),
        (
            "Out of scope",
            &previous.out_of_scope,
            &covered.out_of_scope,
        ),
        (
            "Known gaps",
            previous.known_gaps.as_deref().unwrap_or_default(),
            covered.known_gaps.as_deref().unwrap_or_default(),
        ),
        (
            "Quality repairs",
            previous.quality_repairs.as_deref().unwrap_or_default(),
            covered.quality_repairs.as_deref().unwrap_or_default(),
        ),
        (
            "Changed tests",
            previous.changed_tests.as_deref().unwrap_or_default(),
            covered.changed_tests.as_deref().unwrap_or_default(),
        ),
        (
            "Outside states",
            previous.outside_states.as_deref().unwrap_or_default(),
            covered.outside_states.as_deref().unwrap_or_default(),
        ),
    ];
    let mut other_parts = Vec::new();
    for (name, before, after) in fields {
        if before != after {
            let ops = line_ops(before, after);
            let adds = ops.iter().filter(|op| matches!(op, Op::Add(_))).count();
            let dels = ops.iter().filter(|op| matches!(op, Op::Del(_))).count();
            other_parts.push(format!("{name}: +{adds} −{dels}"));
        }
    }
    if previous.decisions != covered.decisions {
        other_parts.push("Decision answers changed".into());
    }
    (done_when, other_parts)
}

/// Why the approval reopened, and what changed since the last approval.
struct Reopen {
    same_plan: bool,
    plan_diff: Option<String>,
    causes: Vec<Cause>,
    lapsed: Option<String>,
    feedback_round: Option<FeedbackRound>,
}

impl Reopen {
    fn read(repo: &Repo, st: &state::RunState, covered: &Covered) -> Result<Self, Refusal> {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let last = last_approved_digest(repo, st)?;
        let same_plan = last.as_deref() == Some(covered.hash().as_str());
        let plan_diff = match &last {
            Some(digest) if !same_plan => Some(approval::changes_since(&dir, digest, covered)),
            _ => None,
        };
        let base = st
            .signal_base
            .as_ref()
            .and_then(|base| base.base.as_deref());
        let causes = crate::signals::late_causes(repo, st)?
            .into_iter()
            .map(|cause: LateCause| Cause {
                id: cause.id,
                reason: cause.reason,
                edits: cause
                    .files
                    .iter()
                    .map(|file| Edit::read(repo, base, file))
                    .collect(),
            })
            .collect();
        let ids: Vec<SignalId> = crate::signals::load(&dir)?
            .map(|run| run.signals.iter().map(|signal| signal.id).collect())
            .unwrap_or_default();
        let previous_plan = previous_covered(repo, st, &dir);
        let feedback_round = FeedbackRound::read(&dir, previous_plan.as_ref(), covered);
        Ok(Self {
            same_plan,
            plan_diff,
            causes,
            lapsed: crate::human_gates::lapsed(repo, st, &ids),
            feedback_round,
        })
    }

    fn plan_sentence(&self) -> &'static str {
        if self.same_plan {
            "The plan did not change."
        } else {
            "The plan changed since the last approval."
        }
    }

    /// One plain sentence: what reopened the approval.
    fn why(&self) -> String {
        // A signal raised after the approval never reopens it alone (contract §5, "Signals
        // after approval"). So a policy decision or a plan change comes first.
        if self.lapsed.is_some() {
            "A policy decision no longer holds, so the last approval does not count.".into()
        } else if let Some(round) = &self.feedback_round {
            format!("Feedback round {} needs a plan change.", round.number)
        } else if !self.same_plan {
            "The run needs a new approval.".into()
        } else if self.causes.iter().any(|cause| !cause.edits.is_empty()) {
            "The build edited a file that the last approval did not cover.".into()
        } else if !self.causes.is_empty() {
            "The build raised a signal that the last approval did not cover.".into()
        } else {
            "The run needs a new approval.".into()
        }
    }

    fn approving(&self) -> &'static str {
        if self.causes.is_empty() {
            "Approving signs this plan again. Changing asks the planner to edit the plan."
        } else {
            "Approving signs this plan again and records the signals above, so the build goes on. Changing asks the planner to edit the plan."
        }
    }

    /// The question without its links: a heading, a plain paragraph and bullets.
    fn question(&self) -> String {
        if let Some(round) = &self.feedback_round {
            // The feedback round bullets follow the issue order: needs, test-first tests,
            // picked items, plan changes and what each choice does.
            let mut bullets = round.bullets();
            if let Some(reason) = &self.lapsed {
                bullets.push(format!("- {reason}"));
            }
            return format!(
                "## Why the approval reopened\n\n{} {}\n\n{}",
                self.plan_sentence(),
                self.why(),
                bullets.join("\n")
            );
        }
        let mut bullets = Vec::new();
        let edits: Vec<&Edit> = self.causes.iter().flat_map(|cause| &cause.edits).collect();
        bullets.extend(edits.iter().take(LISTED_PATHS).map(|edit| edit.bullet()));
        if edits.len() > LISTED_PATHS {
            bullets.push(format!(
                "- and {} more files, listed in the changes file",
                edits.len() - LISTED_PATHS
            ));
        }
        for cause in &self.causes {
            bullets.push(format!(
                "- `{}`: {}",
                cause.id.as_str(),
                plain_reason(cause.id)
            ));
        }
        if let Some(reason) = &self.lapsed {
            bullets.push(format!("- {reason}"));
        }
        bullets.push(format!("- {}", self.approving()));
        format!(
            "## Why the approval reopened\n\n{} {}\n\n{}",
            self.plan_sentence(),
            self.why(),
            bullets.join("\n")
        )
    }

    /// The changes file: the reason, the plan change and the diff of each raising path.
    fn file(&self) -> String {
        let mut text = format!(
            "# Why the plan approval reopened\n\n{} {}\n\n{}\n\n## Plan changes since the last approval\n\n",
            self.plan_sentence(),
            self.why(),
            self.approving()
        );
        match &self.plan_diff {
            None => text.push_str("The plan did not change.\n"),
            Some(diff) => {
                text.push_str(diff.trim_end());
                text.push('\n');
            }
        }
        if let Some(round) = &self.feedback_round {
            text.push_str("\n## Feedback round records\n\n");
            text.push_str(&round.bullets().join("\n"));
            text.push('\n');
        }
        if let Some(reason) = &self.lapsed {
            text.push_str(&format!(
                "\n## A policy decision no longer holds\n\n{reason}\n"
            ));
        }
        for cause in &self.causes {
            text.push_str(&format!(
                "\n## `{}`\n\n{}\n",
                cause.id.as_str(),
                plain_reason(cause.id)
            ));
            if cause.edits.is_empty() {
                text.push_str(&format!("\nNo changed path is known. {}\n", cause.reason));
            }
            for edit in &cause.edits {
                text.push_str(&format!(
                    "\n### `{}` {} {}\n",
                    edit.path,
                    edit.counts,
                    edit.location()
                ));
                if !edit.patch.is_empty() {
                    text.push_str(&format!("\n```diff\n{}```\n", edit.patch));
                }
            }
        }
        text
    }
}

/// The covered plan of the latest passing plan approval of the run, read from the commit
/// that the approval statement names, or from the round base when the plan files are not in
/// that commit. `None` when the chain or the plan cannot be read.
fn previous_covered(repo: &Repo, st: &state::RunState, dir: &Path) -> Option<Covered> {
    let entries = adlc_evidence::read_chain(&repo.top, &st.run).ok()?;
    let approval = entries
        .iter()
        .rev()
        .filter_map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).ok())
        .find(|statement| {
            statement.predicate.step == "plan-approval"
                && statement.predicate.result == adlc_evidence::StepResult::Pass
        })
        .and_then(|statement| {
            statement
                .subject
                .iter()
                .find(|subject| subject.name == "change")
                .map(|subject| subject.digest.git_commit.clone())
        });
    let round_base = crate::reopen::latest_round(dir)
        .and_then(|round| round["base"].as_str().map(str::to_owned));
    let read = crate::retroactive::local::read;
    for commit in approval.into_iter().chain(round_base) {
        let Ok(spec_text) = read(
            &repo.top,
            &[
                "show",
                // adlc-lint-ignore run-data-reference -- Reads the approved plan spec from the approval or round-base commit.
                &format!("{commit}:.adlc/changes/{}/spec.md", st.folder()),
            ],
        ) else {
            continue;
        };
        let Ok(ticket_text) = read(
            &repo.top,
            &[
                "show",
                // adlc-lint-ignore run-data-reference -- Reads the approved plan ticket from the approval or round-base commit.
                &format!("{commit}:.adlc/changes/{}/ticket.json", st.folder()),
            ],
        ) else {
            continue;
        };
        let Ok(spec) = adlc_ticket::spec::parse(&spec_text) else {
            continue;
        };
        let Ok(ticket) = serde_json::from_str::<Value>(&ticket_text) else {
            continue;
        };
        return Some(adlc_ticket::approval::covered_ticket(&spec, &ticket));
    }
    None
}

/// The plan digest that the latest passing plan approval of the run signed.
fn last_approved_digest(repo: &Repo, st: &state::RunState) -> Result<Option<String>, Refusal> {
    let chain = adlc_evidence::read_chain(&repo.top, &st.run)
        .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    Ok(chain
        .into_iter()
        .rev()
        .filter_map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(&bytes).ok())
        .find(|statement| {
            statement.predicate.step == "plan-approval"
                && statement.predicate.result == adlc_evidence::StepResult::Pass
        })
        .and_then(|statement| {
            adlc_evidence::approval_evidence(&statement.predicate.evidence)
                .map(|evidence| evidence.plan.to_string())
        }))
}

/// One line of a file comparison.
#[derive(Debug, PartialEq, Eq)]
enum Op<'a> {
    Same(&'a str),
    Del(&'a str),
    Add(&'a str),
}

/// The lines that `old` and `new` share, and the lines that only one holds. It trims the
/// common start and end, then finds the longest common run of lines in the middle.
fn line_ops<'a>(old: &'a str, new: &'a str) -> Vec<Op<'a>> {
    let before: Vec<&str> = old.lines().collect();
    let after: Vec<&str> = new.lines().collect();
    let start = before
        .iter()
        .zip(&after)
        .take_while(|(left, right)| left == right)
        .count();
    let end = before[start..]
        .iter()
        .rev()
        .zip(after[start..].iter().rev())
        .take_while(|(left, right)| left == right)
        .count();
    let mut ops: Vec<Op> = before[..start].iter().map(|line| Op::Same(line)).collect();
    ops.extend(middle_ops(
        &before[start..before.len() - end],
        &after[start..after.len() - end],
    ));
    ops.extend(
        before[before.len() - end..]
            .iter()
            .map(|line| Op::Same(line)),
    );
    ops
}

fn middle_ops<'a>(before: &[&'a str], after: &[&'a str]) -> Vec<Op<'a>> {
    let (rows, columns) = (before.len(), after.len());
    if rows * columns > COMPARE_CELLS {
        return before
            .iter()
            .map(|line| Op::Del(line))
            .chain(after.iter().map(|line| Op::Add(line)))
            .collect();
    }
    // `run[cell(i, j)]` is the length of the longest common run of before[i..] and after[j..].
    let cell = |row: usize, column: usize| row * (columns + 1) + column;
    let mut run = vec![0u32; (rows + 1) * (columns + 1)];
    for row in (0..rows).rev() {
        for column in (0..columns).rev() {
            run[cell(row, column)] = if before[row] == after[column] {
                run[cell(row + 1, column + 1)] + 1
            } else {
                run[cell(row + 1, column)].max(run[cell(row, column + 1)])
            };
        }
    }
    let (mut row, mut column) = (0, 0);
    let mut ops = Vec::new();
    while row < rows && column < columns {
        if before[row] == after[column] {
            ops.push(Op::Same(before[row]));
            row += 1;
            column += 1;
        } else if run[cell(row + 1, column)] >= run[cell(row, column + 1)] {
            ops.push(Op::Del(before[row]));
            row += 1;
        } else {
            ops.push(Op::Add(after[column]));
            column += 1;
        }
    }
    ops.extend(before[row..].iter().map(|line| Op::Del(line)));
    ops.extend(after[column..].iter().map(|line| Op::Add(line)));
    ops
}

/// The comparison as hunks with three lines of context, in unified diff form. Every line
/// ends with a line break. It stops after [`PATCH_LINES`] changed lines.
fn hunks(ops: &[Op]) -> String {
    const CONTEXT: usize = 3;
    let mut keep = vec![false; ops.len()];
    for (index, op) in ops.iter().enumerate() {
        if !matches!(op, Op::Same(_)) {
            let from = index.saturating_sub(CONTEXT);
            let to = (index + CONTEXT + 1).min(ops.len());
            keep[from..to].fill(true);
        }
    }
    let mut text = String::new();
    let (mut old_line, mut new_line, mut shown) = (1, 1, 0);
    let mut open = false;
    for (index, op) in ops.iter().enumerate() {
        if keep[index] {
            if !open {
                text.push_str(&format!("@@ -{old_line} +{new_line} @@\n"));
                open = true;
            }
            if !matches!(op, Op::Same(_)) {
                shown += 1;
                if shown > PATCH_LINES {
                    let more = ops[index..]
                        .iter()
                        .filter(|op| !matches!(op, Op::Same(_)))
                        .count();
                    text.push_str(&format!("… {more} more changed lines\n"));
                    return text;
                }
            }
            match op {
                Op::Same(line) => text.push_str(&format!(" {line}\n")),
                Op::Del(line) => text.push_str(&format!("-{line}\n")),
                Op::Add(line) => text.push_str(&format!("+{line}\n")),
            }
        } else {
            open = false;
        }
        match op {
            Op::Same(_) => {
                old_line += 1;
                new_line += 1;
            }
            Op::Del(_) => old_line += 1,
            Op::Add(_) => new_line += 1,
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_line_comparison_counts_only_the_changed_lines() {
        let old: String = (0..600).map(|n| format!("line {n}\n")).collect();
        let new = old
            .replace("line 121\n", "")
            .replace("line 410\n", "line 410 changed\nextra\n");
        let ops = line_ops(&old, &new);
        let count = |keep: fn(&Op) -> bool| ops.iter().filter(|op| keep(op)).count();
        assert_eq!(count(|op| matches!(op, Op::Add(_))), 2);
        assert_eq!(count(|op| matches!(op, Op::Del(_))), 2);
        let text = hunks(&ops);
        assert!(
            text.contains("-line 121\n") && text.contains("+extra\n"),
            "{text}"
        );
        assert!(!text.contains(" line 300\n"), "{text}");
    }

    /// Compares the previous plan from the round base when the approval commit has no plan files.
    #[test]
    fn previous_covered_reads_the_plan_at_the_round_base_when_the_approval_commit_has_none() {
        let repo = crate::testutil::temp_repo("previous-covered");
        let top: &Path = &repo;
        let run = "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH";
        crate::testutil::git(top, &["commit", "-q", "--allow-empty", "-m", "Base"]).unwrap();
        let run_base = crate::testutil::git(top, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        // adlc-lint-ignore run-data-reference -- The test commits synthetic plan files to its fixture.
        let spec_path = format!(".adlc/changes/{run}/spec.md");
        // adlc-lint-ignore run-data-reference -- The test commits synthetic plan files to its fixture.
        let ticket_path = format!(".adlc/changes/{run}/ticket.json");
        std::fs::create_dir_all(top.join(&spec_path).parent().unwrap()).unwrap();
        let spec = "# Export rows\n\n## Intent\nKeep rows readable.\n\n## Done when\nRows are exported.\n\n## Behavior choices\n- Plain text.\n\n## Out of scope\n- None.\n\n---\n\n## Appendix\n\n### Checks\nCheck 1: `true`\n";
        let ticket = json!({
            "schema": "adlc.ticket/1",
            "id": run,
            "title": "Export",
            "scope": ["src/**"],
            "size": "full",
            "steps": ["plan"],
            "decisions": [],
            "tests": {"required": false, "skipReason": "Docs"}
        });
        std::fs::write(top.join(&spec_path), spec).unwrap();
        std::fs::write(top.join(&ticket_path), ticket.to_string()).unwrap();
        crate::testutil::git(top, &["add", "--", &spec_path, &ticket_path]).unwrap();
        crate::testutil::git(
            top,
            &["commit", "-q", "--no-gpg-sign", "-m", "chore(plan): plan"],
        )
        .unwrap();
        let round_base = crate::testutil::git(top, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        let common = crate::git::discover(top).unwrap().common_dir;
        let dir = state::run_dir(&common, run);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::reopen::ROUND_FILE),
            json!({
                "schema": crate::reopen::ROUND_SCHEMA,
                "round": 1,
                "base": round_base,
                "items": [],
            })
            .to_string(),
        )
        .unwrap();
        let st: state::RunState = serde_json::from_value(json!({
            "run": run,
            "request": "Add a note",
            "branch": "change",
            "session": "holder",
            "open": 9,
            "status": "finished",
            "waiting_for": "agent",
            "questions": [],
            "answers": [],
            "flail": {},
        }))
        .unwrap();
        let approval = adlc_evidence::Statement {
            _type: adlc_evidence::STATEMENT_TYPE.into(),
            predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
            subject: vec![adlc_evidence::Subject {
                name: "change".into(),
                digest: adlc_evidence::subject(top, &run_base, None).unwrap(),
            }],
            predicate: adlc_evidence::Predicate {
                ticket: run.into(),
                step: "plan-approval".into(),
                eval: false,
                result: adlc_evidence::StepResult::Pass,
                signals: vec![],
                reviewers: vec![],
                missing_capabilities: vec![],
                evidence: vec![],
                tool: adlc_evidence::Tool {
                    version: "test".into(),
                    policy: None,
                    build: None,
                },
                previous: None,
                time: "2026-01-01T00:00:00Z".into(),
            },
        };
        adlc_evidence::append_local(top, run, approval, &adlc_evidence::Signer::Unsigned).unwrap();
        let repo = crate::git::discover(top).unwrap();
        let covered = previous_covered(&repo, &st, &dir).expect("the previous plan");
        let expected = {
            let spec = adlc_ticket::spec::parse(spec).unwrap();
            adlc_ticket::approval::covered_ticket(&spec, &ticket)
        };
        assert_eq!(covered.hash(), expected.hash());
    }

    #[test]
    fn the_plan_summary_never_cuts_the_spec() {
        let long = "word ".repeat(120);
        let long = long.trim();
        let checks: String = (1..=6).map(|n| format!("Check {n} {long}\n")).collect();
        let cases = [
            (None, "", "", vec![]),
            (
                Some(" Export rows "),
                "Keep rows readable.",
                "Rows are exported.",
                vec![
                    "## Export rows".to_string(),
                    "Keep rows readable.".to_string(),
                    "### Done when\n- Rows are exported.".to_string(),
                ],
            ),
            (
                Some(" "),
                "Keep rows readable.",
                "Rows are exported.",
                vec![
                    "Keep rows readable.".to_string(),
                    "### Done when\n- Rows are exported.".to_string(),
                ],
            ),
            (
                None,
                "Keep rows readable.",
                "Rows are exported.\nEmpty input works.",
                vec![
                    "Keep rows readable.".to_string(),
                    "### Done when\n- Rows are exported.\n- Empty input works.".to_string(),
                ],
            ),
            (
                None,
                &format!("First {long}\n\nSecond paragraph."),
                &checks,
                vec![
                    format!("First {long}\n\nSecond paragraph."),
                    std::iter::once("### Done when".to_string())
                        .chain((1..=6).map(|n| format!("- Check {n} {long}")))
                        .collect::<Vec<_>>()
                        .join("\n"),
                ],
            ),
            (
                None,
                "Keep rows readable.",
                "Rows are exported.\nOld files still open (added by the planning agent)\n  on every platform.",
                vec![
                    "Keep rows readable.".to_string(),
                    "### Done when\n- Rows are exported.".to_string(),
                    "### Added by the planning agent, not in your request\n- Old files still open on every platform.".to_string(),
                ],
            ),
            (
                None,
                "",
                "(added by the planning agent) Rows are sorted.",
                vec!["### Added by the planning agent, not in your request\n- Rows are sorted.".to_string()],
            ),
            (
                None,
                "",
                "1. Rows are exported.\n2. Rows are sorted. (added by the planning agent)",
                vec![
                    "### Done when\n- Rows are exported.".to_string(),
                    "### Added by the planning agent, not in your request\n- Rows are sorted.".to_string(),
                ],
            ),
        ];
        for (title, intent, done_when, expected) in cases {
            assert_eq!(
                plan_summary(title, intent, done_when),
                expected,
                "{title:?} {intent:?}"
            );
        }
    }

    #[test]
    fn a_repeat_approval_starts_with_why_it_reopened() {
        let edit = || Edit {
            path: "AGENTS.md".to_string(),
            counts: "+1 −0".to_string(),
            commit: Some("abc1234".to_string()),
            patch: String::new(),
        };
        let cases = [
            (
                true,
                vec![edit()],
                "## Why the approval reopened\n\nThe plan did not change. The build edited a file that the last approval did not cover.\n\n- `AGENTS.md` +1 −0 in commit `abc1234`",
            ),
            (
                false,
                vec![],
                "## Why the approval reopened\n\nThe plan changed since the last approval. The run needs a new approval.\n\n- `trust-root-change`",
            ),
        ];
        for (same_plan, edits, start) in cases {
            let reopen = Reopen {
                same_plan,
                plan_diff: None,
                causes: vec![Cause {
                    id: SignalId::TrustRootChange,
                    reason: "AGENTS.md".to_string(),
                    edits,
                }],
                lapsed: None,
                feedback_round: None,
            };
            let question = reopen.question();
            assert!(question.starts_with(start), "{question}");
            assert!(!question.contains("Approve again?"), "{question}");
        }
    }

    #[test]
    fn scope_line_reads_each_case() {
        let numbered = |prefix: &str, n: usize, suffix: &str| -> Vec<String> {
            (0..n).map(|i| format!("{prefix}{i}{suffix}")).collect()
        };
        let named = |list: &[&str]| -> Vec<String> { list.iter().map(|e| e.to_string()).collect() };
        let dash = "applications/dashboard/src/";
        let cases: Vec<(Vec<String>, Option<&str>)> = vec![
            (vec![], None),
            (
                named(&["applications/dashboard/src/components/ViewModeSwitcher.tsx"]),
                Some("Changes `ViewModeSwitcher.tsx` in `applications/dashboard`."),
            ),
            (
                named(&[
                    "applications/dashboard/src/ViewModeSwitcher.tsx",
                    "applications/dashboard/src/ViewModeSwitcher.test.tsx",
                    "applications/dashboard/src/ViewModeSwitcher.stories.tsx",
                ]),
                Some(
                    "Changes `ViewModeSwitcher.tsx` in `applications/dashboard`, plus 1 test and 1 story.",
                ),
            ),
            (
                [
                    numbered(dash, 3, ".tsx"),
                    numbered(dash, 5, ".test.tsx"),
                    numbered(dash, 2, ".stories.tsx"),
                    numbered(dash, 1, ".snap"),
                ]
                .concat(),
                Some(
                    "Changes 3 files in `applications/dashboard`, plus 5 tests, 2 stories and 1 snapshot.",
                ),
            ),
            (
                [
                    numbered(dash, 8, ".tsx"),
                    numbered("packages/ui/Button", 3, ".tsx"),
                    numbered("docs/guide", 1, ".md"),
                    numbered(dash, 6, ".test.tsx"),
                    numbered(dash, 4, ".stories.tsx"),
                    numbered("applications/dashboard/src/__mocks__/m", 2, ".ts"),
                    numbered("applications/dashboard/src/__fixtures__/f", 1, ".json"),
                ]
                .concat(),
                Some(
                    "Changes 12 files in 3 areas: `applications/dashboard` (8), `packages/ui` (3) and `docs` (1), plus 6 tests, 4 stories, 2 mocks and 1 fixture.",
                ),
            ),
            (
                [
                    numbered(dash, 8, ".tsx"),
                    numbered("packages/ui/Button", 5, ".tsx"),
                    numbered("applications/editor/src/a", 3, ".tsx"),
                    numbered("docs/guide", 2, ".md"),
                    numbered("tools/run", 1, ".sh"),
                    numbered(dash, 9, ".test.tsx"),
                ]
                .concat(),
                Some(
                    "Changes 19 files in 5 areas: `applications/dashboard` (8), `packages/ui` (5), `applications/editor` (3) and 2 more areas, plus 9 tests.",
                ),
            ),
            (
                [
                    numbered(dash, 4, ".test.tsx"),
                    numbered(dash, 2, ".stories.tsx"),
                ]
                .concat(),
                Some("Changes 4 tests and 2 stories, no product code."),
            ),
            (
                named(&[
                    "applications/dashboard/src/**",
                    "applications/dashboard/src/**/*.test.tsx",
                    "applications/dashboard/src/**/*.stories.tsx",
                ]),
                Some(
                    "Can change any file under `applications/dashboard/src`, plus its tests and stories.",
                ),
            ),
            (
                named(&["src/**", "ui/**/*.stories.tsx"]),
                Some("Can change any file under `src`, plus any story under `ui`."),
            ),
            (
                named(&["src/**", "src/**/*.test.ts", "ui/**/*.stories.tsx"]),
                Some("Can change any file under `src`, plus its tests and any story under `ui`."),
            ),
            (
                named(&["tools/*.sh", "src/**", "docs/**"]),
                Some("Can change any file under `docs`, `src` and `tools`."),
            ),
            (
                named(&["src/**", "Cargo.toml", "docs/a.md"]),
                Some("Can change any file under `src` and 2 other files."),
            ),
            (
                named(&["**/*.rs"]),
                Some("Can change any file under `the repository root`."),
            ),
            (
                named(&[".", "src/a.rs", "docs/**", "src/a.test.ts"]),
                Some("Can change any file in the repository."),
            ),
            (
                named(&["src/engine/run.rs", "src/__tests__/__snapshots__/a.snap"]),
                Some("Changes `run.rs` in `src/engine`, plus 1 test."),
            ),
            (
                named(&["src/engine/run.rs", "src/fixtures/rows.json"]),
                Some("Changes `run.rs` in `src/engine`, plus 1 fixture."),
            ),
            (
                named(&["src/Button.tsx", "src/__snapshots__/Button.snap"]),
                Some("Changes `Button.tsx` in `src`, plus 1 snapshot."),
            ),
            (
                named(&["a/f.rs", "b/f.rs", "c/f.rs", "d/f.rs"]),
                Some("Changes 4 files in 4 areas: `a` (1), `b` (1), `c` (1) and 1 more area."),
            ),
            (
                named(&["src/**", "ui/**/*.stories.tsx", "web/**/*.stories.tsx"]),
                Some("Can change any file under `src`, plus any story under 2 folders."),
            ),
            (
                numbered("pkg", 200, "/**/*.test.ts"),
                Some("Changes any test under 200 folders, no product code."),
            ),
            (
                named(&["/Cargo.toml"]),
                Some("Changes `Cargo.toml` in `the repository root`."),
            ),
            (
                named(&["src//**"]),
                Some("Can change any file under `src`."),
            ),
            (
                named(&["/*.rs"]),
                Some("Can change any file under `the repository root`."),
            ),
            (
                named(&["Cargo.toml"]),
                Some("Changes `Cargo.toml` in `the repository root`."),
            ),
            (named(&["src/main.rs"]), Some("Changes `main.rs` in `src`.")),
            (
                named(&["src/a.rs", "src/b.rs", "docs/a.md", "docs/b.md"]),
                Some("Changes 4 files in 2 areas: `docs` (2) and `src` (2)."),
            ),
            (
                numbered("src/file", 200, ".rs"),
                Some("Changes 200 files in `src`."),
            ),
            (
                (0..200).map(|n| format!("area{n}/x/f.rs")).collect(),
                Some(
                    "Changes 200 files in 200 areas: `area0/x` (1), `area1/x` (1), `area10/x` (1) and 197 more areas.",
                ),
            ),
        ];
        for (scope, expected) in cases {
            let line = scope_line(&scope, support_file);
            assert_eq!(line.as_deref(), expected, "{scope:?}");
            if let Some(line) = line {
                assert!(!line.contains('\n') && line.len() < 240, "{line}");
            }
        }
    }

    #[test]
    fn the_planned_signals_line_groups_paths_by_signal() {
        use SignalId::{
            GatePolicyChange, InstructionChange, OwnershipChange, SensitiveCode, TrustRootChange,
        };
        let hit = |path: &str, id| (path.to_string(), id);
        let cases = [
            (vec![], None::<&str>),
            (vec![hit("AGENTS.md", TrustRootChange)], None),
            (
                vec![
                    hit("AGENTS.md", TrustRootChange),
                    hit("a/AGENTS.md", TrustRootChange),
                ],
                None,
            ),
            (
                vec![
                    hit("AGENTS.md", TrustRootChange),
                    hit("AGENTS.md", TrustRootChange),
                    hit("a/AGENTS.md", TrustRootChange),
                    hit(".github/CODEOWNERS", OwnershipChange),
                ],
                Some(
                    "This plan edits `.github/CODEOWNERS`, a CODEOWNERS file. Approving covers that.",
                ),
            ),
            (
                vec![
                    hit(".github/CODEOWNERS", TrustRootChange),
                    hit(".github/CODEOWNERS", OwnershipChange),
                ],
                Some(
                    "This plan edits `.github/CODEOWNERS`, a CODEOWNERS file. Approving covers that.",
                ),
            ),
            (
                vec![hit("docs/guide.md", InstructionChange)],
                Some(
                    "This plan edits `docs/guide.md`, an instruction document. Approving covers that.",
                ),
            ),
            (
                vec![hit("src/auth.rs", SensitiveCode)],
                Some(
                    "This plan edits `src/auth.rs`, a sensitive-code path. Approving covers that.",
                ),
            ),
            (
                vec![hit("policy.json", GatePolicyChange)],
                Some(
                    "This plan edits `policy.json`, a file that sets adlc-next's own rules. Approving covers that.",
                ),
            ),
            (
                (0..5)
                    .map(|n| hit(&format!("d{n}/CODEOWNERS"), OwnershipChange))
                    .collect(),
                Some(
                    "This plan edits `d0/CODEOWNERS`, `d1/CODEOWNERS`, `d2/CODEOWNERS` and 2 more, CODEOWNERS files. Approving covers that.",
                ),
            ),
        ];
        for (hits, expected) in cases {
            assert_eq!(planned_signals_line(&hits).as_deref(), expected, "{hits:?}");
        }
    }

    /// The feedback round approval prompt lists the records, in the order of the issue, and
    /// holds no text that the planner wrote for the prompt.
    #[test]
    fn a_round_plan_revision_prompt_lists_its_records() {
        let round = FeedbackRound {
            number: 2,
            needs: vec![
                "The test-first test `tests/totals.rs` changed or was deleted in the round.".into(),
                "The round change raised signal `sensitive-code`, which needs plan approval."
                    .into(),
            ],
            test_first: vec!["tests/totals.rs".into()],
            items: vec![
                (
                    "review-comment-61".into(),
                    "reader".into(),
                    "review-comment".into(),
                ),
                ("R4".into(), "reviewer".into(), "".into()),
            ],
            done_when: vec![
                "Added `Done when` check: Rows keep a total.".into(),
                "Changed `Done when` check: Rows stay readable. (was: Rows print.)".into(),
                "Removed `Done when` check: Old rows stay.".into(),
            ],
            other_parts: vec!["Intent: +1 −1".into(), "Behavior choices: +2 −0".into()],
            keep_plan: true,
        };
        let reopen = Reopen {
            same_plan: false,
            plan_diff: None,
            causes: Vec::new(),
            lapsed: None,
            feedback_round: Some(round.clone()),
        };
        let question = reopen.question();
        let expected = [
            "## Why the approval reopened",
            "The plan changed since the last approval.",
            "Feedback round 2 needs a plan change.",
            "The test-first test `tests/totals.rs` changed or was deleted in the round.",
            "The round change raised signal `sensitive-code`, which needs plan approval.",
            "Test-first test `tests/totals.rs` changed or was deleted in the round. The round does not run `test-first` again for it.",
            "`review-comment-61` by reader in review-comment",
            "`R4` by reviewer",
            "Added `Done when` check: Rows keep a total.",
            "Changed `Done when` check: Rows stay readable. (was: Rows print.)",
            "Removed `Done when` check: Old rows stay.",
            "Intent: +1 −1",
            "Behavior choices: +2 −0",
            "`Approve`: sign the revised plan",
            "`Change`: ask the planner to edit the plan",
            "`Keep the plan`: restore the plan files to the last approved plan, sign nothing and open `build` again.",
        ];
        let mut offset = 0;
        for part in expected {
            let found = question[offset..]
                .find(part)
                .unwrap_or_else(|| panic!("missing `{part}` after {offset}:\n{question}"));
            offset += found + part.len();
        }
        assert!(
            !question.contains("A planner summary"),
            "no planner text belongs in the prompt: {question}"
        );
        let file = reopen.file();
        for part in [
            "Feedback round 2 needs a plan change.",
            "`review-comment-61` by reader in review-comment",
            "Added `Done when` check: Rows keep a total.",
            "`Keep the plan`",
        ] {
            assert!(file.contains(part), "missing `{part}` in {file}");
        }
        // The Done when comparison reports added, changed and removed checks in full, and the
        // line counts of the other covered parts.
        let previous = Covered {
            intent: "Old intent\nSecond line.\n".into(),
            done_when: "Rows print.\nOld rows stay.\n".into(),
            behavior_choices: String::new(),
            out_of_scope: String::new(),
            known_gaps: None,
            quality_repairs: None,
            changed_tests: None,
            outside_states: None,
            decisions: Vec::new(),
            linked_agreed: false,
            questions: Vec::new(),
            retroactive: None,
            tests: None,
            retractions: Vec::new(),
            evidence: Vec::new(),
            measures: Vec::new(),
            practices: Vec::new(),
        };
        let now = Covered {
            intent: "New intent\nSecond line.\n".into(),
            done_when: "Rows stay readable.\nRows keep a total.\n".into(),
            behavior_choices: "One.\nTwo.\n".into(),
            ..previous.clone()
        };
        let (done_when, other) = plan_change_lines(&previous, &now);
        assert_eq!(
            done_when,
            vec![
                "Changed `Done when` check: Rows stay readable. (was: Rows print.)".to_string(),
                "Changed `Done when` check: Rows keep a total. (was: Old rows stay.)".to_string(),
            ]
        );
        assert_eq!(
            other,
            vec![
                "Intent: +1 −1".to_string(),
                "Behavior choices: +2 −0".to_string()
            ]
        );
    }
}
