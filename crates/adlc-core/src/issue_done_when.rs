//! Issue Done-when tracking in planning (contract §4, "The first-version boundary" and "A named
//! issue").
//!
//! When a run reads a named issue whose body has a `Done when` heading, planning uses that list
//! in two places:
//! 1. `needs_scope_boundary` skips the first-version boundary question when the request asks to
//!    build that issue as planned.
//! 2. The plan step checks that every Done-when item of the issue maps to its own spec
//!    `## Done when` outcome (with a command check or a `pull-request:` evidence check) or to an
//!    `## Out of scope` line with a reason.

use adlc_ticket::{
    Problem,
    spec::{self, Section, Spec},
};
use std::collections::BTreeSet;
use std::path::Path;

/// Common English words omitted when matching issue Done-when items to spec targets.
const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "being", "by", "can", "could", "did", "do",
    "does", "each", "every", "for", "from", "get", "gets", "got", "had", "has", "have", "how",
    "if", "in", "into", "is", "it", "its", "may", "must", "of", "on", "or", "other", "our", "same",
    "should", "so", "some", "still", "such", "than", "that", "the", "their", "them", "then",
    "there", "these", "they", "this", "those", "to", "under", "up", "use", "uses", "using", "was",
    "we", "were", "what", "when", "where", "which", "while", "who", "will", "with", "would",
];

/// Phrases indicating the owner wants only part of the issue rather than building it as planned.
const PARTIAL_SLICE_CUES: &[&str] = &[
    "slice",
    "subset",
    "first version",
    "mvp",
    "split",
    "part of",
];

/// Build verbs indicating the request asks to build the named issue.
const BUILD_VERBS: &[&str] = &["implement", "build", "fix", "do", "close", "resolve"];

/// Phrases explicitly asking to follow the issue's plan.
const AS_PLANNED_PHRASES: &[&str] = &[
    "as planned",
    "as the issue plans",
    "as written",
    "per the issue",
];

/// Tracks Markdown code fences (` ``` ` or `~~~`) of length at least 3.
fn track_fence(line: &str, fence: &mut Option<(u8, usize)>) {
    let trimmed = line.trim_start_matches(' ');
    let Some(&marker) = trimmed.as_bytes().first() else {
        return;
    };
    if line.len() - trimmed.len() > 3 || !matches!(marker, b'`' | b'~') {
        return;
    }
    let len = trimmed.bytes().take_while(|&b| b == marker).count();
    if len < 3 {
        return;
    }
    let rest = &trimmed[len..];
    match *fence {
        None => {
            if marker == b'~' || !rest.contains('`') {
                *fence = Some((marker, len));
            }
        }
        Some((open_marker, open_len)) => {
            if marker == open_marker && len >= open_len && rest.trim().is_empty() {
                *fence = None;
            }
        }
    }
}

/// The heading text of a Markdown ATX heading (`# ...`), trimmed and without a trailing `:`.
fn heading_text(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    let text = rest.trim().trim_end_matches('#').trim();
    let text = text.trim_end_matches(':').trim();
    (!text.is_empty()).then_some(text)
}

/// Strips a leading Markdown list marker (`- `, `* `, `+ `, `1. `, `1) `) and an optional task
/// checkbox (`[ ] `, `[x] `, `[X] `).
fn strip_list_marker(line: &str) -> Option<&str> {
    let rest = ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| line.strip_prefix(marker))
        .or_else(|| {
            let (digits, tail) = line.split_once(['.', ')'])?;
            (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                .then(|| tail.strip_prefix(' '))
                .flatten()
        })?;
    let rest = rest.trim_start();
    let rest = rest
        .strip_prefix("[ ]")
        .or_else(|| rest.strip_prefix("[x]"))
        .or_else(|| rest.strip_prefix("[X]"))
        .map_or(rest, str::trim_start);
    Some(rest.trim())
}

