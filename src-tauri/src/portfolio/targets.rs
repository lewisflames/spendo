//! Rebalance allocation targets (book-scoped config).

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::db::{with_tx_err, AppError};
use crate::sql;

/// Percentage-point slack that absorbs floating-point dust when validating the
/// target sum (e.g. 33.4 + 33.3 + 33.3).
const TARGET_SUM_EPSILON: f64 = 1e-6;

/// Saved rebalance target for one commodity. Book-scoped user config like
/// `import_rules`.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AllocationTarget {
    pub commodity_guid: String,
    pub target_pct: f64,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AllocationTargetInput {
    pub commodity_guid: String,
    pub target_pct: f64,
}

pub(crate) fn fetch_allocation_targets_inner(
    conn: &Connection,
) -> Result<Vec<AllocationTarget>, AppError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT t.commodity_guid, t.target_pct
             FROM allocation_targets t
             JOIN commodities c ON c.guid = t.commodity_guid
             ORDER BY c.mnemonic ASC, t.commodity_guid ASC",
        )
        .map_err(AppError::from)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(AllocationTarget {
                commodity_guid: row.get(0)?,
                target_pct: row.get(1)?,
            })
        })
        .map_err(AppError::from)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(AppError::from)?;
    Ok(rows)
}

/// Reject values that could never describe an allocation: out-of-range or
/// non-finite percentages, duplicates, sums above 100%, unknown commodities.
fn validate_allocation_targets(
    conn: &Connection,
    targets: &[AllocationTargetInput],
) -> Result<(), AppError> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut total = 0.0;
    for t in targets {
        if !t.target_pct.is_finite() || !(0.0..=100.0).contains(&t.target_pct) {
            return Err(AppError::Validation(format!(
                "Keep the target for {} between 0 and 100",
                t.commodity_guid
            )));
        }
        if !seen.insert(t.commodity_guid.as_str()) {
            return Err(AppError::Validation(format!(
                "You listed {} twice. Keep one row per holding",
                t.commodity_guid
            )));
        }
        total += t.target_pct;
    }
    if total > 100.0 + TARGET_SUM_EPSILON {
        return Err(AppError::Validation(
            "Those targets add up to more than 100%. Trim them back".to_string(),
        ));
    }

    // Validate GUIDs in chunks so a large portfolio never builds one massive
    // `IN (…)` list. Duplicates are already rejected, so a matching count
    // means every GUID exists.
    for chunk in targets.chunks(sql::MAX_IN_PARAMS) {
        let placeholders = sql::in_clause(chunk.len());
        let params: Vec<&dyn rusqlite::ToSql> = chunk
            .iter()
            .map(|t| &t.commodity_guid as &dyn rusqlite::ToSql)
            .collect();
        let count: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM commodities WHERE guid IN ({placeholders})"),
                params.as_slice(),
                |row| row.get(0),
            )
            .map_err(AppError::from)?;
        if count as usize != chunk.len() {
            return Err(AppError::Validation(
                "One of those targets points somewhere unknown. Refresh and try again".to_string(),
            ));
        }
    }
    Ok(())
}

/// Replace the book's targets wholesale (the payload is tiny and the client
/// always has the full picture). Wrapped in a transaction so a failed insert
/// can't leave a half-saved allocation behind.
pub(super) fn save_allocation_targets_inner(
    conn: &Connection,
    targets: &[AllocationTargetInput],
) -> Result<Vec<AllocationTarget>, AppError> {
    validate_allocation_targets(conn, targets)?;
    with_tx_err(conn, || {
        conn.prepare_cached("DELETE FROM allocation_targets")?
            .execute([])?;
        let mut stmt = conn.prepare_cached(
            "INSERT INTO allocation_targets (commodity_guid, target_pct) VALUES (?1, ?2)",
        )?;
        for t in targets {
            stmt.execute(params![t.commodity_guid, t.target_pct])?;
        }
        Ok::<(), AppError>(())
    })?;
    fetch_allocation_targets_inner(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portfolio::tests::setup_valued_portfolio;

    fn target(commodity_guid: &str, target_pct: f64) -> AllocationTargetInput {
        AllocationTargetInput {
            commodity_guid: commodity_guid.to_string(),
            target_pct,
        }
    }

    #[test]
    fn allocation_targets_round_trip_and_replace() {
        let conn = setup_valued_portfolio();
        assert!(fetch_allocation_targets_inner(&conn).unwrap().is_empty());

        let saved =
            save_allocation_targets_inner(&conn, &[target("c-aapl", 60.0), target("c-xyz", 40.0)])
                .unwrap();
        // Mnemonic order (AAPL before XYZ), values preserved.
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].commodity_guid, "c-aapl");
        assert_eq!(saved[0].target_pct, 60.0);
        assert_eq!(saved[1].commodity_guid, "c-xyz");
        assert_eq!(saved[1].target_pct, 40.0);

        // A bulk replace drops targets that are no longer sent.
        let replaced = save_allocation_targets_inner(&conn, &[target("c-xyz", 100.0)]).unwrap();
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].commodity_guid, "c-xyz");
        assert_eq!(replaced[0].target_pct, 100.0);

        // The full snapshot survives a fresh read.
        assert_eq!(fetch_allocation_targets_inner(&conn).unwrap(), replaced);

        // An empty list clears the book's targets.
        assert!(save_allocation_targets_inner(&conn, &[])
            .unwrap()
            .is_empty());
        assert!(fetch_allocation_targets_inner(&conn).unwrap().is_empty());
    }

    #[test]
    fn allocation_targets_reject_invalid_values() {
        let conn = setup_valued_portfolio();

        // Out-of-range and non-finite percentages.
        for (pct, label) in [
            (-0.1, "negative"),
            (100.1, "over 100"),
            (f64::NAN, "nan"),
            (f64::INFINITY, "infinite"),
        ] {
            assert!(
                save_allocation_targets_inner(&conn, &[target("c-aapl", pct)]).is_err(),
                "accepted {label} target {pct}"
            );
        }

        // Sum above 100, duplicates and unknown commodities.
        assert!(save_allocation_targets_inner(
            &conn,
            &[target("c-aapl", 60.0), target("c-xyz", 50.0)]
        )
        .is_err());
        assert!(save_allocation_targets_inner(
            &conn,
            &[target("c-aapl", 10.0), target("c-aapl", 20.0)]
        )
        .is_err());
        assert!(save_allocation_targets_inner(&conn, &[target("missing", 10.0)]).is_err());

        // Failed writes leave the stored state untouched, and boundary values
        // (0 and 100, sum exactly 100) are accepted.
        assert!(fetch_allocation_targets_inner(&conn).unwrap().is_empty());
        let saved =
            save_allocation_targets_inner(&conn, &[target("c-aapl", 100.0), target("c-xyz", 0.0)])
                .unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].target_pct, 0.0);
    }

    #[test]
    fn allocation_targets_cascade_with_commodity_delete() {
        let conn = setup_valued_portfolio();
        save_allocation_targets_inner(&conn, &[target("c-aapl", 50.0), target("c-xyz", 50.0)])
            .unwrap();

        // Removing the commodity drops its target but leaves the rest
        // untouched. Its account goes first: accounts keep their commodity.
        conn.execute_batch(
            "DELETE FROM splits WHERE account_guid = 'broker';
             DELETE FROM accounts WHERE guid = 'broker';
             DELETE FROM commodities WHERE guid = 'c-aapl';",
        )
        .unwrap();
        let remaining = fetch_allocation_targets_inner(&conn).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].commodity_guid, "c-xyz");
    }
}
