//! Bounded-memory streaming JSONL (newline-delimited JSON) reader.

use std::io::{BufRead, BufReader, Read};

use serde_json::Value;

use crate::contract::{DataContract, ValidationConfig};
use crate::error::Result;
use crate::reader::CountingReader;
use crate::report::ValidationReport;
use crate::validator::StreamingValidator;

/// Validates a JSONL stream line by line against `contract` with bounded memory.
///
/// Reuses a single line buffer and tracks present columns per row without materializing
/// the dataset in memory. Malformed JSON lines are recorded as [`crate::report::RuleKind::MalformedRow`]
/// rather than aborting the stream.
///
/// # Errors
///
/// Returns [`crate::error::RowpactError::Io`] on underlying read failures or
/// [`crate::error::RowpactError::InvalidContract`] / [`crate::error::RowpactError::InvalidRegex`]
/// if the contract is invalid.
pub fn validate_jsonl_reader<R: Read>(
    reader: R,
    contract: &DataContract,
    config: ValidationConfig,
) -> Result<ValidationReport> {
    let mut validator = StreamingValidator::new(contract, config)?;
    let mut buf_reader = BufReader::new(CountingReader::new(reader));
    let mut line_buf = String::new();
    let mut seen_in_row = vec![false; validator.column_count()];
    let mut num_scratch = String::new();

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

        let row_num = validator.next_row();
        let parsed: serde_json::Result<Value> = serde_json::from_str(trimmed);
        let value = match parsed {
            Ok(v) => v,
            Err(err) => {
                validator.record_malformed_row(row_num, format!("invalid JSON line: {err}"));
                continue;
            }
        };

        let Some(obj) = value.as_object() else {
            validator.record_malformed_row(row_num, "JSONL record must be a JSON object");
            continue;
        };

        seen_in_row.fill(false);

        for (key, val) in obj {
            if let Some(col_idx) = validator.column_index(key) {
                seen_in_row[col_idx] = true;
                validate_json_value(&mut validator, col_idx, val, row_num, &mut num_scratch);
            } else if validator.is_strict_columns() {
                validator.record_unexpected_column(key, row_num);
            }
        }

        for (col_idx, was_seen) in seen_in_row.iter().enumerate() {
            if !was_seen {
                validator.validate_null(col_idx, row_num);
            }
        }
    }

    let bytes_processed = buf_reader.into_inner().bytes_read();
    Ok(validator.finish(bytes_processed))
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
            let text = if *b { "true" } else { "false" };
            validator.validate_text(col_idx, text, row_num);
        }
        Value::Number(n) => {
            use std::fmt::Write;
            scratch.clear();
            let _ = write!(scratch, "{n}");
            validator.validate_text(col_idx, scratch, row_num);
        }
        Value::Array(_) | Value::Object(_) => {
            scratch.clear();
            if let Ok(serialized) = serde_json::to_string(value) {
                validator.validate_text(col_idx, &serialized, row_num);
            } else {
                validator.validate_null(col_idx, row_num);
            }
        }
    }
}
