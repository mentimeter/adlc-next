//! Pack manifest and repository config models, without the build checks or the wasm runtime.
pub mod config;
pub mod manifest;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackError {
    pub message: String,
    pub next: String,
    pub cause: Option<&'static str>,
    pub kind: ErrorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Other,
    ProgramUnavailable,
    Setup,
    Progressed,
    Refusal(&'static str),
}

impl PackError {
    pub fn code(&self) -> &'static str {
        match self.kind {
            ErrorKind::Refusal(code) => code,
            ErrorKind::Setup => "setup",
            _ => "not-ready",
        }
    }
    pub fn new(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: next.into(),
            cause: None,
            kind: ErrorKind::Other,
        }
    }

    /// A refusal of a config, for readers of the run base outside this crate.
    pub fn config(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self::new(message, next)
    }

    pub fn with_cause(mut self, cause: &'static str) -> Self {
        self.cause = Some(cause);
        self
    }
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.message, self.next)
    }
}

impl std::error::Error for PackError {}
