//! Declarative YAML/JSON data-contract schema and parser.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::CONTRACT_SPEC_VERSION;
use crate::error::{Result, RowpactError};

/// Supported logical column types for strict validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataType {
    /// Signed 64-bit integer.
    I64,
    /// 64-bit IEEE-754 floating-point number (finite values only).
    F64,
    /// Boolean (`true` / `false`, `1` / `0` in strict lowercase text).
    Bool,
    /// Valid UTF-8 text.
    String,
    /// Canonical hyphenated UUID (`8-4-4-4-12` hex digits).
    Uuid,
    /// ISO-8601 calendar date (`YYYY-MM-DD`).
    Date,
    /// ISO-8601 timestamp (`YYYY-MM-DD[T ]HH:MM:SS[.fff][Z|+-HH:MM]`).
    Timestamp,
}

/// Categories of personally identifiable information detected by the PII scanner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PiiKind {
    /// Email address (RFC-style local@domain.tld).
    Email,
    /// Payment card number verified with the Luhn checksum algorithm.
    CreditCard,
    /// International or local telephone number.
    Phone,
    /// Chilean RUT verified with Modulo-11 check digit.
    ClRut,
    /// United States Social Security Number (`XXX-XX-XXXX`).
    UsSsn,
}

/// Declarative validation constraints for a single dataset column.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnRule {
    /// Expected logical data type of non-null values.
    #[serde(rename = "type")]
    pub data_type: DataType,

    /// Whether empty/null cells are allowed. Defaults to `true`.
    #[serde(default = "default_nullable")]
    pub nullable: bool,

    /// Enforce distinct values across rows (bounded by [`ValidationConfig::max_unique_keys`]).
    #[serde(default)]
    pub unique: bool,

    /// Inclusive lower numeric bound (applicable to `i64` and `f64`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,

    /// Inclusive upper numeric bound (applicable to `i64` and `f64`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,

    /// Exhaustive list of permitted string representations.
    #[serde(rename = "enum", default, skip_serializing_if = "Option::is_none")]
    pub allowed_values: Option<Vec<String>>,

    /// Regular expression pattern every non-null value must match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,

    /// PII categories forbidden in this column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbid_pii: Vec<PiiKind>,

    /// Online Welford z-score threshold above which numeric values are flagged as outliers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outlier_zscore: Option<f64>,
}

impl ColumnRule {
    /// Creates a minimal nullable column rule with the given logical type.
    #[must_use]
    pub const fn new(data_type: DataType) -> Self {
        Self {
            data_type,
            nullable: true,
            unique: false,
            min: None,
            max: None,
            allowed_values: None,
            regex: None,
            forbid_pii: Vec::new(),
            outlier_zscore: None,
        }
    }
}

const fn default_nullable() -> bool {
    true
}

/// Top-level declarative data contract matching the `rowpact` v1 YAML specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataContract {
    /// Contract specification version (must equal [`CONTRACT_SPEC_VERSION`]).
    pub version: u8,

    /// Human-readable logical dataset identifier.
    pub dataset: String,

    /// When `true`, extra columns absent from `rules` are reported as schema drift.
    #[serde(default)]
    pub strict_columns: bool,

    /// Deterministic map from column name to its validation rule.
    pub rules: BTreeMap<String, ColumnRule>,
}

impl DataContract {
    /// Parses and semantically validates a YAML data contract.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::Yaml`] if syntax is invalid, or
    /// [`RowpactError::InvalidContract`] if semantic invariants fail.
    pub fn from_yaml(yaml: &str) -> Result<Self> {
        let contract: Self = serde_yaml_ng::from_str(yaml)?;
        contract.validate_semantics()?;
        Ok(contract)
    }

    /// Parses and semantically validates a JSON data contract.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::Json`] or [`RowpactError::InvalidContract`].
    pub fn from_json(json: &str) -> Result<Self> {
        let contract: Self = serde_json::from_str(json)?;
        contract.validate_semantics()?;
        Ok(contract)
    }

    /// Serializes this contract to canonical YAML.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::Yaml`] if serialization fails.
    pub fn to_yaml(&self) -> Result<String> {
        Ok(serde_yaml_ng::to_string(self)?)
    }

