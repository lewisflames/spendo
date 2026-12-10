//! Where fetched prices come from. Each source fetches a dated history for a
//! symbol in its own notation (`AAPL`, `USDEUR=X` on Yahoo; `USD/EUR` at the
//! ECB); the rows written from it record its [`PriceOrigin`] in
//! `prices.source`. Prices entered by hand record [`PriceOrigin::Manual`].

use serde::{Deserialize, Serialize};
use std::future::Future;

/// What a stored price came from (`prices.source`). Stored lowercase; a NULL
/// source (prices from before version 6, or written by an older Spendo) or
/// one a newer Spendo added reads as unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PriceOrigin {
    /// Yahoo Finance's chart API: securities, and exchange rates the ECB
    /// doesn't publish.
    Yahoo,
    /// The European Central Bank's euro reference rates.
    Ecb,
    /// Entered by hand on a holding's Prices tab (`manual_prices.rs`). Wins
    /// over a fetched price for the same day, and no refresh replaces it.
    Manual,
}

impl PriceOrigin {
    /// Every origin this version reads.
    pub const ALL: [PriceOrigin; 3] = [PriceOrigin::Yahoo, PriceOrigin::Ecb, PriceOrigin::Manual];
    /// Origins a price refresh fetches, and so may replace. Kept apart from
    /// [`Self::ALL`]: a source a refresh doesn't fetch (like hand-entered
    /// prices) must never be overwritten by one.
    pub const FETCHED: [PriceOrigin; 2] = [PriceOrigin::Yahoo, PriceOrigin::Ecb];

    pub fn as_str(self) -> &'static str {
        match self {
            PriceOrigin::Yahoo => "yahoo",
            PriceOrigin::Ecb => "ecb",
            PriceOrigin::Manual => "manual",
        }
    }

    /// The origin stored as `value`, or `None` for one this version doesn't
    /// know.
    pub fn from_stored(value: &str) -> Option<PriceOrigin> {
        Self::ALL.into_iter().find(|o| o.as_str() == value)
    }
}

/// One symbol's fetched history: `(unix timestamp, price)` pairs, oldest
/// first, plus the quote currency the source reported, when it did.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchedHistory {
    pub prices: Vec<(i64, f64)>,
    pub currency: Option<String>,
}

/// A provider of dated price histories.
pub trait PriceSource {
    /// Human-readable name, for messages and logs.
    fn name(&self) -> &'static str;

    /// The history of `symbol` from `period1` (every day the source has when
    /// `None`) up to `period2`, both Unix timestamps. Errors are
    /// user-facing messages.
    fn fetch_history(
        &self,
        symbol: &str,
        period1: Option<i64>,
        period2: i64,
    ) -> impl Future<Output = Result<FetchedHistory, String>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_store_as_their_serde_names() {
        for origin in PriceOrigin::ALL {
            let json = serde_json::to_string(&origin).unwrap();
            assert_eq!(json, format!("\"{}\"", origin.as_str()));
            assert_eq!(PriceOrigin::from_stored(origin.as_str()), Some(origin));
        }
        assert_eq!(PriceOrigin::from_stored("broker"), None);
        assert_eq!(PriceOrigin::from_stored("YAHOO"), None);
        // A refresh never replaces what it didn't fetch.
        assert!(!PriceOrigin::FETCHED.contains(&PriceOrigin::Manual));
    }
}
