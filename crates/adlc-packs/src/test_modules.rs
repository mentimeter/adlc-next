//! Inline test modules: the parts of an implementation file that count as tests.
//!
//! A pack names them with `testModules` in its manifest. The core finds each module with the pack's
//! own tree-sitter grammar, never with text patterns. When a file cannot be parsed, the core cannot
//! see the module, so callers treat the whole file as frozen.
use crate::manifest::{self, Pack, TestModules};
use adlc_mutator::grammar::Sandboxed;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::HashMap, ops::Range, time::Duration};
use tree_sitter::Node;

/// The parse budget for one file. A slower parse counts as a file that cannot be parsed.
const BUDGET: Duration = Duration::from_secs(5);

/// The test modules of one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modules {
    /// The byte ranges of each test module, in file order, and the text outside them.
    Parsed {
        spans: Vec<Range<usize>>,
        outside: Vec<Vec<u8>>,
    },
    /// The file cannot be parsed. The reason names why.
    Unparsed(String),
}

impl Modules {
    /// The digest of the module texts that the core freezes. See [`digest`].
    pub fn digest(&self, bytes: &[u8]) -> Option<String> {
        match self {
            Modules::Parsed { spans, .. } => Some(digest(bytes, spans)),
            Modules::Unparsed(_) => None,
        }
    }
}

/// The SHA-256 of each module's bytes, in file order. Each module adds its byte length in
/// decimal, a `:` and then its bytes. A file without a module has the digest of no bytes.
pub fn digest(bytes: &[u8], spans: &[Range<usize>]) -> String {
    let mut hash = Sha256::new();
    for span in spans {
        hash.update(format!("{}:", span.len()).as_bytes());
        hash.update(&bytes[span.clone()]);
    }
    adlc_evidence::lower_hex(&hash.finalize())
}

/// What a change to a file did to its inline test modules, as `test-first` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The modules changed and the tokens outside them did not. The file is a test when it exists.
    Tests,
    /// A version has a test module, and the tokens outside the modules changed.
    Code,
    /// A version has a test module, and neither the modules nor the tokens outside them changed.
    Unchanged,
    /// Neither version has a test module, so the rule does not apply.
    NoModules,
    /// A version cannot be parsed. The reason names why.
    Unparsed(String),
}

