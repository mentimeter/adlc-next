use crate::*;
use adlc_paths::glob::matches;

pub(crate) mod class_only;
mod dependency;
mod instructions;
mod links;
mod lint_ignore;
pub(crate) mod non_production;
mod outside;
mod ownership;
mod removal;
mod test_setup;
mod translations;
pub(crate) mod wide;
pub use removal::{Removed, RemovedName, code_file, definitions, removed, test_like};
pub use wide::{
    WideCounts, legacy_wide_change, manifest_dirs, production_path, wide_change, wide_counts,
    wide_signals,
};

const TRUST: &[&str] = &[
    ".github/workflows/**",
    ".github/actions/**",
    ".gitlab-ci.yml",
    ".circleci/**",
    ".buildkite/**",
    "azure-pipelines.yml",
    "jenkinsfile",
    ".adlc/**",
    "codeowners",
    ".github/codeowners",
    "docs/codeowners",
    ".gitlab/codeowners",
    "**/action.yml",
    "**/action.yaml",
    "**/jenkinsfile",
    ".gitlab/ci/**",
    "**/install*.sh",
    "**/install*.ps1",
    "**/agents.md",
    "**/agent.md",
    "**/claude.md",
    "**/gemini.md",
    // Team rules: a change to them must not review itself (contract 11.2).
    "**/review.md",
    "**/skill.md",
    "skills-lock.json",
    ".agents/**",
    ".claude/**",
    ".cursor/**",
    ".cursorrules",
    ".windsurfrules",
    ".windsurf/rules/**",
    ".clinerules/**",
    ".codex/**",
    ".opencode/**",
    "opencode.json",
    "opencode.jsonc",
    ".mcp.json",
    ".gemini/**",
    ".github/copilot-instructions.md",
    ".github/instructions/**",
    ".github/agents/**",
    ".github/prompts/**",
    ".husky/**",
    ".githooks/**",
    ".pre-commit-config.yaml",
    "lefthook.yml",
    "lefthook.yaml",
    ".lefthook.yml",
    ".lefthook.yaml",
    "**/.gitattributes",
    ".gitmodules",
    "**/.cargo/config",
    "**/.cargo/config.toml",
    ".github/dependabot.yml",
    ".github/dependabot.yaml",
    "**/setup*.sh",
    "**/setup*.ps1",
];
pub fn ignored(path: &str) -> bool {
    if path == ".adlc/manifest.jsonl" {
        return true;
    }
    for prefix in [
        ".adlc/tickets/",
        ".adlc/ticket-archive/",
        ".adlc/manifest.d/",
        ".omo/evidence/",
    ] {
        if let Some(rest) = path.strip_prefix(prefix) {
            return !rest.contains('\\')
                && rest
                    .split('/')
                    .all(|part| !part.is_empty() && part != "." && part != "..")
                && !built_in(rest, false);
        }
    }
    let Some(rest) = path.strip_prefix(".adlc/changes/") else {
        return false;
    };
    let Some((run, file)) = rest.split_once('/') else {
        return false;
    };
    !run.is_empty() && run != "." && run != ".." && adlc_evidence::run_data::data_name(file)
}
/// The literal file names of the built-in trust roots, in folded case, such as
/// `agents.md` or `action.yml`. A test data glob that can match one is refused.
pub fn trust_root_names() -> impl Iterator<Item = &'static str> {
    TRUST
        .iter()
        .filter_map(|pattern| pattern.rsplit('/').next())
        .filter(|name| !name.contains('*'))
}
/// Whether `path` is a path that the signal rules protect: a built-in trust root, a
/// repository trust-root, sensitive-code, `floorPaths` or `policy` path, or the fixed floor.
/// The check folds case as the built-in trust roots do. Test data never covers such a path.
pub fn protected_path(path: &str, repo: &RepoRules) -> bool {
    built_in(path, false)
        || floor(path)
        || matched(&repo.trust_root, path)
        || matched(&repo.sensitive, path)
        || matched(&repo.floor, path)
        || repo.policy.iter().any(|policy| policy == path)
}
fn matched(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|p| matches(p, path))
}
/// The CODEOWNERS files among the built-in trust roots. A change to them alone raises
/// `ownership-change` in place of `trust-root-change` (contract §5).
const OWNERSHIP: &[&str] = &[
    "codeowners",
    ".github/codeowners",
    "docs/codeowners",
    ".gitlab/codeowners",
];
/// Whether `path` is a CODEOWNERS file, at any depth, by folded case and by the Windows
/// name, as the built-in trust roots match. A change to one keeps every decision after
/// the plan with a person (contract §7.2, "Decisions after the plan").
pub fn is_codeowners(path: &str) -> bool {
    let path = fold_case(path);
    let windows = fold_windows_names(&path);
    [path.as_str(), windows.as_str()]
        .iter()
        .any(|path| suffixes(path).any(|path| OWNERSHIP.contains(&path)))
}
/// Whether `path` is a trust root only as a CODEOWNERS file. A changed mode, another
/// built-in root at the same path and a parent folder of a root fail closed: they stay
/// `trust-root-change`.
fn ownership_only(path: &str, mode_changed: bool) -> bool {
    if mode_changed {
        return false;
    }
    let living = living_spec(path);
    let path = fold_case(path);
    let windows = fold_windows_names(&path);
    let names = [path.as_str(), windows.as_str()];
    let ownership = names
        .iter()
        .any(|path| suffixes(path).any(|path| OWNERSHIP.contains(&path)));
    let other = names.iter().any(|path| {
        suffixes(path).enumerate().any(|(at, path)| {
            TRUST
                .iter()
                .filter(|p| !OWNERSHIP.contains(p))
                .any(|p| root_hit(p, path, living && at == 0))
        })
    });
    ownership && !other
}
/// Built-in roots match at any depth, by folded case and by the Windows name without
/// trailing dots and spaces. A root listed for the repository root also matches in a
/// subfolder, as tools read nested copies too.
///
/// A living spec (`.adlc/specs/**`, see [`living_spec`]) skips the `.adlc/**` root. The skip
/// holds for the whole path only: a deeper `.adlc` folder under the specs is still a root.
fn built_in(path: &str, mode_changed: bool) -> bool {
    let living = living_spec(path);
    let path = fold_case(path);
    let windows = fold_windows_names(&path);
    [path.as_str(), windows.as_str()].into_iter().any(|path| {
        suffixes(path).enumerate().any(|(at, path)| {
            TRUST.iter().any(|p| {
                root_hit(p, path, living && at == 0) || (mode_changed && root_parent(p, path))
            })
        })
    })
}
/// The built-in root that a living spec skips.
const ADLC_ROOT: &str = ".adlc/**";
/// Whether the built-in root `pattern` matches `path`, or names the folder `path`. `spec` is
/// whether `path` is a whole living spec: it never meets the `.adlc/**` root.
fn root_hit(pattern: &str, path: &str, spec: bool) -> bool {
    !(spec && pattern == ADLC_ROOT)
        && (matches(pattern, path) || pattern.strip_suffix("/**") == Some(path))
}
/// The path and each tail of it that starts at a folder boundary.
fn suffixes(path: &str) -> impl Iterator<Item = &str> {
    std::iter::once(path).chain(path.match_indices('/').map(|(i, _)| &path[i + 1..]))
}
/// Windows drops trailing dots and spaces from each name. A name of only dots stays.
fn fold_windows_names(path: &str) -> String {
    path.split('/')
        .map(|part| match part.trim_end_matches(['.', ' ']) {
            "" => part,
            folded => folded,
        })
        .collect::<Vec<_>>()
        .join("/")
}
fn root_parent(pattern: &str, path: &str) -> bool {
    if let Some(tail) = pattern.strip_prefix("**/") {
        // A leading **/ alone must not make every mode-changed path a root.
        return tail
            .split_once('/')
            .is_some_and(|(dir, _)| path.rsplit('/').next() == Some(dir));
    }
    pattern
        .split('*')
        .next()
        .unwrap()
        .strip_prefix(path)
        .is_some_and(|rest| rest.starts_with('/'))
}
fn fold_case(path: &str) -> String {
    path.chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}
