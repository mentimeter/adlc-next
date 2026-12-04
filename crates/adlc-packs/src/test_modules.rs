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
        /// For each span, the lines that name what encloses it. See [`Modules::digest`].
        around: Vec<Vec<u8>>,
        /// The assertion names that the file defines or imports outside the spans, sorted.
        shadows: Vec<String>,
        /// A line for each attribute outside the spans that imports macros, sorted.
        macros: Vec<String>,
    },
    /// The file cannot be parsed. The reason names why.
    Unparsed(String),
}

impl Modules {
    /// The digest that the core freezes: the module texts, what encloses each module, and the
    /// assertion names that the file defines or imports outside the modules.
    ///
    /// The input is the input of [`digest`], with two additions. After the bytes of a module
    /// that has lines around it come `around `, the byte length of those lines in decimal, a
    /// `:` and the lines. After the last module of a file that shadows an assertion name come
    /// `shadows `, the byte length of the names in decimal, a `:` and the names, each with a
    /// newline. After them, for a file with a span and a macro import, come `macros `, the byte
    /// length of the lines in decimal, a `:` and the lines, each with a newline. A file without
    /// such lines and names has the digest of [`digest`].
    pub fn digest(&self, bytes: &[u8]) -> Option<String> {
        let Modules::Parsed {
            spans,
            around,
            shadows,
            macros,
            ..
        } = self
        else {
            return None;
        };
        let mut hash = Sha256::new();
        for (index, span) in spans.iter().enumerate() {
            hash.update(format!("{}:", span.len()).as_bytes());
            hash.update(&bytes[span.clone()]);
            if let Some(lines) = around.get(index).filter(|lines| !lines.is_empty()) {
                hash.update(format!("around {}:", lines.len()).as_bytes());
                hash.update(lines);
            }
        }
        if !spans.is_empty() && !shadows.is_empty() {
            let names: String = shadows.iter().map(|name| format!("{name}\n")).collect();
            hash.update(format!("shadows {}:", names.len()).as_bytes());
            hash.update(names.as_bytes());
        }
        if !spans.is_empty() && !macros.is_empty() {
            let lines: String = macros.iter().map(|line| format!("{line}\n")).collect();
            hash.update(format!("macros {}:", lines.len()).as_bytes());
            hash.update(lines.as_bytes());
        }
        Some(adlc_evidence::lower_hex(&hash.finalize()))
    }

