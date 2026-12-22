//! The blocking rate refresh shared by the command-line modes and the JSON-RPC server.

use numr_core::{Engine, FetchConfig};
use tokio::runtime::Runtime;

/// Fetch rates, apply them to the engine and persist them.
///
/// Returns warnings about partial success; an error leaves the engine's rates unchanged.
pub fn refresh_rates(
    engine: &mut Engine,
    runtime: &Runtime,
    config: &FetchConfig,
) -> Result<Vec<String>, String> {
    let fetched = runtime
        .block_on(numr_core::fetch_rates_with_config(config))
        .map_err(|error| format!("failed to fetch exchange rates: {error}"))?;
    engine
        .apply_raw_rates(&fetched.rates)
        .map_err(|error| format!("rejected exchange rates: {error}"))?;
    let mut warnings: Vec<String> = fetched.warning.into_iter().collect();
    if let Err(error) = engine.save_rates_to_cache(&fetched.rates) {
        warnings.push(format!(
            "failed to persist the exchange-rate cache: {error}"
        ));
    }
    Ok(warnings)
}
