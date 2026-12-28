//! Inline test modules: the parts of an implementation file that count as tests.
//!
//! A pack names them with `testModules` in its manifest. ADLC finds each module with the pack's
//! own tree-sitter grammar, never with text patterns. When a file cannot be parsed, ADLC cannot
//! see the module, so callers treat the whole file as frozen.
use crate::manifest::{self, Pack, TestModules};
use adlc_mutator::grammar::Sandboxed;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::HashMap, ops::Range, time::Duration};
use tree_sitter::Node;

/// The parse budget for one file. A slower parse counts as a file that cannot be parsed.
const BUDGET: Duration = Duration::from_secs(5);
/// The most module files that [`find_in`] reads for one file. More files add a line, so the
/// digest still changes when the module tree grows past the limit.
const MODULE_FILES: usize = 64;

/// Reads another file of the same tree by its path from the repository root. `Ok(None)` is an
/// absent file. `Err` is a file that is there but cannot be read as a regular file.
pub type Reader<'a> = dyn Fn(&str) -> Result<Option<Vec<u8>>, String> + 'a;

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
        /// A line for each macro import or assertion name that a declared module file brings
        /// in, sorted. Only [`find_in`] reads module files. See [`Reach`].
        module_macros: Vec<String>,
    },
    /// The file cannot be parsed. The reason names why.
    Unparsed(String),
}