/// Extracts top-level list items under any `Done when` / `Done-when` heading in an issue body
/// (outside code fences). Indented continuation lines and sub-bullets join the item above.
pub(crate) fn issue_items(body: &str) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    let mut fence = None;
    let mut in_done_when = false;
    for raw in body.lines() {
        let was_fenced = fence.is_some();
        track_fence(raw, &mut fence);
        if was_fenced || fence.is_some() {
            continue;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(heading) = heading_text(trimmed) {
            let lower = heading.to_ascii_lowercase();
            in_done_when = matches!(lower.as_str(), "done when" | "done-when");
            continue;
        }
        if !in_done_when {
            continue;
        }
        let indented = raw.starts_with([' ', '\t']);
        if indented && let Some(last) = items.last_mut() {
            let part = strip_list_marker(trimmed).unwrap_or(trimmed);
            if !part.is_empty() {
                last.push(' ');
                last.push_str(part);
            }
            continue;
        }
        if let Some(text) = strip_list_marker(trimmed)
            && !text.is_empty()
        {
            items.push(text.to_owned());
        }
    }
    items
}

/// Whether the issue body has a `Done when` / `Done-when` heading with at least one list item.
pub(crate) fn has_done_when(body: &str) -> bool {
    !issue_items(body).is_empty()
}

/// Whether `haystack` (already lowercase) contains `phrase` on word boundaries.
fn contains_phrase(haystack: &str, phrase: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(phrase) {
        let at = start + offset;
        let end = at + phrase.len();
        let left_ok = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = at + 1;
    }
    false
}

/// Whether `request` asks to build a named issue as planned, without asking for a partial slice.
pub(crate) fn request_builds_named_issue_as_planned(request: &str) -> bool {
    if crate::named_issue::first(request).is_none() {
        return false;
    }
    if crate::named_issue::alone(request) {
        return true;
    }
    let mut prose = String::new();
    let mut fence = None;
    for raw in request.lines() {
        let was_fenced = fence.is_some();
        track_fence(raw, &mut fence);
        if was_fenced || fence.is_some() {
            continue;
        }
        prose.push_str(&raw.to_ascii_lowercase());
        prose.push('\n');
    }
    if PARTIAL_SLICE_CUES
        .iter()
        .any(|cue| contains_phrase(&prose, cue))
    {
        return false;
    }
    AS_PLANNED_PHRASES
        .iter()
        .any(|phrase| contains_phrase(&prose, phrase))
        || BUILD_VERBS.iter().any(|verb| contains_phrase(&prose, verb))
}

/// Checks whether a normalized `## Out of scope` line states a reason after its subject.
fn out_of_scope_has_reason(item: &str) -> bool {
    let text = strip_list_marker(item.trim()).unwrap_or(item.trim());
    let has_word = |part: &str| part.chars().any(|c| c.is_alphanumeric());
    // ` — `, ` – `, ` - `, `; ` with alphanumeric words on both sides.
    for sep in [" — ", " – ", " - ", "; "] {
        if let Some((left, right)) = text.split_once(sep)
            && has_word(left)
            && has_word(right)
        {
            return true;
        }
    }
    // `: ` outside URLs (`http://`, `https://`), with alphanumeric words on both sides.
    let mut search = 0;
    while let Some(offset) = text[search..].find(": ") {
        let at = search + offset;
        let left = &text[..at];
        let right = &text[at + 2..];
        let is_scheme = left.ends_with("http") || left.ends_with("https");
        if !is_scheme && has_word(left) && has_word(right) {
            return true;
        }
        search = at + 2;
    }
    // ` because ` or ` since ` with alphanumeric words on both sides.
    let lower = text.to_ascii_lowercase();
    for cue in [" because ", " since "] {
        if let Some((left, right)) = lower.split_once(cue)
            && has_word(left)
            && has_word(right)
        {
            return true;
        }
    }
    // A parenthetical with at least two alphanumeric words after subject words.
    let mut rest = text;
    while let Some((before, after_open)) = rest.split_once('(') {
        if let Some((inside, after_close)) = after_open.split_once(')') {
            let inside_words = inside
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .count();
            if has_word(before) && inside_words >= 2 {
                return true;
            }
            rest = after_close;
        } else {
            break;
        }
    }
    false
}

