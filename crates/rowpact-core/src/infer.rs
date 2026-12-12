//! Single-pass streaming schema and data-contract inference for CSV and JSONL.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read};

use csv::{ByteRecord, ReaderBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::CONTRACT_SPEC_VERSION;
use crate::contract::{ColumnRule, DataContract, DataType, PiiKind};
use crate::error::{Result, RowpactError};
use crate::pii::detect_all_pii;
use crate::reader::CountingReader;
use crate::stats::{BoundedUniqueTracker, UniqueOutcome, WelfordStats};
use crate::validator::{is_valid_iso_date, is_valid_iso_timestamp, is_valid_uuid};

/// Tunable bounds controlling automatic contract inference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InferConfig {
    /// Maximum number of distinct string values eligible for `enum` inference.
    pub max_enum_cardinality: usize,
    /// Maximum number of unique fingerprints tracked per column during inference.
    pub max_unique_keys: usize,
    /// When `true`, any PII kinds observed during inference are added to `forbid_pii`
    /// so subsequent runs gate against leaks. Defaults to `false` so inferred contracts
    /// pass round-trip validation on the source sample while still surfacing warnings.
    pub forbid_detected_pii: bool,
}

impl Default for InferConfig {
    fn default() -> Self {
        Self {
            max_enum_cardinality: 12,
            max_unique_keys: 250_000,
            forbid_detected_pii: false,
        }
    }
}

/// Output of single-pass contract inference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InferenceResult {
    /// Inferred declarative [`DataContract`], ready to serialize to YAML or JSON.
    pub contract: DataContract,
    /// Total number of rows scanned during inference.
    pub rows_scanned: u64,
    /// Total bytes consumed from the input stream.
    pub bytes_processed: u64,
    /// PII categories detected per column during the inference pass.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub detected_pii: BTreeMap<String, Vec<PiiKind>>,
}

const TYPE_I64: u8 = 1 << 0;
const TYPE_F64: u8 = 1 << 1;
const TYPE_BOOL: u8 = 1 << 2;
const TYPE_UUID: u8 = 1 << 3;
const TYPE_DATE: u8 = 1 << 4;
const TYPE_TIMESTAMP: u8 = 1 << 5;
const TYPE_ALL: u8 = TYPE_I64 | TYPE_F64 | TYPE_BOOL | TYPE_UUID | TYPE_DATE | TYPE_TIMESTAMP;

pub(crate) struct ColumnInferrer {
    name: String,
    total_count: u64,
    null_count: u64,
    non_null_count: u64,
    type_mask: u8,
    stats: WelfordStats,
    distinct_strings: BTreeSet<String>,
    enum_overflowed: bool,
    unique_tracker: BoundedUniqueTracker,
    has_duplicates: bool,
    pii_seen: BTreeSet<PiiKind>,
}

impl ColumnInferrer {
    pub(crate) fn new(name: String, max_unique_keys: usize) -> Self {
        Self {
            name,
            total_count: 0,
            null_count: 0,
            non_null_count: 0,
            type_mask: TYPE_ALL,
            stats: WelfordStats::new(),
            distinct_strings: BTreeSet::new(),
            enum_overflowed: false,
            unique_tracker: BoundedUniqueTracker::new(max_unique_keys),
            has_duplicates: false,
            pii_seen: BTreeSet::new(),
        }
    }

    const fn has_type(&self, flag: u8) -> bool {
        (self.type_mask & flag) != 0
    }

    const fn clear_type(&mut self, flag: u8) {
        self.type_mask &= !flag;
    }

