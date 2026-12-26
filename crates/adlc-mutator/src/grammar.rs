//! The one grammar loader. The mutator and the lint both load and parse through [`Sandboxed`].
use crate::{MutatorError, wasm};
use std::{
    collections::HashMap,
    ops::ControlFlow,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tree_sitter::{Language, ParseOptions, Parser, Query, QueryError, Tree, WasmStore};

/// Why a grammar did not load.
#[derive(Debug)]
pub enum LoadError {
    /// The module boundary check refused the module.
    Module(MutatorError),
    /// The runtime did not accept the module as a tree-sitter language.
    Language(String),
    /// The runtime did not start the store or the parser.
    Runtime(String),
}

/// A tree-sitter WebAssembly grammar, loaded in its sandbox, with its own parser.
///
/// Compiling a module takes most of a load, and starting a store takes most of the rest. So a
/// process keeps what it compiled: the language of each module, by its exact bytes, and the
/// store of each dropped grammar. A later load of the same bytes compiles nothing.
pub struct Sandboxed {
    pub name: String,
    pub language: Language,
    parser: Parser,
}

/// What a process keeps for later loads.
#[derive(Default)]
struct Kept {
    /// Each compiled module, by its exact bytes, as a language that any store can run.
    languages: Vec<(Box<[u8]>, Language)>,
    /// Stores that no grammar uses now. A store starts each parse with a clean heap.
    stores: Vec<WasmStore>,
}

/// The most languages and the most stores that a process keeps. A request loads a few
/// grammars at most.
const KEPT_MAX: usize = 8;

fn kept() -> std::sync::MutexGuard<'static, Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The most queries that a process keeps. The rules of a repository hold far fewer.
const QUERIES_MAX: usize = 4096;

/// Each compiled query, by its language and its source text. The key holds a copy of the
/// language, so the language stays loaded and no other language can take its address.
type KeptQueries = HashMap<(Language, String), Arc<Query>>;

fn kept_queries() -> std::sync::MutexGuard<'static, KeptQueries> {
    static QUERIES: OnceLock<Mutex<KeptQueries>> = OnceLock::new();
    QUERIES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Sandboxed {
    /// `source` compiled as a query on this grammar's language.
    ///
    /// Compiling a query analyses each pattern against the whole grammar, and every request
    /// loads the same rules again. So a process keeps each query that it compiled. A query is
    /// the same for the same language and source, and nothing changes a query after it is
    /// compiled.
    pub fn query(&self, source: &str) -> Result<Arc<Query>, QueryError> {
        let key = (self.language.clone(), source.to_owned());
        if let Some(query) = kept_queries().get(&key) {
            return Ok(Arc::clone(query));
        }
        let query = Arc::new(Query::new(&self.language, source)?);
        let mut kept = kept_queries();
        if kept.len() >= QUERIES_MAX {
            kept.clear();
        }
        Ok(Arc::clone(kept.entry(key).or_insert(query)))
    }

    /// Check the module imports, then load the module in a store on the shared engine.
    pub fn load(name: &str, bytes: &[u8]) -> Result<Self, LoadError> {
        let symbol = wasm::inspect(bytes).map_err(LoadError::Module)?;
        let (language, store) = {
            let mut kept = kept();
            let language = kept
                .languages
                .iter()
                .find(|(held, _)| **held == *bytes)
                .map(|(_, language)| language.clone());
            (language, kept.stores.pop())
        };
        let mut store = match store {
            Some(store) => store,
            None => {
                static ENGINE: OnceLock<tree_sitter::wasmtime::Engine> = OnceLock::new();
                let engine = ENGINE.get_or_init(tree_sitter::wasmtime::Engine::default);
                WasmStore::new(engine).map_err(|e| LoadError::Runtime(e.to_string()))?
            }
        };
        let language = match language {
            Some(language) => language,
            None => {
                let language = store
                    .load_language(&symbol, bytes)
                    .map_err(|e| LoadError::Language(e.to_string()))?;
                let mut kept = kept();
                if kept.languages.len() < KEPT_MAX
                    && !kept.languages.iter().any(|(held, _)| **held == *bytes)
                {
                    kept.languages.push((bytes.into(), language.clone()));
                }
                language
            }
        };
        let mut parser = Parser::new();
        parser
            .set_wasm_store(store)
            .map_err(|e| LoadError::Runtime(e.to_string()))?;
        parser
            .set_language(&language)
            .map_err(|e| LoadError::Runtime(e.to_string()))?;
        Ok(Self {
            name: name.to_owned(),
            language,
            parser,
        })
    }

    /// Parse `bytes` within `budget`. Returns `None` when the budget runs out.
    pub fn parse(&mut self, bytes: &[u8], budget: Duration) -> Option<Tree> {
        if budget.is_zero() {
            return None;
        }
        let start = adlc_base::clock::now();
        let mut progress = |_: &tree_sitter::ParseState| {
            if adlc_base::clock::since(start) >= budget {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        // A cancelled parse must not resume a previous file's state.
        self.parser.reset();
        let tree = self.parser.parse_with_options(
            &mut |offset, _| &bytes[offset..],
            None,
            Some(ParseOptions::new().progress_callback(&mut progress)),
        );
        if adlc_base::clock::since(start) >= budget {
            None
        } else {
            tree
        }
    }
}

impl Drop for Sandboxed {
    fn drop(&mut self) {
        let Some(store) = self.parser.take_wasm_store() else {
            return;
        };
        let mut kept = kept();
        if kept.stores.len() < KEPT_MAX {
            kept.stores.push(store);
        }
    }
}

/// A mutator grammar: the sandboxed grammar and the file patterns it parses.
pub(crate) struct Loaded {
    pub files: Vec<String>,
    pub grammar: Sandboxed,
}

impl Loaded {
    pub fn load(input: crate::Grammar) -> Result<Self, MutatorError> {
        let grammar = Sandboxed::load(&input.name, &input.bytes).map_err(|e| match e {
            LoadError::Module(e) => e,
            LoadError::Language(e) => {
                MutatorError::new(format!("Cannot load grammar {}: {e}", input.name))
            }
            LoadError::Runtime(e) => MutatorError::new(e),
        })?;
        Ok(Self {
            files: input.files,
            grammar,
        })
    }

    pub fn parse(&mut self, bytes: &[u8]) -> Result<Tree, MutatorError> {
        self.grammar
            .parse(bytes, Duration::from_secs(5))
            .ok_or_else(|| {
                MutatorError::new(
                    "Parsing exceeded its five-second deadline; split the file and retry.",
                )
            })
    }
}