/// Whether `new` holds a matching line that `old` lacks. Only new occurrences count: a line
/// between two edits is not new, and a second copy of an existing line is.
fn adds_line(old: &str, new: &str, keep: impl Fn(&str) -> bool) -> bool {
    let mut added = new.lines().filter(|line| keep(line)).peekable();
    if added.peek().is_none() {
        return false;
    }
    let mut old_counts = std::collections::HashMap::new();
    for line in old.lines().filter(|line| keep(line)) {
        *old_counts.entry(line).or_insert(0usize) += 1;
    }
    added.any(|line| match old_counts.get_mut(line) {
        Some(count) if *count > 0 => {
            *count -= 1;
            false
        }
        _ => true,
    })
}
fn signal(id: SignalId, from: Source, reason: impl Into<String>) -> Signal {
    Signal {
        id,
        from,
        reason: reason.into(),
    }
}

/// Unreadable current settings cannot remove protection from the base settings.
pub fn config_unavailable() -> Signal {
    signal(
        SignalId::SensitiveCode,
        Source::RepoConfig,
        "Cannot read current signal config; fix .adlc/config.json",
    )
}
fn path_rules(path: &str, repo: &RepoRules, request: bool, mode_changed: bool) -> Vec<Signal> {
    if ignored(path) {
        return vec![];
    }
    let mut out = vec![];
    if matched(&repo.sensitive, path) {
        out.push(signal(
            SignalId::SensitiveCode,
            if request {
                Source::Request
            } else {
                Source::RepoConfig
            },
            format!("{path} matches a sensitive-code path"),
        ));
    }
    let built_in = built_in(path, mode_changed);
    let policy = repo.human_gates && repo.policy.iter().any(|policy| policy == path);
    let listed = policy || matched(&repo.trust_root, path);
    if built_in && !listed && ownership_only(path, mode_changed) {
        out.push(signal(
            SignalId::OwnershipChange,
            if request {
                Source::Request
            } else {
                Source::Diff
            },
            format!("{path} is a CODEOWNERS file"),
        ));
    } else if built_in || listed {
        out.push(signal(
            SignalId::TrustRootChange,
            if request {
                Source::Request
            } else if built_in {
                Source::Diff
            } else {
                Source::RepoConfig
            },
            format!("{path} is a trust-root path"),
        ));
    }
    if repo.human_gates && (policy || floor(path) || matched(&repo.floor, path)) {
        out.push(signal(
            SignalId::GatePolicyChange,
            if request {
                Source::Request
            } else {
                Source::RepoConfig
            },
            format!("{path} holds adlc-next configuration or policy"),
        ));
    }
    out
}
/// The fixed floor of the human gate policy: `.adlc/**` at the repository root, except
/// `.adlc/changes/` and the living specs under `.adlc/specs/`. The root folds case and Windows
/// names, as the built-in trust roots do. The exemptions match only the exact spelling, as the
/// run-data exemption does.
pub fn floor(path: &str) -> bool {
    if path.starts_with(".adlc/changes/") || living_spec(path) {
        return false;
    }
    let folded = fold_windows_names(&fold_case(path));
    folded == ".adlc" || folded.starts_with(".adlc/")
}
fn text_path_signals<'a>(
    words: impl Iterator<Item = &'a str>,
    repo: &RepoRules,
    ignore: impl Fn(&str) -> bool,
    exempt: &[String],
) -> Vec<Signal> {
    text_paths(words, ignore)
        .iter()
        .flat_map(|path| {
            let mut signals = path_rules(path, repo, true, false);
            drop_exempt_trust_root(path, exempt, &mut signals);
            signals
        })
        .collect()
}

/// Remove `trust-root-change` from the signals of `path` when `path` is in `exempt`: the paths
/// that the diff of a retroactive run already classifies as `instruction-change`.
fn drop_exempt_trust_root(path: &str, exempt: &[String], signals: &mut Vec<Signal>) {
    if exempt.iter().any(|known| known == path) {
        signals.retain(|signal| signal.id != SignalId::TrustRootChange);
    }
}

/// The paths that the diff from the run base to the recorded head of a retroactive run classifies as
/// `instruction-change`: an additive instruction document (contract §5, "Instruction documents").
/// The spec and scope scans of that run leave these paths out of `trust-root-change`.
pub fn retroactive_instruction_paths(recorded: &Diff, repo: &RepoRules) -> Vec<String> {
    paths_raising(recorded, repo, SignalId::InstructionChange)
}

/// The path signals that a sentence raises only with a change word (contract §5, "Rules for the
/// request scan"). A path that a sentence only names is not an edit.
const EDIT_SIGNALS: &[SignalId] = &[
    SignalId::TrustRootChange,
    SignalId::InstructionChange,
    SignalId::TeamRuleChange,
    SignalId::GatePolicyChange,
];

/// The sentences of `line`. A sentence ends at `.`, `!` or `?` before a space, or at the end
/// of the line.
fn sentences(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = line;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .char_indices()
            .find(|&(at, c)| {
                matches!(c, '.' | '!' | '?') && rest[at + 1..].starts_with(char::is_whitespace)
            })
            .map_or(rest.len(), |(at, _)| at + 1);
        let (sentence, tail) = rest.split_at(end);
        rest = tail;
        Some(sentence)
    })
}

/// The path signals of a text scan, one sentence at a time. A sentence without a change word keeps
/// only `sensitive-code`.
fn sentence_path_signals(
    text: &str,
    repo: &RepoRules,
    ignore: impl Fn(&str) -> bool,
    exempt: &[String],
) -> Vec<Signal> {
    let mut out = vec![];
    for sentence in text.lines().flat_map(sentences) {
        let mut signals = text_path_signals(sentence.split_whitespace(), repo, &ignore, exempt);
        if !ownership::change_word(sentence) {
            signals.retain(|signal| !EDIT_SIGNALS.contains(&signal.id));
        }
        if !ownership::request_change(sentence) {
            signals.retain(|signal| signal.id != SignalId::OwnershipChange);
        }
        out.extend(signals);
    }
    out
}

