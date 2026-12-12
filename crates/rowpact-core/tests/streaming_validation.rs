//! End-to-end integration tests for streaming CSV/JSONL validation and contract inference.

use std::fmt::Write as _;
use std::io::Cursor;

use rowpact_core::{
    DataContract, DataType, InferConfig, PiiKind, RuleKind, ValidationConfig, infer_csv_reader,
    infer_jsonl_reader, validate_csv_reader, validate_jsonl_reader,
};

const FINTECH_CONTRACT_YAML: &str = r"
version: 1
dataset: fintech_transactions
strict_columns: true
rules:
  transaction_id:
    type: uuid
    nullable: false
    unique: true
  amount_usd:
    type: f64
    nullable: false
    min: 0.0
    max: 100000.0
    outlier_zscore: 4.5
  currency:
    type: string
    nullable: false
    enum: [USD, CLP, EUR]
  event_date:
    type: date
    nullable: false
  customer_note:
    type: string
    nullable: true
    forbid_pii: [email, credit_card, phone, cl_rut]
";

#[test]
fn validates_clean_and_dirty_csv_across_all_seven_rules() {
    let contract = DataContract::from_yaml(FINTECH_CONTRACT_YAML).expect("valid contract");

    let mut csv = String::from("transaction_id,amount_usd,currency,event_date,customer_note\n");
    // 35 clean baseline rows to warm up Welford z-score stats (mean ~100, std ~1)
    for i in 0..35u32 {
        let amount = if i % 2 == 0 { 99.0 } else { 101.0 };
        let _ = writeln!(
            csv,
            "550e8400-e29b-41d4-a716-44665544{i:04x},{amount},USD,2026-12-01,clean payment"
        );
    }

    // Dirty row 36: duplicate UUID + negative amount (range) + invalid currency (enum) + bad date (type) + email PII
    csv.push_str(
        "550e8400-e29b-41d4-a716-446655440000,-5.0,ARS,2026-02-29,reach alice@example.cl\n",
    );
    // Dirty row 37: null UUID + extreme outlier (amount 50000 within max but z >> 4.5) + Chilean RUT PII
    csv.push_str(",50000.0,CLP,2026-12-02,RUT 12.345.678-5 verified\n");
    // Dirty row 38: valid UUID + clean amount + Luhn credit card leak
    csv.push_str(
        "550e8400-e29b-41d4-a716-44665544ffff,100.0,EUR,2026-12-03,card 4242-4242-4242-4242\n",
    );

    let report = validate_csv_reader(
        Cursor::new(csv.as_bytes()),
        &contract,
        ValidationConfig::default(),
    )
    .expect("streaming CSV validation succeeds");

    assert_eq!(report.rows_scanned, 38);
    assert!(!report.is_passing());
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::Uniqueness),
        Some(&1)
    );
    assert_eq!(report.violations_by_rule.get(&RuleKind::Range), Some(&1));
    assert_eq!(report.violations_by_rule.get(&RuleKind::Enum), Some(&1));
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::TypeMismatch),
        Some(&1)
    );
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::Nullability),
        Some(&1)
    );
    // Both row 36 (-5.0) and row 37 (50000.0) exceed z > 4.5 relative to the 100 +/- 1 baseline.
    assert_eq!(report.violations_by_rule.get(&RuleKind::Outlier), Some(&2));
    assert_eq!(report.violations_by_rule.get(&RuleKind::PiiLeak), Some(&3));

    let note_profile = &report.columns["customer_note"];
    assert_eq!(note_profile.pii_hits.get(&PiiKind::Email), Some(&1));
    assert_eq!(note_profile.pii_hits.get(&PiiKind::ClRut), Some(&1));
    assert_eq!(note_profile.pii_hits.get(&PiiKind::CreditCard), Some(&1));
}

#[test]
fn detects_schema_drift_and_handles_invalid_utf8_without_panicking() {
    let contract = DataContract::from_yaml(
        r"
version: 1
dataset: drift_test
strict_columns: true
rules:
  id: { type: i64, nullable: false }
  label: { type: string, nullable: false }
",
    )
    .expect("valid contract");

    // Missing `label`, unexpected `rogue_col`
    let csv = "id,rogue_col\n1,abc\n";
    let report = validate_csv_reader(
        Cursor::new(csv.as_bytes()),
        &contract,
        ValidationConfig::default(),
    )
    .expect("validates schema drift");

    assert_eq!(report.missing_columns, vec!["label"]);
    assert_eq!(report.unexpected_columns, vec!["rogue_col"]);
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::MissingColumn),
        Some(&1)
    );
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::UnexpectedColumn),
        Some(&1)
    );

    // Malformed UTF-8 bytes in `label` must produce TypeMismatch instead of panicking
    let mut bad_bytes = b"id,label\n1,".to_vec();
    bad_bytes.extend_from_slice(&[0xff, 0xfe, b'\n']);
    let utf8_report = validate_csv_reader(
        Cursor::new(bad_bytes),
        &contract,
        ValidationConfig::default(),
    )
    .expect("handles invalid UTF-8 cleanly");
    assert_eq!(
        utf8_report.violations_by_rule.get(&RuleKind::TypeMismatch),
        Some(&1)
    );
}

