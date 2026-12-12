//! WebAssembly boundary crate exposing `rowpact-core` to browser Web Workers.

#![allow(unsafe_code)]

use std::io::Cursor;

use rowpact_core::{
    CsvChunkValidator, DataContract, InferConfig, JsonlChunkValidator, ValidationConfig,
    infer_csv_reader, infer_jsonl_reader, validate_csv_reader, validate_jsonl_reader,
};
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// Returns the underlying `rowpact-core` version string for browser diagnostics.
#[wasm_bindgen]
#[must_use]
pub fn wasm_engine_version() -> String {
    rowpact_core::engine_version().to_string()
}

/// Incremental streaming CSV validator for browser `File.slice()` Web Workers.
#[wasm_bindgen]
pub struct WasmCsvStreamValidator {
    inner: Option<CsvChunkValidator>,
}

#[wasm_bindgen]
impl WasmCsvStreamValidator {
    /// Compiles a YAML data contract into an incremental streaming CSV validator.
    ///
    /// # Errors
    ///
    /// Throws a JS string error if the YAML contract or any regex rule is invalid.
    #[wasm_bindgen(constructor)]
    pub fn new(contract_yaml: &str) -> Result<Self, JsValue> {
        let contract = DataContract::from_yaml(contract_yaml).map_err(js_err)?;
        let inner =
            CsvChunkValidator::new(&contract, ValidationConfig::default()).map_err(js_err)?;
        Ok(Self { inner: Some(inner) })
    }

    /// Feeds the next raw byte slice (e.g. from `File.slice().arrayBuffer()`) into the stream.
    ///
    /// # Errors
    ///
    /// Throws a JS string error if the validator was already finished or framing fails.
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<(), JsValue> {
        let validator = self
            .inner
            .as_mut()
            .ok_or_else(|| JsValue::from_str("validator has already been finalized"))?;
        validator.push_chunk(chunk).map_err(js_err)
    }

    /// Flushes remaining buffered bytes and returns the `ValidationReport` as a JS object.
    ///
    /// # Errors
    ///
    /// Throws a JS string error if already finalized, missing headers, or serialization fails.
    pub fn finish(&mut self) -> Result<JsValue, JsValue> {
        let validator = self
            .inner
            .take()
            .ok_or_else(|| JsValue::from_str("validator has already been finalized"))?;
        let report = validator.finish().map_err(js_err)?;
        to_js_value(&report)
    }
}

/// Incremental streaming JSONL validator for browser `File.slice()` Web Workers.
#[wasm_bindgen]
pub struct WasmJsonlStreamValidator {
    inner: Option<JsonlChunkValidator>,
}

#[wasm_bindgen]
impl WasmJsonlStreamValidator {
    /// Compiles a YAML data contract into an incremental streaming JSONL validator.
    ///
    /// # Errors
    ///
    /// Throws a JS string error if the YAML contract or any regex rule is invalid.
    #[wasm_bindgen(constructor)]
    pub fn new(contract_yaml: &str) -> Result<Self, JsValue> {
        let contract = DataContract::from_yaml(contract_yaml).map_err(js_err)?;
        let inner =
            JsonlChunkValidator::new(&contract, ValidationConfig::default()).map_err(js_err)?;
        Ok(Self { inner: Some(inner) })
    }

    /// Feeds the next raw byte slice into the streaming JSONL validator.
    ///
    /// # Errors
    ///
    /// Throws a JS string error if the validator was already finalized.
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<(), JsValue> {
        let validator = self
            .inner
            .as_mut()
            .ok_or_else(|| JsValue::from_str("validator has already been finalized"))?;
        validator.push_chunk(chunk);
        Ok(())
    }

    /// Flushes remaining buffered bytes and returns the `ValidationReport` as a JS object.
    ///
    /// # Errors
    ///
    /// Throws a JS string error if already finalized or serialization fails.
    pub fn finish(&mut self) -> Result<JsValue, JsValue> {
        let validator = self
            .inner
            .take()
            .ok_or_else(|| JsValue::from_str("validator has already been finalized"))?;
        let report = validator.finish();
        to_js_value(&report)
    }
}

