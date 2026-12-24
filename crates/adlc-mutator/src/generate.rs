use crate::{Generated, Input, Mutant, Mutator, MutatorError, SwitchAbsence};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, Query, QueryCursor, StreamingIterator, Tree};

/// Add the 1-based lines of every token in `node` that is outside a grammar extra.
fn token_lines(root: Node, out: &mut BTreeSet<usize>) {
    let mut cursor = root.walk();
    'walk: loop {
        let node = cursor.node();
        let skip = node.is_extra();
        if !skip && node.child_count() == 0 && node.start_byte() < node.end_byte() {
            out.extend(node.start_position().row + 1..=node.end_position().row + 1);
        }
        if !skip && cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.node() == root {
                break 'walk;
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
}

/// The 1-based selected lines that hold executable code (see [`crate::Generated::code_lines`]).
fn code_lines(
    tree: &Tree,
    source: &[u8],
    code: Option<&Query>,
    lines: Option<&BTreeSet<usize>>,
) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    match code {
        None => token_lines(tree.root_node(), &mut out),
        Some(query) => {
            let capture = query
                .capture_index_for_name("code")
                .expect("validated capture");
            let mut cursor = QueryCursor::new();
            let mut matches = cursor.matches(query, tree.root_node(), source);
            while let Some(found) = matches.next() {
                for capture in found.captures().iter().filter(|c| c.index == capture) {
                    token_lines(capture.node, &mut out);
                }
            }
        }
    }
    if let Some(lines) = lines {
        out.retain(|line| lines.contains(line));
    }
    out
}

/// The byte ranges of executable code, the `@code` captures, and of the nodes that hold no
/// switch, the `@noswitch` captures. `None` without a `code` query, so every node counts.
type CodeRanges = (Vec<(usize, usize)>, Vec<(usize, usize)>);

