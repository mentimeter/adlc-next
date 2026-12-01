use crate::{
    Input, LintError,
    grammar::Loaded,
    report::Hit,
    rules::{RelationKind, Rule, compile_query},
};
use std::{
    collections::BTreeMap,
    ops::ControlFlow,
    time::{Duration, Instant},
};
use tree_sitter::{Node, Query, QueryCursor, QueryCursorOptions, StreamingIterator, Tree};

pub(crate) struct Compiled {
    main: Query,
    requires: Vec<Query>,
    unless: Vec<Query>,
}

impl Compiled {
    pub fn new(rule: &Rule, grammar: &Loaded) -> Result<Self, LintError> {
        let main = compile_query(
            rule,
            rule.query.as_ref().expect("query matcher"),
            grammar,
            "finding",
        )?;
        let relations = |relations: &[crate::rules::Relation]| -> Result<Vec<Query>, LintError> {
            relations
                .iter()
                .map(|relation| {
                    let query = compile_query(rule, &relation.query, grammar, "context")?;
                    for (left, right) in &relation.same {
                        if main.capture_index_for_name(left).is_none()
                            || query.capture_index_for_name(right).is_none()
                        {
                            return Err(rule.error("same must name main and context captures."));
                        }
                    }
                    Ok(query)
                })
                .collect()
        };
        let requires = relations(&rule.requires)?;
        let unless = relations(&rule.unless)?;
        Ok(Self {
            main,
            requires,
            unless,
        })
    }

    pub fn run(
        &self,
        rule: &Rule,
        tree: &Tree,
        input: &Input,
        budget: &mut Duration,
    ) -> Result<Vec<Hit>, ()> {
        let start = Instant::now();
        let result = self.check(rule, tree, input, start, *budget);
        *budget = budget.saturating_sub(start.elapsed());
        result
    }

    fn check(
        &self,
        rule: &Rule,
        tree: &Tree,
        input: &Input,
        start: Instant,
        budget: Duration,
    ) -> Result<Vec<Hit>, ()> {
        // Context queries run once, not once per finding.
        let required = self
            .requires
            .iter()
            .map(|q| matches(q, tree, &input.bytes, start, budget))
            .collect::<Result<Vec<_>, _>>()?;
        let excluded = self
            .unless
            .iter()
            .map(|q| matches(q, tree, &input.bytes, start, budget))
            .collect::<Result<Vec<_>, _>>()?;
        let main = matches(&self.main, tree, &input.bytes, start, budget)?;
        let mut out = Vec::new();
        for matched in main {
            for finding in matched.get("finding").into_iter().flatten() {
                if start.elapsed() >= budget {
                    return Err(());
                }
                let holds = |relation: &crate::rules::Relation, contexts: &Vec<Captures<'_>>| {
                    contexts.iter().any(|context| {
                        context.get("context").into_iter().flatten().any(|node| {
                            relates(relation.relation, *finding, *node, &rule.scope)
                                && relation.same.iter().all(|(left, right)| {
                                    same(&matched, left, context, right, &input.bytes)
                                })
                        })
                    })
                };
                if rule
                    .requires
                    .iter()
                    .zip(&required)
                    .all(|(r, c)| holds(r, c))
                    && !rule.unless.iter().zip(&excluded).any(|(r, c)| holds(r, c))
                {
                    out.push(rule.hit(input, finding.start_byte(), finding.end_byte()));
                }
            }
        }
        if start.elapsed() >= budget {
            return Err(());
        }
        Ok(out)
    }
}

type Captures<'a> = BTreeMap<String, Vec<Node<'a>>>;

fn matches<'a>(
    query: &Query,
    tree: &'a Tree,
    bytes: &[u8],
    start: Instant,
    budget: Duration,
) -> Result<Vec<Captures<'a>>, ()> {
    if start.elapsed() >= budget {
        return Err(());
    }
    let mut cursor = QueryCursor::new();
    let mut cancelled = false;
    let mut progress = |_: &tree_sitter::QueryCursorState| {
        cancelled = start.elapsed() >= budget;
        if cancelled {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let mut found = cursor.matches_with_options(
        query,
        tree.root_node(),
        bytes,
        QueryCursorOptions::new().progress_callback(&mut progress),
    );
    let mut out = Vec::new();
    while let Some(matched) = found.next() {
        if start.elapsed() >= budget {
            return Err(());
        }
        let mut captures: Captures<'_> = BTreeMap::new();
        for capture in matched.captures() {
            captures
                .entry(query.capture_names()[capture.index as usize].to_string())
                .or_default()
                .push(capture.node);
        }
        out.push(captures);
    }
    drop(found);
    if cancelled || cursor.did_exceed_match_limit() || start.elapsed() >= budget {
        Err(())
    } else {
        Ok(out)
    }
}

fn same(
    main: &Captures<'_>,
    left: &str,
    context: &Captures<'_>,
    right: &str,
    bytes: &[u8],
) -> bool {
    let (Some(left), Some(right)) = (main.get(left), context.get(right)) else {
        return false;
    };
    left.iter()
        .map(|n| &bytes[n.byte_range()])
        .eq(right.iter().map(|n| &bytes[n.byte_range()]))
}

fn scope<'a>(mut node: Node<'a>, kinds: &[String]) -> Option<Node<'a>> {
    while let Some(parent) = node.parent() {
        if kinds.iter().any(|kind| kind == parent.kind()) {
            return Some(parent);
        }
        node = parent;
    }
    None
}

fn relates(relation: RelationKind, finding: Node<'_>, context: Node<'_>, kinds: &[String]) -> bool {
    match relation {
        RelationKind::InFile => true,
        RelationKind::Inside => {
            context.start_byte() <= finding.start_byte() && finding.end_byte() <= context.end_byte()
        }
        RelationKind::Contains => {
            finding.start_byte() <= context.start_byte() && context.end_byte() <= finding.end_byte()
        }
        RelationKind::Before => {
            context.end_byte() <= finding.start_byte()
                && scope(finding, kinds).is_some_and(|s| Some(s) == scope(context, kinds))
        }
    }
}

pub(crate) fn nesting(
    rule: &Rule,
    tree: &Tree,
    input: &Input,
    budget: &mut Duration,
) -> Result<Vec<Hit>, ()> {
    let start = Instant::now();
    let config = rule.nesting.as_ref().expect("nesting matcher");
    let mut out = Vec::new();
    let mut stack = vec![(tree.root_node(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if start.elapsed() >= *budget {
            *budget = Duration::ZERO;
            return Err(());
        }
        let counts = config.kinds.iter().any(|kind| kind == node.kind())
            && !node
                .parent()
                .is_some_and(|parent| config.not_under.iter().any(|kind| kind == parent.kind()));
        let depth = depth + usize::from(counts);
        if counts && depth == config.limit {
            out.push(rule.hit(input, node.start_byte(), node.end_byte()));
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            stack.push((child, depth));
        }
    }
    *budget = budget.saturating_sub(start.elapsed());
    Ok(out)
}