    /// What the digest covers besides the module texts, for a refusal: one sentence for each
    /// module that an item encloses, one for the shadowed assertion names and one for the macro
    /// imports. Empty when the digest covers only the module texts.
    pub fn outside_note(&self) -> String {
        let Modules::Parsed {
            spans,
            around,
            shadows,
            macros,
            ..
        } = self
        else {
            return String::new();
        };
        let mut note = String::new();
        for lines in around.iter().filter(|lines| !lines.is_empty()) {
            let lines = String::from_utf8_lossy(lines);
            let enclosing: Vec<&str> = lines.lines().collect();
            note.push_str(&format!(
                " A test module is inside these items or under these attributes: {}.",
                enclosing
                    .iter()
                    .map(|line| format!("`{}`", line.trim()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !spans.is_empty() && !shadows.is_empty() {
            note.push_str(&format!(
                " The file defines or imports these assertion names outside its test modules: {}.",
                shadows
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !spans.is_empty() && !macros.is_empty() {
            note.push_str(&format!(
                " The file imports macros outside its test modules with these attributes: {}.",
                macros
                    .iter()
                    .map(|line| format!("`{line}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        note
    }
}

/// The SHA-256 of each module's bytes, in file order. Each module adds its byte length in
/// decimal, a `:` and then its bytes. A file without a module has the digest of no bytes.
/// [`Modules::digest`] adds what is around the modules.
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
            Some(Modules::Unparsed(reason)) => Err(reason),
            Some(modules) => {
                let digest = modules.digest(bytes).unwrap_or_default();
                let Modules::Parsed { spans, outside, .. } = modules else {
                    unreachable!("an unparsed file returned above");
                };
                Ok((spans.len(), digest, outside))
            }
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
        let mut around = Vec::new();
        collect(root, rule, bytes, &mut spans, &mut Vec::new(), &mut around);
        let mut outside = Vec::new();
        leaves(root, &spans, bytes, &mut outside);
        let mut shadows = Vec::new();
        shadowed(root, rule, &spans, bytes, &mut shadows);
        shadows.sort();
        shadows.dedup();
        let mut macros = Vec::new();
        macro_imports(root, rule, &spans, bytes, &mut macros);
        macros.sort();
        macros.dedup();
        Modules::Parsed {
            spans,
            outside,
            around,
            shadows,
            macros,
        }
    })
}

/// The bytes of `node` without ASCII whitespace.
fn squeezed(node: Node<'_>, bytes: &[u8]) -> Vec<u8> {
    bytes[node.byte_range()]
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect()
}

/// The attribute nodes right before `children[index]`, with comments between them, nearest
/// first.
fn attributes_before<'a>(children: &[Node<'a>], index: usize, rule: &TestModules) -> Vec<Node<'a>> {
    children[..index]
        .iter()
        .rev()
        .filter(|before| !before.is_extra())
        .take_while(|before| before.kind() == rule.attribute_item)
        .copied()
        .collect()
}

/// Collect the span of each item that a test attribute marks. A module inside a test module is
/// part of the outer span.
///
/// `chain` holds the lines of the nodes that enclose `node`, outermost first. `around` gets the
/// joined lines for each span. A node adds these lines, each with a newline:
/// - for a node below the root, its kind, a space and the text of its `name` field, if any;
/// - for a node below the root, each attribute right before it, without whitespace;
/// - each condition attribute that is a child of it, without whitespace.
fn collect(
    node: Node<'_>,
    rule: &TestModules,
    bytes: &[u8],
    spans: &mut Vec<Range<usize>>,
    chain: &mut Vec<Vec<u8>>,
    around: &mut Vec<Vec<u8>>,
) {
    let mut cursor = node.walk();
    let children: Vec<_> = node.children(&mut cursor).collect();
    // The condition attributes inside this node apply to everything in it.
    let mut inner = Vec::new();
    for child in &children {
        if Some(child.kind()) == rule.inner_attribute_item.as_deref() {
            let text = squeezed(*child, bytes);
            if rule
                .condition_attributes
                .iter()
                .any(|prefix| text.starts_with(prefix.as_bytes()))
            {
                inner.extend(text);
                inner.push(b'\n');
            }
        }
    }
    chain.push(inner);
    for (index, child) in children.iter().enumerate() {
        let attributes = attributes_before(&children, index, rule);
        if child.kind() == rule.item && child.child_by_field_name("body").is_some() {
            let mut marked = false;
            let mut excluded = false;
            for before in &attributes {
                let text = squeezed(*before, bytes);
                marked |= text == rule.attribute.as_bytes();
                excluded |= rule
                    .exclude_attributes
                    .iter()
                    .any(|prefix| text.starts_with(prefix.as_bytes()));
            }
            if marked
                && !excluded
                && let Some(first) = attributes.last()
            {
                spans.push(first.start_byte()..child.end_byte());
                around.push(chain.concat());
                continue;
            }
        }
        if child.child_count() == 0 {
            continue;
        }
        let mut lines = child.kind().as_bytes().to_vec();
        lines.push(b' ');
        if let Some(name) = child.child_by_field_name("name") {
            lines.extend(&bytes[name.byte_range()]);
        }
        lines.push(b'\n');
        for before in attributes.iter().rev() {
            lines.extend(squeezed(*before, bytes));
            lines.push(b'\n');
        }
        chain.push(lines);
        collect(*child, rule, bytes, spans, chain, around);
        chain.pop();
    }
    chain.pop();
}

/// Collect each assertion name that the file defines or imports outside the spans.
///
/// A definition is a node of a `definitionItems` kind whose `name` field is an assertion name.
/// An import is a node of the `importItem` kind. It binds each token that is an assertion name
/// and that the path separator does not follow.
fn shadowed(
    node: Node<'_>,
    rule: &TestModules,
    spans: &[Range<usize>],
    bytes: &[u8],
    names: &mut Vec<String>,
) {
    let range = node.byte_range();
    if spans
        .iter()
        .any(|span| span.start <= range.start && range.end <= span.end)
    {
        return;
    }
    let assertion = |text: &[u8]| {
        rule.assertion_names
            .iter()
            .find(|name| name.as_bytes() == text)
    };
    if rule.definition_items.iter().any(|kind| kind == node.kind())
        && let Some(name) = node.child_by_field_name("name")
        && let Some(name) = assertion(&bytes[name.byte_range()])
    {
        names.push(name.clone());
    }
    if Some(node.kind()) == rule.import_item.as_deref() {
        let mut tokens = Vec::new();
        leaves(node, &[], bytes, &mut tokens);
        for (index, token) in tokens.iter().enumerate() {
            let separated = tokens.get(index + 1).is_some_and(|next| {
                Some(next.as_slice()) == rule.path_separator.as_deref().map(str::as_bytes)
            });
            if !separated && let Some(name) = assertion(token) {
                names.push(name.clone());
            }
        }
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        shadowed(child, rule, spans, bytes, names);
    }
}

/// Collect a line for each attribute outside the spans that can import macros.
///
/// An attribute imports macros when its text, without whitespace, holds an entry of
/// `macroImportAttributes`. The core reads two kinds of attribute:
/// - an `attributeItem` node right before a node of a `macroImportItems` kind. The line is the
///   attribute text without whitespace, a space, the item kind, a space and the text of the
///   item's `name` field;
/// - an `innerAttributeItem` node. The line is the attribute text without whitespace, a space,
///   the kind of the node that holds it, a space and the text of that node's `name` field.
///
/// In Rust, `#[macro_use] mod helpers;` brings the macros of `helpers.rs` into the code after it.
/// A new macro there with the name of an assertion makes the assertions of a frozen module check
/// nothing, and the file with the module does not show the macro.
fn macro_imports(
    node: Node<'_>,
    rule: &TestModules,
    spans: &[Range<usize>],
    bytes: &[u8],
    lines: &mut Vec<String>,
) {
    if rule.macro_import_attributes.is_empty() {
        return;
    }
    let inside = |range: Range<usize>| {
        spans
            .iter()
            .any(|span| span.start <= range.start && range.end <= span.end)
    };
    if inside(node.byte_range()) {
        return;
    }
    let imports = |text: &[u8]| {
        rule.macro_import_attributes.iter().any(|entry| {
            text.windows(entry.len().max(1))
                .any(|window| window == entry.as_bytes())
        })
    };
    let line = |attribute: Node<'_>, item: Node<'_>| {
        let name = item
            .child_by_field_name("name")
            .map(|name| String::from_utf8_lossy(&bytes[name.byte_range()]).into_owned())
            .unwrap_or_default();
        format!(
            "{} {} {name}",
            String::from_utf8_lossy(&squeezed(attribute, bytes)),
            item.kind()
        )
    };
    let mut cursor = node.walk();
    let children: Vec<_> = node.children(&mut cursor).collect();
    for (index, child) in children.iter().enumerate() {
        if inside(child.byte_range()) {
            continue;
        }
        if rule
            .macro_import_items
            .iter()
            .any(|kind| kind == child.kind())
        {
            for attribute in attributes_before(&children, index, rule) {
                if imports(&squeezed(attribute, bytes)) {
                    lines.push(line(attribute, *child));
                }
            }
        }
        if Some(child.kind()) == rule.inner_attribute_item.as_deref()
            && imports(&squeezed(*child, bytes))
        {
            lines.push(line(*child, node));
        }
        macro_imports(*child, rule, spans, bytes, lines);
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
