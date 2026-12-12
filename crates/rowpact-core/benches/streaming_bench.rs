//! Criterion throughput benchmarks for streaming CSV and JSONL validation.

use std::fmt::Write as _;
use std::hint::black_box;
use std::io::Cursor;
use std::time::Duration;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use rowpact_core::{DataContract, ValidationConfig, validate_csv_reader, validate_jsonl_reader};

const BENCH_CONTRACT_YAML: &str = r"
version: 1
dataset: bench_fintech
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

#[allow(clippy::cast_precision_loss)]
fn generate_csv_dataset(rows: usize) -> Vec<u8> {
    let currencies = ["USD", "CLP", "EUR"];
    let mut out = String::with_capacity(rows * 90);
    out.push_str("transaction_id,amount_usd,currency,event_date,customer_note\n");
    for i in 0..rows {
        let cur = currencies[i % currencies.len()];
        let amount = 50.0 + ((i % 200) as f64) * 0.5;
        let note = if i % 1000 == 0 {
            "user leaked alice@example.cl"
        } else {
            "settled standard invoice"
        };
        let _ = writeln!(
            out,
            "550e8400-e29b-41d4-a716-{i:012x},{amount:.2},{cur},2026-12-01,{note}"
        );
    }
    out.into_bytes()
}

#[allow(clippy::cast_precision_loss)]
fn generate_jsonl_dataset(rows: usize) -> Vec<u8> {
    let currencies = ["USD", "CLP", "EUR"];
    let mut out = String::with_capacity(rows * 150);
    for i in 0..rows {
        let cur = currencies[i % currencies.len()];
        let amount = 50.0 + ((i % 200) as f64) * 0.5;
        let note = if i % 1000 == 0 {
            "user leaked alice@example.cl"
        } else {
            "settled standard invoice"
        };
        let _ = writeln!(
            out,
            "{{\"transaction_id\":\"550e8400-e29b-41d4-a716-{i:012x}\",\"amount_usd\":{amount:.2},\"currency\":\"{cur}\",\"event_date\":\"2026-12-01\",\"customer_note\":\"{note}\"}}"
        );
    }
    out.into_bytes()
}

fn bench_streaming_validation(c: &mut Criterion) {
    let contract = DataContract::from_yaml(BENCH_CONTRACT_YAML).expect("valid bench contract");
    let config = ValidationConfig::default();

    let csv_bytes = generate_csv_dataset(100_000);
    let mut csv_group = c.benchmark_group("streaming_csv_100k");
    csv_group.sample_size(10);
    csv_group.measurement_time(Duration::from_secs(6));
    csv_group.throughput(Throughput::Bytes(csv_bytes.len() as u64));
    csv_group.bench_function("validate_7_rules_with_pii", |b| {
        b.iter(|| {
            let report = validate_csv_reader(Cursor::new(black_box(&csv_bytes)), &contract, config)
                .expect("csv bench passes");
            black_box(report.violation_count)
        });
    });
    csv_group.finish();

    let jsonl_bytes = generate_jsonl_dataset(50_000);
    let mut jsonl_group = c.benchmark_group("streaming_jsonl_50k");
    jsonl_group.sample_size(10);
    jsonl_group.measurement_time(Duration::from_secs(6));
    jsonl_group.throughput(Throughput::Bytes(jsonl_bytes.len() as u64));
    jsonl_group.bench_function("validate_7_rules_with_pii", |b| {
        b.iter(|| {
            let report =
                validate_jsonl_reader(Cursor::new(black_box(&jsonl_bytes)), &contract, config)
                    .expect("jsonl bench passes");
            black_box(report.violation_count)
        });
    });
    jsonl_group.finish();
}

criterion_group!(benches, bench_streaming_validation);
criterion_main!(benches);