/// The paths that the words of a text name, in order. An absolute path names a file on a
/// machine, not a path of this repository, so it is left out. The diff check still raises
/// the signal when the build changes such a file.
fn text_paths<'a>(
    words: impl Iterator<Item = &'a str>,
    ignore: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut found = vec![];
    let mut add = |path: &str| {
        if !ignore(path) && !path.starts_with('/') {
            found.push(path.to_owned());
        }
    };
    for word in words {
        let path = word
            .trim_end_matches(['.', ',', ':', ';'])
            .trim_matches(|c: char| !c.is_alphanumeric() && !['.', '/', '_', '-'].contains(&c))
            .trim_end_matches(['.', ',', ':', ';']);
        // Brackets and parentheses are link marks only in a Markdown link. Elsewhere they can be
        // part of a path, such as `app/(auth)/page.tsx` or `pages/[id].tsx`.
        let marks: &[char] = if path.contains("](") {
            &['`', '#', ']', '(', ')']
        } else {
            &['`', '#']
        };
        // A word that still holds link marks or a URL is not one path. Its pieces are.
        if !path.contains(marks) && !path.contains("://") {
            add(path);
        }
        // An external link target names no file of this repository.
        for part in word.split(marks).filter(|part| !part.contains("://")) {
            for piece in
                part.split(|c: char| !c.is_alphanumeric() && !['.', '/', '_', '-'].contains(&c))
            {
                let piece = piece.trim_end_matches(['.', ',', ':', ';']);
                if !piece.is_empty() && piece != path {
                    add(piece);
                }
            }
        }
    }
    found
}

/// The paths that the in-scope part of a request names (contract §5, "Rules for the request scan").
pub fn request_scan_paths(text: &str) -> Vec<String> {
    text_paths(in_scope_text(text).split_whitespace(), |_| false)
}

/// The paths that the covered part of a spec names (contract §5, "Rules for the spec scan").
pub fn spec_scan_paths(spec: &str) -> Vec<String> {
    let scanned = adlc_ticket::spec::covered_in_scope(spec);
    let text = scanned.as_deref().unwrap_or(spec);
    text_paths(text.split_whitespace(), under_run_folder)
}

/// Whether `path` is the run folder or under it. The spec and scope scans leave it out.
pub(crate) fn under_run_folder(path: &str) -> bool {
    const RUN_DATA: &str = ".adlc/changes/";
    let path = path.trim_start_matches("./");
    path.eq_ignore_ascii_case(".adlc/changes")
        || path
            .get(..RUN_DATA.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(RUN_DATA))
}

/// Apply path rules to a plan's `spec.md` (contract §5, "Rules for the spec scan"). A spec that
/// parses gives only its covered text, without the body of `## Out of scope`. Any other spec
/// gives all of its text.
pub fn spec_path_signals(spec: &str, repo: &RepoRules) -> Vec<Signal> {
    spec_path_signals_except(spec, repo, &[])
}

/// [`spec_path_signals`] for a retroactive run. A path in `instruction_paths` raises no `trust-root-change`
/// (see [`retroactive_instruction_paths`]).
pub fn spec_path_signals_except(
    spec: &str,
    repo: &RepoRules,
    instruction_paths: &[String],
) -> Vec<Signal> {
    let scanned = adlc_ticket::spec::covered_in_scope(spec);
    let text = scanned.as_deref().unwrap_or(spec);
    sentence_path_signals(text, repo, under_run_folder, instruction_paths)
}

/// Apply path rules to the entries of the plan's `scope` (contract §5, "Rules for the scope scan"). Each result holds the
/// path that raised the signal, and the signal.
///
/// - An entry is skipped when it is empty, `.`, absolute, has a `..` part or is under the run folder.
/// - An entry that ends in `/`, holds a glob character, or is a folder of `tracked`, expands to the paths of `tracked`
///   under it. The caller adds the `/` to an entry that names a folder in the working tree. Each such path runs the
///   rules on its own, so a folder that only holds a rule match raises nothing.
/// - An expanded entry that matches more paths than the repository's cap raises nothing.
/// - Any other entry names one file and runs the rules as written.
///
/// `tracked` holds the files of the run base. The diff check keeps every path that this scan leaves out.
pub fn scope_path_signals(
    entries: &[String],
    tracked: &[String],
    repo: &RepoRules,
) -> Vec<(String, Signal)> {
    scope_path_signals_except(entries, tracked, repo, &[])
}

/// [`scope_path_signals`] for a retroactive run. A path in `instruction_paths` raises no `trust-root-change`
/// (see [`retroactive_instruction_paths`]). The diff scan still decides for a later commit.
pub fn scope_path_signals_except(
    entries: &[String],
    tracked: &[String],
    repo: &RepoRules,
    instruction_paths: &[String],
) -> Vec<(String, Signal)> {
    let mut out: Vec<(String, Signal)> = vec![];
    for path in scope_files(entries, tracked, repo) {
        let mut signals = path_rules(&path, repo, true, false);
        drop_exempt_trust_root(&path, instruction_paths, &mut signals);
        for signal in signals {
            if !out.iter().any(|(p, s)| *p == path && s.id == signal.id) {
                out.push((path.clone(), signal));
            }
        }
    }
    out
}

/// The files that the scope scan reads for the entries of the plan's `scope`: each file entry as
/// written, and the files of `tracked` under each folder or glob entry within the cap (contract
/// §5, "Rules for the scope scan").
pub fn scope_files(entries: &[String], tracked: &[String], repo: &RepoRules) -> Vec<String> {
    let cap = usize::try_from(repo.scope_files_cap()).unwrap_or(usize::MAX);
    scope_paths(entries, tracked, cap)
}

/// The paths that a plan's `scope` names, expanded as [`scope_path_signals`] expands them, with
/// an explicit cap.
pub fn scope_paths(entries: &[String], tracked: &[String], cap: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut add = |path: &str| {
        if !out.iter().any(|p| p == path) {
            out.push(path.to_string());
        }
    };
    for path in entries.iter().map(|entry| entry.trim_start_matches("./")) {
        if path.is_empty()
            || path == "."
            || path.starts_with('/')
            || path.split('/').any(|part| part == "..")
            || under_run_folder(path)
        {
            continue;
        }
        let Some(under) = scope_entry_files(path, tracked) else {
            add(path);
            continue;
        };
        if under.len() <= cap {
            for file in under.into_iter().filter(|file| !under_run_folder(file)) {
                add(file);
            }
        }
    }
    out
}

/// The paths of `tracked` under a folder or glob entry of the plan's `scope`. `None` when the entry names one file.
fn scope_entry_files<'a>(entry: &str, tracked: &'a [String]) -> Option<Vec<&'a str>> {
    let tracked = tracked.iter().map(String::as_str);
    if entry.contains(['*', '?', '[', '{']) {
        let folder = format!("{}/**", entry.trim_end_matches('/'));
        return Some(
            tracked
                .filter(|path| matches(entry, path) || matches(&folder, path))
                .collect(),
        );
    }
    let prefix = format!("{}/", entry.trim_end_matches('/'));
    let under: Vec<&str> = tracked.filter(|path| path.starts_with(&prefix)).collect();
    (entry.ends_with('/') || !under.is_empty()).then_some(under)
}

