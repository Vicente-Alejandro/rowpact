# rowpact Roadmap

> Authoritative 28-day delivery schedule. All milestones follow strict scope discipline: any feature threatening the target timeline is deferred past `v1.0`.

---

## v0.1 — Foundation & Workspace Scaffolding (Day 1)
- [x] Freeze 1-page specification (`PROJECT_BRIEF.md`) and scope boundaries
- [x] Initialize multi-target Rust Cargo workspace (`rowpact-core`, `rowpact-cli`, `rowpact-wasm`, `rowpact-py`)
- [x] Verify baseline CI gates (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`)

## v0.2 — Streaming Core Engine: CSV & JSONL (Days 2–7)
- [x] Define `DataContract` YAML schema, parser, and structured validation/profiling report types
- [x] Implement bounded-memory streaming `CSV` reader and zero-copy field scanner
- [x] Implement bounded-memory streaming `JSONL` reader
- [x] Implement core validation rules: strict types, nullability, numeric bounds (`min`/`max`), `enum`/`regex`, bounded uniqueness, and online Welford z-score outlier detection
- [x] Implement compiled finite-automaton PII scanner (email, Luhn credit card, phone, Chilean RUT / US SSN)
- [x] Implement single-pass schema & contract auto-inferrer (`infer -> contract.yaml`)
- [x] Add `criterion` micro-benchmarks and memory-bound integration tests

## v0.3 — Multi-Target Bindings & Parquet Support (Days 8–14)
- [x] Implement `rowpact-cli` (`check`, `infer`, `bench` commands with CI exit codes)
- [x] Implement `rowpact-py` via `PyO3` + `maturin` (`validate()`, `infer()`, structured Python report objects, zero Pandas dependency)
- [x] Implement `rowpact-wasm` via `wasm-bindgen` with incremental chunked streaming API for Web Workers
- [x] Add `Parquet` format reader (metadata schema verification + streaming row-group validation via `arrow-rs`/`parquet`)

## v0.4 — Browser Studio & Hostinger Benchmark Lab (Days 15–21)
- [ ] Build Vercel Browser Studio (React/TypeScript + Web Worker + `File.slice()` chunking, 100% local-first)
- [ ] Add 3 one-click realistic demo datasets (*Fintech Transactions*, *Mining/IoT Telemetry*, *Dirty E-Commerce Catalog*)
- [ ] Build live YAML contract editor with instant re-validation and copyable Python `rowpact` snippet
- [ ] Build live head-to-head **Rust WASM vs. Pure JavaScript** benchmark comparator in browser
- [ ] Deploy Hostinger VPS service: fault-injecting dirty dataset generator + reproducible benchmark harness (`rowpact` vs. Pandas vs. Pandera)

## v1.0 — Hardening, Empirical Report & Launch (Days 22–28)
- [ ] Run 500 MB / 1 GB stress tests and verify all 3 hard metrics (< 64 MB peak RSS, >= 15x JS speedup, < 300 ms browser demo)
- [ ] Generate CPU flamegraphs and write the public Engineering Report (bottlenecks found, tradeoffs, and rejected designs)
- [ ] Publish `rowpact-core` / `rowpact-cli` to `crates.io` and `rowpact` wheel to PyPI
- [ ] Deploy production Vercel Studio + Hostinger Benchmark Lab and finalize README with live demo and verified benchmark results