#[test]
fn enforces_bounded_memory_caps_for_uniqueness_and_samples() {
    let contract = DataContract::from_yaml(
        r"
version: 1
dataset: bounded_test
rules:
  id: { type: i64, nullable: false, unique: true, min: 100.0 }
",
    )
    .expect("valid contract");

    let mut csv = String::from("id\n");
    for i in 0..50 {
        let _ = writeln!(csv, "{i}");
    }

    let config = ValidationConfig {
        max_unique_keys: 10,
        max_violation_samples: 5,
        ..ValidationConfig::default()
    };

    let report = validate_csv_reader(Cursor::new(csv.as_bytes()), &contract, config)
        .expect("bounded validation succeeds");

    assert_eq!(report.rows_scanned, 50);
    assert_eq!(report.violation_count, 50);
    assert_eq!(report.samples.len(), 5);
    assert!(report.samples_truncated);
    assert!(report.columns["id"].uniqueness_truncated);
    assert_eq!(report.columns["id"].distinct_tracked, 10);
}

#[test]
fn validates_streaming_jsonl_including_malformed_lines_and_missing_keys() {
    let contract = DataContract::from_yaml(
        r"
version: 1
dataset: telemetry_events
strict_columns: true
rules:
  sensor_id: { type: string, nullable: false, regex: '^SEN-\d{3}$' }
  temp_c: { type: f64, nullable: false, min: -40.0, max: 120.0 }
",
    )
    .expect("valid contract");

    let jsonl = concat!(
        "{\"sensor_id\": \"SEN-001\", \"temp_c\": 24.5}\n",
        "{\"sensor_id\": \"BAD-1\", \"temp_c\": 150.0, \"extra\": 1}\n",
        "{\"sensor_id\": \"SEN-002\"}\n",
        "{broken json line\n",
    );

    let report = validate_jsonl_reader(
        Cursor::new(jsonl.as_bytes()),
        &contract,
        ValidationConfig::default(),
    )
    .expect("JSONL validation succeeds");

    assert_eq!(report.rows_scanned, 4);
    assert_eq!(report.violations_by_rule.get(&RuleKind::Regex), Some(&1));
    assert_eq!(report.violations_by_rule.get(&RuleKind::Range), Some(&1));
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::UnexpectedColumn),
        Some(&1)
    );
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::Nullability),
        Some(&1)
    );
    assert_eq!(
        report.violations_by_rule.get(&RuleKind::MalformedRow),
        Some(&1)
    );
}

#[test]
fn infers_csv_and_jsonl_contracts_and_passes_yaml_round_trip() {
    let mut csv = String::from("id,amount,currency,created_at,note\n");
    let currencies = ["USD", "CLP", "EUR"];
    for i in 0..24u32 {
        let cur = currencies[(i as usize) % currencies.len()];
        let note = if i == 5 {
            "contact ops@example.cl"
        } else {
            "ok"
        };
        let _ = writeln!(
            csv,
            "550e8400-e29b-41d4-a716-44665544{i:04x},{}.5,{cur},2026-12-01T10:00:00Z,{note}",
            10 + i
        );
    }

    let inferred = infer_csv_reader(
        Cursor::new(csv.as_bytes()),
        "inferred_fintech",
        InferConfig::default(),
    )
    .expect("CSV inference succeeds");

    assert_eq!(inferred.rows_scanned, 24);
    assert_eq!(inferred.contract.rules["id"].data_type, DataType::Uuid);
    assert!(inferred.contract.rules["id"].unique);
    assert_eq!(inferred.contract.rules["amount"].data_type, DataType::F64);
    assert_eq!(inferred.contract.rules["amount"].min, Some(10.5));
    assert_eq!(inferred.contract.rules["amount"].max, Some(33.5));
    assert_eq!(
        inferred.contract.rules["currency"].allowed_values,
        Some(vec!["CLP".into(), "EUR".into(), "USD".into()])
    );
    assert_eq!(
        inferred.contract.rules["created_at"].data_type,
        DataType::Timestamp
    );
    assert_eq!(
        inferred.detected_pii.get("note"),
        Some(&vec![PiiKind::Email])
    );

    // Round-trip: serialize inferred contract to YAML, reparse, and validate source CSV cleanly
    let yaml = inferred.contract.to_yaml().expect("serialize YAML");
    let reparsed = DataContract::from_yaml(&yaml).expect("reparse YAML");
    let report = validate_csv_reader(
        Cursor::new(csv.as_bytes()),
        &reparsed,
        ValidationConfig::default(),
    )
    .expect("round-trip validation succeeds");
    assert!(
        report.is_passing(),
        "unexpected violations: {:?}",
        report.samples
    );

    // JSONL inference round-trip
    let jsonl = concat!(
        "{\"id\": 1, \"active\": true, \"day\": \"2026-12-10\"}\n",
        "{\"id\": 2, \"active\": false, \"day\": \"2026-12-11\"}\n",
    );
    let inferred_jsonl = infer_jsonl_reader(
        Cursor::new(jsonl.as_bytes()),
        "inferred_jsonl",
        InferConfig::default(),
    )
    .expect("JSONL inference succeeds");
    assert_eq!(inferred_jsonl.contract.rules["id"].data_type, DataType::I64);
    assert_eq!(
        inferred_jsonl.contract.rules["active"].data_type,
        DataType::Bool
    );
    assert_eq!(
        inferred_jsonl.contract.rules["day"].data_type,
        DataType::Date
    );
    let jsonl_report = validate_jsonl_reader(
        Cursor::new(jsonl.as_bytes()),
        &inferred_jsonl.contract,
        ValidationConfig::default(),
    )
    .expect("JSONL round-trip succeeds");
    assert!(jsonl_report.is_passing());
}
