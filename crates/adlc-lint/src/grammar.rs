use crate::{Grammar, LintError};
use adlc_mutator::grammar::{LoadError, Sandboxed};

/// The lint loads and parses through the shared loader in [`adlc_mutator::grammar`].
pub(crate) type Loaded = Sandboxed;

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

pub(crate) fn load(input: Grammar) -> Result<Loaded, LintError> {
    Sandboxed::load(&input.name, &input.bytes).map_err(|e| {
        let message = match e {
            LoadError::Module(e) => e.message,
            LoadError::Language(e) | LoadError::Runtime(e) => e,
        };
        LintError {
            message: format!("Cannot load grammar `{}`: {message}", input.name),
            next: format!(
                "Rebuild grammar `{}` as a sandboxed tree-sitter WebAssembly module, then repeat the request.",
                input.name
            ),
        }
    })
}
