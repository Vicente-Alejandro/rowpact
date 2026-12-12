//! Native Python extension boundary exposing `rowpact-core` via `PyO3`.

#![cfg_attr(feature = "python", allow(unsafe_code))]

/// Returns the underlying `rowpact-core` version string for Python diagnostics.
#[must_use]
pub const fn python_engine_version() -> &'static str {
    rowpact_core::engine_version()
}

#[cfg(feature = "python")]
mod bindings {
    use std::collections::HashMap;
    use std::fs::{self, File};
    use std::io::{BufReader, Cursor};
    use std::path::Path;

    use pyo3::exceptions::{PyIOError, PyValueError};
    use pyo3::prelude::*;
    use rowpact_core::{
        DataContract, InferConfig, InferenceResult, ValidationConfig, ValidationReport,
        ViolationSample, engine_version as core_version, infer_csv_reader, infer_jsonl_reader,
        infer_parquet_reader, validate_csv_reader, validate_jsonl_reader, validate_parquet_reader,
    };

    /// Structured violation sample exposed to Python.
    #[pyclass(name = "ViolationSample", get_all, from_py_object)]
    #[derive(Debug, Clone)]
    pub struct PyViolationSample {
        /// 1-based row number (`0` for schema-level errors).
        pub row: u64,
        /// Column name associated with the violation.
        pub column: String,
        /// Violated rule category string.
        pub rule: String,
        /// Human-readable diagnostic message.
        pub message: String,
    }

    impl From<&ViolationSample> for PyViolationSample {
        fn from(s: &ViolationSample) -> Self {
            Self {
                row: s.row,
                column: s.column.clone(),
                rule: format!("{:?}", s.rule),
                message: s.message.clone(),
            }
        }
    }

    /// Structured validation report exposed to Python (`rowpact.ValidationReport`).
    #[pyclass(name = "ValidationReport")]
    #[derive(Debug, Clone)]
    pub struct PyValidationReport {
        inner: ValidationReport,
    }

    #[pymethods]
    impl PyValidationReport {
        /// Logical dataset name declared in the contract.
        #[getter]
        fn dataset(&self) -> &str {
            &self.inner.dataset
        }

        /// Total number of rows scanned.
        #[getter]
        const fn rows_scanned(&self) -> u64 {
            self.inner.rows_scanned
        }

        /// Total bytes processed from the input stream.
        #[getter]
        const fn bytes_processed(&self) -> u64 {
            self.inner.bytes_processed
        }

        /// Exact total number of rule violations detected.
        #[getter]
        const fn violation_count(&self) -> u64 {
            self.inner.violation_count
        }

        /// `True` when zero rule violations were recorded.
        #[getter]
        const fn passed(&self) -> bool {
            self.inner.is_passing()
        }

        /// Alias for `passed`.
        #[getter]
        const fn is_passing(&self) -> bool {
            self.inner.is_passing()
        }

        /// Exact violation counts keyed by rule category name.
        #[getter]
        fn violations_by_rule(&self) -> HashMap<String, u64> {
            self.inner
                .violations_by_rule
                .iter()
                .map(|(k, &v)| (format!("{k:?}"), v))
                .collect()
        }

        /// Bounded sample of individual violations.
        #[getter]
        fn samples(&self) -> Vec<PyViolationSample> {
            self.inner
                .samples
                .iter()
                .map(PyViolationSample::from)
                .collect()
        }

        /// Concise one-line human summary suitable for assertions and CI logs.
        fn summary(&self) -> String {
            let status = if self.inner.is_passing() {
                "PASS"
            } else {
                "FAIL"
            };
            format!(
                "[{status}] {} rows={} violations={}",
                self.inner.dataset, self.inner.rows_scanned, self.inner.violation_count
            )
        }

        /// Serializes the full report (including per-column profiles) to JSON.
        fn to_json(&self) -> PyResult<String> {
            serde_json::to_string_pretty(&self.inner)
                .map_err(|e| PyValueError::new_err(e.to_string()))
        }

        fn __repr__(&self) -> String {
            format!(
                "ValidationReport(dataset={:?}, passed={}, rows_scanned={}, violation_count={})",
                self.inner.dataset,
                self.inner.is_passing(),
                self.inner.rows_scanned,
                self.inner.violation_count
            )
        }
    }

