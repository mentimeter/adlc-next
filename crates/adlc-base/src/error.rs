/// A refusal that tells the reader what failed and what to do next.
#[derive(Debug)]
pub struct Error {
    pub message: String,
    pub next: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.message, self.next)
    }
}
impl std::error::Error for Error {}

impl Error {
    pub fn new(message: impl Into<String>, next: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: next.into(),
        }
    }
}
