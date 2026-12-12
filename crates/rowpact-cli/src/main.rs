//! Command-line interface for `rowpact` data-contract validation, inference, and benchmarking.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::{Parser, Subcommand, ValueEnum};
use rowpact_core::{
    DataContract, InferConfig, ValidationConfig, ValidationReport, infer_csv_reader,
    infer_jsonl_reader, infer_parquet_reader, validate_csv_reader, validate_jsonl_reader,
    validate_parquet_reader,
};

const EXIT_PASS: u8 = 0;
const EXIT_VIOLATION: u8 = 1;
const EXIT_ERROR: u8 = 2;

#[derive(Debug, Parser)]
#[command(
    name = "rowpact",
    version,
    about = "Streaming Rust data-contract validator, profiler, and PII gatekeeper"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Validate a dataset against a YAML or JSON data contract.
    Check {
        /// Path to the input dataset file (CSV, JSONL, or Parquet).
        data: PathBuf,

        /// Path to the declarative YAML/JSON contract file.
        #[arg(short, long)]
        contract: PathBuf,

        /// Explicit input format (inferred from file extension if omitted).
        #[arg(short, long, value_enum)]
        format: Option<InputFormat>,

        /// Emit the full `ValidationReport` as JSON to stdout.
        #[arg(long)]
        json: bool,

        /// Maximum number of violation samples retained in the report.
        #[arg(long, default_value_t = 1_000)]
        max_samples: usize,

        /// Maximum number of distinct 64-bit fingerprints tracked per unique column.
        #[arg(long, default_value_t = 1_000_000)]
        max_unique_keys: usize,
    },

    /// Infer a YAML data contract from a dataset in a single streaming pass.
    Infer {
        /// Path to the input dataset file (CSV, JSONL, or Parquet).
        data: PathBuf,

        /// Explicit input format (inferred from file extension if omitted).
        #[arg(short, long, value_enum)]
        format: Option<InputFormat>,

        /// Logical dataset name written into the contract (defaults to file stem).
        #[arg(short, long)]
        dataset: Option<String>,

        /// Write the inferred YAML contract to a file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,

        /// Automatically add detected PII kinds to `forbid_pii` rules.
        #[arg(long)]
        forbid_detected_pii: bool,
    },

    /// Run a self-contained in-memory streaming throughput benchmark.
    Bench {
        /// Number of synthetic fintech rows to generate and validate.
        #[arg(short, long, default_value_t = 100_000)]
        rows: usize,

        /// Format to benchmark.
        #[arg(short, long, value_enum, default_value_t = InputFormat::Csv)]
        format: InputFormat,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum InputFormat {
    Csv,
    Jsonl,
    Parquet,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("[ERROR] {message}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}

fn run(cli: Cli) -> Result<u8, String> {
    match cli.command {
        Commands::Check {
            data,
            contract,
            format,
            json,
            max_samples,
            max_unique_keys,
        } => run_check(
            &data,
            &contract,
            format,
            json,
            ValidationConfig {
                max_violation_samples: max_samples,
                max_unique_keys,
                ..ValidationConfig::default()
            },
        ),
        Commands::Infer {
            data,
            format,
            dataset,
            output,
            forbid_detected_pii,
        } => run_infer(
            &data,
            format,
            dataset.as_deref(),
            output.as_deref(),
            forbid_detected_pii,
        ),
        Commands::Bench { rows, format } => run_bench(rows, format),
    }
}

fn resolve_format(path: &Path, explicit: Option<InputFormat>) -> Result<InputFormat, String> {
    if let Some(fmt) = explicit {
        return Ok(fmt);
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("csv") => Ok(InputFormat::Csv),
        Some("jsonl" | "ndjson") => Ok(InputFormat::Jsonl),
        Some("parquet" | "pq") => Ok(InputFormat::Parquet),
        Some(other) => Err(format!(
            "unsupported file extension '.{other}'; pass --format csv|jsonl|parquet"
        )),
        None => Err(
            "cannot infer format without file extension; pass --format csv|jsonl|parquet".into(),
        ),
    }
}

fn load_contract(path: &Path) -> Result<DataContract, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read contract '{}': {e}", path.display()))?;
    let is_json = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if is_json {
        DataContract::from_json(&raw).map_err(|e| e.to_string())
    } else {
        DataContract::from_yaml(&raw).map_err(|e| e.to_string())
    }
}

fn run_check(
    data_path: &Path,
    contract_path: &Path,
    format: Option<InputFormat>,
    json_output: bool,
    config: ValidationConfig,
) -> Result<u8, String> {
    let fmt = resolve_format(data_path, format)?;
    let contract = load_contract(contract_path)?;
    let file = File::open(data_path)
        .map_err(|e| format!("failed to open dataset '{}': {e}", data_path.display()))?;

    let start = Instant::now();
    let report = match fmt {
        InputFormat::Csv => validate_csv_reader(BufReader::new(file), &contract, config),
        InputFormat::Jsonl => validate_jsonl_reader(BufReader::new(file), &contract, config),
        InputFormat::Parquet => validate_parquet_reader(file, &contract, config),
    }
    .map_err(|e| e.to_string())?;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;

    if json_output {
        let serialized = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to serialize report JSON: {e}"))?;
        println!("{serialized}");
    } else {
        print_human_report(&report, elapsed_ms);
    }

    if report.is_passing() {
        Ok(EXIT_PASS)
    } else {
        Ok(EXIT_VIOLATION)
    }
}

#[allow(clippy::cast_precision_loss)]
fn print_human_report(report: &ValidationReport, elapsed_ms: f64) {
    let status = if report.is_passing() { "PASS" } else { "FAIL" };
    let mb = report.bytes_processed as f64 / (1024.0 * 1024.0);
    let secs = (elapsed_ms / 1_000.0).max(1e-6);
    let mib_per_sec = mb / secs;

    println!(
        "[{status}] {}  rows={} violations={} ({elapsed_ms:.1} ms, {mib_per_sec:.1} MiB/s)",
        report.dataset, report.rows_scanned, report.violation_count
    );

    if !report.violations_by_rule.is_empty() {
        for (rule, count) in &report.violations_by_rule {
            println!("  {rule:?}: {count}");
        }
    }

    for sample in report.samples.iter().take(10) {
        println!(
            "  row {:<6} {:<16} {:?}: {}",
            sample.row, sample.column, sample.rule, sample.message
        );
    }

    if report.samples.len() > 10 || report.samples_truncated {
        println!(
            "  ... showing 10 of {} total violations (pass --json for full samples)",
            report.violation_count
        );
    }
}

fn run_infer(
    data_path: &Path,
    format: Option<InputFormat>,
    dataset: Option<&str>,
    output: Option<&Path>,
    forbid_detected_pii: bool,
) -> Result<u8, String> {
    let fmt = resolve_format(data_path, format)?;
    let dataset_name = dataset
        .map(str::to_string)
        .or_else(|| {
            data_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "dataset".to_string());

    let file = File::open(data_path)
        .map_err(|e| format!("failed to open dataset '{}': {e}", data_path.display()))?;
    let config = InferConfig {
        forbid_detected_pii,
        ..InferConfig::default()
    };

    let result = match fmt {
        InputFormat::Csv => infer_csv_reader(BufReader::new(file), dataset_name, config),
        InputFormat::Jsonl => infer_jsonl_reader(BufReader::new(file), dataset_name, config),
        InputFormat::Parquet => infer_parquet_reader(file, dataset_name, config),
    }
    .map_err(|e| e.to_string())?;

    for (column, kinds) in &result.detected_pii {
        eprintln!("[WARN] PII detected in column '{column}': {kinds:?}");
    }

    let yaml = result.contract.to_yaml().map_err(|e| e.to_string())?;
    if let Some(out_path) = output {
        fs::write(out_path, yaml)
            .map_err(|e| format!("failed to write contract '{}': {e}", out_path.display()))?;
        eprintln!(
            "[OK] inferred contract ({} rules, {} rows) -> {}",
            result.contract.rules.len(),
            result.rows_scanned,
            out_path.display()
        );
    } else {
        print!("{yaml}");
    }

    Ok(EXIT_PASS)
}

#[allow(clippy::cast_precision_loss)]
fn run_bench(rows: usize, format: InputFormat) -> Result<u8, String> {
    const CONTRACT_YAML: &str = r"
version: 1
dataset: bench_fintech
rules:
  transaction_id: { type: uuid, nullable: false, unique: true }
  amount_usd:     { type: f64,  nullable: false, min: 0.0, max: 100000.0, outlier_zscore: 4.5 }
  currency:       { type: string, nullable: false, enum: [USD, CLP, EUR] }
  event_date:     { type: date, nullable: false }
  customer_note:  { type: string, nullable: true, forbid_pii: [email, credit_card, phone, cl_rut] }
";

    if format == InputFormat::Parquet {
        return Err("in-memory `bench` currently supports --format csv or jsonl; benchmark Parquet files directly with `rowpact check`".into());
    }
    let contract = DataContract::from_yaml(CONTRACT_YAML).map_err(|e| e.to_string())?;
    let payload = generate_synthetic_payload(rows, format);

    let start = Instant::now();
    let report = match format {
        InputFormat::Csv => validate_csv_reader(
            Cursor::new(&payload),
            &contract,
            ValidationConfig::default(),
        ),
        InputFormat::Jsonl => validate_jsonl_reader(
            Cursor::new(&payload),
            &contract,
            ValidationConfig::default(),
        ),
        InputFormat::Parquet => unreachable!("handled above"),
    }
    .map_err(|e| e.to_string())?;
    let elapsed_secs = start.elapsed().as_secs_f64().max(1e-6);
    let mib = report.bytes_processed as f64 / (1024.0 * 1024.0);
    let mib_per_sec = mib / elapsed_secs;
    let rows_per_sec = (report.rows_scanned as f64) / elapsed_secs;

    println!(
        "[BENCH] {:?} rows={} size={mib:.2} MiB time={:.1} ms thrpt={mib_per_sec:.2} MiB/s ({rows_per_sec:.0} rows/s) violations={}",
        format,
        report.rows_scanned,
        elapsed_secs * 1_000.0,
        report.violation_count
    );

    Ok(EXIT_PASS)
}

#[allow(clippy::cast_precision_loss)]
fn generate_synthetic_payload(rows: usize, format: InputFormat) -> Vec<u8> {
    let currencies = ["USD", "CLP", "EUR"];
    let mut out = String::with_capacity(rows * 120);
    if format == InputFormat::Csv {
        out.push_str("transaction_id,amount_usd,currency,event_date,customer_note\n");
    }
    for i in 0..rows {
        let cur = currencies[i % currencies.len()];
        let amount = 50.0 + ((i % 200) as f64) * 0.5;
        let note = if i % 1000 == 0 {
            "leaked ops@example.com"
        } else {
            "settled invoice"
        };
        match format {
            InputFormat::Csv => {
                let _ = writeln!(
                    out,
                    "550e8400-e29b-41d4-a716-{i:012x},{amount:.2},{cur},2026-12-01,{note}"
                );
            }
            InputFormat::Jsonl => {
                let _ = writeln!(
                    out,
                    "{{\"transaction_id\":\"550e8400-e29b-41d4-a716-{i:012x}\",\"amount_usd\":{amount:.2},\"currency\":\"{cur}\",\"event_date\":\"2026-12-01\",\"customer_note\":\"{note}\"}}"
                );
            }
            InputFormat::Parquet => {}
        }
    }
    out.into_bytes()
}
