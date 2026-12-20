//! Language-neutral diagnostic severity.

use data_model::{DataError, DataValue, FromData, ToData};

/// Diagnostic severity carried by VMZ wire protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ToData, FromData)]
pub enum Severity {
    /// A compilation or validation error.
    Error,
    /// A non-fatal warning.
    Warning,
    /// Informational guidance.
    Advice,
}

/// Parse host and wire severity labels.
pub fn parse_severity(value: &str) -> Option<Severity> {
    match value.trim().to_ascii_lowercase().as_str() {
        "error" => Some(Severity::Error),
        "warning" | "warn" => Some(Severity::Warning),
        "advice" | "info" => Some(Severity::Advice),
        _ => None,
    }
}

/// Encode severity as the stable kebab-case wire label.
pub mod severity_wire {
    use super::*;

    /// 将 `Severity` 映射为 `error`、`warning` 或 `advice`。
    pub fn to_data(value: &Severity) -> DataValue {
        DataValue::String(
            match value {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Advice => "advice",
            }
            .to_owned(),
        )
    }

    /// 从稳定线标签恢复 `Severity`。
    pub fn from_data(value: &DataValue) -> Result<Severity, DataError> {
        let text = value
            .as_str()
            .ok_or_else(|| DataError::new(format!("expected string for severity, found {}", value.kind())))?;
        parse_severity(text).ok_or_else(|| {
            DataError::new(format!(
                "unknown severity `{text}` (expected error|warning|advice)"
            ))
        })
    }
}
