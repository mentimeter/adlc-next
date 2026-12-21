//! Mutants whose only effect is to pick CSS class names (contract §6, "Mutation: style-only
//! mutants").
use super::{PackError, engine_error, safe_file};
use adlc_mutator::{Generated, Input, Mutant, Mutator};
use serde_json::{Value, json};
use std::path::Path;

/// The `skipped` reason of a mutant that only picks CSS class names.
pub(crate) const REASON: &str = "style only";

/// The pack whose mutants style-only skips apply to.
const PACK: &str = "typescript";

/// The mutants of `inputs` after the selection of `engine`, the mutator of the pack `pack`.
/// For the TypeScript pack, a mutant inside a class value is not run: `skipped` lists it with
/// reason `style only`, before the selection.
pub(crate) fn generate(
    pack: &str,
    engine: &mut Mutator,
    inputs: Vec<Input>,
) -> Result<Generated, PackError> {
    let sources: Vec<(String, Vec<u8>)> = if pack == PACK {
        inputs
            .iter()
            .map(|input| (input.file.clone(), input.bytes.clone()))
            .collect()
    } else {
        Vec::new()
    };
    let mut out = engine.generate(inputs).map_err(engine_error)?;
    let (style, kept): (Vec<Mutant>, Vec<Mutant>) = std::mem::take(&mut out.mutants)
        .into_iter()
        .partition(|mutant| {
            sources.iter().any(|(file, bytes)| {
                *file == mutant.file
                    && std::str::from_utf8(bytes).is_ok_and(|source| {
                        adlc_signals::class_only(file, source, mutant.start, mutant.end)
                    })
            })
        });
    out.mutants = kept;
    out.skipped.extend(style.iter().map(|mutant| {
        json!({"file":mutant.file,"line":mutant.line,"mutant":mutant.id,"rule":mutant.rule,"reason":REASON})
    }));
    Ok(engine.select(out))
}

/// Whether the saved survivor `mutant` only picks CSS class names in the source at `top`. A
/// pack or a repository that does not skip such a mutant can still explain it.
pub(crate) fn survivor(top: &Path, mutant: &Value) -> bool {
    let (Some(file), Some(line), Some(column), Some(original)) = (
        mutant["file"].as_str(),
        mutant["line"].as_u64(),
        mutant["column"].as_u64(),
        mutant["original"].as_str(),
    ) else {
        return false;
    };
    let Some(source) = safe_file(top, file)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
    else {
        return false;
    };
    let line_start = match line {
        0 => return false,
        1 => 0,
        _ => match source.match_indices('\n').nth(line as usize - 2) {
            Some((at, _)) => at + 1,
            None => return false,
        },
    };
    let Some(start) = source[line_start..]
        .char_indices()
        .nth(column.saturating_sub(1) as usize)
        .map(|(at, _)| line_start + at)
    else {
        return false;
    };
    let end = start + original.len();
    source.get(start..end) == Some(original) && adlc_signals::class_only(file, &source, start, end)
}

#[cfg(test)]
#[path = "style_only_tests.rs"]
mod tests;
