use crate::{Grammar, LintError};
use std::{
    ops::ControlFlow,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tree_sitter::{Language, ParseOptions, Parser, Tree, WasmStore};

pub(crate) struct Loaded {
    pub name: String,
    pub language: Language,
    parser: Parser,
}

pub(crate) struct Entry {
    pub name: String,
    pub files: Vec<String>,
    pub loaded: Option<Loaded>,
}

impl Entry {
    pub fn new(input: &Grammar) -> Self {
        Self {
            name: input.name.clone(),
            files: input.files.clone(),
            loaded: None,
        }
    }
}

impl Loaded {
    pub fn load(input: Grammar) -> Result<Self, LintError> {
        let error = |message| LintError {
            message: format!("Cannot load grammar `{}`: {message}", input.name),
            next: format!(
                "Rebuild grammar `{}` as a sandboxed tree-sitter WebAssembly module, then repeat the request.",
                input.name
            ),
        };
        let symbol = adlc_mutator::wasm::inspect(&input.bytes).map_err(|e| error(e.message))?;
        static ENGINE: OnceLock<tree_sitter::wasmtime::Engine> = OnceLock::new();
        let engine = ENGINE.get_or_init(tree_sitter::wasmtime::Engine::default);
        let mut store = WasmStore::new(engine).map_err(|e| error(e.to_string()))?;
        let language = store
            .load_language(&symbol, &input.bytes)
            .map_err(|e| error(e.to_string()))?;
        let mut parser = Parser::new();
        parser
            .set_wasm_store(store)
            .map_err(|e| error(e.to_string()))?;
        parser
            .set_language(&language)
            .map_err(|e| error(e.to_string()))?;
        Ok(Self {
            name: input.name,
            language,
            parser,
        })
    }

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
