//! Symbolic links that reach a trust root. A link is an alias: an edit through it is an
//! edit to the root, so its own path rules are not enough.
use super::*;

/// Where a link target points, as a path from the repository root.
enum Target {
    /// The target stays in the repository. The empty path is the root itself.
    Inside(String),
    /// The target is absolute or leaves the repository. The value is what is left of it
    /// after the parts that leave, which can still name a repository path.
    Unknown(String),
}

/// Resolves `target` from the folder of `link`. A `\` counts as a separator, as on Windows.
fn resolve(link: &str, target: &str) -> Target {
    let target = target.replace('\\', "/");
    let absolute = target.starts_with('/') || target.as_bytes().get(1) == Some(&b':');
    let mut parts: Vec<&str> = if absolute {
        vec![]
    } else {
        let mut parts: Vec<_> = link.split('/').collect();
        parts.pop();
        parts
    };
    let mut escaped = absolute;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => escaped |= parts.pop().is_none(),
            part => parts.push(part),
        }
    }
    let path = parts.join("/");
    if escaped {
        Target::Unknown(path)
    } else {
        Target::Inside(path)
    }
}

/// The spelling that two paths share on a case-folding Windows checkout.
fn folded(path: &str) -> String {
    fold_windows_names(&fold_case(path))
}

/// Whether an edit to `path` changes what `target` points to.
fn reaches(path: &str, target: &Target) -> bool {
    let path = folded(path);
    let under = |dir: &str| dir.is_empty() || path == dir || path.starts_with(&format!("{dir}/"));
    match target {
        Target::Inside(dir) => under(&folded(dir)),
        Target::Unknown(rest) => suffixes(&folded(rest)).any(under),
    }
}

/// The source of the signal when a link target reaches a trust root. `None` when it does not.
fn target_root(target: &Target, repo: &RepoRules) -> Option<Source> {
    let Target::Inside(path) = target else {
        return Some(Source::Diff);
    };
    if path.is_empty() || built_in(path, true) {
        return Some(Source::Diff);
    }
    let parent = |pattern: &String| {
        pattern
            .split(['*', '?', '['])
            .next()
            .is_some_and(|literal| literal.starts_with(&format!("{path}/")))
    };
    (matched(&repo.trust_root, path) || repo.trust_root.iter().any(parent))
        .then_some(Source::RepoConfig)
}

/// The source of the signal when the link at `path` is a trust root itself.
fn link_root(path: &str, repo: &RepoRules) -> Option<Source> {
    if built_in(path, false) {
        Some(Source::Diff)
    } else {
        matched(&repo.trust_root, path).then_some(Source::RepoConfig)
    }
}

fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(200).collect()
}

pub(super) fn signals(diff: &Diff, repo: &RepoRules) -> Vec<Signal> {
    let mut out = vec![];
    // An added or changed link whose old or new target reaches a trust root.
    for f in &diff.files {
        let sides = [
            (
                f.old_link,
                f.status.renamed_from().unwrap_or(&f.path),
                &f.old,
            ),
            (f.new_link, f.path.as_str(), &f.new),
        ];
        for (link, path, target) in sides {
            let Some(target) = target.as_deref().filter(|_| link) else {
                continue;
            };
            if let Some(from) = target_root(&resolve(path, target), repo) {
                out.push(signal(
                    SignalId::TrustRootChange,
                    from,
                    format!(
                        "{path} links to {}, which reaches a trust-root path",
                        clean(target)
                    ),
                ));
            }
        }
    }
    // An edit to the target of a base link that is a trust root, followed through
    // further base links that the first target reaches.
    let mut reached: Vec<(&str, Source, Target)> = vec![];
    let mut open: Vec<_> = diff.base_links.iter().collect();
    loop {
        let before = open.len();
        open.retain(|(link, target)| {
            let from = link_root(link, repo).or_else(|| {
                reached
                    .iter()
                    .find(|(_, _, t)| reaches(link, t))
                    .map(|(_, from, _)| *from)
            });
            match from {
                Some(from) => {
                    reached.push((link, from, resolve(link, target)));
                    false
                }
                None => true,
            }
        });
        if open.len() == before {
            break;
        }
    }
    for f in &diff.files {
        for path in [Some(f.path.as_str()), f.status.renamed_from()]
            .into_iter()
            .flatten()
        {
            if let Some((link, from, _)) = reached.iter().find(|(_, _, t)| reaches(path, t)) {
                out.push(signal(
                    SignalId::TrustRootChange,
                    *from,
                    format!("{path} is reached through the trust-root link {link}"),
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(link: &str, target: &str) -> Option<String> {
        match resolve(link, target) {
            Target::Inside(path) => Some(path),
            Target::Unknown(_) => None,
        }
    }

    #[test]
    fn resolves_from_the_link_folder() {
        assert_eq!(
            inside("AGENTS.md", "docs/x.md").as_deref(),
            Some("docs/x.md")
        );
        assert_eq!(inside("a/b/link", "../c").as_deref(), Some("a/c"));
        assert_eq!(inside("a/link", "./../.").as_deref(), Some(""));
        assert_eq!(inside("a/link", "..\\x").as_deref(), Some("x"));
        assert_eq!(inside("link", "../x"), None);
        assert_eq!(inside("link", "/abs/x"), None);
        assert_eq!(inside("link", "C:/x"), None);
    }

    #[test]
    fn unknown_targets_reach_paths_that_end_them() {
        let target = resolve("AGENTS.md", "/checkout/repo/docs/x.md");
        assert!(reaches("docs/x.md", &target));
        assert!(!reaches("docs/y.md", &target));
        assert!(reaches("anything", &resolve("link", "/")));
    }

    #[test]
    fn reaching_folds_case_and_windows_names() {
        let target = resolve("AGENTS.md", "Docs/X.md");
        assert!(reaches("docs/x.md", &target));
        assert!(reaches("docs./x.md ", &target));
        assert!(reaches("docs/x.md/inner", &target));
        assert!(!reaches("docs/x.mdx", &target));
    }
}
