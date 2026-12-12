//! Incremental chunked streaming validators designed for browser `File.slice()` Web Workers.
//!
//! Callers push arbitrary byte chunks (e.g. 2–4 MiB slices) without loading a 500 MB file
//! into 32-bit WebAssembly linear memory. Partial lines spanning chunk boundaries are buffered
//! in a small carryover vector and stitched transparently on the next chunk.

use std::io::Cursor;

use csv::{ByteRecord, ReaderBuilder};
use serde_json::Value;

use crate::contract::{DataContract, ValidationConfig};
use crate::error::{Result, RowpactError};
use crate::report::ValidationReport;
use crate::validator::StreamingValidator;

/// Incremental CSV validator supporting arbitrary byte-boundary chunking.
pub struct CsvChunkValidator {
    validator: StreamingValidator,
    carry: Vec<u8>,
    header_bound: bool,
    col_mapping: Vec<Option<usize>>,
    record_buf: ByteRecord,
    bytes_processed: u64,
}

impl CsvChunkValidator {
    /// Creates a new incremental CSV validator for `contract`.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::InvalidContract`] or [`RowpactError::InvalidRegex`] if the
    /// contract cannot be compiled.
    pub fn new(contract: &DataContract, config: ValidationConfig) -> Result<Self> {
        Ok(Self {
            validator: StreamingValidator::new(contract, config)?,
            carry: Vec::new(),
            header_bound: false,
            col_mapping: Vec::new(),
            record_buf: ByteRecord::new(),
            bytes_processed: 0,
        })
    }

    /// Feeds the next raw byte slice into the streaming validator.
    ///
    /// Only complete RFC-4180 lines (newlines outside quoted fields) are processed immediately;
    /// any trailing incomplete line is retained until the next chunk or [`Self::finish`].
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::Csv`] if CSV framing is malformed.
    pub fn push_chunk(&mut self, chunk: &[u8]) -> Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        self.bytes_processed += chunk.len() as u64;
        self.carry.extend_from_slice(chunk);

        if let Some(split_pos) = find_last_unquoted_newline(&self.carry) {
            let split_end = split_pos + 1;
            let remainder = self.carry.split_off(split_end);
            let complete = std::mem::replace(&mut self.carry, remainder);
            self.process_complete_bytes(&complete)?;
        }

        Ok(())
    }

    /// Flushes any remaining buffered bytes and returns the final [`ValidationReport`].
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::EmptyDataset`] if no header row was ever received, or
    /// [`RowpactError::Csv`] on malformed trailing CSV framing.
    pub fn finish(mut self) -> Result<ValidationReport> {
        if !self.carry.is_empty() {
            let tail = std::mem::take(&mut self.carry);
            self.process_complete_bytes(&tail)?;
        }
        if !self.header_bound {
            return Err(RowpactError::EmptyDataset(
                "CSV stream contains no header row".to_string(),
            ));
        }
        Ok(self.validator.finish(self.bytes_processed))
    }

    fn process_complete_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut reader = ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(Cursor::new(bytes));

        while reader.read_byte_record(&mut self.record_buf)? {
            if !self.header_bound {
                if self.record_buf.is_empty() {
                    continue;
                }
                let header_strings: Vec<String> = self
                    .record_buf
                    .iter()
                    .enumerate()
                    .map(|(i, raw)| {
                        std::str::from_utf8(raw)
                            .map(str::trim)
                            .map_or_else(|_| format!("__invalid_header_{i}"), str::to_string)
                    })
                    .collect();
                let header_refs: Vec<&str> = header_strings.iter().map(String::as_str).collect();
                self.col_mapping = self.validator.bind_headers(&header_refs);
                self.header_bound = true;
                continue;
            }

            let row_num = self.validator.next_row();
            for (csv_idx, target_col) in self.col_mapping.iter().enumerate() {
                let Some(col_idx) = *target_col else {
                    continue;
                };
                match self.record_buf.get(csv_idx) {
                    Some(raw_bytes) => {
                        self.validator
                            .validate_raw_bytes(col_idx, raw_bytes, row_num);
                    }
                    None => self.validator.validate_null(col_idx, row_num),
                }
            }
        }
        Ok(())
    }
}

/// Incremental JSONL validator supporting arbitrary byte-boundary chunking.
pub struct JsonlChunkValidator {
    validator: StreamingValidator,
    carry: Vec<u8>,
    seen_in_row: Vec<bool>,
    num_scratch: String,
    bytes_processed: u64,
}

impl JsonlChunkValidator {
    /// Creates a new incremental JSONL validator for `contract`.
    ///
    /// # Errors
    ///
    /// Returns [`RowpactError::InvalidContract`] or [`RowpactError::InvalidRegex`] if the
    /// contract cannot be compiled.
    pub fn new(contract: &DataContract, config: ValidationConfig) -> Result<Self> {
        let validator = StreamingValidator::new(contract, config)?;
        let col_count = validator.column_count();
        Ok(Self {
            validator,
            carry: Vec::new(),
            seen_in_row: vec![false; col_count],
            num_scratch: String::new(),
            bytes_processed: 0,
        })
    }

    /// Feeds the next raw byte slice into the incremental JSONL validator.
    pub fn push_chunk(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        self.bytes_processed += chunk.len() as u64;
        self.carry.extend_from_slice(chunk);

        if let Some(last_nl) = self.carry.iter().rposition(|&b| b == b'\n') {
            let split_end = last_nl + 1;
            let remainder = self.carry.split_off(split_end);
            let complete = std::mem::replace(&mut self.carry, remainder);
            for raw_line in complete.split(|&b| b == b'\n') {
                self.process_line(raw_line);
            }
        }
    }

