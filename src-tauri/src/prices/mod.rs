mod cache;
mod overrides;
mod refresh;

use std::sync::atomic::Ordering;
use tauri::State;

use crate::db::{self, AppError, AppState};

#[cfg(test)]
pub use cache::get_cached_price_maps;
#[cfg(test)]
pub(crate) use cache::DAY_PRICES;
pub use cache::{
    get_cached_prices_map, get_cached_security_prices_and_fx, get_last_refresh_timestamp,
    get_price_history, get_security_prices_as_of, latest_quote_currencies, list_commodities,
    load_security_price_events, CachedSecurityPrice, PriceHistory, PriceHistoryEntry,
    SecurityPriceEvents,
};
pub(crate) use overrides::fetch_symbol_overrides_inner;
pub use overrides::SymbolOverride;
pub use refresh::PricesResult;

#[tauri::command]
#[specta::specta]
pub async fn fetch_symbol_overrides(
    state: State<'_, AppState>,
) -> Result<Vec<SymbolOverride>, AppError> {
    db::run_read_blocking(state.db.clone(), fetch_symbol_overrides_inner).await
}

#[tauri::command]
#[specta::specta]
pub async fn set_symbol_override(
    state: State<'_, AppState>,
    commodity_guid: String,
    symbol: String,
) -> Result<SymbolOverride, AppError> {
    let normalized = overrides::normalize_symbol(&symbol)?;
    db::run_blocking(state.db.clone(), move |conn| {
        overrides::set_symbol_override_inner(conn, commodity_guid, normalized)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_symbol_override(
    state: State<'_, AppState>,
    commodity_guid: String,
) -> Result<(), AppError> {
    db::run_blocking(state.db.clone(), move |conn| {
        overrides::delete_symbol_override_inner(conn, &commodity_guid)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn refresh_prices(state: State<'_, AppState>) -> Result<PricesResult, AppError> {
    let generation = state.book_generation.load(Ordering::SeqCst);
    let pre = db::run_read_blocking(state.db.clone(), refresh::read_price_data).await?;

    let (result, write_data) = refresh::fetch_prices_remote(pre).await?;

    // Discard the write if the active book changed while the fetch was in
    // flight; the check runs while the DB lock is held, so it cannot race the
    // swap (which bumps the generation under the same lock).
    let gen_check = state.book_generation.clone();
    db::run_blocking(state.db.clone(), move |conn| {
        if gen_check.load(Ordering::SeqCst) != generation {
            return Err(AppError::Validation(
                "Book changed while prices were refreshing. Those results were discarded"
                    .to_string(),
            ));
        }
        refresh::write_prices_and_log(conn, &write_data)
    })
    .await?;

    Ok(result)
}