    /// Result of single-pass contract inference exposed to Python.
    #[pyclass(name = "InferenceResult")]
    #[derive(Debug, Clone)]
    pub struct PyInferenceResult {
        inner: InferenceResult,
    }

    #[pymethods]
    impl PyInferenceResult {
        /// Total rows scanned during inference.
        #[getter]
        const fn rows_scanned(&self) -> u64 {
            self.inner.rows_scanned
        }

        /// Total bytes processed during inference.
        #[getter]
        const fn bytes_processed(&self) -> u64 {
            self.inner.bytes_processed
        }

        /// PII categories detected per column during inference.
        #[getter]
        fn detected_pii(&self) -> HashMap<String, Vec<String>> {
            self.inner
                .detected_pii
                .iter()
                .map(|(col, kinds)| {
                    (
                        col.clone(),
                        kinds.iter().map(|k| format!("{k:?}")).collect(),
                    )
                })
                .collect()
        }

        /// Serializes the inferred contract to canonical YAML.
        fn to_yaml(&self) -> PyResult<String> {
            self.inner
                .contract
                .to_yaml()
                .map_err(|e| PyValueError::new_err(e.to_string()))
        }

        /// Serializes the inferred contract to pretty JSON.
        fn to_json(&self) -> PyResult<String> {
            self.inner
                .contract
                .to_json_pretty()
                .map_err(|e| PyValueError::new_err(e.to_string()))
        }
    }

    #[derive(Clone, Copy)]
    enum Format {
        Csv,
        Jsonl,
        Parquet,
    }

