use crate::{Grammar, MutatorError, wasm};
use std::{
    ops::ControlFlow,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tree_sitter::{Language, ParseOptions, Parser, Tree, WasmStore};
pub(crate) struct Loaded {
    pub name: String,
    pub files: Vec<String>,
    pub language: Language,
    pub parser: Parser,
}
impl Loaded {
    pub fn load(input: Grammar) -> Result<Self, MutatorError> {
        let symbol = wasm::inspect(&input.bytes)?;
        static ENGINE: OnceLock<tree_sitter::wasmtime::Engine> = OnceLock::new();
        let engine = ENGINE.get_or_init(tree_sitter::wasmtime::Engine::default);
        let mut store = WasmStore::new(engine).map_err(|e| MutatorError::new(e.to_string()))?;
        let language = store
            .load_language(&symbol, &input.bytes)
            .map_err(|e| MutatorError::new(format!("Cannot load grammar {}: {e}", input.name)))?;
        let mut parser = Parser::new();
        parser
            .set_wasm_store(store)
            .map_err(|e| MutatorError::new(e.to_string()))?;
        parser
            .set_language(&language)
            .map_err(|e| MutatorError::new(e.to_string()))?;
        Ok(Self {
            name: input.name,
            files: input.files,
            language,
            parser,
        })
    }
    pub fn parse(&mut self, bytes: &[u8]) -> Result<Tree, MutatorError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut progress = |_: &tree_sitter::ParseState| {
            if Instant::now() >= deadline {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        self.parser
            .parse_with_options(
                &mut |offset, _| &bytes[offset..],
                None,
                Some(ParseOptions::new().progress_callback(&mut progress)),
            )
            .ok_or_else(|| {
                MutatorError::new(
                    "Parsing exceeded its five-second deadline; split the file and retry.",
                )
            })
    }
}