    pub(crate) fn observe_null(&mut self) {
        self.total_count += 1;
        self.null_count += 1;
    }

    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn observe_text(&mut self, raw_text: &str, max_enum_cardinality: usize) {
        let text = raw_text.trim();
        if text.is_empty() {
            self.observe_null();
            return;
        }

        self.total_count += 1;
        self.non_null_count += 1;

        if self.has_type(TYPE_UUID) && !is_valid_uuid(text) {
            self.clear_type(TYPE_UUID);
        }
        if self.has_type(TYPE_DATE) && !is_valid_iso_date(text) {
            self.clear_type(TYPE_DATE);
        }
        if self.has_type(TYPE_TIMESTAMP) && !is_valid_iso_timestamp(text) {
            self.clear_type(TYPE_TIMESTAMP);
        }
        if self.has_type(TYPE_BOOL)
            && !matches!(
                text,
                "true" | "false" | "TRUE" | "FALSE" | "True" | "False" | "1" | "0"
            )
        {
            self.clear_type(TYPE_BOOL);
        }

        if self.has_type(TYPE_I64) {
            if let Ok(n) = text.parse::<i64>() {
                self.stats.update(n as f64);
            } else {
                self.clear_type(TYPE_I64);
                if self.has_type(TYPE_F64) {
                    if let Some(f) = text.parse::<f64>().ok().filter(|v| v.is_finite()) {
                        self.stats.update(f);
                    } else {
                        self.clear_type(TYPE_F64);
                    }
                }
            }
        } else if self.has_type(TYPE_F64) {
            if let Some(f) = text.parse::<f64>().ok().filter(|v| v.is_finite()) {
                self.stats.update(f);
            } else {
                self.clear_type(TYPE_F64);
            }
        }

        if !self.enum_overflowed && !self.distinct_strings.contains(text) {
            if self.distinct_strings.len() < max_enum_cardinality {
                self.distinct_strings.insert(text.to_string());
            } else {
                self.enum_overflowed = true;
                self.distinct_strings.clear();
            }
        }

        if !self.has_duplicates {
            match self.unique_tracker.observe(text.as_bytes()) {
                UniqueOutcome::Duplicate => self.has_duplicates = true,
                UniqueOutcome::Unique | UniqueOutcome::Saturated => {}
            }
        }

        for kind in detect_all_pii(text) {
            self.pii_seen.insert(kind);
        }
    }

    fn finalize(self, config: InferConfig) -> (String, ColumnRule, Vec<PiiKind>) {
        let data_type = if self.non_null_count == 0 {
            DataType::String
        } else if self.has_type(TYPE_UUID) {
            DataType::Uuid
        } else if self.has_type(TYPE_DATE) {
            DataType::Date
        } else if self.has_type(TYPE_TIMESTAMP) {
            DataType::Timestamp
        } else if self.has_type(TYPE_BOOL) {
            DataType::Bool
        } else if self.has_type(TYPE_I64) {
            DataType::I64
        } else if self.has_type(TYPE_F64) {
            DataType::F64
        } else {
            DataType::String
        };

        let mut rule = ColumnRule::new(data_type);
        rule.nullable = self.null_count > 0 || self.non_null_count == 0;

        if matches!(data_type, DataType::I64 | DataType::F64) {
            rule.min = self.stats.min();
            rule.max = self.stats.max();
        }

        if data_type == DataType::String
            && !self.enum_overflowed
            && self.non_null_count >= 10
            && self.distinct_strings.len() >= 2
            && (self.distinct_strings.len() as u64) * 4 <= self.non_null_count
        {
            rule.allowed_values = Some(self.distinct_strings.into_iter().collect());
        }

        if data_type == DataType::Uuid
            && !rule.nullable
            && self.non_null_count >= 2
            && !self.has_duplicates
            && !self.unique_tracker.is_saturated()
        {
            rule.unique = true;
        }

        let detected_pii: Vec<PiiKind> = self.pii_seen.into_iter().collect();
        if config.forbid_detected_pii && !detected_pii.is_empty() {
            rule.forbid_pii.clone_from(&detected_pii);
        }

        (self.name, rule, detected_pii)
    }
}

/// Infers a [`DataContract`] from a CSV stream in a single bounded-memory pass.
///
/// # Errors
///
/// Returns [`RowpactError::EmptyDataset`] if no header row exists, or [`RowpactError::Csv`] on
/// malformed CSV framing.
pub fn infer_csv_reader<R: Read>(
    reader: R,
    dataset: impl Into<String>,
    config: InferConfig,
) -> Result<InferenceResult> {
    let counting = CountingReader::new(reader);
    let mut csv_reader = ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(counting);

    let headers = csv_reader.byte_headers()?.clone();
    if headers.is_empty() {
        return Err(RowpactError::EmptyDataset(
            "CSV stream contains no header row".to_string(),
        ));
    }

    let mut columns: Vec<ColumnInferrer> = headers
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            let name = std::str::from_utf8(raw)
                .map(str::trim)
                .map_or_else(|_| format!("column_{i}"), str::to_string);
            ColumnInferrer::new(name, config.max_unique_keys)
        })
        .collect();

    let mut record = ByteRecord::new();
    let mut rows_scanned: u64 = 0;

    while csv_reader.read_byte_record(&mut record)? {
        rows_scanned += 1;
        for (idx, col) in columns.iter_mut().enumerate() {
            match record.get(idx) {
                Some(raw) if !raw.is_empty() => {
                    if let Ok(text) = std::str::from_utf8(raw) {
                        col.observe_text(text, config.max_enum_cardinality);
                    } else {
                        col.type_mask = 0;
                        col.total_count += 1;
                        col.non_null_count += 1;
                    }
                }
                _ => col.observe_null(),
            }
        }
    }

    let bytes_processed = csv_reader.into_inner().bytes_read();
    build_inference_result(
        dataset.into(),
        columns,
        rows_scanned,
        bytes_processed,
        config,
    )
}

