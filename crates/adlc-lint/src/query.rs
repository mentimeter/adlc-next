use crate::{
    Input, LintError,
    grammar::Loaded,
    report::Hit,
    rules::{RelationKind, Rule, compile_query},
};
use std::{
    collections::BTreeMap,
    ops::ControlFlow,
    sync::Arc,
    time::{Duration, Instant},
};
use tree_sitter::{Node, Query, QueryCursor, QueryCursorOptions, StreamingIterator, Tree};

pub(crate) struct Compiled {
    main: Arc<Query>,
    requires: Vec<Context>,
    unless: Vec<Context>,
}

/// A relation's context query and the queries of its nested exceptions.
struct Context {
    query: Arc<Query>,
    unless: Vec<Arc<Query>>,
}

/// The matches of one relation's context query and of its nested exceptions.
struct Found<'a> {
    matches: Vec<Captures<'a>>,
    unless: Vec<Vec<Captures<'a>>>,
}

impl Compiled {
    pub fn new(rule: &Rule, grammar: &Loaded) -> Result<Self, LintError> {
        let main = compile_query(
            rule,
            rule.query.as_ref().expect("query matcher"),
            grammar,
            "finding",
        )?;
        let context = |relation: &crate::rules::Relation, outer: &Query| {
            let query = compile_query(rule, &relation.query, grammar, "context")?;
            for (left, right) in &relation.same {
                if outer.capture_index_for_name(left).is_none()
                    || query.capture_index_for_name(right).is_none()
                {
                    return Err(rule.error("same must name main and context captures."));
                }
            }
            Ok(query)
        };
        let relations = |relations: &[crate::rules::Relation]| -> Result<Vec<Context>, LintError> {
            relations
                .iter()
                .map(|relation| {
                    let query = context(relation, &main)?;
                    let unless = relation
                        .unless
                        .iter()
                        .map(|nested| context(nested, &query))
                        .collect::<Result<_, _>>()?;
                    Ok(Context { query, unless })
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
        let start = adlc_base::clock::now();
        let result = self.check(rule, tree, input, start, *budget);
        *budget = budget.saturating_sub(adlc_base::clock::since(start));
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
        let found = |contexts: &[Context]| {
            contexts
                .iter()
                .map(|c| {
                    Ok(Found {
                        matches: matches(&c.query, tree, &input.bytes, start, budget)?,
                        unless: c
                            .unless
                            .iter()
                            .map(|q| matches(q, tree, &input.bytes, start, budget))
                            .collect::<Result<_, _>>()?,
                    })
                })
                .collect::<Result<Vec<_>, ()>>()
        };
        let required = found(&self.requires)?;
        let excluded = found(&self.unless)?;
        let main = matches(&self.main, tree, &input.bytes, start, budget)?;
        let mut out = Vec::new();
        for matched in main {
            for finding in matched.get("finding").into_iter().flatten() {
                if adlc_base::clock::since(start) >= budget {
                    return Err(());
                }
                let holds = |relation: &crate::rules::Relation, contexts: &Found<'_>| {
                    contexts.matches.iter().any(|context| {
                        context.get("context").into_iter().flatten().any(|node| {
                            related(relation, *finding, &matched, *node, context, rule, input)
                                && !relation.unless.iter().zip(&contexts.unless).any(
                                    |(nested, found)| {
                                        found.iter().any(|inner| {
                                            inner.get("context").into_iter().flatten().any(
                                                |other| {
                                                    related(
                                                        nested, *node, context, *other, inner,
                                                        rule, input,
                                                    )
                                                },
                                            )
                                        })
                                    },
                                )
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
        if adlc_base::clock::since(start) >= budget {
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
    if adlc_base::clock::since(start) >= budget {
        return Err(());
    }
    let mut cursor = QueryCursor::new();
    let mut cancelled = false;
    let mut progress = |_: &tree_sitter::QueryCursorState| {
        cancelled = adlc_base::clock::since(start) >= budget;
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
        if adlc_base::clock::since(start) >= budget {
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
    if cancelled || cursor.did_exceed_match_limit() || adlc_base::clock::since(start) >= budget {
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

/// Whether `node` from the `context` captures relates to `subject` from the `outer` captures.
fn related(
    relation: &crate::rules::Relation,
    subject: Node<'_>,
    outer: &Captures<'_>,
    node: Node<'_>,
    context: &Captures<'_>,
    rule: &Rule,
    input: &Input,
) -> bool {
    relates(relation.relation, subject, node, &rule.scope)
        && relation
            .same
            .iter()
            .all(|(left, right)| same(outer, left, context, right, &input.bytes))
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
    let start = adlc_base::clock::now();
    let config = rule.nesting.as_ref().expect("nesting matcher");
    let mut out = Vec::new();
    let mut stack = vec![(tree.root_node(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if adlc_base::clock::since(start) >= *budget {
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
    *budget = budget.saturating_sub(adlc_base::clock::since(start));
    Ok(out)
}
