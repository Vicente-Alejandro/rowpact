<div align="center">

# rowpact

**Local-first Data Contract Studio and Python gatekeeper in Rust.**

[![Rust 1.85 or later](https://img.shields.io/badge/Rust-1.85%2B-b7410e?style=flat-square&logo=rust&logoColor=white)](#requirements)
[![WebAssembly browser target](https://img.shields.io/badge/WASM-browser-0366d6?style=flat-square&logo=webassembly&logoColor=white)](#project-structure)
[![Python PyO3 bindings](https://img.shields.io/badge/Python-PyO3-2b7a2b?style=flat-square&logo=python&logoColor=white)](#project-structure)
[![License: MIT](https://img.shields.io/badge/License-MIT-0366d6?style=flat-square)](./LICENSE)

Bounded&nbsp;memory · WASM&nbsp;studio · PyO3&nbsp;bindings · PII&nbsp;scanning

</div>

---

## Overview

`rowpact` is a single-core Rust validation and profiling engine for high-volume CSV, JSONL, and Parquet datasets. It powers a local-first WebAssembly Browser Studio alongside native Python (`PyO3`) and CLI data-contract gates.

```yaml
version: 1
dataset: fintech_transactions
rules:
  transaction_id: { type: uuid, nullable: false, unique: true }
  amount_usd:     { type: f64,  nullable: false, min: 0.0, outlier_zscore: 4.5 }
  currency:       { type: string, enum: [USD, CLP, EUR] }
  customer_note:  { type: string, forbid_pii: [email, credit_card, phone, cl_rut] }
```

*(Target v1 data contract format defined in [PROJECT_BRIEF.md](./PROJECT_BRIEF.md).)*

```bash
cargo test --workspace
cargo run -p rowpact-cli
```

---

## Table of Contents

- [Overview](#overview)
- [Why rowpact](#why-rowpact)
- [Requirements](#requirements)
- [Installation](#installation)
- [Project Structure](#project-structure)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

---

## Why rowpact

- **Write once, gate everywhere.** Author and test a YAML data contract in a local-first browser studio, then run the exact same Rust engine inside Python ETL pipelines or CI workflows.
- **Bounded memory by design.** Built around streaming validation so 500 MB tabular files can be profiled and checked under a strict 64 MB peak RSS budget instead of exhausting RAM.
- **Zero-upload privacy.** Browser validation executes inside a Web Worker over chunked local files, keeping sensitive datasets and PII off remote servers.
- **Native Python ergonomics without Pandas bloat.** Exposes the Rust core to Python through `PyO3` wheels so data-quality gates run at native speed in lightweight pipelines.

---

## Requirements

| Requirement | Version |
|---|---|
| Rust toolchain | 1.85 or later (edition 2024) |
| Python (for `rowpact-py`) | 3.10 or later |

---

## Installation

### From source

`rowpact` is currently under active development toward `v1.0` and is not yet published to crates.io or PyPI. Build the workspace locally from source:

```bash
cargo build --workspace
```

---

## Project Structure

| Path | Contents |
|---|---|
| `PROJECT_BRIEF.md` | Frozen v1 specification, architecture, scope, and hard target metrics |
| `ROADMAP.md` | 28-day milestone checklist from `v0.1` scaffolding to `v1.0` launch |
| `crates/rowpact-core` | Pure Rust streaming validation, profiling, and contract inference core |
| `crates/rowpact-cli` | Standalone CLI binary for local validation and CI data-contract gates |
| `crates/rowpact-wasm` | `wasm-bindgen` bridge exposing `rowpact-core` to browser Web Workers |
| `crates/rowpact-py` | `PyO3` / `maturin` Python extension module wrapping `rowpact-core` |

---

## Roadmap

Development follows a strict 28-day milestone plan from streaming CSV/JSONL validation through Parquet support, WebAssembly Browser Studio, and reproducible benchmarks. Track active milestones in [ROADMAP.md](./ROADMAP.md) and review the frozen scope in [PROJECT_BRIEF.md](./PROJECT_BRIEF.md).

---

## Contributing

Run the full formatting, lint, and test checks before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## License

[MIT](./LICENSE)
