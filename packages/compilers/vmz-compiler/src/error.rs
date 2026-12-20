//! Typed fallible API for VMZ libraries and the native CLI.
//!
//! **Forbidden:** `anyhow` (or other erased error bags) as the public `Result` error type.
//! Prefer this module's [`Error`] / [`Result`], or a domain-local `thiserror` enum.

use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::sfc::SfcError;

/// Fallible API alias used across `vmz-compiler` (and CLI via re-export).
pub type Result<T> = std::result::Result<T, Error>;

/// Structured error for IO / JSON / SFC / CLI messaging.
#[derive(Debug)]
pub enum Error {
    /// Filesystem or process IO.
    Io(io::Error),

    /// JSON encode/decode.
    Json(data_model::DataError),

    /// `.vmz` SFC split / structure.
    Sfc(SfcError),

    /// Ad-hoc message (CLI / guardrails). Prefer a typed variant when a case stabilizes.
    Msg(String),

    /// Path-associated message.
    Path {
        /// Path the error refers to.
        path: PathBuf,
        /// Human-readable detail.
        message: String,
    },

    /// Wrap with caller context (replacement for `anyhow::Context`).
    Context {
        /// Outer context label.
        context: String,
        /// Inner error.
        source: Box<Error>,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::Sfc(error) => error.fmt(f),
            Self::Msg(message) => f.write_str(message),
            Self::Path { path, message } => write!(f, "{}: {message}", path.display()),
            Self::Context { context, source } => write!(f, "{context}: {source}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Sfc(error) => Some(error),
            Self::Context { source, .. } => Some(source.as_ref()),
            Self::Msg(_) | Self::Path { .. } => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<data_model::DataError> for Error {
    fn from(error: data_model::DataError) -> Self {
        Self::Json(error)
    }
}

impl From<SfcError> for Error {
    fn from(error: SfcError) -> Self {
        Self::Sfc(error)
    }
}

impl Error {
    /// Build a message error.
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Msg(message.into())
    }

    /// Attach context around `self`.
    pub fn with_context(self, context: impl Into<String>) -> Self {
        Self::Context { context: context.into(), source: Box::new(self) }
    }
}

impl From<String> for Error {
    fn from(value: String) -> Self {
        Self::Msg(value)
    }
}

impl From<&str> for Error {
    fn from(value: &str) -> Self {
        Self::Msg(value.into())
    }
}

impl From<std::num::ParseIntError> for Error {
    fn from(value: std::num::ParseIntError) -> Self {
        Self::Msg(value.to_string())
    }
}

/// Extension for `Result` / IO-style `?` chains without `anyhow`.
pub trait ResultExt<T> {
    /// Attach context on `Err`.
    fn context(self, context: impl Into<String>) -> Result<T>;

    /// Attach lazily-formatted context on `Err`.
    fn with_context<F, S>(self, f: F) -> Result<T>
    where
        F: FnOnce() -> S,
        S: Into<String>;
}

impl<T, E> ResultExt<T> for std::result::Result<T, E>
where
    E: Into<Error>,
{
    fn context(self, context: impl Into<String>) -> Result<T> {
        self.map_err(|e| e.into().with_context(context))
    }

    fn with_context<F, S>(self, f: F) -> Result<T>
    where
        F: FnOnce() -> S,
        S: Into<String>,
    {
        self.map_err(|e| e.into().with_context(f()))
    }
}

/// Early-return an [`Error::Msg`] (replacement for `anyhow::bail!`).
#[macro_export]
macro_rules! bail {
    ($($arg:tt)*) => {
        return Err($crate::error::Error::msg(format!($($arg)*)))
    };
}