/// Infers a [`DataContract`] from a JSONL stream in a single bounded-memory pass.
///
/// # Errors
///
/// Returns [`RowpactError::EmptyDataset`] if no valid JSON object rows exist, or
/// [`RowpactError::Io`] on underlying read errors.
pub fn infer_jsonl_reader<R: Read>(
    reader: R,
    dataset: impl Into<String>,
    config: InferConfig,
) -> Result<InferenceResult> {
    let mut buf_reader = BufReader::new(CountingReader::new(reader));
    let mut line_buf = String::new();
    let mut scratch = String::new();
    let mut columns: BTreeMap<String, ColumnInferrer> = BTreeMap::new();
    let mut rows_scanned: u64 = 0;

    loop {
        line_buf.clear();
        let bytes = buf_reader.read_line(&mut line_buf)?;
        if bytes == 0 {
            break;
        }
        let trimmed = line_buf.trim();
        if trimmed.is_empty() {
            continue;
        }

        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        rows_scanned += 1;

        for key in obj.keys() {
            if !columns.contains_key(key) {
                let mut col = ColumnInferrer::new(key.clone(), config.max_unique_keys);
                // Backfill nulls for rows already scanned before this key appeared.
                for _ in 1..rows_scanned {
                    col.observe_null();
                }
                columns.insert(key.clone(), col);
            }
        }

        for (col_name, col) in &mut columns {
            match obj.get(col_name) {
                None | Some(Value::Null) => col.observe_null(),
                Some(Value::String(s)) => col.observe_text(s, config.max_enum_cardinality),
                Some(Value::Bool(b)) => {
                    col.observe_text(
                        if *b { "true" } else { "false" },
                        config.max_enum_cardinality,
                    );
                }
                Some(Value::Number(n)) => {
                    use std::fmt::Write;
                    scratch.clear();
                    let _ = write!(scratch, "{n}");
                    col.observe_text(&scratch, config.max_enum_cardinality);
                }
                Some(other) => {
                    if let Ok(serialized) = serde_json::to_string(other) {
                        col.observe_text(&serialized, config.max_enum_cardinality);
                    } else {
                        col.observe_null();
                    }
                }
            }
        }
    }

    if rows_scanned == 0 || columns.is_empty() {
        return Err(RowpactError::EmptyDataset(
            "JSONL stream contains no valid JSON object records".to_string(),
        ));
    }

    let bytes_processed = buf_reader.into_inner().bytes_read();
    build_inference_result(
        dataset.into(),
        columns.into_values().collect(),
        rows_scanned,
        bytes_processed,
        config,
    )
}

pub(crate) fn build_inference_result(
    dataset: String,
    columns: Vec<ColumnInferrer>,
    rows_scanned: u64,
    bytes_processed: u64,
    config: InferConfig,
) -> Result<InferenceResult> {
    let mut rules = BTreeMap::new();
    let mut detected_pii = BTreeMap::new();

    for col in columns {
        let (name, rule, pii) = col.finalize(config);
        if !pii.is_empty() {
            detected_pii.insert(name.clone(), pii);
        }
        rules.insert(name, rule);
    }

    let contract = DataContract {
        version: CONTRACT_SPEC_VERSION,
        dataset,
        strict_columns: false,
        rules,
    };
    contract.validate_semantics()?;

    Ok(InferenceResult {
        contract,
        rows_scanned,
        bytes_processed,
        detected_pii,
    })
}
