//! Living specs: the capability documents under `.adlc/specs/` (contract §5, "Living specs").
//!
//! A living spec is documentation. It is not agent configuration, gate configuration or policy.
//! The built-in root `.adlc/**` and the fixed floor of the human gate policy skip it. Every
//! other built-in root still applies to a path under the folder, such as `AGENTS.md`.

/// The folder of the living specs, at the repository root, in this exact spelling.
const FOLDER: &str = ".adlc/specs/";

/// Whether the name part `part` is empty or holds only dots and spaces. Such a part is `.`, `..`
/// or a name that Windows reads as one of them.
fn dotted(part: &str) -> bool {
    part.trim_matches(['.', ' ']).is_empty()
}

/// Whether `path` is a path under `.adlc/specs/` that the exemption covers.
///
/// - The spelling is exact and the folder is at the repository root. `.ADLC/specs/x`,
///   `.adlc./specs/x` and `web/.adlc/specs/x` do not count.
/// - At least one name follows the folder. The folder itself, which can be a link, does not count.
/// - No part of the rest is empty, `.`, `..` or only dots and spaces, and the rest holds no `\`.
///   A path that is not normalised, such as `.adlc/specs/../config.json`, does not count.
pub fn living_spec(path: &str) -> bool {
    path.strip_prefix(FOLDER)
        .is_some_and(|rest| !rest.contains('\\') && rest.split('/').all(|part| !dotted(part)))
}

/// Whether the plan's change-list entry `planned` names only living specs: a path under the
/// folder, a glob under the folder, or the folder itself with a trailing `/`. A part with a
/// wildcard can stand for any name. The same exactness rules as for [`living_spec`] apply.
pub fn living_spec_entry(planned: &str) -> bool {
    const WILD: &[char] = &['*', '?', '[', '{'];
    let Some(rest) = planned.strip_prefix(FOLDER) else {
        return false;
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    planned.len() == FOLDER.len()
        || (!rest.contains('\\')
            && rest
                .split('/')
                .all(|part| part.contains(WILD) || !dotted(part)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_entries() {
        for (path, spec, entry) in [
            (".adlc/specs/a.md", true, true),
            (".adlc/specs/a/b.json", true, true),
            (".adlc/specs/.hidden", true, true),
            (".adlc/specs/**", true, true),
            (".adlc/specs/*.md", true, true),
            (".adlc/specs/a/**/b", true, true),
            (".adlc/specs/", false, true),
            (".adlc/specs", false, false),
            (".adlc/specs/a/", false, true),
            (".adlc/specs//a.md", false, false),
            (".adlc/specs/../config.json", false, false),
            (".adlc/specs/a/../../config.json", false, false),
            (".adlc/specs/./a.md", false, false),
            (".adlc/specs/.../a.md", false, false),
            (".adlc/specs/.. /a.md", false, false),
            (".adlc/specs/**/../config.json", false, false),
            (".adlc/specs/a\\..\\b", false, false),
            (".ADLC/specs/a.md", false, false),
            (".adlc/SPECS/a.md", false, false),
            (".adlc./specs/a.md", false, false),
            ("./.adlc/specs/a.md", false, false),
            ("web/.adlc/specs/a.md", false, false),
            (".adlc/**", false, false),
            (".adlc/spec/a.md", false, false),
            (".adlc/specs-x/a.md", false, false),
        ] {
            assert_eq!(living_spec(path), spec, "living_spec({path:?})");
            assert_eq!(
                living_spec_entry(path),
                entry,
                "living_spec_entry({path:?})"
            );
        }
    }
}