/// Compare a file at the comparison base with the file now. `None` is an absent file, which has
/// no modules and no tokens. Whitespace between tokens does not count, so a blank line next to a
/// new module is not a code change.
pub fn change(path: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> Option<Change> {
    rule_for(path)?;
    let read = |bytes: Option<&[u8]>| match bytes {
        None => Ok((0, digest(&[], &[]), Vec::new())),
        Some(bytes) => match find(path, bytes) {
            Some(Modules::Parsed { spans, outside }) => {
                Ok((spans.len(), digest(bytes, &spans), outside))
            }
            Some(Modules::Unparsed(reason)) => Err(reason),
            None => Ok((0, digest(&[], &[]), Vec::new())),
        },
    };
    Some(match (read(before), read(after)) {
        (Err(reason), _) | (_, Err(reason)) => Change::Unparsed(reason),
        (Ok((0, ..)), Ok((0, ..))) => Change::NoModules,
        (Ok((_, _, old)), Ok((_, _, new))) if old != new => Change::Code,
        (Ok((_, old, _)), Ok((_, new, _))) if old != new => Change::Tests,
        _ => Change::Unchanged,
    })
}

/// The built-in pack rule that covers `path`, if any. A path that matches a pack's `testFiles`
/// is a whole test file, so no rule covers it.
pub fn rule_for(path: &str) -> Option<(&'static Pack, &'static TestModules)> {
    let packs = manifest::builtin().ok()?;
    if packs.iter().any(|pack| pack.is_test(path)) {
        return None;
    }
    packs.iter().find_map(|pack| {
        let rule = pack.test_modules.as_ref()?;
        adlc_paths::glob::any_match(&rule.files, path).then_some((pack, rule))
    })
}

/// The globs of every built-in `testModules` rule.
pub fn globs() -> Vec<String> {
    manifest::builtin()
        .map(|packs| {
            packs
                .iter()
                .filter_map(|pack| pack.test_modules.as_ref())
                .flat_map(|rule| rule.files.iter().cloned())
                .collect()
        })
        .unwrap_or_default()
}

/// Find the test modules of `bytes`, a file at `path`. `None` when no rule covers the path.
pub fn find(path: &str, bytes: &[u8]) -> Option<Modules> {
    let (pack, rule) = rule_for(path)?;
    Some(find_with(pack, rule, path, bytes))
}

fn find_with(pack: &Pack, rule: &TestModules, path: &str, bytes: &[u8]) -> Modules {
    let Some(grammar) = pack
        .grammars
        .iter()
        .find(|grammar| adlc_paths::glob::any_match(&grammar.files, path))
    else {
        return Modules::Unparsed(format!("pack `{}` has no grammar for this file", pack.id));
    };
    thread_local! {
        static LOADED: RefCell<HashMap<String, Result<Sandboxed, String>>> = RefCell::new(HashMap::new());
    }
    LOADED.with(|loaded| {
        let mut loaded = loaded.borrow_mut();
        let key = format!("{}/{}", pack.id, grammar.wasm);
        let entry = loaded.entry(key).or_insert_with(|| {
            let wasm = manifest::builtin_file(&pack.id, &grammar.wasm)
                .ok_or_else(|| format!("grammar `{}` is missing", grammar.wasm))?;
            Sandboxed::load(&grammar.wasm, wasm)
                .map_err(|e| format!("grammar `{}` did not load: {e:?}", grammar.wasm))
        });
        let parser = match entry {
            Ok(parser) => parser,
            Err(reason) => return Modules::Unparsed(reason.clone()),
        };
        let Some(tree) = parser.parse(bytes, BUDGET) else {
            return Modules::Unparsed("the parse ran out of time".into());
        };
        let root = tree.root_node();
        if root.has_error() {
            return Modules::Unparsed("the file has a syntax error".into());
        }
        let mut spans = Vec::new();
        collect(root, rule, bytes, &mut spans);
        let mut outside = Vec::new();
        leaves(root, &spans, bytes, &mut outside);
        Modules::Parsed { spans, outside }
    })
}

/// Collect the span of each item that a test attribute marks. A module inside a test module is
/// part of the outer span.
fn collect(node: Node<'_>, rule: &TestModules, bytes: &[u8], spans: &mut Vec<Range<usize>>) {
    let mut cursor = node.walk();
    let children: Vec<_> = node.children(&mut cursor).collect();
    for (index, child) in children.iter().enumerate() {
        if child.kind() == rule.item && child.child_by_field_name("body").is_some() {
            // The attributes right before the item, with comments between them.
            let mut start = None;
            let mut marked = false;
            let mut excluded = false;
            for before in children[..index].iter().rev() {
                if before.is_extra() {
                    continue;
                }
                if before.kind() != rule.attribute_item {
                    break;
                }
                start = Some(before.start_byte());
                let text: Vec<u8> = bytes[before.byte_range()]
                    .iter()
                    .copied()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect();
                marked |= text == rule.attribute.as_bytes();
                excluded |= rule
                    .exclude_attributes
                    .iter()
                    .any(|prefix| text.starts_with(prefix.as_bytes()));
            }
            if marked
                && !excluded
                && let Some(start) = start
            {
                spans.push(start..child.end_byte());
                continue;
            }
        }
        collect(*child, rule, bytes, spans);
    }
}

/// The text of each leaf token outside the spans. Whitespace between tokens is not a token.
fn leaves(node: Node<'_>, spans: &[Range<usize>], bytes: &[u8], out: &mut Vec<Vec<u8>>) {
    let range = node.byte_range();
    if spans
        .iter()
        .any(|span| span.start <= range.start && range.end <= span.end)
    {
        return;
    }
    if node.child_count() == 0 {
        out.push(bytes[range].to_vec());
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        leaves(child, spans, bytes, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans_of(source: &str) -> Vec<&str> {
        match find("src/lib.rs", source.as_bytes()).unwrap() {
            Modules::Parsed { spans, .. } => spans.into_iter().map(|s| &source[s]).collect(),
            Modules::Unparsed(reason) => panic!("unparsed: {reason}"),
        }
    }

    #[test]
    fn finds_the_marked_module_with_its_attributes() {
        let source = "fn a() {}\n#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n";
        assert_eq!(
            spans_of(source),
            ["#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    #[test]\n    fn t() {}\n}"]
        );
    }

    #[test]
    fn a_module_declaration_without_a_body_is_not_a_span() {
        assert!(spans_of("#[cfg(test)]\nmod tests;\n").is_empty());
    }

    #[test]
    fn test_files_have_no_rule() {
        assert!(find("tests/a.rs", b"fn a() {}").is_none());
        assert!(find("src/tests.rs", b"fn a() {}").is_none());
        assert!(find("src/a.ts", b"let a = 1;").is_none());
    }
}
