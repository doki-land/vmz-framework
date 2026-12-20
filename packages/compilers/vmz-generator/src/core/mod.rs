//! Shared CodeGenerator primitives: artifacts, escape, digest, provenance.

mod artifact;
mod escape;

pub use artifact::{ContentType, EmittedArtifact, Provenance, sha256_hex};
pub use escape::{
    escape_css_string, escape_html_attr, escape_html_text, escape_xml_attr, escape_xml_text,
};

/// Fallible CodeGenerator API.
pub type Result<T> = std::result::Result<T, GeneratorError>;

/// Errors from CodeGenerators (IO / parse / print).
#[derive(Debug)]
pub enum GeneratorError {
    /// Filesystem write/read.
    Io(std::io::Error),

    /// Strict JSON encode/decode.
    Json(data_model::DataError),

    /// JSON5 encode/decode.
    Json5(crate::json5::Json5Error),

    /// Language / CSS parse or print failure.
    Msg(String),
}

impl std::fmt::Display for GeneratorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::Json5(error) => error.fmt(f),
            Self::Msg(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for GeneratorError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Json5(error) => Some(error),
            Self::Msg(_) => None,
        }
    }
}

impl From<std::io::Error> for GeneratorError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<data_model::DataError> for GeneratorError {
    fn from(error: data_model::DataError) -> Self {
        Self::Json(error)
    }
}

impl From<crate::json5::Json5Error> for GeneratorError {
    fn from(error: crate::json5::Json5Error) -> Self {
        Self::Json5(error)
    }
}

impl GeneratorError {
    /// Ad-hoc message.
    pub fn msg(s: impl Into<String>) -> Self {
        Self::Msg(s.into())
    }
}
