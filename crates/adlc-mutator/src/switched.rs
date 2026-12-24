//! One source file with many mutants, each behind a switch (contract, "Mutation: switched
//! build"). The rule data gives the text of a switch. This code only puts the texts together.
use crate::{
    Mutant, Mutator, MutatorError, SwitchAbsence,
    rules::{Part, Template},
};
use std::collections::BTreeMap;

/// The values that a switch template names besides the code.
pub struct SwitchVars<'a> {
    /// The name of the switch, random for each build.
    pub name: &'a str,
    /// The folder that holds the file with the active mutant and the reach records.
    pub dir: &'a str,
}

/// Where one switch is in the switched file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// The mutant's id.
    pub id: String,
    /// The mutant's number in the build.
    pub number: usize,
    /// The first and last 1-based line of the switch in the switched file.
    pub lines: (usize, usize),
    /// The 1-based byte column where the switch starts on its first line, and the column
    /// just after its end on its last line.
    pub columns: (usize, usize),
}

/// A switched file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Switched {
    pub bytes: Vec<u8>,
    /// The mutants behind a switch, in source order.
    pub sites: Vec<Site>,
    /// The ids of the mutants that have no switch here.
    pub left_out: Vec<String>,
    /// Why each mutant in `left_out` has no switch here.
    pub left_out_reasons: BTreeMap<String, SwitchAbsence>,
}

struct Item<'a> {
    number: usize,
    mutant: &'a Mutant,
    wrap: (usize, usize),
    template: &'a Template,
}

/// A rendered text and, for each switch in it, the item and its byte range in the text.
type Rendered = (String, Vec<(usize, usize, usize)>);

fn render(
    source: &str,
    range: (usize, usize),
    items: &[(usize, &Item)],
    vars: &SwitchVars,
) -> Rendered {
    let mut out = String::new();
    let mut spans = Vec::new();
    let mut at = range.0;
    let mut index = 0;
    while index < items.len() {
        let (item_index, item) = items[index];
        let (start, end) = item.wrap;
        // The items that follow and start inside this node are inside it.
        let mut next = index + 1;
        while next < items.len() && items[next].1.wrap.0 < end {
            next += 1;
        }
        out.push_str(&source[at..start]);
        let site = out.len();
        let (original, inner) = render(source, item.wrap, &items[index + 1..next], vars);
        for part in &item.template.0 {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Number => out.push_str(&item.number.to_string()),
                Part::Name => out.push_str(vars.name),
                Part::Dir => out.push_str(vars.dir),
                Part::Mutated => {
                    out.push_str(&source[start..item.mutant.start]);
                    out.push_str(&item.mutant.replacement);
                    out.push_str(&source[item.mutant.end..end]);
                }
                Part::Original => {
                    let shift = out.len();
                    spans.extend(
                        inner
                            .iter()
                            .map(|(i, from, to)| (*i, from + shift, to + shift)),
                    );
                    out.push_str(&original);
                }
            }
        }
        spans.push((item_index, site, out.len()));
        at = end;
        index = next;
    }
    out.push_str(&source[at..range.1]);
    (out, spans)
}