impl Modules {
    /// The digest that ADLC freezes: the module texts, what encloses each module, and the
    /// assertion names that the file defines or imports outside the modules.
    ///
    /// The input is the input of [`digest`], with two additions. After the bytes of a module
    /// that has lines around it come `around `, the byte length of those lines in decimal, a
    /// `:` and the lines. After the last module of a file that shadows an assertion name come
    /// `shadows `, the byte length of the names in decimal, a `:` and the names, each with a
    /// newline. After them, for a file with a span and a macro import, come `macros `, the byte
    /// length of the lines in decimal, a `:` and the lines, each with a newline. Last, for a
    /// file with a span and module file lines, come `module-files `, the byte length of the
    /// lines in decimal, a `:` and the lines, each with a newline. A file without such lines and
    /// names has the digest of [`digest`].
    pub fn digest(&self, bytes: &[u8]) -> Option<String> {
        let Modules::Parsed {
            spans,
            around,
            shadows,
            macros,
            module_macros,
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
        if !spans.is_empty() && !module_macros.is_empty() {
            let lines: String = module_macros
                .iter()
                .map(|line| format!("{line}\n"))
                .collect();
            hash.update(format!("module-files {}:", lines.len()).as_bytes());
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
            module_macros,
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
        if !spans.is_empty() && !module_macros.is_empty() {
            note.push_str(&format!(
                " The module files that the file declares can bring macros into it: {}.",
                module_macros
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

/// Whether a change to a file changed its inline test modules: a rule covers the path, both
/// versions parse, the file still has a test module, and the modules differ. Unlike [`change`],
/// a change of the code around the modules does not matter. Removing the last module is no
/// changed test.
pub fn modules_changed(path: &str, before: Option<&[u8]>, after: Option<&[u8]>) -> bool {
    if rule_for(path).is_none() {
        return false;
    }
    // Only the module lines count: a change of the lines around them, such as a macro import
    // in the code, is no changed test. A module must gain a nonblank line that it did not have.
    let read = |bytes: Option<&[u8]>| -> Option<Vec<String>> {
        let Some(bytes) = bytes else {
            return Some(Vec::new());
        };
        match find(path, bytes) {
            Some(Modules::Unparsed(_)) => None,
            Some(Modules::Parsed { spans, .. }) => Some(
                spans
                    .iter()
                    .flat_map(|span| {
                        String::from_utf8_lossy(&bytes[span.clone()])
                            .into_owned()
                            .lines()
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .collect(),
            ),
            None => Some(Vec::new()),
        }
    };
    let (Some(old), Some(new)) = (read(before), read(after)) else {
        return false;
    };
    let old: std::collections::HashSet<&str> = old.iter().map(String::as_str).collect();
    new.iter()
        .any(|line| !line.trim().is_empty() && !old.contains(line.as_str()))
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
///
/// This reads only `bytes`. A frozen digest comes from [`find_in`], which also reads the module
/// files that the file declares.
pub fn find(path: &str, bytes: &[u8]) -> Option<Modules> {
    let (pack, rule) = rule_for(path)?;
    Some(find_with(pack, rule, path, bytes, None))
}

/// Find the test modules of `bytes`, a file at `path`, as [`find`] does. For a file with a test
/// module, the macro import lines also cover the module files that the file declares and that
/// `read` returns. See [`module_macros`].
pub fn find_in(path: &str, bytes: &[u8], read: &Reader<'_>) -> Option<Modules> {
    let (pack, rule) = rule_for(path)?;
    Some(find_with(pack, rule, path, bytes, Some(read)))
}

fn find_with(
    pack: &Pack,
    rule: &TestModules,
    path: &str,
    bytes: &[u8],
    read: Option<&Reader<'_>>,
) -> Modules {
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
        let mut module_macros = Vec::new();
        if let Some(read) = read
            && !spans.is_empty()
            && !rule.module_files.is_empty()
        {
            let mut reach = Reach {
                parser,
                grammar: &grammar.files,
                rule,
                read,
                seen: Vec::new(),
                lines: &mut module_macros,
            };
            reach.declarations(path, root, bytes);
        }
        module_macros.sort();
        module_macros.dedup();
        Modules::Parsed {
            spans,
            outside,
            around,
            shadows,
            macros,
            module_macros,
        }
    })
}

/// Whether `node` is an inner attribute. In Rust, the grammar reads `#! [cfg(any())]` on the
/// first line as a `shebang` node, and the compiler reads it as an inner attribute. So a node of
/// the `shebangItem` kind whose text, without whitespace, starts with `#![` counts too.
fn inner_attribute(node: Node<'_>, rule: &TestModules, bytes: &[u8]) -> bool {
    Some(node.kind()) == rule.inner_attribute_item.as_deref()
        || (Some(node.kind()) == rule.shebang_item.as_deref()
            && squeezed(node, bytes).starts_with(b"#!["))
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
        if inner_attribute(*child, rule, bytes) {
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
/// `macroImportAttributes`. ADLC reads two kinds of attribute:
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
    let imports = |text: &[u8]| imports_macros(rule, text);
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
        if inner_attribute(*child, rule, bytes) && imports(&squeezed(*child, bytes)) {
            lines.push(line(*child, node));
        }
        macro_imports(*child, rule, spans, bytes, lines);
    }
}

/// Whether squeezed attribute text holds an entry of `macroImportAttributes`.
fn imports_macros(rule: &TestModules, text: &[u8]) -> bool {
    rule.macro_import_attributes.iter().any(|entry| {
        text.windows(entry.len().max(1))
            .any(|window| window == entry.as_bytes())
    })
}

/// A module declaration without a body, such as `mod helpers;`.
struct Declaration {
    /// The `name` field, without a raw identifier prefix.
    name: String,
    /// The attributes right before the declaration, without whitespace.
    attributes: Vec<Vec<u8>>,
    /// For each inline module around the declaration, outermost first, the folder names that
    /// it can stand for: its name, and the value of its path attribute, if any. `None` is a
    /// path value that is not a plain string.
    inline: Vec<Vec<Option<String>>>,
}

/// The macro import lines that come from module files.
///
/// In Rust, `mod helpers;` loads `helpers.rs`. An inner `#![macro_use]` at the top of that file
/// brings its macros into the declaring file, as `#[macro_use] mod helpers;` does. So a new
/// macro there with the name of an assertion makes a frozen assertion check nothing, and the
/// file with the test module does not change.
///
/// For each module declaration of a file, `declarations` reads each file that the module can
/// load. It adds a line for each inner attribute there that imports macros. When the module's
/// macros reach the declaring file, through such an inner attribute or through an attribute on
/// the declaration, it also adds a line for each assertion name that the module file defines or
/// imports, and for each of its own macro imports. Then it reads the module declarations of that
/// file in the same way. A module file that cannot be read or parsed adds a line, so the digest
/// fails closed.
struct Reach<'a, 'r> {
    parser: &'a mut Sandboxed,
    grammar: &'a [String],
    rule: &'a TestModules,
    read: &'a Reader<'r>,
    seen: Vec<String>,
    lines: &'a mut Vec<String>,
}

impl Reach<'_, '_> {
    /// Read the module files that `root`, the tree of the file at `path`, declares.
    fn declarations(&mut self, path: &str, root: Node<'_>, bytes: &[u8]) {
        let mut found = Vec::new();
        declared(root, self.rule, bytes, &mut Vec::new(), &mut found);
        for declaration in found {
            let outer = declaration
                .attributes
                .iter()
                .any(|text| imports_macros(self.rule, text));
            match candidates(self.rule, path, &declaration) {
                Ok(files) => {
                    for file in files {
                        self.module(&file, outer);
                    }
                }
                Err(()) => self.lines.push(format!(
                    "{path}: mod {} has a module path that ADLC cannot follow",
                    declaration.name
                )),
            }
        }
    }

    /// Read the module file `file`. `outer` tells whether the declaration imports its macros.
    fn module(&mut self, file: &str, outer: bool) {
        // A module file that ADLC reached before adds a line instead of a second visit,
        // so a cycle of module paths ends.
        if self.seen.iter().any(|seen| seen == file) {
            self.lines
                .push(format!("{file}: the module file is reached more than once"));
            return;
        }
        if self.seen.len() >= MODULE_FILES {
            self.lines
                .push(format!("more than {MODULE_FILES} module files"));
            return;
        }
        self.seen.push(file.to_string());
        let bytes = match (self.read)(file) {
            Ok(None) => return,
            Ok(Some(bytes)) => bytes,
            Err(_) => {
                self.lines
                    .push(format!("{file}: the module file cannot be read"));
                return;
            }
        };
        let tree = adlc_paths::glob::any_match(self.grammar, file)
            .then(|| self.parser.parse(&bytes, BUDGET))
            .flatten()
            .filter(|tree| !tree.root_node().has_error());
        let Some(tree) = tree else {
            self.lines
                .push(format!("{file}: the module file cannot be parsed"));
            return;
        };
        let root = tree.root_node();
        let mut inner = false;
        let mut cursor = root.walk();
        for child in root.children(&mut cursor) {
            if inner_attribute(child, self.rule, &bytes) {
                let text = squeezed(child, &bytes);
                if imports_macros(self.rule, &text) {
                    inner = true;
                    self.lines
                        .push(format!("{file}: {}", String::from_utf8_lossy(&text)));
                }
            }
        }
        if !(outer || inner) {
            return;
        }
        let mut names = Vec::new();
        shadowed(root, self.rule, &[], &bytes, &mut names);
        names.sort();
        names.dedup();
        for name in names {
            self.lines.push(format!("{file}: defines {name}"));
        }
        let mut imports = Vec::new();
        macro_imports(root, self.rule, &[], &bytes, &mut imports);
        for line in imports {
            self.lines.push(format!("{file}: {line}"));
        }
        self.declarations(file, root, &bytes);
    }
}

/// Collect each module declaration without a body below `node`, also inside test modules.
fn declared(
    node: Node<'_>,
    rule: &TestModules,
    bytes: &[u8],
    inline: &mut Vec<Vec<Option<String>>>,
    found: &mut Vec<Declaration>,
) {
    let mut cursor = node.walk();
    let children: Vec<_> = node.children(&mut cursor).collect();
    for (index, child) in children.iter().enumerate() {
        if child.kind() == rule.item {
            let attributes: Vec<Vec<u8>> = attributes_before(&children, index, rule)
                .into_iter()
                .rev()
                .map(|attribute| squeezed(attribute, bytes))
                .collect();
            let name = child
                .child_by_field_name("name")
                .map(|name| String::from_utf8_lossy(&bytes[name.byte_range()]).into_owned())
                .unwrap_or_default();
            let name = name.strip_prefix("r#").unwrap_or(&name).to_string();
            if let Some(body) = child.child_by_field_name("body") {
                let mut names = vec![Some(name)];
                names.extend(attributes.iter().flat_map(|text| path_values(rule, text)));
                inline.push(names);
                declared(body, rule, bytes, inline, found);
                inline.pop();
            } else {
                found.push(Declaration {
                    name,
                    attributes,
                    inline: inline.clone(),
                });
            }
            continue;
        }
        if child.child_count() > 0 {
            declared(*child, rule, bytes, inline, found);
        }
    }
}

/// The values of each path attribute in squeezed attribute text, such as `helpers.rs` in
/// `#[path="helpers.rs"]` or `#[cfg_attr(unix,path="helpers.rs")]`. An entry is `None` when the
/// value is not a plain string.
fn path_values(rule: &TestModules, text: &[u8]) -> Vec<Option<String>> {
    let Some(key) = rule.module_path_attribute.as_deref() else {
        return Vec::new();
    };
    let key = format!("{key}=");
    let text = String::from_utf8_lossy(text);
    let mut values = Vec::new();
    for (at, _) in text.match_indices(&key) {
        if !text[..at].ends_with(['[', '(', ',']) {
            continue;
        }
        let rest = &text[at + key.len()..];
        values.push(
            rest.strip_prefix('"')
                .and_then(|rest| rest.split_once('"'))
                .map(|(value, _)| value)
                .filter(|value| !value.contains('\\'))
                .map(String::from),
        );
    }
    values
}

/// `folder` joined with a relative path, without `.` and `..` parts. `None` when the path is
/// absolute or leaves the repository.
fn join(folder: &str, relative: &str) -> Option<String> {
    if relative.starts_with(['/', '\\']) || relative.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The files that `declaration` in the file at `path` can load. ADLC cannot tell a crate
/// root or a `mod.rs` file from another file, so it reads the module beside the file and in the
/// folder of the file's name. A path attribute adds its target from each of these folders.
/// `Err` when a path attribute is not a plain string, is absolute or leaves the repository.
fn candidates(
    rule: &TestModules,
    path: &str,
    declaration: &Declaration,
) -> Result<Vec<String>, ()> {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut prefixes = vec![folder.to_string(), join(folder, stem).ok_or(())?];
    for names in &declaration.inline {
        let mut next = Vec::new();
        for prefix in &prefixes {
            for name in names {
                next.push(join(prefix, name.as_deref().ok_or(())?).ok_or(())?);
            }
        }
        prefixes = next;
        if prefixes.len() > MODULE_FILES {
            return Err(());
        }
    }
    let targets: Vec<Option<String>> = declaration
        .attributes
        .iter()
        .flat_map(|text| path_values(rule, text))
        .collect();
    let mut files = Vec::new();
    if targets.is_empty() {
        for prefix in &prefixes {
            for pattern in &rule.module_files {
                let relative = pattern.replace("{name}", &declaration.name);
                files.push(join(prefix, &relative).ok_or(())?);
            }
        }
    } else {
        for target in targets {
            let target = target.ok_or(())?;
            files.push(join(folder, &target).ok_or(())?);
            for prefix in &prefixes {
                files.push(join(prefix, &target).ok_or(())?);
            }
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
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