/// Replaces Markdown links `[label](url)` with `label` so URL noise does not skew tokens.
fn strip_markdown_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find("](") {
            let label = &after_open[..close];
            let after_mid = &after_open[close + 2..];
            if let Some(end) = after_mid.find(')') {
                out.push_str(label);
                rest = &after_mid[end + 1..];
                continue;
            }
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);
    out
}

/// Normalizes a lowercase alphanumeric English token so simple inflections match.
fn stem(word: &str) -> String {
    let mut s = if word.len() > 4 && (word.ends_with("ies") || word.ends_with("ied")) {
        format!("{}y", &word[..word.len() - 3])
    } else if word.len() > 5 && word.ends_with("ing") {
        undouble(&word[..word.len() - 3])
    } else if word.len() > 4 && word.ends_with("ed") {
        undouble(&word[..word.len() - 2])
    } else if word.len() > 4 && word.ends_with("es") {
        word[..word.len() - 2].to_owned()
    } else if word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") {
        word[..word.len() - 1].to_owned()
    } else {
        word.to_owned()
    };
    if s.len() > 3 && s.ends_with('e') {
        s.pop();
    }
    s
}

/// Collapses a doubled trailing consonant left behind by `-ing`/`-ed` (`mapp` -> `map`).
fn undouble(stem: &str) -> String {
    let bytes = stem.as_bytes();
    if bytes.len() >= 3 {
        let last = bytes[bytes.len() - 1];
        let prev = bytes[bytes.len() - 2];
        if last == prev
            && last.is_ascii_alphabetic()
            && !matches!(last, b's' | b'l' | b'a' | b'e' | b'i' | b'o' | b'u')
        {
            return stem[..stem.len() - 1].to_owned();
        }
    }
    stem.to_owned()
}

/// Tokenizes `text` into normalized content tokens (stop words removed), plus raw tokens
/// (length >= 2) as a fallback for very short items made entirely of stop words.
fn tokens(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let clean = strip_markdown_links(text);
    let mut content = BTreeSet::new();
    let mut raw = BTreeSet::new();
    for piece in clean.split(|c: char| !c.is_alphanumeric()) {
        if piece.is_empty() {
            continue;
        }
        let lower = piece.to_ascii_lowercase();
        let all_digits = lower.bytes().all(|b| b.is_ascii_digit());
        if lower.len() == 1 && !all_digits {
            continue;
        }
        if lower.len() >= 2 || all_digits {
            raw.insert(lower.clone());
        }
        if STOP_WORDS.binary_search(&lower.as_str()).is_ok() {
            continue;
        }
        content.insert(stem(&lower));
    }
    (content, raw)
}

/// Minimum shared tokens needed for an issue item of size `n` to match a spec target.
fn threshold(item_tokens: usize) -> usize {
    match item_tokens {
        0..=2 => 1,
        3..=6 => 2,
        _ => 3,
    }
}

/// Collects eligible right-side targets from `spec`:
/// - each `## Done when` outcome that has a command check, a `measure:` check or a `pull-request:` evidence check
///   (appending the evidence check's `<record>` text, never command text);
/// - each `## Out of scope` item that states a reason.
fn spec_targets(spec: &Spec) -> Vec<(BTreeSet<String>, BTreeSet<String>)> {
    let checks = spec.checks();
    let evidence = spec.evidence_checks();
    let measures = spec.measure_checks();
    let mut targets = Vec::new();
    for outcome in spec.done_when() {
        let has_command = checks.iter().any(|c| c.number == outcome.number)
            || measures.iter().any(|c| c.number == outcome.number);
        let ev = evidence.iter().find(|c| c.number == outcome.number);
        if has_command {
            targets.push(tokens(&outcome.text));
        } else if let Some(ev) = ev {
            targets.push(tokens(&format!("{} {}", outcome.text, ev.record)));
        }
    }
    if let Some(out_of_scope) = spec.section(Section::OutOfScope) {
        for (_, item) in spec::items(out_of_scope) {
            if out_of_scope_has_reason(&item) {
                targets.push(tokens(&item));
            }
        }
    }
    targets
}

