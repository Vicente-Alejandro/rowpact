//! Core streaming validation, profiling, and data-contract inference engine for `rowpact`.

#![forbid(unsafe_code)]

pub mod contract;
pub mod error;
pub mod infer;
pub mod pii;
pub mod reader;
pub mod report;
pub mod stats;
pub mod validator;

pub use contract::{ColumnRule, DataContract, DataType, PiiKind, ValidationConfig};
pub use error::{Result, RowpactError};
pub use infer::{InferConfig, InferenceResult, infer_csv_reader, infer_jsonl_reader};
pub use reader::chunked::{CsvChunkValidator, JsonlChunkValidator};
pub use reader::csv_stream::validate_csv_reader;
pub use reader::jsonl_stream::validate_jsonl_reader;
#[cfg(feature = "parquet")]
pub use reader::parquet_stream::{infer_parquet_reader, validate_parquet_reader};
pub use report::{ColumnProfile, RuleKind, ValidationReport, ViolationSample};

/// Version of the `rowpact` data contract specification supported by this engine.
pub const CONTRACT_SPEC_VERSION: u8 = 1;

/// Returns the crate version string for diagnostics and boundary checks.
#[must_use]
pub const fn engine_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::{CONTRACT_SPEC_VERSION, ValidationReport, engine_version};

    #[test]
    fn empty_report_passes_by_default() {
        let report = ValidationReport::empty("fintech_transactions");
        assert_eq!(report.dataset, "fintech_transactions");
        assert_eq!(report.rows_scanned, 0);
        assert_eq!(report.violation_count, 0);
        assert!(report.is_passing());
    }

    #[test]
    fn report_fails_when_violations_exist() {
        let mut report = ValidationReport::empty("sensor_telemetry");
        report.rows_scanned = 1_000;
        report.violation_count = 3;
        assert!(!report.is_passing());
    }

    #[test]
    fn engine_metadata_is_populated() {
        assert_eq!(CONTRACT_SPEC_VERSION, 1);
        assert!(!engine_version().is_empty());
    }
}
