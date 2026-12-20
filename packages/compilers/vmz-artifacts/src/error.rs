use std::fmt;

use data_model::DataError;

/// Artifact parse / validate failures (stable for N-API → JS mapping).
#[derive(Debug)]
pub enum ArtifactError {
    /// JSON could not be parsed or mapped to the expected shape.
    Json(DataError),
    /// `schema` field is not the expected wire id.
    Schema(String),
    /// Semantic / normalize failure with a stable message.
    Message(String),
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(f, "invalid deployment JSON: {error}"),
            Self::Schema(schema) => write!(f, "unsupported artifact schema {schema}"),
            Self::Message(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ArtifactError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<DataError> for ArtifactError {
    fn from(error: DataError) -> Self {
        Self::Json(error)
    }
}
