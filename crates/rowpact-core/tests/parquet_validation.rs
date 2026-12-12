//! End-to-end streaming Parquet validation and inference integration tests.

#![cfg(feature = "parquet")]

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use arrow_array::{Float64Array, Int64Array, RecordBatch, StringArray};
use arrow_schema::{DataType as ArrowDataType, Field, Schema};
use parquet::arrow::ArrowWriter;
use rowpact_core::{
    DataContract, DataType, InferConfig, PiiKind, RuleKind, ValidationConfig, infer_parquet_reader,
    validate_parquet_reader,
};

fn temp_parquet_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("rowpact_pq_{label}_{nanos}.parquet"))
}

fn write_sample_parquet(path: &PathBuf) {
    let schema = Arc::new(Schema::new(vec![
        Field::new("id", ArrowDataType::Int64, false),
        Field::new("amount_usd", ArrowDataType::Float64, false),
        Field::new("currency", ArrowDataType::Utf8, false),
        Field::new("note", ArrowDataType::Utf8, true),
    ]));

    let batch = RecordBatch::try_new(
        Arc::clone(&schema),
        vec![
            Arc::new(Int64Array::from(vec![1, 2, 1])),
            Arc::new(Float64Array::from(vec![42.50, -7.25, 19.00])),
            Arc::new(StringArray::from(vec!["USD", "ARS", "CLP"])),
            Arc::new(StringArray::from(vec![
                Some("settled"),
                Some("reach ops@example.com"),
                None,
            ])),
        ],
    )
    .expect("valid arrow RecordBatch");

    let file = File::create(path).expect("create parquet file");
    let mut writer = ArrowWriter::try_new(file, schema, None).expect("init ArrowWriter");
    writer.write(&batch).expect("write batch");
    writer.close().expect("close parquet writer");
}

#[test]
fn validates_parquet_footer_schema_and_streaming_row_groups() {
    let path = temp_parquet_path("validate");
    write_sample_parquet(&path);

    let contract = DataContract::from_yaml(
        r"
version: 1
dataset: parquet_fintech
strict_columns: true
rules:
  id: { type: i64, nullable: false, unique: true }
  amount_usd: { type: f64, nullable: false, min: 0.0 }
  currency: { type: string, nullable: false, enum: [USD, CLP, EUR] }
  note: { type: string, nullable: true, forbid_pii: [email] }
",
    )
    .expect("valid contract");

    let file = File::open(&path).expect("open parquet");
    let report = validate_parquet_reader(file, &contract, ValidationConfig::default())
        .expect("parquet validation succeeds");

    assert_eq!(report.rows_scanned, 3);
    assert!(report.bytes_processed > 0);
    assert!(!report.is_passing());
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::Uniqueness),
        Some(&1)
    );
    assert_eq!(report.violations_by_rule.get(&RuleKind::Range), Some(&1));
    assert_eq!(report.violations_by_rule.get(&RuleKind::Enum), Some(&1));
    assert_eq!(report.violations_by_rule.get(&RuleKind::PiiLeak), Some(&1));

    let _ = fs::remove_file(&path);
}

#[test]
fn infers_parquet_contract_and_passes_round_trip_validation() {
    let path = temp_parquet_path("infer");
    write_sample_parquet(&path);

    let file = File::open(&path).expect("open parquet");
    let inferred = infer_parquet_reader(file, "parquet_inferred", InferConfig::default())
        .expect("parquet inference succeeds");

    assert_eq!(inferred.rows_scanned, 3);
    assert_eq!(inferred.contract.rules["id"].data_type, DataType::I64);
    assert_eq!(
        inferred.contract.rules["amount_usd"].data_type,
        DataType::F64
    );
    assert_eq!(inferred.contract.rules["amount_usd"].min, Some(-7.25));
    assert_eq!(inferred.contract.rules["amount_usd"].max, Some(42.50));
    assert_eq!(
        inferred.detected_pii.get("note"),
        Some(&vec![PiiKind::Email])
    );

    let yaml = inferred.contract.to_yaml().expect("serialize yaml");
    let reparsed = DataContract::from_yaml(&yaml).expect("reparse yaml");
    let check_file = File::open(&path).expect("reopen parquet");
    let report = validate_parquet_reader(check_file, &reparsed, ValidationConfig::default())
        .expect("parquet round-trip validation");
    assert!(
        report.is_passing(),
        "unexpected violations: {:?}",
        report.samples
    );

    let _ = fs::remove_file(&path);
}
