//! Native Python extension boundary exposing `rowpact-core` via `PyO3`.

/// Returns the underlying `rowpact-core` version string for Python diagnostics.
#[must_use]
pub const fn python_engine_version() -> &'static str {
    rowpact_core::engine_version()
}

#[cfg(test)]
mod tests {
    use super::python_engine_version;

    #[test]
    fn exposes_core_version() {
        assert_eq!(python_engine_version(), rowpact_core::engine_version());
    }
}