fn code_ranges(tree: &Tree, source: &[u8], code: Option<&Query>) -> Option<CodeRanges> {
    let query = code?;
    let capture = query
        .capture_index_for_name("code")
        .expect("validated capture");
    let no_switch = query.capture_index_for_name("noswitch");
    let (mut ranges, mut fixed) = (Vec::new(), Vec::new());
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source);
    while let Some(found) = matches.next() {
        for found in found.captures() {
            let range = (found.node.start_byte(), found.node.end_byte());
            if found.index == capture {
                ranges.push(range);
            } else if Some(found.index) == no_switch {
                fixed.push(range);
            }
        }
    }
    Some((ranges, fixed))
}
impl Mutator {
    pub fn generate(&mut self, mut inputs: Vec<Input>) -> Result<Generated, MutatorError> {
        inputs.sort_by(|a, b| a.file.cmp(&b.file));
        let mut out = Generated::default();
        for input in inputs {
            let Some(index) = self
                .grammars
                .iter()
                .position(|g| adlc_paths::glob::any_match(&g.files, &input.file))
            else {
                out.unmatched.push(input.file);
                continue;
            };
            let source = match std::str::from_utf8(&input.bytes) {
                Ok(text) => text,
                Err(_) => {
                    out.skipped.push(
                        serde_json::json!({"file":input.file,"reason":"Source is not UTF-8."}),
                    );
                    continue;
                }
            };
            let grammar = &mut self.grammars[index];
            let tree = grammar.parse(&input.bytes)?;
            if tree.root_node().has_error() {
                out.skipped.push(
                    serde_json::json!({"file":input.file,"reason":"Source has parse errors."}),
                );
                continue;
            }
            out.code_lines.insert(
                input.file.clone(),
                code_lines(
                    &tree,
                    &input.bytes,
                    self.code[index].as_deref(),
                    input.lines.as_ref(),
                ),
            );
            let code = code_ranges(&tree, &input.bytes, self.code[index].as_deref());
            let mut edits = Vec::new();
            let mut seen = BTreeSet::new();
            for (rule_index, rule) in self.rules.iter().enumerate() {
                let Some(query) = &rule.queries[index] else {
                    continue;
                };
                let target = query
                    .capture_index_for_name("target")
                    .expect("validated capture");
                let wrap_capture = rule
                    .switch
                    .as_ref()
                    .and_then(|_| query.capture_index_for_name("wrap"));
                let mut cursor = QueryCursor::new();
                let mut matches = cursor.matches(query, tree.root_node(), input.bytes.as_slice());
                while let Some(found) = matches.next() {
                    // A switch replaces the `@wrap` node of the same match. It must hold the
                    // target and lie inside executable code, and outside each node where a
                    // switch would change what the code means to the compiler.
                    let raw_wrap = found
                        .captures()
                        .iter()
                        .find(|c| Some(c.index) == wrap_capture)
                        .map(|c| (c.node.start_byte(), c.node.end_byte()));
                    for capture in found.captures().iter().filter(|c| c.index == target) {
                        let node = capture.node;
                        let (wrap, absent) = match (rule.switch.as_ref(), raw_wrap) {
                            (None, _) => (None, Some(SwitchAbsence::NoTemplate)),
                            (Some(_), None) => (None, Some(SwitchAbsence::OutsideCode)),
                            (Some(_), Some((start, end)))
                                if !(start <= node.start_byte() && node.end_byte() <= end) =>
                            {
                                (None, Some(SwitchAbsence::OutsideCode))
                            }
                            (Some(_), Some((start, end))) => match code.as_ref() {
                                Some((_, fixed))
                                    if fixed
                                        .iter()
                                        .any(|&(from, to)| from <= start && end <= to) =>
                                {
                                    (None, Some(SwitchAbsence::NoSwitch))
                                }
                                Some((ranges, _))
                                    if !ranges
                                        .iter()
                                        .any(|&(from, to)| from <= start && end <= to) =>
                                {
                                    (None, Some(SwitchAbsence::OutsideCode))
                                }
                                _ => (Some((start, end)), None),
                            },
                        };
                        let text = &source[node.byte_range()];
                        let candidates = if let Some(substitute) = &rule.substitute {
                            substitute.edits(text)
                        } else {
                            vec![(
                                0,
                                text.len(),
                                rule.replacement
                                    .as_ref()
                                    .expect("validated replacement")
                                    .replace("$target", text),
                            )]
                        };
                        for (start, end, replacement) in candidates {
                            let start = node.start_byte() + start;
                            let end = node.start_byte() + end;
                            if replacement == source[start..end]
                                || !seen.insert((start, end, replacement.clone()))
                            {
                                continue;
                            }
                            let line = source[..start].bytes().filter(|b| *b == b'\n').count() + 1;
                            if input
                                .lines
                                .as_ref()
                                .is_some_and(|lines| !lines.contains(&line))
                            {
                                continue;
                            }
                            edits.push((start, end, rule_index, replacement, line, wrap, absent));
                        }
                    }
                }
            }
            edits.sort_by(|a, b| (&a.0, &a.1, &a.2, &a.3).cmp(&(&b.0, &b.1, &b.2, &b.3)));
            let mut ids = BTreeMap::<String, usize>::new();
            for (start, end, rule_index, replacement, line, wrap, absent) in edits {
                let line_start = source[..start].rfind('\n').map_or(0, |at| at + 1);
                let column = source[line_start..start].chars().count() + 1;
                let line_end = source[start..]
                    .find('\n')
                    .map_or(source.len(), |at| start + at);
                let text = &source[line_start..line_end];
                let line_sha256 = adlc_base::lower_hex(&Sha256::digest(
                    text.strip_suffix('\r').unwrap_or(text).as_bytes(),
                ));
                let rule = self.rules[rule_index].name.clone();
                let base = format!("{}:{line}:{column}:{rule}", input.file);
                let count = ids.entry(base.clone()).or_default();
                *count += 1;
                let id = if *count == 1 {
                    base
                } else {
                    format!("{base}#{count}")
                };
                let mut mutant = Mutant {
                    id,
                    file: input.file.clone(),
                    line,
                    column,
                    rule,
                    line_sha256,
                    original: source[start..end].into(),
                    replacement,
                    outcome: "pending".into(),
                    ms: 0,
                    build_ms: None,
                    test_ms: None,
                    timeout_ms: 0,
                    tests: None,
                    command: None,
                    carried: false,
                    killing_file: None,
                    killing_file_identity: None,
                    recheck: None,
                    killing_test: None,
                    recheck_test: None,
                    subset: None,
                    path: None,
                    classic_reason: None,
                    switch_absence: absent,
                    reach: None,
                    wrap,
                    matched: false,
                    syntax_check: None,
                    stopped_at: None,
                    shadow_kept: false,
                    start,
                    end,
                };
                if grammar
                    .parse(&mutant.apply(&input.bytes))?
                    .root_node()
                    .has_error()
                {
                    mutant.outcome = "invalid".into();
                }
                out.mutants.push(mutant);
            }
        }
        Ok(out)
    }
}