    /// Flushes any trailing line without a final newline and returns [`ValidationReport`].
    #[must_use]
    pub fn finish(mut self) -> ValidationReport {
        if !self.carry.is_empty() {
            let tail = std::mem::take(&mut self.carry);
            self.process_line(&tail);
        }
        self.validator.finish(self.bytes_processed)
    }

    fn process_line(&mut self, raw_line: &[u8]) {
        let Ok(raw_str) = std::str::from_utf8(raw_line) else {
            let row_num = self.validator.next_row();
            self.validator
                .record_malformed_row(row_num, "JSONL line contains invalid UTF-8 bytes");
            return;
        };
        let line = raw_str.trim();
        if line.is_empty() {
            return;
        }

        let row_num = self.validator.next_row();
        let value: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(err) => {
                self.validator
                    .record_malformed_row(row_num, format!("invalid JSON line: {err}"));
                return;
            }
        };
        let Some(obj) = value.as_object() else {
            self.validator
                .record_malformed_row(row_num, "JSONL record must be a JSON object");
            return;
        };

        self.seen_in_row.fill(false);

        for (key, val) in obj {
            if let Some(col_idx) = self.validator.column_index(key) {
                self.seen_in_row[col_idx] = true;
                validate_json_value(
                    &mut self.validator,
                    col_idx,
                    val,
                    row_num,
                    &mut self.num_scratch,
                );
            } else if self.validator.is_strict_columns() {
                self.validator.record_unexpected_column(key, row_num);
            }
        }

        for (col_idx, &was_seen) in self.seen_in_row.iter().enumerate() {
            if !was_seen {
                self.validator.validate_null(col_idx, row_num);
            }
        }
    }
}

fn find_last_unquoted_newline(bytes: &[u8]) -> Option<usize> {
    let mut in_quotes = false;
    let mut last_nl = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            in_quotes = !in_quotes;
        } else if b == b'\n' && !in_quotes {
            last_nl = Some(idx);
        }
    }
    last_nl
}

fn validate_json_value(
    validator: &mut StreamingValidator,
    col_idx: usize,
    value: &Value,
    row_num: u64,
    scratch: &mut String,
) {
    match value {
        Value::Null => validator.validate_null(col_idx, row_num),
        Value::String(s) => validator.validate_text(col_idx, s, row_num),
        Value::Bool(b) => {
            validator.validate_text(col_idx, if *b { "true" } else { "false" }, row_num);
        }
        Value::Number(n) => {
            use std::fmt::Write as _;
            scratch.clear();
            let _ = write!(scratch, "{n}");
            validator.validate_text(col_idx, scratch, row_num);
        }
        Value::Array(_) | Value::Object(_) => {
            if let Ok(serialized) = serde_json::to_string(value) {
                validator.validate_text(col_idx, &serialized, row_num);
            } else {
                validator.validate_null(col_idx, row_num);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{CsvChunkValidator, JsonlChunkValidator};
    use crate::contract::{DataContract, ValidationConfig};
    use crate::reader::csv_stream::validate_csv_reader;
    use crate::reader::jsonl_stream::validate_jsonl_reader;

    const CONTRACT_YAML: &str = r"
version: 1
dataset: chunked_test
rules:
  id: { type: i64, nullable: false, unique: true }
  amount: { type: f64, nullable: false, min: 0.0 }
  note: { type: string, forbid_pii: [email] }
";

    #[test]
    fn csv_chunk_validator_matches_full_stream_across_arbitrary_byte_splits() {
        let contract = DataContract::from_yaml(CONTRACT_YAML).expect("valid contract");
        let csv = concat!(
            "id,amount,note\n",
            "1,10.50,\"quoted\nmultiline note\"\n",
            "2,-3.25,reach ops@example.com\n",
            "1,42.00,café payment without trailing newline"
        );

        let expected = validate_csv_reader(
            Cursor::new(csv.as_bytes()),
            &contract,
            ValidationConfig::default(),
        )
        .expect("full csv pass");

        // Split into awkward 7-byte slices (cuts mid-UTF-8, mid-number, mid-quoted-newline)
        let mut chunked = CsvChunkValidator::new(&contract, ValidationConfig::default())
            .expect("init chunked csv");
        for slice in csv.as_bytes().chunks(7) {
            chunked.push_chunk(slice).expect("push chunk");
        }
        let actual = chunked.finish().expect("finish chunked csv");

        assert_eq!(actual, expected);
    }

    #[test]
    fn jsonl_chunk_validator_matches_full_stream_across_arbitrary_byte_splits() {
        let contract = DataContract::from_yaml(CONTRACT_YAML).expect("valid contract");
        let jsonl = concat!(
            "{\"id\": 1, \"amount\": 10.5, \"note\": \"café ok\"}\n",
            "{\"id\": 2, \"amount\": -1.0, \"note\": \"ops@example.com\"}\n",
            "{\"id\": 1, \"amount\": 5.0, \"note\": \"duplicate\"}"
        );

        let expected = validate_jsonl_reader(
            Cursor::new(jsonl.as_bytes()),
            &contract,
            ValidationConfig::default(),
        )
        .expect("full jsonl pass");

        let mut chunked = JsonlChunkValidator::new(&contract, ValidationConfig::default())
            .expect("init chunked jsonl");
        for slice in jsonl.as_bytes().chunks(11) {
            chunked.push_chunk(slice);
        }
        let actual = chunked.finish();

        assert_eq!(actual, expected);
    }
}
