use crate::{Generated, Input, Mutant, Mutator, MutatorError};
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

/// The byte ranges of executable code: the `@code` captures. `None` without a `code` query,
/// so every node counts.
fn code_ranges(tree: &Tree, source: &[u8], code: Option<&Query>) -> Option<Vec<(usize, usize)>> {
    let query = code?;
    let capture = query
        .capture_index_for_name("code")
        .expect("validated capture");
    let mut ranges = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source);
    while let Some(found) = matches.next() {
        for capture in found.captures().iter().filter(|c| c.index == capture) {
            ranges.push((capture.node.start_byte(), capture.node.end_byte()));
        }
    }
    Some(ranges)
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
                    self.code[index].as_ref(),
                    input.lines.as_ref(),
                ),
            );
            let code = code_ranges(&tree, &input.bytes, self.code[index].as_ref());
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
                    // target and lie inside executable code.
                    let wrap = found
                        .captures()
                        .iter()
                        .find(|c| Some(c.index) == wrap_capture)
                        .map(|c| (c.node.start_byte(), c.node.end_byte()));
                    for capture in found.captures().iter().filter(|c| c.index == target) {
                        let node = capture.node;
                        let wrap = wrap.filter(|(start, end)| {
                            *start <= node.start_byte()
                                && node.end_byte() <= *end
                                && code.as_ref().is_none_or(|ranges| {
                                    ranges.iter().any(|(from, to)| from <= start && end <= to)
                                })
                        });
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
                            edits.push((start, end, rule_index, replacement, line, wrap));
                        }
                    }
                }
            }
            edits.sort_by(|a, b| (&a.0, &a.1, &a.2, &a.3).cmp(&(&b.0, &b.1, &b.2, &b.3)));
            let mut ids = BTreeMap::<String, usize>::new();
            for (start, end, rule_index, replacement, line, wrap) in edits {
                let line_start = source[..start].rfind('\n').map_or(0, |at| at + 1);
                let column = source[line_start..start].chars().count() + 1;
                let line_end = source[start..]
                    .find('\n')
                    .map_or(source.len(), |at| start + at);
                let text = &source[line_start..line_end];
                let line_sha256 = adlc_evidence::lower_hex(&Sha256::digest(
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
                    timeout_ms: 0,
                    tests: None,
                    command: None,
                    carried: false,
                    killing_file: None,
                    recheck: None,
                    subset: None,
                    path: None,
                    reach: None,
                    wrap,
                    matched: false,
                    syntax_check: None,
                    stopped_at: None,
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
