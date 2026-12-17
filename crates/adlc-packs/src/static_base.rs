//! Static checks that already fail on the run base (contract §6, "Static checks that
//! failed on the base").
use std::collections::BTreeMap;

/// The normalized failure lines of a static check's output. `roots` are the folders that
/// the command ran from, as the output can name them.
///
/// Each line loses its color codes and its surrounding white space. Each root becomes `.`,
/// each `\` becomes `/`, and each run of ASCII digits becomes `0`. Empty lines drop out.
pub fn failure_lines(output: &str, roots: &[String]) -> Vec<String> {
    let mut roots: Vec<String> = roots
        .iter()
        .filter(|root| !root.is_empty())
        .map(|root| root.replace('\\', "/").trim_end_matches('/').to_owned())
        .filter(|root| !root.is_empty())
        .collect();
    // A longer root first, so a root inside another one is not cut in half.
    roots.sort_by_key(|root| std::cmp::Reverse(root.len()));
    roots.dedup();
    crate::steps::strip_colors(output)
        .lines()
        .filter_map(|line| {
            let mut line = line.replace('\\', "/");
            for root in &roots {
                line = line.replace(root.as_str(), ".");
            }
            let line = line.trim();
            if line.is_empty() {
                return None;
            }
            let mut normalized = String::with_capacity(line.len());
            let mut digits = false;
            for c in line.chars() {
                if c.is_ascii_digit() {
                    if !digits {
                        normalized.push('0');
                    }
                    digits = true;
                } else {
                    normalized.push(c);
                    digits = false;
                }
            }
            Some(normalized)
        })
        .collect()
}

/// Whether the branch output fails only as the base output does: it has at least one
/// failure line, and the base output holds each of its failure lines at least as many
/// times.
pub fn same_on_base(branch: &[String], base: &[String]) -> bool {
    if branch.is_empty() {
        return false;
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for line in base {
        *counts.entry(line.as_str()).or_default() += 1;
    }
    branch
        .iter()
        .all(|line| match counts.get_mut(line.as_str()) {
            Some(count) if *count > 0 => {
                *count -= 1;
                true
            }
            _ => false,
        })
}