/// Maximum-cardinality bipartite matching (Kuhn's augmenting paths) assigning each issue item to at
/// most one distinct spec target.
fn match_items(edges: &[Vec<usize>], target_count: usize) -> Vec<Option<usize>> {
    fn augment(
        item: usize,
        edges: &[Vec<usize>],
        visited: &mut [bool],
        target_owner: &mut [Option<usize>],
    ) -> bool {
        for &target in &edges[item] {
            if visited[target] {
                continue;
            }
            visited[target] = true;
            if target_owner[target].is_none()
                || augment(
                    target_owner[target].expect("checked"),
                    edges,
                    visited,
                    target_owner,
                )
            {
                target_owner[target] = Some(item);
                return true;
            }
        }
        false
    }

    let mut target_owner: Vec<Option<usize>> = vec![None; target_count];
    for item in 0..edges.len() {
        let mut visited = vec![false; target_count];
        augment(item, edges, &mut visited, &mut target_owner);
    }
    let mut matched = vec![None; edges.len()];
    for (target, owner) in target_owner.into_iter().enumerate() {
        if let Some(item) = owner {
            matched[item] = Some(target);
        }
    }
    matched
}

/// Checks that every `## Done when` item in `issue_body` maps to its own spec `## Done when`
/// outcome (with a command or `pull-request:` check) or to an `## Out of scope` line with a
/// reason. Returns one `Problem` per uncovered issue item, naming it verbatim.
pub fn check_spec(issue_body: &str, spec: &Spec) -> Vec<Problem> {
    let items = issue_items(issue_body);
    if items.is_empty() {
        return Vec::new();
    }
    let targets = spec_targets(spec);
    let edges: Vec<Vec<usize>> = items
        .iter()
        .map(|item| {
            let (content, raw) = tokens(item);
            let mut candidates: Vec<(usize, usize)> = targets
                .iter()
                .enumerate()
                .filter_map(|(idx, (t_content, t_raw))| {
                    let (shared, needed) = if content.is_empty() {
                        (raw.intersection(t_raw).count(), 1)
                    } else {
                        (
                            content.intersection(t_content).count(),
                            threshold(content.len()),
                        )
                    };
                    (shared >= needed).then_some((shared, idx))
                })
                .collect();
            // Strongest overlap first, breaking ties deterministically by target index.
            candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            candidates.into_iter().map(|(_, idx)| idx).collect()
        })
        .collect();
    let matched = match_items(&edges, targets.len());
    items
        .into_iter()
        .enumerate()
        .filter(|(idx, _)| matched[*idx].is_none())
        .map(|(_, item)| Problem {
            file: "spec.md",
            line: None,
            message: format!(
                "Named issue Done-when item is missing from the plan: `{item}`."
            ),
            next: "Give each named-issue Done-when item its own ## Done when outcome with a Check N: `<command>` or Check N: pull-request: <record> under ### Checks, or an ## Out of scope line with a reason (`- <item>: <reason>`). Do not fold items together or place them only in ## Behavior choices or ### Changes. Commit spec.md and call done again.".into(),
        })
        .collect()
}

/// Checks `spec.md` against the Done-when items of `issue.md` in `state_dir`.
/// Skips eval runs, retroactive runs, runs without an issue body, and specs that fail to parse.
pub(crate) fn check_plan(top: &Path, folder: &str, state_dir: &Path, eval: bool) -> Vec<Problem> {
    if eval {
        return Vec::new();
    }
    let change_dir = top.join(".adlc").join("changes").join(folder);
    let ticket_retroactive = std::fs::read(change_dir.join("ticket.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|ticket| ticket.get("retroactive").is_some());
    if ticket_retroactive {
        return Vec::new();
    }
    let Ok(markdown) = std::fs::read_to_string(state_dir.join("issue.md")) else {
        return Vec::new();
    };
    let Some(body) = crate::named_issue::body(&markdown) else {
        return Vec::new();
    };
    let Ok(spec_text) = std::fs::read_to_string(change_dir.join("spec.md")) else {
        return Vec::new();
    };
    let Ok(spec) = spec::parse(&spec_text) else {
        return Vec::new();
    };
    check_spec(&body, &spec)
}
