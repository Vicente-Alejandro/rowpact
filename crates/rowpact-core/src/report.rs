//! Structured validation reports, per-column profiles, and violation samples.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::contract::{DataType, PiiKind};

/// Classification of a single data-contract violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    /// Required column declared in the contract was absent from the dataset schema.
    MissingColumn,
    /// Extra column appeared in the dataset while `strict_columns: true`.
    UnexpectedColumn,
    /// Null or empty value appeared in a `nullable: false` column.
    Nullability,
    /// Field failed strict parsing for its declared [`DataType`] (or contained invalid UTF-8).
    TypeMismatch,
    /// Numeric value fell outside `[min, max]`.
    Range,
    /// Value was not present in the column's `enum` set.
    Enum,
    /// Value failed the column's `regex` pattern.
    Regex,
    /// Duplicate value detected in a `unique: true` column.
    Uniqueness,
    /// Forbidden PII pattern detected in the field.
    PiiLeak,
    /// Numeric value exceeded the online Welford `outlier_zscore` threshold.
    Outlier,
    /// Malformed record (e.g. non-object JSONL line or invalid JSON syntax).
    MalformedRow,
}

/// Bounded sample of an individual violation for diagnostics and browser UI display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViolationSample {
    /// 1-based data row index (`0` for schema-level violations).
    pub row: u64,
    /// Column name associated with the violation (`"<row>"` for malformed records).
    pub column: String,
    /// Violated rule category.
    pub rule: RuleKind,
    /// Concise human-readable diagnostic message.
    pub message: String,
}

/// Streaming statistical and quality summary collected for one column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnProfile {
    /// Column name.
    pub name: String,
    /// Expected logical data type from the contract.
    pub expected_type: DataType,
    /// Total rows evaluated for this column.
    pub total_count: u64,
    /// Count of null or empty cells.
    pub null_count: u64,
    /// Total rule violations recorded for this column.
    pub violation_count: u64,
    /// Minimum observed finite numeric value (when applicable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Maximum observed finite numeric value (when applicable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Running mean for numeric columns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mean: Option<f64>,
    /// Sample standard deviation for numeric columns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub std_dev: Option<f64>,
    /// Distinct value count tracked up to `max_profile_distinct` (or `max_unique_keys`).
    pub distinct_tracked: usize,
    /// `true` if the bounded uniqueness tracker hit its memory cap on this column.
    pub uniqueness_truncated: bool,
    /// Exact counts of detected PII leaks per [`PiiKind`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pii_hits: BTreeMap<PiiKind, u64>,
}

/// Complete report returned after a streaming validation pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationReport {
    /// Logical dataset name from the contract.
    pub dataset: String,
    /// Total number of data rows scanned.
    pub rows_scanned: u64,
    /// Total bytes processed from the input stream.
    pub bytes_processed: u64,
    /// Exact total number of rule violations detected across the entire stream.
    pub violation_count: u64,
    /// Exact violation counts grouped by [`RuleKind`].
    pub violations_by_rule: BTreeMap<RuleKind, u64>,
    /// Columns declared in the contract that were missing from the dataset.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_columns: Vec<String>,
    /// Extra columns found in the dataset when `strict_columns: true`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unexpected_columns: Vec<String>,
    /// Per-column quality and statistical profiles (sorted by column name).
    pub columns: BTreeMap<String, ColumnProfile>,
    /// Bounded sample of individual violations (capped at `max_violation_samples`).
    pub samples: Vec<ViolationSample>,
    /// `true` when `violation_count > samples.len()`.
    pub samples_truncated: bool,
}

impl ValidationReport {
    /// Creates an empty report for the given dataset name.
    #[must_use]
    pub fn empty(dataset: impl Into<String>) -> Self {
        Self {
            dataset: dataset.into(),
            rows_scanned: 0,
            bytes_processed: 0,
            violation_count: 0,
            violations_by_rule: BTreeMap::new(),
            missing_columns: Vec::new(),
            unexpected_columns: Vec::new(),
            columns: BTreeMap::new(),
            samples: Vec::new(),
            samples_truncated: false,
        }
    }

    /// Returns `true` when zero rule violations were recorded.
    #[must_use]
    pub const fn is_passing(&self) -> bool {
        self.violation_count == 0
    }
}
