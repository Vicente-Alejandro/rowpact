//! Zero-per-row-allocation streaming CSV reader backed by `csv::ByteRecord` reuse.

use std::io::Read;

use csv::{ByteRecord, ReaderBuilder};

use crate::contract::{DataContract, ValidationConfig};
use crate::error::{Result, RowpactError};
use crate::reader::CountingReader;
use crate::report::ValidationReport;
use crate::validator::StreamingValidator;

/// Validates a CSV stream against `contract` in a single bounded-memory pass.
///
/// Reuses one `csv::ByteRecord` buffer across the entire stream so heap usage stays
/// constant (`O(1)`) relative to file size.
///
/// # Errors
///
/// Returns [`RowpactError::EmptyDataset`] if the stream has no header row, or
/// [`RowpactError::Csv`] / [`RowpactError::InvalidContract`] on framing or contract errors.
pub fn validate_csv_reader<R: Read>(
    reader: R,
    contract: &DataContract,
    config: ValidationConfig,
) -> Result<ValidationReport> {
    let mut validator = StreamingValidator::new(contract, config)?;
    let counting = CountingReader::new(reader);
    let mut csv_reader = ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(counting);

    let header_record = csv_reader.byte_headers()?.clone();
    if header_record.is_empty() {
        return Err(RowpactError::EmptyDataset(
            "CSV stream contains no header row".to_string(),
        ));
    }

    let header_strings: Vec<String> = header_record
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            std::str::from_utf8(raw)
                .map(str::trim)
                .map_or_else(|_| format!("__invalid_header_{i}"), str::to_string)
        })
        .collect();
    let header_refs: Vec<&str> = header_strings.iter().map(String::as_str).collect();
    let col_mapping = validator.bind_headers(&header_refs);

    let mut record = ByteRecord::new();
    while csv_reader.read_byte_record(&mut record)? {
        let row_num = validator.next_row();
        for (csv_idx, target_col) in col_mapping.iter().enumerate() {
            let Some(col_idx) = *target_col else {
                continue;
            };
            match record.get(csv_idx) {
                Some(raw_bytes) => validator.validate_raw_bytes(col_idx, raw_bytes, row_num),
                None => validator.validate_null(col_idx, row_num),
            }
        }
    }

    let bytes_processed = csv_reader.into_inner().bytes_read();
    Ok(validator.finish(bytes_processed))
}