/// The request judgment for `behavior-change`. Each kind of change it names keeps the `minimal`
/// path (contract §5, "Paths that change no behavior").
const REQUEST_BEHAVIOR_QUESTION: &str = "Does the request change behavior rather than only docs, formatting, copy, styling, tests or dependency versions? Changing text that a model reads, such as prompts, system messages or tool descriptions, changes behavior. Styling is CSS classes or values, such as colors, sizes, spacing and layering. A test change that skips or deletes a test changes behavior. Adding a feature flag that no code reads yet, and adding or editing a literal property value of an existing analytics call, do not change behavior. A request to bump, pin or override a dependency version only changes versions.";
/// The diff judgment for `behavior-change`.
const DIFF_BEHAVIOR_QUESTION: &str = "Do these changes alter behavior rather than only copy, formatting or styling? Changing text that a model reads, such as prompts, system messages or tool descriptions, changes behavior. Styling is CSS classes or values, such as colors, sizes, spacing and layering; a class that hides, shows or disables an element alters behavior. A new feature flag entry that no changed code reads, and an added or edited literal property value of an existing analytics call, do not alter behavior. A change to an analytics schema, or a new value that code computes, does.";
/// The request text without the parts that it puts out of scope (contract §5, "Rules for the
/// request scan"):
///
/// - A Markdown heading that starts with `out of scope`, in any letter case, and every line up
///   to the next heading.
/// - Any other line that starts with `out of scope`, after list and emphasis marks, and the
///   lines below it up to a blank line. When that line ends with `:`, a blank line before its
///   list does not end the part.
/// - In the other lines, each sentence that holds `out of scope`. A sentence ends at `.`, `!` or
///   `?` before a space, or at the end of the line.
pub fn in_scope_text(text: &str) -> String {
    fn starts_out_of_scope(line: &str) -> bool {
        line.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, '#' | '*' | '_' | '-' | '+' | '>')
        })
        .get(..12)
        .is_some_and(|start| start.eq_ignore_ascii_case("out of scope"))
    }
    fn holds_out_of_scope(sentence: &str) -> bool {
        sentence.to_ascii_lowercase().contains("out of scope")
    }
    enum Skip {
        No,
        Heading,
        /// `colon`: the line ended with `:`. `body`: a line below it was skipped.
        Block {
            colon: bool,
            body: bool,
        },
    }
    let mut out = String::with_capacity(text.len());
    let mut skip = Skip::No;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let heading = trimmed.starts_with('#');
        match skip {
            Skip::Heading if !heading => continue,
            Skip::Block { colon, .. } if !trimmed.is_empty() => {
                skip = Skip::Block { colon, body: true };
                continue;
            }
            Skip::Block {
                colon: true,
                body: false,
            } => continue,
            _ => skip = Skip::No,
        }
        if starts_out_of_scope(trimmed) {
            skip = if heading {
                Skip::Heading
            } else {
                Skip::Block {
                    colon: trimmed.ends_with(':'),
                    body: false,
                }
            };
            out.push('\n');
            continue;
        }
        for sentence in sentences(line) {
            if !holds_out_of_scope(sentence) {
                out.push_str(sentence);
            }
        }
        if line.ends_with('\n') && !out.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

pub fn request_rules(text: &str, repo: &RepoRules) -> RuleOutcome {
    if crate::config_request::is_request(text) {
        return RuleOutcome::default();
    }
    let in_scope = in_scope_text(text);
    let raised = sentence_path_signals(&in_scope, repo, |_| false, &[]);
    let mut outcome = RuleOutcome {
        raised,
        undecided: vec![
            Undecided {
                id: SignalId::BehaviorChange,
                question: REQUEST_BEHAVIOR_QUESTION,
                files: vec![],
            },
            Undecided {
                id: SignalId::UnclearRequest,
                question: "Does the request lack a clear outcome?",
                files: vec![],
            },
        ],
    };
    match outside::request(text) {
        outside::RequestMatch::Strong => outcome.raised.push(signal(
            SignalId::OutsideDependency,
            Source::Request,
            "The request names an outside dependency or one of its states.",
        )),
        outside::RequestMatch::Weak => outcome.undecided.push(Undecided {
            id: SignalId::OutsideDependency,
            question: "Does the request touch an outside dependency whose states could change what the code must do?",
            files: vec![],
        }),
        outside::RequestMatch::None => {}
    }
    match removal::request(text) {
        outside::RequestMatch::Strong => outcome.raised.push(signal(
            SignalId::Removal,
            Source::Request,
            "The request retires, deprecates or sunsets a feature.",
        )),
        outside::RequestMatch::Weak => outcome.undecided.push(Undecided {
            id: SignalId::Removal,
            question: "Does the request remove a feature, a public name, a command, a flag or a file, so that tests of the old behavior no longer apply?",
            files: vec![],
        }),
        outside::RequestMatch::None => {}
    }
    outcome
}
/// True when the request text holds an explicit Done-when list: a line that reads only `Done when`, and a list
/// item with text as the next non-blank line. Markdown heading marks, emphasis and a colon around the words are
/// allowed. A list item starts with `-`, `*`, `+`, `N.` or `N)` and a space, and can hold a task box.
pub fn done_when_list(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let words = line
            .trim_start_matches('#')
            .trim_matches(|c: char| c == '*' || c == '_' || c == ':' || c.is_whitespace());
        if words.eq_ignore_ascii_case("done when")
            && lines
                .by_ref()
                .find(|l| !l.is_empty())
                .is_some_and(list_item_with_text)
        {
            return true;
        }
    }
    false
}
fn list_item_with_text(line: &str) -> bool {
    let rest = if let Some(rest) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        rest
    } else {
        let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        match line[digits..]
            .strip_prefix(". ")
            .or_else(|| line[digits..].strip_prefix(") "))
        {
            Some(rest) if digits > 0 => rest,
            _ => return false,
        }
    };
    let rest = rest.trim_start();
    let rest = ["[ ]", "[x]", "[X]"]
        .iter()
        .find_map(|tick| rest.strip_prefix(tick))
        .unwrap_or(rest);
    !rest.trim().is_empty()
}
/// What ADLC read of the files in a change's scope, for the request judgment without a judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeFacts {
    /// Each file in scope, as its path and its text.
    Read(Vec<(String, String)>),
    /// ADLC could not read the scope. The text names the cause.
    Unreadable(String),
}

const NO_SCOPE: &str = "judge not configured (unavailable); no file in scope to check for an outside dependency; add conservatively";

