use std::io;

/// Stable stage and user-safe message for HTTP and CLI error envelopes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    stage: &'static str,
    kind: Option<&'static str>,
    message: String,
}

impl Error {
    pub fn new(stage: &'static str, message: impl Into<String>) -> Self {
        Self {
            stage,
            kind: None,
            message: message.into(),
        }
    }

    pub fn with_kind(mut self, kind: &'static str) -> Self {
        self.kind = Some(kind);
        self
    }

    pub fn stage(&self) -> &'static str {
        self.stage
    }
    pub fn kind(&self) -> Option<&'static str> {
        self.kind
    }
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.stage, self.message)
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::new("io", error.to_string())
    }
}
