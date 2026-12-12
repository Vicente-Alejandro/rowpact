# rowpact — Project Brief (Frozen v1 Specification)

> **Write Once, Gate Everywhere.**  
> A local-first Data Contract Studio (`Rust -> WASM`) and native Python gatekeeper (`PyO3`) for high-volume tabular datasets.

---

## 1. Problem Statement & Positioning

Data and backend engineering teams routinely ingest 100–500 MB CSV, JSONL, and Parquet files containing broken types, silent schema drift, extreme numeric outliers, or leaked personally identifiable information (PII).

- **Existing Python validators** (Great Expectations, Pandera, Soda) are slow, memory-intensive, dependency-heavy, and lack an instant local-first visual workflow.
- **Browser analytical engines** (DuckDB-WASM) solve interactive SQL querying, not declarative data-contract authoring or zero-dependency CI/CD gating.

**rowpact** closes this gap with a **single Rust core** compiled to three targets:
1. Drop a dirty dataset into the **Browser Studio** (zero server uploads, bounded memory).
2. Auto-profile columns, flag PII leaks, and infer an editable YAML **Data Contract** in milliseconds.
3. Export that exact contract and enforce it inside Python ETL pipelines (`pip install rowpact`) or CI/CD workflows (`rowpact check`) powered by the exact same Rust engine.

---

## 2. System Architecture (1 Core -> 3 Surfaces + 1 Benchmark Lab)

| Component | Target / Deployment | Responsibility |
|---|---|---|
| `rowpact-core` | Pure Rust crate (`crates.io`) | Streaming, bounded-memory profiling & validation engine (`CSV`, `JSONL`, `Parquet`), compiled finite-automaton PII detection, YAML contract parser, and schema inference. |
| `rowpact-wasm` | Browser Studio (Vercel) | Runs `rowpact-core` inside a Web Worker with `File.slice()` chunking to prevent 32-bit WASM OOM. Includes 3 one-click demo datasets, live YAML contract editor, and a side-by-side **Rust WASM vs. pure JavaScript** benchmark. |
| `rowpact-py` & `rowpact-cli` | Python wheel (`PyO3` / `maturin` on PyPI) + static CLI | Zero-Pandas native Python extension and standalone CLI binary for ETL pipelines and GitHub Actions data gates. |
| `benchmark-lab` | Hostinger VPS | Dirty-dataset generator with configurable fault injection (corrupted dates, PII leaks, numeric outliers) plus a public reproducible benchmark runner (**rowpact vs. Pandas vs. Pandera**) publishing p95 latency, throughput (MB/s), peak RSS memory, and CPU flamegraphs. |

---

## 3. Data Contract Specification (`contract.yaml`)

```yaml
version: 1
dataset: fintech_transactions
rules:
  transaction_id:
    type: uuid
    nullable: false
    unique: true
  amount_usd:
    type: f64
    nullable: false
    min: 0.0
    outlier_zscore: 4.5
  currency:
    type: string
    enum: [USD, CLP, EUR]
  customer_note:
    type: string
    forbid_pii: [email, credit_card, phone, cl_rut]
```

---

## 4. Strict v1 Scope (28-Day Iron Rule)

### In Scope (v1.0)
- **Formats:** Byte-level streaming `CSV` and `JSONL` (Weeks 1–2); `Parquet` metadata + row-group scanning via `arrow-rs` / `parquet` (Week 3).
- **7 Core Validation Rules:**
  1. Strict type verification (`i64`, `f64`, `bool`, `string`, `uuid`, ISO-8601 `date`/`timestamp`)
  2. Nullability constraint (`nullable: false`)
  3. Numeric range bounds (`min`, `max`)
  4. Domain restrictions (`enum`, compiled `regex`)
  5. Bounded uniqueness checks
  6. Compiled finite-automaton PII detection (email, Luhn-verified credit cards, phone numbers, Chilean RUT / US SSN)
  7. Streaming statistical outlier detection (online Welford z-score)
- **Auto-Inference:** Automatic contract YAML generation from a single streaming pass.
- **Surfaces:** Vercel Browser Studio (3 realistic demo datasets + live Rust WASM vs. JS benchmark), PyPI `PyO3` package, CLI binary, and Hostinger VPS benchmark lab + Engineering Report.

### Explicitly Out of Scope (Cut for v1.0)
- User accounts, authentication, or server-side file persistence (100% local-first in browser).
- Generic SQL query execution (no competition with DuckDB-WASM).
- Direct data-warehouse connectors (Snowflake, BigQuery, S3, Postgres).

---

## 5. Hard Engineering Metrics (Success Criteria)

Every architectural decision must serve three measurable, reproducible targets proving that Rust is physically necessary:

1. **Bounded Memory:** Validate and profile a **500 MB CSV** in **< 64 MB peak RSS** (streaming pass, zero full-file materialization).
2. **Demonstrable Speedup:** Achieve **>= 15x speedup** over an equivalent pure-JavaScript validator in browser WASM, and **>= 10x speedup with >= 5x lower peak RSS** versus Pandas/Pandera in Python (`PyO3`).
3. **Zero-Friction Browser Demo:** Complete full profiling, PII scanning, and contract inference on a **200,000-row demo dataset in < 300 ms** inside a Web Worker without blocking the UI thread.
