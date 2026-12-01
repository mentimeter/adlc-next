//! The one grammar loader. The mutator and the lint both load and parse through [`Sandboxed`].
use crate::{MutatorError, wasm};
use std::{
    ops::ControlFlow,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tree_sitter::{Language, ParseOptions, Parser, Tree, WasmStore};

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
pub struct Sandboxed {
    pub name: String,
    pub language: Language,
    parser: Parser,
}

impl Sandboxed {
    /// Check the module imports, then load the module in a store on the shared engine.
    pub fn load(name: &str, bytes: &[u8]) -> Result<Self, LoadError> {
        let symbol = wasm::inspect(bytes).map_err(LoadError::Module)?;
        static ENGINE: OnceLock<tree_sitter::wasmtime::Engine> = OnceLock::new();
        let engine = ENGINE.get_or_init(tree_sitter::wasmtime::Engine::default);
        let mut store = WasmStore::new(engine).map_err(|e| LoadError::Runtime(e.to_string()))?;
        let language = store
            .load_language(&symbol, bytes)
            .map_err(|e| LoadError::Language(e.to_string()))?;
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
        let start = Instant::now();
        let mut progress = |_: &tree_sitter::ParseState| {
            if start.elapsed() >= budget {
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
        if start.elapsed() >= budget {
            None
        } else {
            tree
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
