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
    Json(serde_json::Error),

    /// JSON5 encode/decode.
    Json5(json5::Error),

    /// YAML encode/decode.
    Yaml(yaml_serde::Error),

    /// Language / CSS parse or print failure.
    Msg(String),
}

impl std::fmt::Display for GeneratorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::Json5(error) => error.fmt(f),
            Self::Yaml(error) => error.fmt(f),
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
            Self::Yaml(error) => Some(error),
            Self::Msg(_) => None,
        }
    }
}

impl From<std::io::Error> for GeneratorError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for GeneratorError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<json5::Error> for GeneratorError {
    fn from(error: json5::Error) -> Self {
        Self::Json5(error)
    }
}

impl From<yaml_serde::Error> for GeneratorError {
    fn from(error: yaml_serde::Error) -> Self {
        Self::Yaml(error)
    }
}

impl GeneratorError {
    /// Ad-hoc message.
    pub fn msg(s: impl Into<String>) -> Self {
        Self::Msg(s.into())
    }
}