/// The paths that a request names, in order and without repeats. A path holds a `.` or a `/`, is relative, has no
/// `..` part and is not run data. ADLC checks which of them exist.
pub fn request_paths(text: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    let mut add = |raw: &str| {
        let path = raw.trim_start_matches("./").trim_end_matches('/');
        let named = raw.contains(['.', '/'])
            && path.chars().any(char::is_alphanumeric)
            && !path.starts_with('/')
            && !path.split('/').any(|part| part == ".." || part.is_empty())
            && !path.contains("://")
            && !ignored(path)
            && !path
                .get(..".adlc/changes".len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(".adlc/changes"));
        if named && !paths.iter().any(|p| p == path) {
            paths.push(path.to_string());
        }
    };
    for word in text.split_whitespace() {
        for piece in
            word.split(|c: char| !c.is_alphanumeric() && !['.', '/', '_', '-'].contains(&c))
        {
            add(piece.trim_end_matches(['.', ',', ':', ';']));
        }
    }
    paths
}

/// With no judge at all, two request judgments are settled without one:
///
/// - An explicit Done-when list settles `unclear-request` as clear.
/// - `outside-dependency` comes from the code facts in `scope`. A file that names an outside dependency raises it
///   as a rule. A read scope without such a file leaves it out.
///
/// A scope that ADLC could not read, or that holds no file, has no facts. Then `outside-dependency` stays
/// undecided, so the missing judgment adds it, and a raised signal records the cause. The raised signal comes first,
/// so its reason is the one that the run keeps. Every other undecided signal stays and is added conservatively.
///
/// Returns the reason why `outside-dependency` is left out, when the code facts leave it out. The run records it,
/// so a person can see why the signal is absent.
pub fn without_judge(text: &str, outcome: &mut RuleOutcome, scope: &ScopeFacts) -> Option<String> {
    if done_when_list(text) {
        outcome
            .undecided
            .retain(|u| u.id != SignalId::UnclearRequest);
    }
    if !outcome
        .undecided
        .iter()
        .any(|u| u.id == SignalId::OutsideDependency)
    {
        return None;
    }
    let clean =
        |text: &str| -> String { text.chars().filter(|c| !c.is_control()).take(200).collect() };
    let reason = match scope {
        ScopeFacts::Unreadable(cause) => format!(
            "judge not configured (unavailable); cannot read the scope ({}); add conservatively",
            clean(cause)
        ),
        ScopeFacts::Read(files) if files.is_empty() => NO_SCOPE.into(),
        ScopeFacts::Read(files) => {
            outcome
                .undecided
                .retain(|u| u.id != SignalId::OutsideDependency);
            match files
                .iter()
                .find(|(_, text)| outside::names_identifier(text))
            {
                Some((path, _)) => {
                    format!("no judge: {} names an outside dependency.", clean(path))
                }
                None => {
                    let count = match files.len() {
                        1 => "1 file".to_string(),
                        n => format!("{n} files"),
                    };
                    return Some(format!(
                        "no judge: scope read ({count}), no outside dependency found."
                    ));
                }
            }
        }
    };
    outcome
        .raised
        .push(signal(SignalId::OutsideDependency, Source::Request, reason));
    None
}
pub fn plan_rules(questions: &[String], signals: &[Signal]) -> Vec<Signal> {
    let mut raised = vec![];
    if !questions.is_empty() {
        raised.push(signal(
            SignalId::OwnerDecision,
            Source::Request,
            "The planner needs an owner decision",
        ));
    }
    if signals.iter().any(|s| s.id == SignalId::UnclearRequest) {
        raised.push(signal(
            SignalId::UnclearRequest,
            Source::Request,
            "The planner has low confidence",
        ));
    }
    raised
}
/// Planner entries are hints by id, not statements with an authoritative source.
pub fn planner_signals(entries: &serde_json::Value, current: &SignalSet) -> Vec<Signal> {
    entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = SignalId::parse(entry.get("id")?.as_str()?)?;
            if matches!(
                id,
                SignalId::Retroactive
                    | SignalId::ExistingTestChange
                    | SignalId::GatePolicyChange
                    | SignalId::TeamRuleChange
            ) {
                return None;
            }
            // Only the run's saved provenance can identify a repeated chain hint.
            if current
                .iter()
                .any(|s| s.id == id && s.from == Source::Chain)
            {
                return None;
            }
            let reason = entry["reason"]
                .as_str()
                .unwrap_or("reported by the planner");
            Some(signal(
                id,
                Source::Request,
                format!(
                    "planner: {}",
                    reason
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(191)
                        .collect::<String>()
                ),
            ))
        })
        .collect()
}
fn docs(path: &str) -> bool {
    docs_type(path) && !fixture_path(path)
}
fn fixture_path(path: &str) -> bool {
    path.split('/').any(|part| {
        [
            "tests",
            "test",
            "testdata",
            "fixtures",
            "__snapshots__",
            "golden",
        ]
        .contains(&part)
    })
}
fn docs_type(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name == "CMakeLists.txt"
        || (name.ends_with(".txt")
            && ["requirements", "constraints"]
                .iter()
                .any(|prefix| name.starts_with(prefix)))
    {
        return false;
    }
    ["md", "markdown", "rst", "adoc", "txt"].contains(&path.rsplit('.').next().unwrap_or(""))
        || ["LICENSE", "CHANGELOG"].iter().any(|prefix| {
            name.strip_prefix(prefix).is_some_and(|rest| {
                rest.is_empty() || (rest.starts_with('-') && !rest.contains('.'))
            })
        })
        || ["AUTHORS", "NOTICE"].contains(&name)
}
/// A data file or a generated-looking file: JSON, JSON lines, YAML, CSV, TSV, a lockfile, a
/// source map, or JavaScript or CSS that its name marks as minified or bundled. A review packet
/// can leave out its oversized diff (contract §6, "Review: large data files"). A documentation
/// file is never a data file, so a reviewer reads every change to it.
pub fn data_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let folded = name.to_ascii_lowercase();
    if docs_type(path) || folded.ends_with(".mdx") {
        return false;
    }
    if dependency::LOCKFILES.contains(&name) || folded.ends_with(".lock") || folded == "go.sum" {
        return true;
    }
    let Some((stem, ext)) = folded.rsplit_once('.') else {
        return false;
    };
    const DATA: &[&str] = &[
        "json", "jsonl", "ndjson", "json5", "geojson", "yaml", "yml", "csv", "tsv", "map",
    ];
    DATA.contains(&ext)
        || (["js", "mjs", "cjs", "css"].contains(&ext)
            && [".min", ".bundle", ".chunk"]
                .iter()
                .any(|mark| stem.ends_with(mark)))
}
fn whitespace_sensitive(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    [
        "makefile",
        "gnumakefile",
        "build",
        "build.bazel",
        "workspace",
    ]
    .contains(&name.as_str())
        || [
            "py", "yaml", "yml", "mk", "hs", "pug", "sass", "bzl", "star", "coffee", "pyw", "sh",
            "bash", "zsh",
        ]
        .contains(&name.rsplit('.').next().unwrap_or(""))
}
fn makefile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    ["makefile", "gnumakefile"].contains(&name.as_str()) || name.ends_with(".mk")
}
fn lines(text: &str, sensitive: bool) -> Vec<&str> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| if sensitive { l.trim_end() } else { l.trim() })
        .collect()
}
// Only closed, single-line literals may hide their contents from the rules.
fn mask(text: &str, apostrophe_strings: bool) -> String {
    text.split_inclusive('\n')
        .map(|line| mask_line(line, apostrophe_strings))
        .collect()
}
/// UI component files, where a list of class strings sets styling.
fn component_file(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["tsx", "jsx", "vue", "svelte", "html"].contains(&ext.to_ascii_lowercase().as_str())
    })
}
/// Masked text without the lines that hold only one string and an optional trailing comma.
fn without_string_lines(masked: &str) -> String {
    masked
        .split_inclusive('\n')
        .filter(|line| {
            let line = line.trim();
            let line = line.strip_suffix(',').unwrap_or(line);
            !masked_string(line)
        })
        .collect()
}
/// The functions that join class names into one class string.
const CLASS_JOINERS: &[&str] = &["clsx", "cn", "classnames", "classNames", "cx"];
/// Masked text where each attribute value `={<joiner>(<strings>)}`, whose arguments are only
/// masked strings, reads as one string `=""`. A call with any other argument stays.
fn without_class_calls(masked: &str) -> String {
    let mut out = String::with_capacity(masked.len());
    let mut rest = masked;
    while let Some(at) = rest.find("={") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        match class_call_len(after) {
            Some(len) => {
                out.push_str("=\"\"");
                rest = &after[len..];
            }
            None => {
                out.push_str("={");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
/// Whether masked `text` is one masked string: `""`, `''` or ``` `` ```.
fn masked_string(text: &str) -> bool {
    ["\"\"", "''", "``"].contains(&text)
}
/// The white space between the parts of a class-joining call.
const CALL_SPACE: [char; 4] = [' ', '\t', '\r', '\n'];
/// The arguments of the class-joining call `<joiner>(<arguments>)` at the start of masked
/// `text`, as byte ranges of `text`, and the length of the call. `None` when no joiner starts
/// `text` or the call does not close.
fn class_call_args(text: &str) -> Option<(Vec<std::ops::Range<usize>>, usize)> {
    let name = CLASS_JOINERS.iter().find(|name| {
        text.strip_prefix(**name)
            .is_some_and(|r| r.starts_with('('))
    })?;
    let (args, close) = bracket_items(text, name.len())?;
    Some((args, close + 1))
}
/// The items between the bracket at byte `open` of masked `text` and the bracket that closes
/// it, split at the commas outside nested brackets, and the byte of the closing bracket.
fn bracket_items(text: &str, open: usize) -> Option<(Vec<std::ops::Range<usize>>, usize)> {
    let mut depth = 0usize;
    let mut from = open + 1;
    let mut items = Vec::new();
    for (at, byte) in text.bytes().enumerate().skip(open + 1) {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth > 0 => depth -= 1,
            b')' | b']' | b'}' => {
                items.push(from..at);
                return Some((items, at));
            }
            b',' if depth == 0 => {
                items.push(from..at);
                from = at + 1;
            }
            _ => {}
        }
    }
    None
}
/// The length of `<joiner>(<strings>)}` at the start of `text`, or `None`. The arguments are
/// at least one masked string, with commas and white space between them.
fn class_call_len(text: &str) -> Option<usize> {
    let (args, len) = class_call_args(text)?;
    let mut strings = 0;
    for arg in args {
        match text[arg].trim_matches(CALL_SPACE) {
            "" => {}
            arg if masked_string(arg) => strings += 1,
            _ => return None,
        }
    }
    let rest = text[len..].trim_start_matches(CALL_SPACE);
    (strings > 0 && rest.starts_with('}')).then_some(text.len() - rest.len() + 1)
}
/// File types where `'` opens a string. Elsewhere `'` is a digit separator, a
/// lifetime, a prime or a quote with no closing mark, so it masks only a
/// character literal such as `'x'` or `'\n'`.
fn apostrophe_strings(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if [
        "makefile",
        "gnumakefile",
        "dockerfile",
        "gemfile",
        "rakefile",
    ]
    .contains(&name.as_str())
    {
        return true;
    }
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    [
        "js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "vue", "svelte", "py", "pyw", "pyi",
        "rb", "rake", "gemspec", "php", "sh", "bash", "zsh", "ksh", "fish", "ps1", "psm1", "sql",
        "pl", "pm", "lua", "dart", "r", "groovy", "gradle", "coffee", "ex", "exs", "erl", "hrl",
        "yaml", "yml", "toml", "html", "htm", "xml", "css", "scss", "sass", "less", "mk", "vim",
        "pas",
    ]
    .contains(&ext)
}
fn char_literal(text: &str) -> bool {
    let mut chars = text.chars();
    if chars.next() != Some('\'') {
        return false;
    }
    match chars.next() {
        Some('\\') => {
            match chars.next() {
                Some('x') => {
                    if !(0..2).all(|_| chars.next().is_some_and(|c| c.is_ascii_hexdigit())) {
                        return false;
                    }
                }
                Some('u') => {
                    if chars.next() != Some('{') {
                        return false;
                    }
                    let mut digits = 0;
                    loop {
                        match chars.next() {
                            Some('}') if digits > 0 => break,
                            Some(c) if c.is_ascii_hexdigit() && digits < 6 => digits += 1,
                            _ => return false,
                        }
                    }
                }
                Some('n' | 'r' | 't' | '0' | '\\' | '\'' | '"') => {}
                _ => return false,
            }
            chars.next() == Some('\'')
        }
        Some(c) if !['\'', '\n', '\r'].contains(&c) => chars.next() == Some('\''),
        _ => false,
    }
}
fn mask_line(line: &str, apostrophe_strings: bool) -> String {
    let mut out = String::new();
    let mut quote = None;
    let mut escape = false;
    for (index, c) in line.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == q {
                quote = None;
                out.push(c);
            }
        } else {
            out.push(c);
            if ['"', '`'].contains(&c)
                || (c == '\'' && (apostrophe_strings || char_literal(&line[index..])))
            {
                quote = Some(c);
            }
        }
    }
    if quote.is_some() { line.into() } else { out }
}
#[derive(PartialEq)]
enum Behavior {
    None,
    Add,
    Judge,
}
fn changed_quotes(changed: &[&str]) -> bool {
    changed.iter().any(|line| line.contains(['"', '\'', '`']))
}
struct ChangedLines<'a> {
    lines: Vec<&'a str>,
    continuation_affected: bool,
}
fn changed_lines<'a>(old: &'a str, new: &'a str) -> ChangedLines<'a> {
    let different = old != new;
    let old: Vec<_> = old.split('\n').collect();
    let new: Vec<_> = new.split('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let before = prefix.checked_sub(1);
    let neighbors = [
        before.and_then(|index| old.get(index)),
        before.and_then(|index| new.get(index)),
        old.get(old.len() - suffix),
        new.get(new.len() - suffix),
    ];
    let continuation_affected = different
        && neighbors
            .into_iter()
            .flatten()
            .chain(old[prefix..old.len() - suffix].iter())
            .chain(new[prefix..new.len() - suffix].iter())
            .any(|line| line.trim_end().ends_with('\\'));
    let lines = old[prefix..old.len() - suffix]
        .iter()
        .chain(new[prefix..new.len() - suffix].iter())
        .copied()
        .collect();
    ChangedLines {
        lines,
        continuation_affected,
    }
}
fn newline_insensitive(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    ext.is_some_and(|ext| {
        [
            "rs", "c", "h", "cc", "cpp", "hpp", "java", "json", "css", "scss",
        ]
        .contains(&ext.as_str())
    })
}
fn rust_file(path: &str) -> bool {
    path.rsplit('.')
        .next()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
}
fn shebang(path: &str, text: &Option<String>) -> bool {
    text.as_ref()
        .is_some_and(|text| text.starts_with("#!") && !(rust_file(path) && text.starts_with("#![")))
}
fn carriage_returns(text: &str) -> Vec<(usize, usize)> {
    text.split('\n')
        .enumerate()
        .flat_map(|(line, text)| {
            text.bytes()
                .enumerate()
                .filter_map(move |(column, byte)| (byte == b'\r').then_some((line, column)))
        })
        .collect()
}
/// The text that a change adds: a new file whole, or the changed lines of the new side.
fn added_text(file: &FileChange) -> Option<String> {
    let new = file.new.as_deref()?;
    let Some(old) = file.old.as_deref() else {
        return Some(new.to_owned());
    };
    let old: Vec<_> = old.split('\n').collect();
    let new: Vec<_> = new.split('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    Some(new[prefix..new.len() - suffix].join("\n"))
}
fn behavior(file: &FileChange, repo: &RepoRules) -> Behavior {
    if file.mode_changed || file.status == Status::ModeOnly {
        return Behavior::Add;
    }
    let paths = || std::iter::once(file.path.as_str()).chain(file.status.renamed_from());
    // A pack test file can also match a support glob (for example, an e2e spec).
    // Keep the test-file rules for skips, removals and renames in that case.
    if paths().all(|path| {
        repo.is_listed_non_production(path)
            || repo.is_verification(path)
            || (non_production::test_support(path) && !non_production::test_file(path))
    }) {
        return Behavior::None;
    }
    if non_production::ignore_list_only(file) {
        return Behavior::None;
    }
    if translations::translation_only(file, repo) {
        return Behavior::None;
    }
    if let Some(added) = added_text(file)
        && non_production::test_only(file, &added)
    {
        return Behavior::None;
    }
    if non_production::image_asset(file) {
        return Behavior::Judge;
    }
    if non_production::svg_with_code(file) {
        return Behavior::Add;
    }
    if file.binary {
        return Behavior::Add;
    }
    if shebang(&file.path, &file.old) || shebang(&file.path, &file.new) {
        return if file.status == Status::Modified && file.old == file.new {
            Behavior::None
        } else {
            Behavior::Add
        };
    }
    if fixture_path(&file.path) && docs_type(&file.path) {
        return Behavior::Add;
    }
    let renamed_code = file.status.renamed_from().is_some_and(|from| !docs(from));
    if docs(&file.path) && !renamed_code {
        return Behavior::None;
    }
    if file.path.ends_with(".mdx") {
        return Behavior::Judge;
    }
    // A path that the repository lists under `judgePaths`, such as a flag registry, goes to the
    // judge (contract §5, "Paths that change no behavior").
    if file.status == Status::Modified && !file.binary && repo.is_judge_path(&file.path) {
        return Behavior::Judge;
    }
    if file.binary || file.status != Status::Modified {
        return Behavior::Add;
    }
    let (Some(old), Some(new)) = (&file.old, &file.new) else {
        return Behavior::Add;
    };
    if old.len() > 1024 * 1024 || new.len() > 1024 * 1024 {
        return Behavior::Add;
    }
    let sensitive = whitespace_sensitive(&file.path);
    let changed = changed_lines(old, new);
    if !newline_insensitive(&file.path) && changed.continuation_affected {
        return Behavior::Add;
    }
    if !newline_insensitive(&file.path) && carriage_returns(old) != carriage_returns(new) {
        return Behavior::Add;
    }
    if changed.lines.iter().any(|line| {
        line.trim_end() != *line && (makefile(&file.path) || line.trim_end().ends_with('\\'))
    }) {
        return Behavior::Add;
    }
    if lines(old, sensitive) == lines(new, sensitive) {
        return Behavior::None;
    }
    if sensitive && lines(old, false) == lines(new, false) {
        return Behavior::Add;
    }
    if old.split_whitespace().eq(new.split_whitespace()) && !sensitive {
        if !newline_insensitive(&file.path)
            || changed.lines.iter().any(|line| {
                ["//", "/*", "#", "--", ";;"]
                    .iter()
                    .any(|marker| line.contains(marker))
            })
        {
            return Behavior::Add;
        }
        return if changed_quotes(&changed.lines) {
            Behavior::Judge
        } else {
            Behavior::None
        };
    }
    let strings = apostrophe_strings(&file.path);
    if mask(old, strings) == mask(new, strings) {
        return Behavior::Judge;
    }
    // In a component file, an added or removed line that holds only a string, such as a class
    // name in a `clsx` list, is for the judge too (contract §5, "Paths that change no behavior").
    // A class string that becomes a class-joining call of string literals only, such as
    // `className="a"` to `className={clsx("a", "b")}`, counts as a string too.
    if component_file(&file.path)
        && without_string_lines(&without_class_calls(&mask(old, strings)))
            == without_string_lines(&without_class_calls(&mask(new, strings)))
    {
        return Behavior::Judge;
    }
    // A YAML edit confined to the text of block scalars, such as prompt text, is for the judge.
    if non_production::yaml(&file.path)
        && mask(&non_production::without_block_text(old), strings)
            == mask(&non_production::without_block_text(new), strings)
    {
        Behavior::Judge
    } else {
        Behavior::Add
    }
}
/// A generated path counts as generated only when the diff also changes a path that is neither
/// generated nor run data. Without such a change, a regeneration and a hand edit look the same.
pub(crate) fn generated_exempt(diff: &Diff) -> bool {
    diff.files.iter().any(|f| {
        let run_data = ignored(&f.path) && f.status.renamed_from().is_none_or(ignored);
        !f.generated && !run_data
    })
}
/// Apply the content rule only to the new path of a provably additive instruction document.
fn file_path_rules(file: &FileChange, path: &str, repo: &RepoRules) -> Vec<Signal> {
    let mut signals = path_rules(path, repo, false, file.mode_changed);
    if path == file.path
        && instructions::only_document(path, repo, file.mode_changed)
        && instructions::additive(file)
    {
        for entry in &mut signals {
            if entry.id == SignalId::TrustRootChange {
                *entry = signal(
                    SignalId::InstructionChange,
                    Source::Diff,
                    format!("{path} adds instruction lines"),
                );
            }
        }
        if instructions::team_rule(path)
            && signals
                .iter()
                .any(|entry| entry.id == SignalId::InstructionChange)
        {
            signals.push(signal(
                SignalId::TeamRuleChange,
                Source::Diff,
                format!("{path} changes team rule text and needs a review eval"),
            ));
        }
    }
    signals
}

fn diff_file_path_rules(
    diff: &Diff,
    file: &FileChange,
    path: &str,
    repo: &RepoRules,
) -> Vec<Signal> {
    let mut signals = file_path_rules(file, path, repo);
    if path == file.path
        && signals.iter().any(|s| s.id == SignalId::OwnershipChange)
        && ownership::only_new_paths(diff, file)
    {
        signals.retain(|s| s.id != SignalId::OwnershipChange);
    }
    signals
}

/// The changed paths whose path rules raise `id`, in diff order. A rename
/// counts by its new and its old path.
pub fn paths_raising(diff: &Diff, repo: &RepoRules, id: SignalId) -> Vec<String> {
    let mut paths: Vec<String> = vec![];
    for f in &diff.files {
        for path in std::iter::once(f.path.as_str()).chain(f.status.renamed_from()) {
            if diff_file_path_rules(diff, f, path, repo)
                .iter()
                .any(|signal| signal.id == id)
                && !paths.iter().any(|known| known == path)
            {
                paths.push(path.into());
            }
        }
    }
    paths
}
/// Whether every file of a non-empty diff only changes dependency versions. Run data, renames
/// and any other file make it false. The gate's bot account rule reads it (contract §10).
pub fn dependency_only(diff: &Diff) -> bool {
    !diff.files.is_empty()
        && diff.files.iter().all(|f| {
            !ignored(&f.path) && f.status.renamed_from().is_none() && dependency::version_only(f)
        })
}

pub fn diff_rules(diff: &Diff, repo: &RepoRules) -> RuleOutcome {
    let mut set = SignalSet::default();
    let mut pending = vec![];
    let generated_exempt = generated_exempt(diff);
    for f in &diff.files {
        let old_path = f.status.renamed_from();
        if ignored(&f.path) && old_path.is_none_or(ignored) {
            continue;
        }
        if !ignored(&f.path) {
            set.merge(diff_file_path_rules(diff, f, &f.path, repo));
        }
        if let Some(path) = old_path {
            set.merge(diff_file_path_rules(diff, f, path, repo));
        }
        if !set.contains(SignalId::TestSetupChange)
            && let Some(reason) = test_setup::reason(diff, f)
        {
            set.merge([signal(SignalId::TestSetupChange, Source::Diff, reason)]);
        }
        if generated_exempt && f.generated && !ignored(&f.path) {
            continue;
        }
        if !ignored(&f.path)
            && !f.symlink_changed
            && let Some(new) = f.new.as_deref()
            && lint_ignore::added_marker(f.old.as_deref().unwrap_or_default(), new)
        {
            let id = if non_production::test_file(&f.path)
                && old_path.is_none_or(non_production::test_file)
            {
                SignalId::TestLintIgnore
            } else {
                SignalId::LintIgnore
            };
            set.merge([signal(
                id,
                Source::Diff,
                format!("{} adds a comment that turns off a check.", f.path),
            )]);
        }
        if !set.contains(SignalId::LintIgnore)
            && f.path == ".adlc/config.json"
            && let Some(new) = f.new.as_deref()
            && lint_ignore::added_config_entry(f.old.as_deref().unwrap_or_default(), new)
        {
            set.merge([signal(
                SignalId::LintIgnore,
                Source::Diff,
                format!(
                    "{} adds a lint.ignore entry that turns off a check.",
                    f.path
                ),
            )]);
        }
        if !ignored(&f.path) && dependency::version_only(f) {
            set.merge([signal(
                SignalId::DependencyChange,
                Source::Diff,
                format!("{} changes only dependency versions", f.path),
            )]);
            continue;
        }
        if !set.contains(SignalId::OutsideDependency)
            && !ignored(&f.path)
            && !non_production::test_file(&f.path)
            && !non_production::test_support(&f.path)
            && !f.symlink_changed
            && let Some(new) = f.new.as_deref()
            && outside::added_identifier(f.old.as_deref().unwrap_or_default(), new)
        {
            set.merge([signal(
                SignalId::OutsideDependency,
                Source::Diff,
                format!("{} adds a line that names an outside dependency.", f.path),
            )]);
        }
        // Renaming code into the run-data folder must still count as a removal.
        let mut candidate = f.clone();
        if ignored(&f.path) {
            candidate.path = old_path.unwrap().into();
        }
        let mut found = behavior(&candidate, repo);
        // Runner configs under e2e can change which tests run, even for a string-only edit.
        if !ignored(&f.path)
            && matches("**/e2e/**", &f.path)
            && test_setup::config_path(&f.path)
            && !non_production::test_support(&f.path)
            && test_setup::reason(diff, f).is_some()
        {
            found = Behavior::Add;
        }
        // A test edit that changes which tests run, such as a dropped `mod` line, still counts.
        if found == Behavior::None
            && !ignored(&f.path)
            && non_production::test_file(&f.path)
            && test_setup::reason(diff, f).is_some()
        {
            found = Behavior::Add;
        }
        match found {
            Behavior::None => {}
            Behavior::Add => {
                set.merge([signal(
                    SignalId::BehaviorChange,
                    Source::Diff,
                    format!("{} changes code or executable data", candidate.path),
                )]);
            }
            Behavior::Judge => pending.push(f.path.clone()),
        }
    }
    set.merge(links::signals(diff, repo));
    // A file that a base REVIEW.md imports is team rule text too (contract §5).
    if let Some(path) = diff.files.iter().find_map(|f| {
        let renamed = match &f.status {
            Status::Renamed { from } => Some(from.as_str()),
            _ => None,
        };
        [Some(f.path.as_str()), renamed]
            .into_iter()
            .flatten()
            .find(|path| diff.base_rule_imports.iter().any(|import| import == path))
    }) {
        set.merge([signal(
            SignalId::TrustRootChange,
            Source::Diff,
            format!("{path} is team rule text that a base REVIEW.md imports"),
        )]);
    }
    let removed = removal::removed(diff);
    if let Some(path) = removed.files.first() {
        set.merge([signal(
            SignalId::Removal,
            Source::Diff,
            format!("{path} is a code file that the change deletes."),
        )]);
    } else if let Some(gone) = removed.names.first() {
        set.merge([signal(
            SignalId::Removal,
            Source::Diff,
            format!("{} no longer defines `{}`.", gone.path, gone.name),
        )]);
    }
    let undecided = if !set.contains(SignalId::BehaviorChange) && !pending.is_empty() {
        vec![Undecided {
            id: SignalId::BehaviorChange,
            question: DIFF_BEHAVIOR_QUESTION,
            files: pending,
        }]
    } else {
        vec![]
    };
    RuleOutcome {
        raised: set.iter().cloned().collect(),
        undecided,
    }
}
