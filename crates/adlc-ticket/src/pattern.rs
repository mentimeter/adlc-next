//! The deliberately small pattern grammar accepted by the published schema.
use std::collections::BTreeSet;

#[derive(Debug)]
struct Atom {
    ranges: Vec<(char, char)>,
    min: usize,
    max: Option<usize>,
}

#[derive(Debug)]
pub(crate) struct Pattern {
    atoms: Vec<Atom>,
    start: bool,
    end: bool,
}

impl Pattern {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let mut chars = text.chars().peekable();
        let start = chars.next_if_eq(&'^').is_some();
        let mut atoms = Vec::new();
        let mut end = false;
        while let Some(c) = chars.next() {
            if c == '$' && chars.peek().is_none() {
                end = true;
                break;
            }
            let mut ranges = Vec::new();
            match c {
                '[' => {
                    while chars.peek().is_some_and(|c| *c != ']') {
                        let low = chars.next().unwrap();
                        if matches!(low, '^' | '\\' | '[') {
                            return Err(
                                "Unsupported pattern class. Use literals and ranges.".into()
                            );
                        }
                        let high = if chars.next_if_eq(&'-').is_some() {
                            chars
                                .next()
                                .filter(|c| *c != ']')
                                .ok_or("Incomplete pattern range.")?
                        } else {
                            low
                        };
                        if low > high {
                            return Err("Reversed pattern range.".into());
                        }
                        ranges.push((low, high));
                    }
                    if ranges.is_empty() || chars.next() != Some(']') {
                        return Err("Unclosed or empty pattern class.".into());
                    }
                }
                '\\' => {
                    let literal = chars.next().ok_or("Incomplete pattern escape.")?;
                    if literal.is_alphanumeric() {
                        return Err("Unsupported pattern escape. Use a literal class.".into());
                    }
                    ranges.push((literal, literal));
                }
                '^' | '$' | '(' | ')' | '|' | '.' | '{' | '}' | '?' | '*' | '+' | ']' => {
                    return Err(format!(
                        "Unsupported pattern token `{c}`. Use the supported pattern subset."
                    ));
                }
                _ => ranges.push((c, c)),
            }
            let (min, max) = match chars.peek() {
                Some('?') => {
                    chars.next();
                    (0, Some(1))
                }
                Some('*') => {
                    chars.next();
                    (0, None)
                }
                Some('+') => {
                    chars.next();
                    (1, None)
                }
                Some('{') => {
                    chars.next();
                    let mut number = String::new();
                    while chars.peek().is_some_and(char::is_ascii_digit) {
                        number.push(chars.next().unwrap());
                    }
                    let min = number
                        .parse::<usize>()
                        .map_err(|_| "Invalid pattern repetition.")?;
                    let max = if chars.next_if_eq(&',').is_some() {
                        number.clear();
                        while chars.peek().is_some_and(char::is_ascii_digit) {
                            number.push(chars.next().unwrap());
                        }
                        number
                            .parse::<usize>()
                            .map_err(|_| "Invalid pattern repetition.")?
                    } else {
                        min
                    };
                    if chars.next() != Some('}') || max < min {
                        return Err("Invalid pattern repetition bounds.".into());
                    }
                    (min, Some(max))
                }
                _ => (1, Some(1)),
            };
            atoms.push(Atom { ranges, min, max });
        }
        Ok(Self { atoms, start, end })
    }

    pub(crate) fn matches(&self, text: &str) -> bool {
        let chars: Vec<_> = text.chars().collect();
        let mut positions: BTreeSet<usize> = if self.start {
            [0].into()
        } else {
            (0..=chars.len()).collect()
        };
        for atom in &self.atoms {
            let mut next = BTreeSet::new();
            for pos in positions {
                let limit = atom.max.unwrap_or(chars.len()).min(chars.len() - pos);
                if atom.min == 0 {
                    next.insert(pos);
                }
                for count in 1..=limit {
                    if !atom.ranges.iter().any(|(lo, hi)| {
                        *lo <= chars[pos + count - 1] && chars[pos + count - 1] <= *hi
                    }) {
                        break;
                    }
                    if count >= atom.min {
                        next.insert(pos + count);
                    }
                }
            }
            positions = next;
        }
        if self.end {
            positions.contains(&chars.len())
        } else {
            !positions.is_empty()
        }
    }
}
