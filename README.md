<div align="center">

# ROWPACT

**Streaming Rust engine for tabular data contracts and PII gating.**

[![Rust 1.85 or later](https://img.shields.io/badge/Rust-1.85%2B-b7410e?style=flat-square&logo=rust&logoColor=white)](#requirements)
[![Python 3.10 or later](https://img.shields.io/badge/Python-3.10%2B-3776ab?style=flat-square&logo=python&logoColor=white)](#requirements)
[![License: MIT](https://img.shields.io/badge/License-MIT-0366d6?style=flat-square)](./LICENSE)

Streaming&nbsp;CSV/JSONL · 7&nbsp;contract&nbsp;rules · Luhn/RUT&nbsp;PII · Single-pass&nbsp;infer

</div>

---

## Overview

`ROWPACT` validates and profiles high-volume CSV and JSONL streams in Rust using declarative YAML data contracts, targeting backend and data engineers who need bounded-memory quality gates without full-file materialization. A single pure-Rust core (`rowpact-core`) underpins the workspace, with CLI, Python (`PyO3`), WebAssembly, and Parquet targets on the active roadmap.

> [!NOTE]
> This repository is under active pre-`1.0` development. Public APIs and YAML contract fields may change before `1.0`; track milestone status in [ROADMAP.md](./ROADMAP.md).

```rust
use std::io::Cursor;
use rowpact_core::{DataContract, RuleKind, ValidationConfig, validate_csv_reader};

let yaml = r"
version: 1
dataset: fintech_transactions
rules:
  amount_usd: { type: f64, nullable: false, min: 0.0 }
  customer_note: { type: string, forbid_pii: [email, credit_card, cl_rut] }
";
let contract = DataContract::from_yaml(yaml)?;
let csv = b"amount_usd,customer_note\n42.50,settled\n-5.00,contact ops@example.com\n";
let report = validate_csv_reader(Cursor::new(&csv[..]), &contract, ValidationConfig::default())?;
assert_eq!(report.violations_by_rule.get(&RuleKind::Range), Some(&1));
assert_eq!(report.violations_by_rule.get(&RuleKind::PiiLeak), Some(&1));
```

*(Self-contained `rowpact-core` validation pass catching a negative range violation and an email PII leak on row 2 without loading the dataset into a DataFrame.)*

See [Installation](#installation).

---

## Table of Contents

- [Overview](#overview)
- [Why ROWPACT](#why-rowpact)
- [Requirements](#requirements)
- [Installation](#installation)
- [Usage](#usage)
- [Benchmarks](#benchmarks)
- [Project Structure](#project-structure)
- [Non-Goals](#non-goals)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

---

## Why ROWPACT

- **Bounded-memory streaming.** Reuses a single `csv::ByteRecord` or `BufRead` line buffer (`crates/rowpact-core/src/reader/`) and caps uniqueness tracking (`max_unique_keys`, default `1_000_000` 64-bit FNV-1a fingerprints) and retained violation samples (`max_violation_samples`, default `1_000`) instead of materializing full files in RAM.
- **Checksum-verified PII scanning.** Prefilters raw bytes before running linear-time `regex` automata (`crates/rowpact-core/src/pii.rs`), then verifies payment cards with Luhn (`is_valid_luhn`) and Chilean RUTs with Modulo-11 (`is_valid_cl_rut`) to reject look-alike numeric IDs.
- **Online statistical outlier detection.** Tracks running mean and sample variance with Welford's algorithm (`WelfordStats`) in `O(1)` memory per column, flagging `outlier_zscore` spikes after `outlier_warmup_rows` (default `30`) without folding flagged outliers back into the baseline.
- **Single-pass contract inference.** Infers strict logical types, nullability, numeric bounds, low-cardinality enums, and PII warnings in one streaming pass (`infer_csv_reader`, `infer_jsonl_reader`), emitting deterministic YAML backed by `BTreeMap`.

### Comparison

| Axis | ROWPACT | Pandas / Pandera / Great Expectations |
|---|---|---|
| Memory model | Streaming row pass with capped uniqueness and sample buffers | Full DataFrame materialization in Python memory |
| Runtime dependencies | Pure Rust core (`unsafe_code = "forbid"`), zero Python runtime required | Python runtime plus Pandas/NumPy dependency tree |
| Browser execution | Designed around a `wasm32`-compatible Rust core (UI in `v0.4`) | Server-side Python only |

Use DuckDB-WASM when you need ad-hoc SQL analytics over local files, or Pandera and Great Expectations when your workflow already depends on in-memory Python DataFrames and data-warehouse integrations.

---

## Requirements

| Requirement | Version |
|---|---|
| Rust toolchain | 1.85+ (edition 2024) |
| Python (planned `rowpact-py` wheels) | 3.10+ |

---

## Installation

`ROWPACT` is not yet published to crates.io or PyPI. Clone the repository and run the workspace smoke command:

```bash
git clone https://github.com/Vicente-Alejandro/rowpact.git
cd rowpact
cargo run -p rowpact-cli
```

This builds `rowpact-core` and `rowpact-cli` locally inside `target/` and prints `rowpact v0.1.0 (contract spec v1)` without modifying files outside the repository or making runtime network calls.

---

## Usage

`rowpact-core` is the implemented engine today (`v0.2`); `rowpact-cli`, `rowpact-py`, and `rowpact-wasm` are workspace boundary stubs scheduled for full implementation in `v0.3`.

### Supported Contract Rules

| Rule field | Enforcement |
|---|---|
| `type` | Strict `i64`, finite `f64`, `bool`, UTF-8 `string`, canonical `uuid`, ISO-8601 `date` (leap-year checked), or `timestamp` |
| `nullable` | Rejects empty/null cells when `false` (`true` by default) |
| `min` / `max` | Inclusive numeric lower and upper bounds for `i64` and `f64` |
| `enum` | Restricts non-null values to an explicit allowed list |
| `regex` | Matches non-null values against a precompiled linear-time regex |
| `unique` | Flags duplicate 64-bit FNV-1a fingerprints up to `max_unique_keys` |
| `forbid_pii` | Scans for `email`, `credit_card` (Luhn), `phone`, `cl_rut` (Mod-11), and `us_ssn` |
| `outlier_zscore` | Flags numeric values whose online Welford z-score exceeds the threshold |

### Core Library API

| Entrypoint | Input | Output |
|---|---|---|
| `DataContract::from_yaml` | YAML `&str` | Validated `DataContract` or `RowpactError` |
| `validate_csv_reader` | `impl Read`, `&DataContract`, `ValidationConfig` | `ValidationReport` with per-column profiles and counts |
| `validate_jsonl_reader` | `impl Read`, `&DataContract`, `ValidationConfig` | `ValidationReport` (records malformed JSON lines without aborting) |
| `infer_csv_reader` | `impl Read`, dataset name, `InferConfig` | `InferenceResult` with inferred `DataContract` and `detected_pii` |
| `infer_jsonl_reader` | `impl Read`, dataset name, `InferConfig` | `InferenceResult` with inferred `DataContract` and `detected_pii` |

Infer a YAML contract from a CSV stream in one pass:

```rust
use std::io::Cursor;
use rowpact_core::{InferConfig, infer_csv_reader};

let csv = b"id,amount,currency\n1,12.50,USD\n2,18.00,CLP\n";
let inferred = infer_csv_reader(Cursor::new(&csv[..]), "orders", InferConfig::default())?;
let yaml = inferred.contract.to_yaml()?;
assert!(yaml.contains("dataset: orders"));
```

---

## Benchmarks

Measured with `criterion 0.8.2` (`crates/rowpact-core/benches/streaming_bench.rs`) on Windows, Intel Core i5-10300H @ 2.50 GHz, `rustc 1.97.1`, single-threaded release build, with all 7 rule categories and 4 PII detectors active per row:

| Workload | Median time | Throughput |
|---|---|---|
| CSV (100,000 rows, 5 columns) | `114.15 ms` | `69.76 MiB/s` |
| JSONL (50,000 rows, 5 columns) | `124.55 ms` | `62.60 MiB/s` |

Reproduce locally:

```bash
cargo bench -p rowpact-core --bench streaming_bench -- --quick
```

---

## Project Structure

| Path | Contents |
|---|---|
| `PROJECT_BRIEF.md` | Frozen v1 specification, architecture, scope cuts, and target metrics |
| `ROADMAP.md` | 28-day milestone checklist from `v0.1` workspace to `v1.0` launch |
| `crates/rowpact-core` | Streaming CSV/JSONL engine, rules, PII scanner, Welford stats, and inferrer |
| `crates/rowpact-cli` | CLI binary crate (`rowpact`, subcommands scheduled for `v0.3`) |
| `crates/rowpact-wasm` | WebAssembly bridge crate (`wasm-bindgen` streaming API in `v0.3`) |
| `crates/rowpact-py` | Python extension crate (`PyO3` / `maturin` bindings in `v0.3`) |

---

## Non-Goals

- **No user accounts or server-side file storage.** Validation is built for local execution and zero-upload browser processing; datasets never persist remotely.
- **Not a SQL query engine.** Use DuckDB-WASM or DataFusion for analytical SQL; `ROWPACT` enforces declarative data contracts and streaming profiles only.
- **No warehouse connectors in v1.** Direct Snowflake, BigQuery, Postgres, and S3 adapters are excluded from `v1.0` to keep the core self-contained.
- **No `unsafe` Rust.** The workspace sets `unsafe_code = "forbid"` in `Cargo.toml` to keep parsing and byte scanning memory-safe across native and WASM builds.

---

## Roadmap

Milestones `v0.1` (workspace scaffolding) and `v0.2` (streaming CSV/JSONL core, 7 rules, PII scanner, auto-inferrer, and `criterion` benchmarks) are complete. Next up in `v0.3` are `rowpact-cli` commands, `PyO3` wheels, `wasm-bindgen` chunked streaming, and `Parquet` support; see [ROADMAP.md](./ROADMAP.md) and [PROJECT_BRIEF.md](./PROJECT_BRIEF.md).

---

## Contributing

Run formatting, strict Clippy lints, and the full workspace test suite before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## License

[MIT](./LICENSE)
