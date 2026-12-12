//! Streaming Apache Parquet reader performing footer schema verification and bounded
//! `RecordBatch` row-group validation/inference via `arrow-rs` and `parquet`.

use std::fmt::Write as _;

use arrow_array::Array;
use arrow_cast::display::{ArrayFormatter, FormatOptions};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::file::reader::ChunkReader;

use crate::contract::{DataContract, ValidationConfig};
use crate::error::{Result, RowpactError};
use crate::infer::{ColumnInferrer, InferConfig, InferenceResult, build_inference_result};
use crate::report::ValidationReport;
use crate::validator::StreamingValidator;

/// Bounded number of rows decoded per `RecordBatch` to keep peak RSS well below budget.
const PARQUET_BATCH_SIZE: usize = 8_192;

/// Validates a Parquet source (`std::fs::File`, `bytes::Bytes`, etc.) against `contract`.
///
/// First inspects the Parquet footer schema to detect missing or unexpected columns, then
/// streams `RecordBatch`es of at most 8,192 rows without materializing the full file.
///
/// # Errors
///
/// Returns [`RowpactError::Parquet`] if Parquet metadata or row-group decoding fails,
/// [`RowpactError::EmptyDataset`] if the schema has zero columns, or
/// [`RowpactError::InvalidContract`] / [`RowpactError::InvalidRegex`] on contract errors.
pub fn validate_parquet_reader<R: ChunkReader + 'static>(
    reader: R,
    contract: &DataContract,
    config: ValidationConfig,
) -> Result<ValidationReport> {
    let mut validator = StreamingValidator::new(contract, config)?;
    let bytes_processed = reader.len();

    let builder = ParquetRecordBatchReaderBuilder::try_new(reader)
        .map_err(|e| RowpactError::Parquet(e.to_string()))?;

    let schema = builder.schema();
    if schema.fields().is_empty() {
        return Err(RowpactError::EmptyDataset(
            "Parquet schema contains no columns".to_string(),
        ));
    }

    let field_names: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
    let col_mapping = validator.bind_headers(&field_names);

    let batch_reader = builder
        .with_batch_size(PARQUET_BATCH_SIZE)
        .build()
        .map_err(|e| RowpactError::Parquet(e.to_string()))?;

    let format_options = FormatOptions::default();
    let mut scratch = String::with_capacity(64);

    for batch_result in batch_reader {
        let batch = batch_result.map_err(|e| RowpactError::Parquet(e.to_string()))?;
        let num_rows = batch.num_rows();

        // Build formatters once per batch only for columns governed by the contract.
        let mut active_cols: Vec<(usize, &dyn Array, ArrayFormatter<'_>)> = Vec::new();
        for (pq_idx, target_col) in col_mapping.iter().enumerate() {
            let Some(col_idx) = *target_col else {
                continue;
            };
            let array = batch.column(pq_idx).as_ref();
            let formatter = ArrayFormatter::try_new(array, &format_options)
                .map_err(|e| RowpactError::Parquet(e.to_string()))?;
            active_cols.push((col_idx, array, formatter));
        }

        for row_idx in 0..num_rows {
            let row_num = validator.next_row();
            for (col_idx, array, formatter) in &active_cols {
                if array.is_null(row_idx) {
                    validator.validate_null(*col_idx, row_num);
                } else {
                    scratch.clear();
                    let _ = write!(scratch, "{}", formatter.value(row_idx));
                    validator.validate_text(*col_idx, &scratch, row_num);
                }
            }
        }
    }

    Ok(validator.finish(bytes_processed))
}

/// Infers a [`DataContract`] from a Parquet source in a single streaming `RecordBatch` pass.
///
/// # Errors
///
/// Returns [`RowpactError::Parquet`] on decoding errors or [`RowpactError::EmptyDataset`]
/// when the Parquet schema has no columns.
pub fn infer_parquet_reader<R: ChunkReader + 'static>(
    reader: R,
    dataset: impl Into<String>,
    config: InferConfig,
) -> Result<InferenceResult> {
    let bytes_processed = reader.len();
    let builder = ParquetRecordBatchReaderBuilder::try_new(reader)
        .map_err(|e| RowpactError::Parquet(e.to_string()))?;

    let schema = builder.schema();
    if schema.fields().is_empty() {
        return Err(RowpactError::EmptyDataset(
            "Parquet schema contains no columns".to_string(),
        ));
    }

    let mut columns: Vec<ColumnInferrer> = schema
        .fields()
        .iter()
        .map(|f| ColumnInferrer::new(f.name().clone(), config.max_unique_keys))
        .collect();

    let batch_reader = builder
        .with_batch_size(PARQUET_BATCH_SIZE)
        .build()
        .map_err(|e| RowpactError::Parquet(e.to_string()))?;

    let format_options = FormatOptions::default();
    let mut scratch = String::with_capacity(64);
    let mut rows_scanned: u64 = 0;

    for batch_result in batch_reader {
        let batch = batch_result.map_err(|e| RowpactError::Parquet(e.to_string()))?;
        let num_rows = batch.num_rows();
        rows_scanned += num_rows as u64;

        for (col_idx, col_inferrer) in columns.iter_mut().enumerate() {
            let array = batch.column(col_idx).as_ref();
            let formatter = ArrayFormatter::try_new(array, &format_options)
                .map_err(|e| RowpactError::Parquet(e.to_string()))?;

            for row_idx in 0..num_rows {
                if array.is_null(row_idx) {
                    col_inferrer.observe_null();
                } else {
                    scratch.clear();
                    let _ = write!(scratch, "{}", formatter.value(row_idx));
                    col_inferrer.observe_text(&scratch, config.max_enum_cardinality);
                }
            }
        }
    }

    build_inference_result(
        dataset.into(),
        columns,
        rows_scanned,
        bytes_processed,
        config,
    )
}