/// Validates an in-memory CSV string against a YAML contract and returns a JS report object.
///
/// # Errors
///
/// Throws a JS string error if the contract or CSV stream is invalid.
#[wasm_bindgen]
pub fn validate_csv_str(data: &str, contract_yaml: &str) -> Result<JsValue, JsValue> {
    let contract = DataContract::from_yaml(contract_yaml).map_err(js_err)?;
    let report = validate_csv_reader(
        Cursor::new(data.as_bytes()),
        &contract,
        ValidationConfig::default(),
    )
    .map_err(js_err)?;
    to_js_value(&report)
}

/// Validates an in-memory JSONL string against a YAML contract and returns a JS report object.
///
/// # Errors
///
/// Throws a JS string error if the contract is invalid.
#[wasm_bindgen]
pub fn validate_jsonl_str(data: &str, contract_yaml: &str) -> Result<JsValue, JsValue> {
    let contract = DataContract::from_yaml(contract_yaml).map_err(js_err)?;
    let report = validate_jsonl_reader(
        Cursor::new(data.as_bytes()),
        &contract,
        ValidationConfig::default(),
    )
    .map_err(js_err)?;
    to_js_value(&report)
}

#[derive(Serialize)]
struct WasmInferencePayload {
    contract_yaml: String,
    rows_scanned: u64,
    bytes_processed: u64,
    detected_pii: std::collections::BTreeMap<String, Vec<rowpact_core::PiiKind>>,
}

/// Infers a YAML contract from CSV text in a single pass and returns `{ contract_yaml, rows_scanned, bytes_processed, detected_pii }`.
///
/// # Errors
///
/// Throws a JS string error if the dataset is empty or malformed.
#[wasm_bindgen]
pub fn infer_csv_str(
    data: &str,
    dataset: &str,
    forbid_detected_pii: bool,
) -> Result<JsValue, JsValue> {
    let config = InferConfig {
        forbid_detected_pii,
        ..InferConfig::default()
    };
    let res = infer_csv_reader(Cursor::new(data.as_bytes()), dataset, config).map_err(js_err)?;
    let payload = WasmInferencePayload {
        contract_yaml: res.contract.to_yaml().map_err(js_err)?,
        rows_scanned: res.rows_scanned,
        bytes_processed: res.bytes_processed,
        detected_pii: res.detected_pii,
    };
    to_js_value(&payload)
}

/// Infers a YAML contract from JSONL text in a single pass and returns `{ contract_yaml, rows_scanned, bytes_processed, detected_pii }`.
///
/// # Errors
///
/// Throws a JS string error if the dataset contains no valid JSON objects.
#[wasm_bindgen]
pub fn infer_jsonl_str(
    data: &str,
    dataset: &str,
    forbid_detected_pii: bool,
) -> Result<JsValue, JsValue> {
    let config = InferConfig {
        forbid_detected_pii,
        ..InferConfig::default()
    };
    let res = infer_jsonl_reader(Cursor::new(data.as_bytes()), dataset, config).map_err(js_err)?;
    let payload = WasmInferencePayload {
        contract_yaml: res.contract.to_yaml().map_err(js_err)?,
        rows_scanned: res.rows_scanned,
        bytes_processed: res.bytes_processed,
        detected_pii: res.detected_pii,
    };
    to_js_value(&payload)
}

fn js_err(err: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&err.to_string())
}

fn to_js_value<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    serde_wasm_bindgen::to_value(value).map_err(js_err)
}

#[cfg(test)]
mod tests {
    use super::wasm_engine_version;

    #[test]
    fn exposes_core_version() {
        assert_eq!(wasm_engine_version(), rowpact_core::engine_version());
    }
}