impl Mutator {
    /// Puts each mutant of `file` behind a switch. `mutants` gives each mutant with its number
    /// in the build. A mutant stays out when its rule has no switch template, when it has no
    /// `wrap` node, when the source differs from it, or when the file would not parse with it.
    pub fn switched(
        &mut self,
        file: &str,
        source: &[u8],
        mutants: &[(usize, &Mutant)],
        vars: &SwitchVars,
    ) -> Result<Switched, MutatorError> {
        let unchanged = |mutants: &[(usize, &Mutant)]| {
            let mut left_out = Vec::new();
            let mut left_out_reasons = BTreeMap::new();
            for (_, mutant) in mutants {
                left_out.push(mutant.id.clone());
                left_out_reasons.insert(
                    mutant.id.clone(),
                    mutant.switch_absence.unwrap_or(SwitchAbsence::DoesNotParse),
                );
            }
            Switched {
                bytes: source.to_vec(),
                sites: Vec::new(),
                left_out,
                left_out_reasons,
            }
        };
        let (Some(grammar), Ok(text)) = (
            self.grammars
                .iter()
                .position(|g| adlc_paths::glob::any_match(&g.files, file)),
            std::str::from_utf8(source),
        ) else {
            return Ok(unchanged(mutants));
        };
        let mut left_out = Vec::new();
        let mut left_out_reasons = BTreeMap::new();
        let mut items = Vec::new();
        for (number, mutant) in mutants {
            let template = self
                .rules
                .iter()
                .find(|rule| rule.name == mutant.rule)
                .and_then(|rule| rule.switch.as_ref());
            let fits = |(start, end): (usize, usize)| {
                start <= mutant.start
                    && mutant.start <= mutant.end
                    && mutant.end <= end
                    && end <= text.len()
                    && text.is_char_boundary(start)
                    && text.is_char_boundary(end)
                    && text.get(mutant.start..mutant.end) == Some(mutant.original.as_str())
            };
            match (template, mutant.wrap.filter(|wrap| fits(*wrap))) {
                (Some(template), Some(wrap)) if mutant.file == file => items.push(Item {
                    number: *number,
                    mutant,
                    wrap,
                    template,
                }),
                _ => {
                    let reason = if template.is_none() {
                        SwitchAbsence::NoTemplate
                    } else {
                        mutant.switch_absence.unwrap_or(SwitchAbsence::DoesNotParse)
                    };
                    left_out.push(mutant.id.clone());
                    left_out_reasons.insert(mutant.id.clone(), reason);
                }
            }
        }
        // Outer nodes first. Mutants of one node keep their order.
        items.sort_by(|a, b| {
            (a.wrap.0, std::cmp::Reverse(a.wrap.1), a.number).cmp(&(
                b.wrap.0,
                std::cmp::Reverse(b.wrap.1),
                b.number,
            ))
        });
        // Nodes of one tree nest or lie apart. Anything else has no switch.
        let mut open: Vec<usize> = Vec::new();
        let mut kept = Vec::new();
        for item in items {
            while open.last().is_some_and(|end| *end <= item.wrap.0) {
                open.pop();
            }
            if open.last().is_some_and(|end| item.wrap.1 > *end) {
                left_out.push(item.mutant.id.clone());
                left_out_reasons.insert(item.mutant.id.clone(), SwitchAbsence::DoesNotParse);
                continue;
            }
            open.push(item.wrap.1);
            kept.push(item);
        }
        let grammar = &mut self.grammars[grammar];
        let mut parses = |text: &str| -> Result<bool, MutatorError> {
            Ok(!grammar.parse(text.as_bytes())?.root_node().has_error())
        };
        let whole = (0, text.len());
        let indexed = |items: &[Item]| -> Rendered {
            let list = items.iter().enumerate().collect::<Vec<_>>();
            render(text, whole, &list, vars)
        };
        let (mut out, mut spans) = indexed(&kept);
        if !kept.is_empty() && !parses(&out)? {
            // Find the switches that do not parse alone, and go on without them.
            let mut good = Vec::new();
            for item in kept {
                if parses(&indexed(std::slice::from_ref(&item)).0)? {
                    good.push(item);
                } else {
                    left_out.push(item.mutant.id.clone());
                    left_out_reasons.insert(item.mutant.id.clone(), SwitchAbsence::DoesNotParse);
                }
            }
            kept = good;
            (out, spans) = indexed(&kept);
            if !kept.is_empty() && !parses(&out)? {
                return Ok(unchanged(mutants));
            }
        }
        let line_of = |offset: usize| {
            1 + out.as_bytes()[..offset]
                .iter()
                .filter(|b| **b == b'\n')
                .count()
        };
        let column_of = |offset: usize| {
            1 + offset
                - out.as_bytes()[..offset]
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map_or(0, |at| at + 1)
        };
        spans.sort_unstable();
        let sites = spans
            .into_iter()
            .map(|(index, from, to)| Site {
                id: kept[index].mutant.id.clone(),
                number: kept[index].number,
                lines: (line_of(from), line_of(to)),
                columns: (column_of(from), column_of(to)),
            })
            .collect();
        left_out.sort();
        Ok(Switched {
            bytes: out.into_bytes(),
            sites,
            left_out,
            left_out_reasons,
        })
    }
}
