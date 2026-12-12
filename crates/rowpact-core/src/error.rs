//! Typed error definitions for `rowpact-core`.

use thiserror::Error;

/// Unified error type returned by contract parsing, streaming readers, and inference.
#[derive(Debug, Error)]
pub enum RowpactError {
    /// Failed to parse or serialize a YAML data contract.
    #[error("invalid YAML contract: {0}")]
    Yaml(#[from] serde_yaml_ng::Error),

    /// Failed to parse or serialize JSON content.
    #[error("invalid JSON payload: {0}")]
    Json(#[from] serde_json::Error),

    /// Underlying CSV framing or I/O error.
    #[error("CSV streaming error: {0}")]
    Csv(#[from] csv::Error),

    /// Underlying I/O error while reading a stream.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Invalid regular expression supplied in a column rule.
    #[error("invalid regex for column '{column}': {source}")]
    InvalidRegex {
        /// Column name whose contract rule defined the regex.
        column: String,
        /// Underlying regex compilation error.
        #[source]
        source: regex::Error,
    },

    /// Semantic error in the contract definition itself.
    #[error("invalid contract definition: {0}")]
    InvalidContract(String),

    /// Input dataset contained no header row or could not be inferred.
    #[error("empty dataset: {0}")]
    EmptyDataset(String),

    /// Parquet metadata or streaming row-group decoding failure.
    #[error("Parquet streaming error: {0}")]
    Parquet(String),
}

/// Convenience result alias for `rowpact-core`.
pub type Result<T> = std::result::Result<T, RowpactError>;
