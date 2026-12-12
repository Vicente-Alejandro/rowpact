//! WebAssembly boundary crate exposing `rowpact-core` to browser Web Workers.

/// Returns the underlying `rowpact-core` version string for browser diagnostics.
#[must_use]
pub const fn wasm_engine_version() -> &'static str {
    rowpact_core::engine_version()
}

#[cfg(test)]
mod tests {
    use super::wasm_engine_version;

    #[test]
    fn exposes_core_version() {
        assert_eq!(wasm_engine_version(), rowpact_core::engine_version());
    }
}
