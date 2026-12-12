//! Command-line entrypoint for `rowpact`.

use rowpact_core::{CONTRACT_SPEC_VERSION, engine_version};

fn main() {
    println!(
        "rowpact v{} (contract spec v{})",
        engine_version(),
        CONTRACT_SPEC_VERSION
    );
}
