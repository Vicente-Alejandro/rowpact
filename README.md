<div align="center">

# ROWPACT

**Streaming Rust engine for tabular data contracts and PII gating.**

[![Rust 1.85 or later](https://img.shields.io/badge/Rust-1.85%2B-b7410e?style=flat-square&logo=rust&logoColor=white)](#requirements)
[![Python 3.10 or later](https://img.shields.io/badge/Python-3.10%2B-3776ab?style=flat-square&logo=python&logoColor=white)](#requirements)
[![WebAssembly wasm32 target](https://img.shields.io/badge/WASM-wasm32-0366d6?style=flat-square&logo=webassembly&logoColor=white)](#project-structure)
[![License: MIT](https://img.shields.io/badge/License-MIT-0366d6?style=flat-square)](./LICENSE)

CSV/JSONL/Parquet · CLI/PyO3/WASM · Luhn/RUT&nbsp;PII · Bounded&nbsp;memory

</div>

---

## Overview

`ROWPACT` validates and profiles high-volume CSV, JSONL, and Apache Parquet streams in Rust using declarative YAML data contracts, targeting backend and data engineers who need bounded-memory quality gates without DataFrame materialization. A single pure-Rust core (`rowpact-core`) powers the CLI (`rowpact`), native Python `PyO3` wheels, and chunked `wasm-bindgen` browser bindings.

> [!NOTE]
> This repository is under active pre-`1.0` development. Public APIs, CLI flags, and YAML contract fields may change before `1.0`; track milestone status in [ROADMAP.md](./ROADMAP.md).

```text
[FAIL] fintech_transactions  rows=3 violations=4 (5.6 ms, 0.0 MiB/s)
  Range: 1
  Enum: 1
  PiiLeak: 2
  row 2      amount_usd       Range: value -5 is below minimum 0
  row 2      currency         Enum: value 'ARS' is not in allowed enum set
  row 2      customer_note    PiiLeak: detected forbidden PII (Email)
  row 3      customer_note    PiiLeak: detected forbidden PII (ClRut)
```

*(Output of `rowpact check sample.csv -c contract.yaml` on a 3-row fintech sample, exiting with code `1`.)*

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
- [Exit Codes](#exit-codes)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

---

## Why ROWPACT

- **Bounded-memory streaming.** Reuses a single `csv::ByteRecord` or `BufRead` line buffer (`crates/rowpact-core/src/reader/`), streams Parquet in 8,192-row `RecordBatch` slices, and caps uniqueness tracking (`max_unique_keys`, default `1_000_000` 64-bit FNV-1a fingerprints) and stored samples (`max_violation_samples`, default `1_000`).
- **Checksum-verified PII scanning.** Prefilters raw bytes before running linear-time `regex` automata (`crates/rowpact-core/src/pii.rs`), then verifies payment cards with Luhn (`is_valid_luhn`) and Chilean RUTs with Modulo-11 (`is_valid_cl_rut`) to reject look-alike numeric IDs.
- **Online statistical outlier detection.** Tracks running mean and sample variance with Welford's algorithm (`WelfordStats`) in `O(1)` memory per column, flagging `outlier_zscore` spikes after `outlier_warmup_rows` (default `30`) without folding flagged outliers into the baseline.
- **One core across CLI, Python, and WASM.** Ships a static Rust CLI, a zero-Pandas `abi3-py310` Python extension (`PyO3`), and incremental `File.slice()` chunked validators (`CsvChunkValidator`, `JsonlChunkValidator`) compiled for `wasm32-unknown-unknown`.

### Comparison

| Axis | ROWPACT | Pandas / Pandera / Great Expectations |
|---|---|---|
| Memory model | Streaming row/batch pass with capped uniqueness and sample buffers | Full DataFrame materialization in Python memory |
| Runtime dependencies | Pure Rust core (`arrow-rs`/`parquet` pure-Rust codecs), zero Pandas | Python runtime plus Pandas/NumPy dependency tree |
| Browser execution | Chunked `wasm-bindgen` core verified on `wasm32-unknown-unknown` | Server-side Python only |

Use DuckDB-WASM when you need ad-hoc SQL analytics over local files, or Pandera and Great Expectations when your workflow already depends on in-memory Python DataFrames and data-warehouse integrations.

---

## Requirements

| Requirement | Version |
|---|---|
| Rust toolchain | 1.85+ (edition 2024) |
| Python (for `rowpact-py` wheels via `maturin`) | 3.10+ (`abi3-py310`) |
| Rust WASM target (for `rowpact-wasm`) | `wasm32-unknown-unknown` |

---

## Installation

`ROWPACT` is not yet published to crates.io or PyPI. Clone the repository and run the built-in 10,000-row smoke benchmark:

```bash
git clone https://github.com/Vicente-Alejandro/rowpact.git
cd rowpact
cargo run -p rowpact-cli -- bench --rows 10000
```

This builds `rowpact-core` and `rowpact-cli` locally inside `target/` and prints throughput for 10,000 synthetic fintech rows without modifying files outside the repository or making runtime network calls.

### Python extension

Build and install the native `abi3-py310` wheel into an active virtual environment with `uv` and `maturin`:

```bash
uv venv .venv
uvx maturin develop --manifest-path crates/rowpact-py/Cargo.toml
```

### WebAssembly target

```bash
rustup target add wasm32-unknown-unknown
cargo check -p rowpact-wasm --target wasm32-unknown-unknown
```

---

## Usage

### CLI commands

```bash
rowpact check data.parquet -c contract.yaml --json
rowpact infer data.csv --forbid-detected-pii -o contract.yaml
```

| Flag | Description |
|---|---|
| `-c`, `--contract <PATH>` | YAML or JSON contract path (`check`) |
| `-f`, `--format <FMT>` | Explicit `csv`, `jsonl`, or `parquet` (inferred from extension if omitted) |
| `--json` | Emit the full `ValidationReport` JSON to stdout (`check`) |
| `--max-samples <N>` | Max retained violation samples, default `1000` (`check`) |
| `--max-unique-keys <N>` | Max 64-bit uniqueness fingerprints per column, default `1000000` (`check`) |
| `-d`, `--dataset <NAME>` | Dataset name written into inferred contract (`infer`) |
| `-o`, `--output <PATH>` | Write inferred YAML to file instead of stdout (`infer`) |
| `--forbid-detected-pii` | Add detected PII kinds to `forbid_pii` rules (`infer`) |

### Python API

```python
import rowpact

inferred = rowpact.infer("orders.parquet")
with open("contract.yaml", "w", encoding="utf-8") as fh:
    fh.write(inferred.to_yaml())

report = rowpact.validate("orders.parquet", "contract.yaml")
assert report.passed, report.summary()
```

### Supported contract rules

| Rule field | Enforcement |
|---|---|
| `type` | Strict `i64`, finite `f64`, `bool`, UTF-8 `string`, canonical `uuid`, ISO-8601 `date`, or `timestamp` |
| `nullable` | Rejects empty/null cells when `false` (`true` by default) |
| `min` / `max` | Inclusive numeric lower and upper bounds for `i64` and `f64` |
| `enum` | Restricts non-null values to an explicit allowed list |
| `regex` | Matches non-null values against a precompiled linear-time regex |
| `unique` | Flags duplicate 64-bit FNV-1a fingerprints up to `max_unique_keys` |
| `forbid_pii` | Scans for `email`, `credit_card` (Luhn), `phone`, `cl_rut` (Mod-11), and `us_ssn` |
| `outlier_zscore` | Flags numeric values whose online Welford z-score exceeds the threshold |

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
| `crates/rowpact-core` | Streaming CSV, JSONL, chunked, and Parquet engine, rules, PII scanner, and inferrer |
| `crates/rowpact-cli` | Standalone `rowpact` CLI (`check`, `infer`, `bench`) with CI exit codes |
| `crates/rowpact-wasm` | `wasm-bindgen` chunked streaming validators and single-pass inferrers for Web Workers |
| `crates/rowpact-py` | `PyO3` / `maturin` Python `abi3-py310` extension (`validate`, `infer`, zero Pandas) |

---

## Non-Goals

- **No user accounts or server-side file storage.** Validation is built for local execution and zero-upload browser processing; datasets never persist remotely.
- **Not a SQL query engine.** Use DuckDB-WASM or DataFusion for analytical SQL; `ROWPACT` enforces declarative data contracts and streaming profiles only.
- **No warehouse connectors in v1.** Direct Snowflake, BigQuery, Postgres, and S3 adapters are excluded from `v1.0` to keep the core self-contained.
- **No `unsafe` core logic.** Both `rowpact-core` and `rowpact-cli` enforce `#![forbid(unsafe_code)]`; workspace-level `unsafe_code = "deny"` is relaxed solely for `PyO3` and `wasm-bindgen` proc-macro FFI glue.

---

## Exit Codes

| Code | Meaning |
|---|---|
| `0` | Validation passed, or `infer` / `bench` completed without error |
| `1` | Contract check detected one or more rule violations |
| `2` | Invalid arguments, unreadable file, unsupported format, or invalid contract |

---

## Roadmap

Milestones `v0.1` (workspace), `v0.2` (streaming CSV/JSONL core), and `v0.3` (CLI, `PyO3`, `wasm-bindgen` chunked streaming, and `Parquet`) are complete. Next up in `v0.4` are the Vercel Browser Studio (with live Rust WASM vs. JS benchmarks) and the Hostinger VPS benchmark lab; see [ROADMAP.md](./ROADMAP.md) and [PROJECT_BRIEF.md](./PROJECT_BRIEF.md).

---

## Contributing

Run formatting, strict Clippy lints, and the workspace plus Parquet test suites before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p rowpact-core --all-features
```

---

## License

[MIT](./LICENSE)
