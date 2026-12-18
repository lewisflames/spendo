use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;

use crate::db::AppError;

use super::cache::list_commodities;

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SymbolOverride {
    pub commodity_guid: String,
    pub mnemonic: String,
    pub namespace: String,
    pub full_name: Option<String>,
    pub symbol: Option<String>,
}

/// Normalize free-text Yahoo symbols: trim + ASCII-uppercase (`aapl` →
/// `AAPL`, `btc-eur` → `BTC-EUR`). Rejects empty, overlong (>32) or values
/// containing whitespace, `/`, `?` or `#` (URL path breakers).
pub(super) fn normalize_symbol(input: &str) -> Result<String, AppError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Enter a Yahoo symbol, like AAPL".to_string(),
        ));
    }
    if trimmed.len() > 32 {
        return Err(AppError::Validation(
            "Keep the symbol under 32 characters".to_string(),
        ));
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '/' | '?' | '#'))
    {
        return Err(AppError::Validation(
            "Symbols can't have spaces, '/', '?' or '#'".to_string(),
        ));
    }
    Ok(trimmed.to_ascii_uppercase())
}

/// commodity_guid -> override symbol. Errors propagate: the table is created
/// by `init_db`, so a failure here means a real DB problem, not a legacy book.
pub(super) fn symbol_override_map(conn: &Connection) -> Result<HashMap<String, String>, AppError> {
    let mut stmt = conn.prepare("SELECT commodity_guid, symbol FROM symbol_overrides")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<Result<HashMap<_, _>, _>>()?)
}

pub(crate) fn fetch_symbol_overrides_inner(
    conn: &Connection,
) -> Result<Vec<SymbolOverride>, AppError> {
    let commodities = list_commodities(conn)?;
    let overrides = symbol_override_map(conn)?;
    Ok(commodities
        .into_iter()
        .map(|c| SymbolOverride {
            commodity_guid: c.guid.clone(),
            mnemonic: c.mnemonic,
            namespace: c.namespace,
            full_name: c.full_name,
            symbol: overrides.get(&c.guid).cloned(),
        })
        .collect())
}

/// Guard against typos: the commodity must exist and be priceable
/// (non-CURRENCY, non-template).
pub(super) fn set_symbol_override_inner(
    conn: &Connection,
    commodity_guid: String,
    normalized: String,
) -> Result<SymbolOverride, AppError> {
    let (mnemonic, namespace, full_name): (String, String, Option<String>) = conn
        .query_row(
            "SELECT mnemonic, namespace, fullname FROM commodities WHERE guid = ?1",
            [&commodity_guid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(AppError::from)?
        .ok_or_else(|| AppError::NotFound(format!("Unknown commodity: {commodity_guid}")))?;
    if namespace == "CURRENCY" || namespace == "template" {
        return Err(AppError::Validation(
            "Symbol overrides apply to securities only".to_string(),
        ));
    }
    conn.execute(
        "INSERT INTO symbol_overrides (commodity_guid, symbol) VALUES (?1, ?2)
         ON CONFLICT(commodity_guid) DO UPDATE SET symbol = excluded.symbol",
        rusqlite::params![commodity_guid, normalized],
    )?;
    Ok(SymbolOverride {
        commodity_guid,
        mnemonic,
        namespace,
        full_name,
        symbol: Some(normalized),
    })
}

pub(super) fn delete_symbol_override_inner(
    conn: &Connection,
    commodity_guid: &str,
) -> Result<(), AppError> {
    conn.execute(
        "DELETE FROM symbol_overrides WHERE commodity_guid = ?1",
        [commodity_guid],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_db;

    fn setup_commodities() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_db(&conn).unwrap();
        conn.execute(
            "INSERT INTO commodities (guid, mnemonic, namespace, fullname) VALUES
             ('c-aapl', 'AAPL', 'NASDAQ', 'Apple'),
             ('c-eur', 'EUR', 'CURRENCY', NULL)",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn normalize_symbol_uppercases_and_trims() {
        assert_eq!(normalize_symbol("  aapl ").unwrap(), "AAPL");
        assert_eq!(normalize_symbol("btc-eur").unwrap(), "BTC-EUR");
        assert_eq!(normalize_symbol("^GSPC").unwrap(), "^GSPC");
        assert!(normalize_symbol("").is_err());
        assert!(normalize_symbol("   ").is_err());
        assert!(normalize_symbol("AA PL").is_err());
        assert!(normalize_symbol("A/B").is_err());
        assert!(normalize_symbol(&"A".repeat(33)).is_err());
    }

    #[test]
    fn override_map_empty_without_rows() {
        let conn = setup_commodities();
        assert!(symbol_override_map(&conn).unwrap().is_empty());
        let list = fetch_symbol_overrides_inner(&conn).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].commodity_guid, "c-aapl");
        assert_eq!(list[0].symbol, None);
    }

    #[test]
    fn override_set_overwrites_and_delete_removes() {
        let conn = setup_commodities();
        set_symbol_override_inner(&conn, "c-aapl".to_string(), "AAPL".to_string()).unwrap();
        assert_eq!(
            symbol_override_map(&conn).unwrap().get("c-aapl").cloned(),
            Some("AAPL".to_string())
        );

        set_symbol_override_inner(&conn, "c-aapl".to_string(), "AAPL.DE".to_string()).unwrap();
        assert_eq!(
            symbol_override_map(&conn).unwrap().get("c-aapl").cloned(),
            Some("AAPL.DE".to_string())
        );

        delete_symbol_override_inner(&conn, "c-aapl").unwrap();
        assert!(symbol_override_map(&conn).unwrap().is_empty());
    }

    #[test]
    fn override_rejects_currencies_and_unknown_commodities() {
        let conn = setup_commodities();
        assert!(
            set_symbol_override_inner(&conn, "c-eur".to_string(), "EUR=X".to_string()).is_err()
        );
        assert!(
            set_symbol_override_inner(&conn, "missing".to_string(), "AAPL".to_string()).is_err()
        );
    }
}