    fn resolve_format(path: Option<&Path>, explicit: Option<&str>) -> PyResult<Format> {
        if let Some(fmt) = explicit {
            return match fmt.to_ascii_lowercase().as_str() {
                "csv" => Ok(Format::Csv),
                "jsonl" | "ndjson" => Ok(Format::Jsonl),
                "parquet" | "pq" => Ok(Format::Parquet),
                other => Err(PyValueError::new_err(format!(
                    "unsupported format '{other}'; expected 'csv', 'jsonl', or 'parquet'"
                ))),
            };
        }
        let ext = path
            .and_then(|p| p.extension())
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("csv") => Ok(Format::Csv),
            Some("jsonl" | "ndjson") => Ok(Format::Jsonl),
            Some("parquet" | "pq") => Ok(Format::Parquet),
            Some(other) => Err(PyValueError::new_err(format!(
                "unsupported file extension '.{other}'; pass format='csv', 'jsonl', or 'parquet'"
            ))),
            None => Err(PyValueError::new_err(
                "cannot infer format without extension; pass format='csv', 'jsonl', or 'parquet'",
            )),
        }
    }

    fn load_contract(contract_path: &str) -> PyResult<DataContract> {
        let path = Path::new(contract_path);
        let raw = fs::read_to_string(path)
            .map_err(|e| PyIOError::new_err(format!("failed to read contract: {e}")))?;
        let is_json = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        let res = if is_json {
            DataContract::from_json(&raw)
        } else {
            DataContract::from_yaml(&raw)
        };
        res.map_err(|e| PyValueError::new_err(e.to_string()))
    }

    /// Validates a CSV or JSONL file on disk against a YAML/JSON contract file.
    #[pyfunction]
    #[pyo3(signature = (data_path, contract_path, format=None, max_samples=1_000, max_unique_keys=1_000_000))]
    fn validate(
        data_path: &str,
        contract_path: &str,
        format: Option<&str>,
        max_samples: usize,
        max_unique_keys: usize,
    ) -> PyResult<PyValidationReport> {
        let path = Path::new(data_path);
        let fmt = resolve_format(Some(path), format)?;
        let contract = load_contract(contract_path)?;
        let file = File::open(path)
            .map_err(|e| PyIOError::new_err(format!("failed to open dataset: {e}")))?;
        let config = ValidationConfig {
            max_violation_samples: max_samples,
            max_unique_keys,
            ..ValidationConfig::default()
        };

        let report = match fmt {
            Format::Csv => validate_csv_reader(BufReader::new(file), &contract, config),
            Format::Jsonl => validate_jsonl_reader(BufReader::new(file), &contract, config),
            Format::Parquet => validate_parquet_reader(file, &contract, config),
        }
        .map_err(|e| PyValueError::new_err(e.to_string()))?;

        Ok(PyValidationReport { inner: report })
    }

    /// Validates in-memory CSV or JSONL text against a YAML contract string.
    #[pyfunction]
    #[pyo3(signature = (data, contract_yaml, format="csv", max_samples=1_000, max_unique_keys=1_000_000))]
    fn validate_str(
        data: &str,
        contract_yaml: &str,
        format: &str,
        max_samples: usize,
        max_unique_keys: usize,
    ) -> PyResult<PyValidationReport> {
        let fmt = resolve_format(None, Some(format))?;
        let contract = DataContract::from_yaml(contract_yaml)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let config = ValidationConfig {
            max_violation_samples: max_samples,
            max_unique_keys,
            ..ValidationConfig::default()
        };

        let report = match fmt {
            Format::Csv => validate_csv_reader(Cursor::new(data.as_bytes()), &contract, config),
            Format::Jsonl => validate_jsonl_reader(Cursor::new(data.as_bytes()), &contract, config),
            Format::Parquet => {
                return Err(PyValueError::new_err(
                    "Parquet is a binary format; pass a file path to validate()",
                ));
            }
        }
        .map_err(|e| PyValueError::new_err(e.to_string()))?;

        Ok(PyValidationReport { inner: report })
    }

    /// Infers a declarative data contract from a CSV or JSONL file in one streaming pass.
    #[pyfunction]
    #[pyo3(signature = (data_path, dataset=None, format=None, forbid_detected_pii=false))]
    fn infer(
        data_path: &str,
        dataset: Option<&str>,
        format: Option<&str>,
        forbid_detected_pii: bool,
    ) -> PyResult<PyInferenceResult> {
        let path = Path::new(data_path);
        let fmt = resolve_format(Some(path), format)?;
        let dataset_name = dataset
            .map(str::to_string)
            .or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "dataset".to_string());
        let file = File::open(path)
            .map_err(|e| PyIOError::new_err(format!("failed to open dataset: {e}")))?;
        let config = InferConfig {
            forbid_detected_pii,
            ..InferConfig::default()
        };

        let result = match fmt {
            Format::Csv => infer_csv_reader(BufReader::new(file), dataset_name, config),
            Format::Jsonl => infer_jsonl_reader(BufReader::new(file), dataset_name, config),
            Format::Parquet => infer_parquet_reader(file, dataset_name, config),
        }
        .map_err(|e| PyValueError::new_err(e.to_string()))?;

        Ok(PyInferenceResult { inner: result })
    }

    /// Infers a declarative data contract from in-memory CSV or JSONL text.
    #[pyfunction]
    #[pyo3(signature = (data, dataset="dataset", format="csv", forbid_detected_pii=false))]
    fn infer_str(
        data: &str,
        dataset: &str,
        format: &str,
        forbid_detected_pii: bool,
    ) -> PyResult<PyInferenceResult> {
        let fmt = resolve_format(None, Some(format))?;
        let config = InferConfig {
            forbid_detected_pii,
            ..InferConfig::default()
        };

        let result = match fmt {
            Format::Csv => infer_csv_reader(Cursor::new(data.as_bytes()), dataset, config),
            Format::Jsonl => infer_jsonl_reader(Cursor::new(data.as_bytes()), dataset, config),
            Format::Parquet => {
                return Err(PyValueError::new_err(
                    "Parquet is a binary format; pass a file path to infer()",
                ));
            }
        }
        .map_err(|e| PyValueError::new_err(e.to_string()))?;

        Ok(PyInferenceResult { inner: result })
    }

    /// Returns the underlying `rowpact-core` version string.
    #[pyfunction]
    fn engine_version() -> &'static str {
        core_version()
    }

    /// Native Python module entrypoint (`import rowpact`).
    #[pymodule]
    #[pyo3(name = "rowpact")]
    pub fn rowpact_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add_class::<PyValidationReport>()?;
        m.add_class::<PyViolationSample>()?;
        m.add_class::<PyInferenceResult>()?;
        m.add_function(wrap_pyfunction!(validate, m)?)?;
        m.add_function(wrap_pyfunction!(validate_str, m)?)?;
        m.add_function(wrap_pyfunction!(infer, m)?)?;
        m.add_function(wrap_pyfunction!(infer_str, m)?)?;
        m.add_function(wrap_pyfunction!(engine_version, m)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::python_engine_version;

    #[test]
    fn exposes_core_version() {
        assert_eq!(python_engine_version(), rowpact_core::engine_version());
    }
}