    /// Serializes this contract to pretty-printed JSON.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::Json`] if serialization fails.
    pub fn to_json_pretty(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Verifies contract-level invariants before compiling evaluators.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::InvalidContract`] on unsupported version, empty dataset name,
    /// empty rule set, inverted numeric bounds, or non-positive z-score thresholds.
    pub fn validate_semantics(&self) -> Result<()> {
        if self.version != CONTRACT_SPEC_VERSION {
            return Err(RowpactError::InvalidContract(format!(
                "unsupported contract version {}, expected {CONTRACT_SPEC_VERSION}",
                self.version
            )));
        }
        if self.dataset.trim().is_empty() {
            return Err(RowpactError::InvalidContract(
                "dataset name must not be empty".to_string(),
            ));
        }
        if self.rules.is_empty() {
            return Err(RowpactError::InvalidContract(
                "contract must declare at least one column rule".to_string(),
            ));
        }

        for (column, rule) in &self.rules {
            if let (Some(min), Some(max)) = (rule.min, rule.max)
                && min > max
            {
                return Err(RowpactError::InvalidContract(format!(
                    "column '{column}' has min ({min}) greater than max ({max})"
                )));
            }
            if let Some(z) = rule.outlier_zscore
                && (!z.is_finite() || z <= 0.0)
            {
                return Err(RowpactError::InvalidContract(format!(
                    "column '{column}' outlier_zscore must be finite and positive, got {z}"
                )));
            }
            if let Some(allowed) = &rule.allowed_values
                && allowed.is_empty()
            {
                return Err(RowpactError::InvalidContract(format!(
                    "column '{column}' enum must contain at least one allowed value"
                )));
            }
        }

        Ok(())
    }
}

/// Runtime bounds controlling memory usage during streaming validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationConfig {
    /// Maximum number of distinct 64-bit hashes tracked per `unique` column before capping.
    pub max_unique_keys: usize,
    /// Maximum number of individual violation samples retained in the report.
    pub max_violation_samples: usize,
    /// Minimum numeric observations required before flagging online Welford z-score outliers.
    pub outlier_warmup_rows: u64,
    /// Maximum number of distinct values retained in column profiles for cardinality/enum hints.
    pub max_profile_distinct: usize,
}

impl Default for ValidationConfig {
    fn default() -> Self {
        Self {
            max_unique_keys: 1_000_000,
            max_violation_samples: 1_000,
            outlier_warmup_rows: 30,
            max_profile_distinct: 64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DataContract, DataType, PiiKind};

    const SAMPLE_YAML: &str = r"
version: 1
dataset: fintech_transactions
rules:
  transaction_id:
    type: uuid
    nullable: false
    unique: true
  amount_usd:
    type: f64
    nullable: false
    min: 0.0
    outlier_zscore: 4.5
  currency:
    type: string
    enum: [USD, CLP, EUR]
  customer_note:
    type: string
    forbid_pii: [email, credit_card, phone, cl_rut]
";

    #[test]
    fn parses_project_brief_yaml_contract() {
        let contract = DataContract::from_yaml(SAMPLE_YAML).expect("valid sample YAML");
        assert_eq!(contract.version, 1);
        assert_eq!(contract.dataset, "fintech_transactions");
        assert_eq!(contract.rules.len(), 4);

        let tx = &contract.rules["transaction_id"];
        assert_eq!(tx.data_type, DataType::Uuid);
        assert!(!tx.nullable);
        assert!(tx.unique);

        let note = &contract.rules["customer_note"];
        assert_eq!(
            note.forbid_pii,
            vec![
                PiiKind::Email,
                PiiKind::CreditCard,
                PiiKind::Phone,
                PiiKind::ClRut,
            ]
        );
    }

    #[test]
    fn round_trips_yaml_deterministically() {
        let contract = DataContract::from_yaml(SAMPLE_YAML).expect("valid YAML");
        let serialized = contract.to_yaml().expect("serialize YAML");
        let reparsed = DataContract::from_yaml(&serialized).expect("reparse YAML");
        assert_eq!(contract, reparsed);
    }

    #[test]
    fn rejects_invalid_contract_semantics() {
        let bad_version = "version: 2\ndataset: d\nrules:\n  a: { type: i64 }\n";
        assert!(DataContract::from_yaml(bad_version).is_err());

        let inverted_bounds =
            "version: 1\ndataset: d\nrules:\n  a: { type: f64, min: 10.0, max: 5.0 }\n";
        assert!(DataContract::from_yaml(inverted_bounds).is_err());

        let bad_zscore =
            "version: 1\ndataset: d\nrules:\n  a: { type: f64, outlier_zscore: 0.0 }\n";
        assert!(DataContract::from_yaml(bad_zscore).is_err());
    }
}