/// The bracket depth at each byte of `text`, before that byte.
fn depths(text: &str) -> Vec<i32> {
    let mut depth = 0;
    text.bytes()
        .map(|byte| {
            let before = depth;
            match byte {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                _ => {}
            }
            before
        })
        .collect()
}

/// True when `twin` is a twin of `mutant` under `twins` (see [`Mutator::select`]).
fn is_twin(twins: &crate::rules::Twins, mutant: &Mutant, twin: &Mutant) -> bool {
    if twin.file != mutant.file || twin.line != mutant.line || twin.rule == twins.rule {
        return false;
    }
    if twins.same.contains(&twin.rule)
        && twin.column == mutant.column
        && twin.original == mutant.original
    {
        return true;
    }
    if !twins.inside.contains(&twin.rule)
        || twin.start < mutant.start
        || twin.end > mutant.end
        || twin.start == mutant.end
    {
        return false;
    }
    let text = &mutant.original;
    let depth = depths(text);
    let split = (0..text.len()).any(|at| {
        depth[at] == 0
            && text.is_char_boundary(at)
            && twins
                .split
                .iter()
                .any(|token| text[at..].starts_with(token.as_str()))
    });
    !split && depth[twin.start - mutant.start] == 0
}

impl Mutator {
    /// Picks the mutants to run from `generated`, by the `select` of the rules file. Without a
    /// `select`, every mutant stays. With one, these steps run in order:
    ///
    /// 1. Invalid mutants and mutants of a `drop` rule leave.
    /// 2. With `twins`, a mutant of `twins.rule` leaves when a mutant that stays is its twin.
    /// 3. With `perLine`, only the first-ranked mutant of each file and line stays.
    /// 4. With `cap`, only the first `cap` ranked mutants stay.
    ///
    /// The rank is the rule's tier, then the lower column, then the lower SHA-256 of the id.
    /// The mutants keep their generated order.
    ///
    /// With `shadow`, every mutant stays, and the steps only set `shadow_kept` on the mutants
    /// that they would keep.
    pub fn select(&self, mut generated: Generated) -> Generated {
        let Some(select) = &self.select else {
            return generated;
        };
        if select.shadow {
            let all = std::mem::take(&mut generated.mutants);
            let kept = pick(select, all.clone())
                .into_iter()
                .map(|m| m.id)
                .collect::<BTreeSet<_>>();
            generated.mutants = all
                .into_iter()
                .map(|mut m| {
                    m.shadow_kept = kept.contains(&m.id);
                    m
                })
                .collect();
            return generated;
        }
        generated.mutants = pick(select, std::mem::take(&mut generated.mutants));
        generated
    }
}

/// The mutants that the steps of `select` keep, in their generated order (see [`Mutator::select`]).
fn pick(select: &crate::rules::Selection, mutants: Vec<Mutant>) -> Vec<Mutant> {
    {
        let rank = |m: &Mutant| {
            (
                select.tiers.get(&m.rule).copied().unwrap_or(u32::MAX),
                m.column,
                adlc_base::lower_hex(&Sha256::digest(m.id.as_bytes())),
            )
        };
        let mut kept: Vec<(usize, Mutant)> = mutants
            .into_iter()
            .filter(|m| m.outcome != "invalid" && !select.drop.contains(&m.rule))
            .enumerate()
            .collect();
        if let Some(twins) = &select.twins {
            let pruned = kept
                .iter()
                .filter(|(_, m)| {
                    m.rule == twins.rule && kept.iter().any(|(_, twin)| is_twin(twins, m, twin))
                })
                .map(|(at, _)| *at)
                .collect::<BTreeSet<_>>();
            kept.retain(|(at, _)| !pruned.contains(at));
        }
        if select.per_line {
            let mut best = BTreeMap::<(String, usize), (usize, _)>::new();
            for (at, m) in &kept {
                let key = (m.file.clone(), m.line);
                let candidate = rank(m);
                if best.get(&key).is_none_or(|(_, held)| candidate < *held) {
                    best.insert(key, (*at, candidate));
                }
            }
            let winners = best.values().map(|(at, _)| *at).collect::<BTreeSet<_>>();
            kept.retain(|(at, _)| winners.contains(at));
        }
        if let Some(cap) = select.cap {
            kept.sort_by_cached_key(|(_, m)| rank(m));
            kept.truncate(cap);
            kept.sort_by_key(|(at, _)| *at);
        }
        kept.into_iter().map(|(_, m)| m).collect()
    }
}
