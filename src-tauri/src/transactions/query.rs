use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};

use crate::accounts;
use crate::db::AppError;
use crate::fx;
use crate::payees;
use crate::sql;
use crate::tags;
use crate::units::{Quantity, Units, QUANTITY_UNITS, VALUE_UNITS};
use crate::utils::{self, SortDir, TxSortKey};

use super::{
    Filters, HeatmapPoint, PayeeTemplate, SplitDetail, SplitInfo, TemplateSplit, TransactionDetail,
    TransactionDetailResult, TransactionRow, TransactionsResult,
};

/// SQLite caps bound parameters per statement; chunk large GUID lists so a
/// full-width transaction page (or export) can never hit "too many SQL
/// variables". Each chunk holds whole transaction GUIDs, so per-transaction
/// ordering/totals are unaffected.
const MAX_IN_PARAMS: usize = sql::MAX_IN_PARAMS;

/// Cap on inline `IN (?1, ...)` parameters per account/category subtree filter
/// so two simultaneous subtree filters plus date/search never approach SQLite's
/// bound-parameter limit. Larger subtrees fall back to a non-correlated
/// `t.guid IN (SELECT ... WITH RECURSIVE ...)` subquery.
const MAX_SUBTREE_IN_PARAMS: usize = sql::MAX_IN_PARAMS / 2;

/// Split row enriched with fields only the transaction-detail view renders.
#[derive(Debug, Clone)]
struct SplitData {
    info: SplitInfo,
    account_type: String,
    /// Raw signed quantity (`quantity_units`) — share counts for
    /// investment accounts; equals `amount` for plain currency accounts.
    quantity: Quantity,
    /// Reconcile state ('n' new, 'c' cleared, 'y' reconciled).
    reconcile_state: Option<String>,
    /// Description of the split's account (falls back to its name in the UI).
    account_description: Option<String>,
    /// Optional code of the split's account, shown as a chip in the detail view.
    account_code: Option<String>,
    /// Mnemonic of the split account's commodity. Drives FX conversion of the
    /// transaction total and quantity display on the detail page.
    commodity: Option<String>,
}

impl SplitData {
    fn to_detail(&self) -> SplitDetail {
        SplitDetail {
            guid: self.info.guid.clone(),
            account_guid: self.info.account_guid.clone(),
            account_name: self.info.account_name.clone(),
            account_type: self.account_type.clone(),
            amount: self.info.amount,
            quantity: (self.quantity != Quantity::from_units(self.info.amount))
                .then_some(self.quantity),
            commodity: self.commodity.clone(),
            memo: self.info.memo.clone(),
            reconcile_state: self.reconcile_state.clone(),
            account_description: self.account_description.clone(),
            account_code: self.account_code.clone(),
        }
    }
}

/// Shared transaction-list WHERE builder. `param_offset` reserves leading
/// placeholder indices already used by the surrounding query. Date window and
/// search come from `sql::push_tx_date_search`; date bounds are validated so a
/// malformed value can't silently NULL out the comparison.
///
/// Tag and account/category filters use non-correlated `t.guid IN (SELECT ...)`
/// subqueries (pre-resolving account subtrees via `accounts::get_subaccount_guids`)
/// so SQLite builds a small ephemeral index once instead of risking an O(N^2)
/// correlated `EXISTS` plan.
pub(super) fn build_filter_conditions(
    conn: &Connection,
    filters: &Option<Filters>,
    param_offset: usize,
) -> Result<sql::WhereBuilder, AppError> {
    let mut w = sql::WhereBuilder::new(param_offset);
    w.visible();

    if let Some(ref f) = filters {
        let from = utils::validate_optional_iso_date(f.date_from.as_deref())?;
        let to = utils::validate_optional_iso_date(f.date_to.as_deref())?;
        sql::push_tx_date_search(&mut w, from.as_deref(), to.as_deref(), f.search.as_deref());
        if let Some(tag) = f.tag_guid.as_deref().filter(|g| !g.is_empty()) {
            w.add(
                "t.guid IN (SELECT tt.tx_guid FROM transaction_tags tt WHERE tt.tag_guid = {})",
                vec![Box::new(tag.to_string())],
            );
        }
        if let Some(payee) = f.payee_guid.as_deref().filter(|g| !g.is_empty()) {
            w.add("t.payee_guid = {}", vec![Box::new(payee.to_string())]);
        }
        for account in [&f.account_guid, &f.category_guid] {
            if let Some(account) = account.as_deref().filter(|g| !g.is_empty()) {
                let sub_guids = accounts::get_subaccount_guids(conn, account)?;
                if sub_guids.is_empty() {
                    w.push_raw("0 = 1");
                } else if sub_guids.len() <= MAX_SUBTREE_IN_PARAMS {
                    let markers = vec!["{}"; sub_guids.len()].join(", ");
                    let params: Vec<Box<dyn rusqlite::types::ToSql>> = sub_guids
                        .into_iter()
                        .map(|g| Box::new(g) as Box<dyn rusqlite::types::ToSql>)
                        .collect();
                    w.add(
                        &format!(
                            "t.guid IN (SELECT fs.tx_guid FROM splits fs WHERE fs.account_guid IN ({markers}))"
                        ),
                        params,
                    );
                } else {
                    // `UNION` (not `UNION ALL`) so a corrupt `parent_guid` cycle terminates.
                    w.add(
                        "t.guid IN (SELECT fs.tx_guid FROM splits fs WHERE fs.account_guid IN (\
                            WITH RECURSIVE sub(guid) AS (\
                                SELECT {} \
                                UNION \
                                SELECT a.guid FROM accounts a JOIN sub ON a.parent_guid = sub.guid\
                            ) SELECT guid FROM sub))",
                        vec![Box::new(account.to_string())],
                    );
                }
            }
        }
    }

    Ok(w)
}

/// Per-transaction split rows plus the FX-converted transaction total.
type SplitMaps = (HashMap<String, Vec<SplitData>>, HashMap<String, Units>);

/// Report currency + lazily loaded per-currency FX history shared by one
/// list/detail command. Single-currency books (and pages touching only the
/// report currency) never query `prices`, and foreign-currency rows load only
/// the specific currencies encountered.
struct FxContext {
    report_currency: String,
    report_guid: Option<Option<String>>,
    history: fx::FxHistory,
}

impl FxContext {
    fn load(conn: &Connection) -> Result<Self, AppError> {
        Ok(Self {
            report_currency: fx::report_currency_or_empty(conn)?,
            report_guid: None,
            history: fx::FxHistory::empty(),
        })
    }

    fn convert(
        &mut self,
        conn: &Connection,
        amount: Units,
        commodity: Option<&str>,
        post_date: &str,
    ) -> Result<Units, AppError> {
        if amount.is_zero() || self.report_currency.is_empty() {
            return Ok(amount);
        }
        let Some(currency) = commodity else {
            return Ok(amount);
        };
        if currency == self.report_currency {
            return Ok(amount);
        }
        let report_guid = match self.report_guid {
            Some(ref cached) => cached.as_deref(),
            None => self
                .report_guid
                .insert(fx::get_report_currency_guid(conn)?)
                .as_deref(),
        };
        let Some(rg) = report_guid else {
            return Ok(amount);
        };
        self.history.ensure_currency(conn, rg, currency)?;
        Ok(self
            .history
            .convert_units_on_date(amount, currency, &self.report_currency, post_date))
    }
}

fn fetch_splits_for_txns(conn: &Connection, guids: &[String]) -> Result<SplitMaps, AppError> {
    let mut ctx = FxContext::load(conn)?;
    fetch_splits_for_txns_with(conn, guids, &mut ctx)
}

fn fetch_splits_for_txns_with(
    conn: &Connection,
    guids: &[String],
    ctx: &mut FxContext,
) -> Result<SplitMaps, AppError> {
    if guids.is_empty() {
        return Ok((HashMap::new(), HashMap::new()));
    }

    let mut map: HashMap<String, Vec<SplitData>> = HashMap::new();
    let mut totals: HashMap<String, Units> = HashMap::new();

    for chunk in guids.chunks(MAX_IN_PARAMS) {
        let query_sql = format!(
            "SELECT s.guid, s.tx_guid, s.account_guid, a.name as account_name,
                    s.memo,
                    {} as amount,
                    {} as signed_amount,
                    t.post_date,
                    c.mnemonic as commodity,
                    {} as quantity,
                    a.description as account_description,
                    s.reconcile_state,
                    a.code as account_code,
                    a.account_type
             FROM splits s
             JOIN accounts a ON a.guid = s.account_guid
             LEFT JOIN commodities c ON c.guid = a.commodity_guid
             JOIN transactions t ON t.guid = s.tx_guid
             WHERE s.tx_guid IN ({})
             ORDER BY s.tx_guid,
                      ABS(s.value_units) DESC,
                      signed_amount ASC,
                      s.guid ASC",
            VALUE_UNITS,
            utils::signed_amount_expr(VALUE_UNITS, "a.account_type"),
            QUANTITY_UNITS,
            sql::in_clause(chunk.len())
        );

        let mut stmt = conn.prepare(&query_sql)?;
        let param_refs = sql::string_param_refs(chunk);

        let rows: Vec<(String, SplitData, Units, String)> = stmt
            .query_map(param_refs.as_slice(), |row| {
                Ok((
                    row.get::<_, String>(1)?, // tx_guid
                    SplitData {
                        info: SplitInfo {
                            guid: row.get(0)?,
                            account_guid: row.get(2)?,
                            account_name: row.get(3)?,
                            amount: row.get(5)?,
                            memo: row.get(4)?,
                        },
                        account_type: row.get(13)?,
                        commodity: row.get::<_, Option<String>>(8)?,
                        quantity: row.get(9)?,
                        account_description: row.get::<_, Option<String>>(10)?,
                        account_code: row.get::<_, Option<String>>(12)?,
                        reconcile_state: row.get::<_, Option<String>>(11)?,
                    },
                    row.get::<_, Units>(6)?,  // signed_amount
                    row.get::<_, String>(7)?, // post_date
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for (tx_guid, split, signed_amount, post_date) in rows {
            // Sorted by integer magnitude desc, then signed asc (outflow leg
            // first), so the first split per transaction is deterministic: its
            // signed value is the transaction total, converted to the report
            // currency at the transaction date's FX.
            if !totals.contains_key(&tx_guid) {
                let total =
                    ctx.convert(conn, signed_amount, split.commodity.as_deref(), &post_date)?;
                totals.insert(tx_guid.clone(), total);
            }
            map.entry(tx_guid).or_default().push(split);
        }
    }
    Ok((map, totals))
}

#[derive(Debug)]
struct TxRow {
    guid: String,
    post_date: String,
    description: Option<String>,
    num: Option<String>,
    notes: Option<String>,
}

fn map_tx_rows(conn: &Connection, rows: Vec<TxRow>) -> Result<Vec<TransactionRow>, AppError> {
    let mut ctx = FxContext::load(conn)?;
    map_tx_rows_with(conn, rows, &mut ctx)
}

fn map_tx_rows_with(
    conn: &Connection,
    rows: Vec<TxRow>,
    ctx: &mut FxContext,
) -> Result<Vec<TransactionRow>, AppError> {
    let guids: Vec<String> = rows.iter().map(|r| r.guid.clone()).collect();
    let (split_map, total_map) = fetch_splits_for_txns_with(conn, &guids, ctx)?;
    let mut tag_map = tags::tags_for_txns(conn, &guids)?;
    let mut payee_map = payees::payees_for_txns(conn, &guids)?;

    Ok(rows
        .into_iter()
        .map(|r| TransactionRow {
            tags: tag_map.remove(&r.guid).unwrap_or_default(),
            payee: payee_map.remove(&r.guid),
            splits: split_map
                .get(&r.guid)
                .map(|v| v.iter().map(|d| d.info.clone()).collect())
                .unwrap_or_default(),
            total_amount: total_map.get(&r.guid).copied().unwrap_or(Units::ZERO),
            guid: r.guid,
            post_date: r.post_date,
            description: r.description,
            num: r.num,
            notes: r.notes,
        })
        .collect())
}

/// FX-converted total per transaction, matching the totals computed by
/// [`fetch_splits_for_txns_with`] (leading split = largest integer magnitude,
/// then signed ascending, then guid) without running SQLite's full-table
/// `ROW_NUMBER()` sort over every split. Used to sort by amount before
/// paginating.
fn fetch_tx_totals(
    conn: &Connection,
    where_clause: &str,
    params: &[Box<dyn rusqlite::types::ToSql>],
    ctx: &mut FxContext,
) -> Result<Vec<(String, Units)>, AppError> {
    // Load account sign/commodity once (a few dozen rows) instead of joining
    // `accounts` + `commodities` on every split row.
    let acct_meta: HashMap<String, (bool, Option<String>)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT a.guid, a.account_type, c.mnemonic
             FROM accounts a
             LEFT JOIN commodities c ON c.guid = a.commodity_guid",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let guid: String = row.get(0)?;
                let account_type: String = row.get(1)?;
                let commodity: Option<String> = row.get(2)?;
                Ok((guid, (utils::is_credit_normal(&account_type), commodity)))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;
        rows
    };

    // Winner per transaction: (post_date, best_abs, best_signed, best_split_guid, commodity).
    struct Best {
        post_date: String,
        abs_raw: u64,
        signed: Units,
        split_guid: Option<String>,
        commodity: Option<String>,
    }

    let query_sql = format!(
        "SELECT t.guid, t.post_date, s.guid, s.account_guid, s.value_units
         FROM transactions t
         LEFT JOIN splits s ON s.tx_guid = t.guid
         {where_clause}"
    );
    let mut stmt = conn.prepare(&query_sql)?;
    let refs = sql::param_refs(params);
    let mut best_by_tx: HashMap<String, Best> = HashMap::new();
    let mut rows = stmt.query(refs.as_slice())?;
    while let Some(row) = rows.next()? {
        let tx_guid: String = row.get(0)?;
        let split_guid: Option<String> = row.get(2)?;
        if let Some(split_guid) = split_guid {
            let acct_guid: String = row.get(3)?;
            let value: Units = row.get(4)?;
            let (credit_normal, commodity) = acct_meta
                .get(&acct_guid)
                .map(|(cn, c)| (*cn, c.as_deref()))
                .unwrap_or((false, None));
            let signed = if credit_normal { -value } else { value };
            let abs_raw = value.raw().unsigned_abs();
            match best_by_tx.entry(tx_guid) {
                std::collections::hash_map::Entry::Occupied(mut occ) => {
                    let cur = occ.get_mut();
                    let better = match cur.split_guid.as_deref() {
                        None => true,
                        Some(cur_sg) => {
                            abs_raw > cur.abs_raw
                                || (abs_raw == cur.abs_raw
                                    && (signed < cur.signed
                                        || (signed == cur.signed && split_guid.as_str() < cur_sg)))
                        }
                    };
                    if better {
                        cur.abs_raw = abs_raw;
                        cur.signed = signed;
                        cur.split_guid = Some(split_guid);
                        cur.commodity = commodity.map(str::to_string);
                    }
                }
                std::collections::hash_map::Entry::Vacant(vac) => {
                    let post_date: String = row.get(1)?;
                    vac.insert(Best {
                        post_date,
                        abs_raw,
                        signed,
                        split_guid: Some(split_guid),
                        commodity: commodity.map(str::to_string),
                    });
                }
            }
        } else if let std::collections::hash_map::Entry::Vacant(vac) = best_by_tx.entry(tx_guid) {
            let post_date: String = row.get(1)?;
            vac.insert(Best {
                post_date,
                abs_raw: 0,
                signed: Units::ZERO,
                split_guid: None,
                commodity: None,
            });
        }
    }

    let mut out = Vec::with_capacity(best_by_tx.len());
    for (guid, best) in best_by_tx {
        let converted = ctx.convert(
            conn,
            best.signed,
            best.commodity.as_deref(),
            &best.post_date,
        )?;
        out.push((guid, converted));
    }
    Ok(out)
}

pub(crate) fn fetch_transactions_inner(
    conn: &Connection,
    page: i64,
    page_size: i64,
    filters: Option<Filters>,
    sort_by: Option<TxSortKey>,
    sort_dir: Option<SortDir>,
) -> Result<TransactionsResult, AppError> {
    let w = build_filter_conditions(conn, &filters, 0)?;
    let where_clause = w.where_clause();

    // Amount sorting needs the FX-converted totals, which are computed in
    // Rust. Fetch one lightweight total row per matching transaction (avoiding
    // a duplicate COUNT(*) query), clamp page into `1..=total_pages`, select
    // only the page slice via `select_nth_unstable_by` (O(N) instead of O(N log N)),
    // then enrich only the page's transactions.
    if sort_by == Some(TxSortKey::Amount) {
        let mut ctx = FxContext::load(conn)?;
        let mut totals = fetch_tx_totals(conn, &where_clause, &w.params, &mut ctx)?;
        let total = totals.len() as i64;
        let (page_size, total_pages, safe_page, offset) = utils::paginate(total, page, page_size);

        let ascending = sort_dir == Some(SortDir::Asc);
        let cmp = |a: &(String, Units), b: &(String, Units)| {
            let ord = a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0));
            if ascending {
                ord
            } else {
                ord.reverse()
            }
        };
        let start = offset as usize;
        let end = (start + page_size as usize).min(totals.len());
        let page_guids: Vec<String> = if start < end {
            if end < totals.len() {
                totals.select_nth_unstable_by(end, cmp);
                totals.truncate(end);
            }
            if start > 0 {
                totals.select_nth_unstable_by(start, cmp);
            }
            let slice = &mut totals[start..];
            slice.sort_unstable_by(cmp);
            slice.iter().map(|(guid, _)| guid.clone()).collect()
        } else {
            Vec::new()
        };

        // Fetch the page's transaction headers, preserving the sorted order.
        let mut rows_by_guid: HashMap<String, TxRow> = HashMap::new();
        for chunk in page_guids.chunks(MAX_IN_PARAMS) {
            let query_sql = format!(
                "SELECT guid, post_date, description, num, notes
                 FROM transactions
                 WHERE guid IN ({})",
                sql::in_clause(chunk.len())
            );
            let mut stmt = conn.prepare(&query_sql)?;
            let param_refs = sql::string_param_refs(chunk);
            let rows = stmt
                .query_map(param_refs.as_slice(), |row| {
                    Ok(TxRow {
                        guid: row.get(0)?,
                        post_date: row.get(1)?,
                        description: row.get(2)?,
                        num: row.get(3)?,
                        notes: row.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            for row in rows {
                rows_by_guid.insert(row.guid.clone(), row);
            }
        }
        let page_rows: Vec<TxRow> = page_guids
            .iter()
            .filter_map(|guid| rows_by_guid.remove(guid))
            .collect();

        let transactions = map_tx_rows_with(conn, page_rows, &mut ctx)?;

        return Ok(TransactionsResult {
            transactions,
            total,
            page: safe_page,
            page_size,
            total_pages,
        });
    }

    let order_clause = match (sort_by, sort_dir) {
        (Some(TxSortKey::Description), Some(SortDir::Asc)) => {
            "ORDER BY COALESCE(LOWER(description), '') ASC, guid ASC"
        }
        (Some(TxSortKey::Description), _) => {
            "ORDER BY COALESCE(LOWER(description), '') DESC, guid DESC"
        }
        (Some(TxSortKey::Date), Some(SortDir::Asc)) => "ORDER BY post_date ASC, guid ASC",
        _ => "ORDER BY post_date DESC, guid DESC",
    };

    // Unfiltered queries (`w` only holds `VISIBLE_TX_FILTER`): a covering-index
    // `COUNT(*)` plus an index-ordered `LIMIT/OFFSET` stops after `page_size`
    // rows instead of materializing every row in the table for `COUNT(*) OVER()`.
    if w.clauses.len() == 1 && w.params.is_empty() {
        let has_future = utils::has_future_transactions(conn)?;
        let eff_where = if has_future {
            where_clause.as_str()
        } else {
            ""
        };
        let count_sql = format!("SELECT COUNT(*) FROM transactions t{eff_where}");
        let total: i64 = conn
            .prepare_cached(&count_sql)?
            .query_row([], |row| row.get(0))?;
        let (page_size, total_pages, safe_page, offset) = utils::paginate(total, page, page_size);
        let rows: Vec<TxRow> = if total == 0 {
            Vec::new()
        } else {
            let page_sql = format!(
                "SELECT guid, post_date, description, num, notes
                 FROM transactions t{eff_where} {order_clause}
                 LIMIT ?1 OFFSET ?2"
            );
            let mut stmt = conn.prepare_cached(&page_sql)?;
            let mapped = stmt
                .query_map(rusqlite::params![page_size, offset], |row| {
                    Ok(TxRow {
                        guid: row.get(0)?,
                        post_date: row.get(1)?,
                        description: row.get(2)?,
                        num: row.get(3)?,
                        notes: row.get(4)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            mapped
        };
        let transactions = map_tx_rows(conn, rows)?;
        return Ok(TransactionsResult {
            transactions,
            total,
            page: safe_page,
            page_size,
            total_pages,
        });
    }

    let clamped_size = utils::clamp_page_size(page_size);
    let requested_page = page.max(1);
    let requested_offset = (requested_page - 1) * clamped_size;

    let limit_idx = w.params.len() + 1;
    let offset_idx = w.params.len() + 2;
    let query_sql = format!(
        "SELECT guid, post_date, description, num, notes, COUNT(*) OVER() AS total_cnt
         FROM transactions t{where_clause} {order_clause}
         LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
    );

    let fetch_page = |limit: i64, offset: i64| -> Result<(Vec<TxRow>, Option<i64>), AppError> {
        let mut query_stmt = conn.prepare(&query_sql)?;
        let limit_ref: &dyn rusqlite::types::ToSql = &limit;
        let offset_ref: &dyn rusqlite::types::ToSql = &offset;
        let mut refs = sql::param_refs(&w.params);
        refs.push(limit_ref);
        refs.push(offset_ref);

        let mut total_cnt: Option<i64> = None;
        let rows: Vec<TxRow> = query_stmt
            .query_map(refs.as_slice(), |row| {
                if total_cnt.is_none() {
                    total_cnt = Some(row.get(5)?);
                }
                Ok(TxRow {
                    guid: row.get(0)?,
                    post_date: row.get(1)?,
                    description: row.get(2)?,
                    num: row.get(3)?,
                    notes: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((rows, total_cnt))
    };

    let (mut rows, total_cnt) = fetch_page(clamped_size, requested_offset)?;
    let (total, page_size, total_pages, safe_page) = if let Some(total) = total_cnt {
        let (ps, tp, sp, _) = utils::paginate(total, requested_page, clamped_size);
        (total, ps, tp, sp)
    } else if requested_page == 1 {
        let (ps, tp, sp, _) = utils::paginate(0, 1, clamped_size);
        (0, ps, tp, sp)
    } else {
        // Out-of-range page (`offset >= total`): resolve the true total and
        // clamp to the last valid page.
        let count_sql = format!("SELECT COUNT(*) FROM transactions t{where_clause}");
        let mut count_stmt = conn.prepare(&count_sql)?;
        let param_refs = sql::param_refs(&w.params);
        let total: i64 = count_stmt.query_row(param_refs.as_slice(), |row| row.get(0))?;
        let (ps, tp, sp, clamped_offset) = utils::paginate(total, requested_page, clamped_size);
        if total > 0 {
            let (clamped_rows, _) = fetch_page(ps, clamped_offset)?;
            rows = clamped_rows;
        }
        (total, ps, tp, sp)
    };

    let transactions = map_tx_rows(conn, rows)?;

    Ok(TransactionsResult {
        transactions,
        total,
        page: safe_page,
        page_size,
        total_pages,
    })
}

/// Per-day transaction counts for the activity heatmap, honoring the same
/// filters and visibility window as the ledger list.
pub(crate) fn fetch_transaction_heatmap_inner(
    conn: &Connection,
    filters: Option<Filters>,
) -> Result<Vec<HeatmapPoint>, AppError> {
    let w = build_filter_conditions(conn, &filters, 0)?;
    let where_clause = w.where_clause();

    let query_sql = format!(
        "SELECT substr(t.post_date, 1, 10) AS day, COUNT(*) AS cnt
         FROM transactions t{where_clause}
         GROUP BY day
         ORDER BY day"
    );
    let mut stmt = conn.prepare(&query_sql)?;
    let param_refs = sql::param_refs(&w.params);

    let points = stmt
        .query_map(param_refs.as_slice(), |row| {
            Ok(HeatmapPoint {
                date: row.get(0)?,
                count: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(points)
}

/// Nearest neighbor of a transaction in the ledger list ordering
/// (`post_date DESC, guid DESC`), restricted to the same visibility window as
/// the list. `above = true` finds the row displayed above (more recent),
/// `false` the row below (older).
fn neighbor_guid(
    conn: &Connection,
    post_date: &str,
    guid: &str,
    above: bool,
) -> Result<Option<String>, AppError> {
    let (op, order) = if above {
        (">", "ORDER BY t.post_date ASC, t.guid ASC")
    } else {
        ("<", "ORDER BY t.post_date DESC, t.guid DESC")
    };
    let query_sql = format!(
        // Alias the table: VISIBLE_TX_FILTER qualifies its column as `t`.
        "SELECT t.guid FROM transactions t
         WHERE {}
           AND (t.post_date {op} ?1 OR (t.post_date = ?1 AND t.guid {op} ?2))
         {order}
         LIMIT 1",
        utils::VISIBLE_TX_FILTER
    );
    let mut stmt = conn.prepare_cached(&query_sql)?;
    stmt.query_row(rusqlite::params![post_date, guid], |row| row.get(0))
        .optional()
        .map_err(AppError::from)
}

pub(crate) fn fetch_transaction_inner(
    conn: &Connection,
    guid: &str,
) -> Result<Option<TransactionDetailResult>, AppError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT t.guid, t.post_date, t.description, t.num, t.notes
         FROM transactions t
         WHERE t.guid = ?1 AND {}",
        utils::VISIBLE_TX_FILTER
    ))?;
    let base = stmt
        .query_row([guid], |row| {
            Ok(TxRow {
                guid: row.get(0)?,
                post_date: row.get(1)?,
                description: row.get(2)?,
                num: row.get(3)?,
                notes: row.get(4)?,
            })
        })
        .optional()?;

    let Some(base) = base else {
        return Ok(None);
    };

    let guids = [base.guid.clone()];
    let (split_map, total_map) = fetch_splits_for_txns(conn, &guids)?;
    let attachment_count: i64 = conn
        .prepare_cached("SELECT COUNT(*) FROM attachments WHERE tx_guid = ?1")?
        .query_row([&base.guid], |row| row.get(0))?;
    let tags = tags::tags_for_txns(conn, &guids)?
        .remove(&base.guid)
        .unwrap_or_default();
    let payee = payees::payees_for_txns(conn, &guids)?.remove(&base.guid);

    let transaction = TransactionDetail {
        tags,
        payee,
        guid: base.guid.clone(),
        post_date: base.post_date.clone(),
        description: base.description,
        num: base.num,
        notes: base.notes,
        splits: split_map
            .get(&base.guid)
            .map(|v| v.iter().map(|d| d.to_detail()).collect())
            .unwrap_or_default(),
        total_amount: total_map.get(&base.guid).copied().unwrap_or(Units::ZERO),
        attachment_count,
    };

    let prev_guid = neighbor_guid(conn, &base.post_date, &base.guid, true)?;
    let next_guid = neighbor_guid(conn, &base.post_date, &base.guid, false)?;

    Ok(Some(TransactionDetailResult {
        transaction,
        prev_guid,
        next_guid,
    }))
}

/// Latest visible transaction with this payee (same-day ties go to the one
/// entered last), `None` when it has none. Memos stay behind: they describe
/// that one occurrence.
pub(crate) fn fetch_payee_template_inner(
    conn: &Connection,
    payee_guid: &str,
) -> Result<Option<PayeeTemplate>, AppError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT t.guid, t.post_date FROM transactions t
         WHERE t.payee_guid = ?1 AND {}
         ORDER BY t.post_date DESC, t.rowid DESC
         LIMIT 1",
        utils::VISIBLE_TX_FILTER
    ))?;
    let latest: Option<(String, String)> = stmt
        .query_row([payee_guid], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((tx_guid, post_date)) = latest else {
        return Ok(None);
    };
    let (mut split_map, _) = fetch_splits_for_txns(conn, std::slice::from_ref(&tx_guid))?;
    let splits = split_map
        .remove(&tx_guid)
        .unwrap_or_default()
        .iter()
        .map(|s| {
            let detail = s.to_detail();
            TemplateSplit {
                account_guid: detail.account_guid,
                amount: detail.amount,
                quantity: detail.quantity,
            }
        })
        .collect();
    Ok(Some(PayeeTemplate {
        transaction_guid: tx_guid,
        post_date: post_date.get(..10).unwrap_or(&post_date).to_string(),
        splits,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::bulk::{resolve_bulk_guids, BulkTarget};
    use super::super::mutate::create_transaction_inner;
    use super::super::test_helpers::*;
    use super::*;
    use crate::transactions::TxInput;

    /// Exercises neighbor_guid's visibility-window query, which must alias
    /// `transactions` as `t` to match the shared filter fragment.
    #[test]
    fn detail_returns_neighbors_in_ledger_order() {
        let conn = setup();

        // Ledger order is newest-first: `prev` is the more recent row.
        let oldest = fetch_transaction_inner(&conn, "t1")
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(oldest.prev_guid.as_deref(), Some("t2"));
        assert_eq!(oldest.next_guid, None);

        let newest = fetch_transaction_inner(&conn, "t2")
            .expect("query runs")
            .expect("tx exists");
        assert_eq!(newest.prev_guid, None);
        assert_eq!(newest.next_guid.as_deref(), Some("t1"));
    }

    /// The heatmap must reuse the shared visibility-window filter: future-dated
    /// transactions stay out of the per-day counts.
    #[test]
    fn heatmap_counts_visible_transactions_per_day() {
        let conn = setup();
        conn.execute(
            "INSERT INTO transactions (guid, post_date) VALUES ('t3', '2099-01-01')",
            [],
        )
        .unwrap();

        let points = fetch_transaction_heatmap_inner(&conn, None).expect("query runs");
        assert_eq!(
            points,
            vec![
                HeatmapPoint {
                    date: "2024-01-10".into(),
                    count: 1
                },
                HeatmapPoint {
                    date: "2024-02-05".into(),
                    count: 1
                }
            ]
        );
    }

    #[test]
    fn payee_template_copies_the_latest_visible_transaction() {
        let conn = setup_two_accounts();
        let create = |date: &str, cents: i64| {
            let mut input = balanced_input();
            input.post_date = date.to_string();
            input.payee = Some("Mercadona".to_string());
            input.splits[0].amount = Units::from_cents(-cents);
            input.splits[1].amount = Units::from_cents(cents);
            create_transaction_inner(&conn, input).expect("create runs")
        };
        create("2024-03-01", 1_000);
        let same_day_later = create("2024-03-05", 2_000);
        create("2024-03-05", 3_000);
        let payee: String = conn
            .query_row("SELECT guid FROM payees", [], |r| r.get(0))
            .unwrap();
        // A future-dated transaction stays outside the visibility window.
        let future = create("2024-03-10", 9_000);
        conn.execute(
            "UPDATE transactions SET post_date = '2099-01-01' WHERE guid = ?1",
            [&future],
        )
        .unwrap();

        let template = fetch_payee_template_inner(&conn, &payee)
            .expect("query runs")
            .expect("payee has transactions");
        assert_ne!(template.transaction_guid, same_day_later);
        assert_eq!(template.post_date, "2024-03-05");
        let mut splits: Vec<(String, Units)> = template
            .splits
            .iter()
            .map(|s| (s.account_guid.clone(), s.amount))
            .collect();
        splits.sort();
        assert_eq!(
            splits,
            [
                ("checking".to_string(), Units::from_cents(-3_000)),
                ("groceries".to_string(), Units::from_cents(3_000)),
            ],
            "same-day ties go to the transaction entered last"
        );
        assert!(template.splits.iter().all(|s| s.quantity.is_none()));

        assert_eq!(
            fetch_payee_template_inner(&conn, "no-such-payee").unwrap(),
            None
        );
    }

    /// Regression: malformed filter dates used to make `date(?, '+1 day')`
    /// NULL and silently return zero rows instead of an error.
    #[test]
    fn list_rejects_malformed_date_filters() {
        let conn = setup();
        let err = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: None,
                date_from: Some("2024-1-5".to_string()),
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("Invalid date"),
            "unexpected: {err}"
        );

        let err = fetch_transaction_heatmap_inner(
            &conn,
            Some(Filters {
                search: None,
                date_from: None,
                date_to: Some("01/02/2024".to_string()),
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("Invalid date"),
            "unexpected: {err}"
        );
    }

    #[test]
    fn list_filters_sorts_and_paginates_visible_transactions() {
        let conn = setup_two_accounts();
        conn.execute(
            "UPDATE transactions SET description = 'Coffee' WHERE guid = 't1'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE transactions SET description = 'Rent' WHERE guid = 't2'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transactions (guid, post_date, description) VALUES ('t3', '2099-01-01', 'Future')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO splits (guid, tx_guid, account_guid, value_units, quantity_units)
             VALUES ('s-t3', 't3', 'checking', 10000, 100000000)",
            [],
        )
        .unwrap();

        // Future-dated rows stay hidden from the list.
        let all = fetch_transactions_inner(&conn, 1, 50, None, None, None).unwrap();
        assert_eq!(all.total, 2);
        assert_eq!(
            all.transactions
                .iter()
                .map(|t| t.guid.as_str())
                .collect::<Vec<_>>(),
            vec!["t2", "t1"]
        );

        // Search and date range combine with AND.
        let filtered = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: Some("coffee".into()),
                date_from: Some("2024-02-01".into()),
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(filtered.total, 0);

        let search = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: Some("coffee".into()),
                date_from: None,
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(search.total, 1);
        assert_eq!(search.transactions[0].guid, "t1");

        // Page 2 of size 1 holds the older transaction.
        let page2 = fetch_transactions_inner(&conn, 2, 1, None, None, None).unwrap();
        assert_eq!(page2.page, 2);
        assert_eq!(page2.total_pages, 2);
        assert_eq!(page2.transactions.len(), 1);
        assert_eq!(page2.transactions[0].guid, "t1");

        // Amount sorting uses the FX-converted transaction total.
        let asc = fetch_transactions_inner(
            &conn,
            1,
            50,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Asc),
        )
        .unwrap();
        assert_eq!(asc.transactions[0].guid, "t2");
        let desc = fetch_transactions_inner(
            &conn,
            1,
            50,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Desc),
        )
        .unwrap();
        assert_eq!(desc.transactions[0].guid, "t1");

        // Amount-sorted pagination slices the sorted list and still enriches
        // only the page's transactions with their totals.
        let amount_page_1 = fetch_transactions_inner(
            &conn,
            1,
            1,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Desc),
        )
        .unwrap();
        assert_eq!(amount_page_1.total_pages, 2);
        assert_eq!(amount_page_1.transactions[0].guid, "t1");
        assert_eq!(
            amount_page_1.transactions[0].total_amount,
            Units::from_cents(5_000)
        );
        let amount_page_2 = fetch_transactions_inner(
            &conn,
            2,
            1,
            None,
            Some(TxSortKey::Amount),
            Some(SortDir::Desc),
        )
        .unwrap();
        assert_eq!(amount_page_2.transactions[0].guid, "t2");
        assert_eq!(
            amount_page_2.transactions[0].total_amount,
            Units::from_cents(-1_500)
        );
    }

    #[test]
    fn list_filters_by_tag_and_searches_tag_names() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, tagged_input(&["Summer trip"])).unwrap();
        create_transaction_inner(&conn, tagged_input(&["work"])).unwrap();
        let trip = tags::ensure_tag(&conn, "Summer trip").unwrap();

        let by_tag = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: None,
                date_from: None,
                date_to: None,
                tag_guid: Some(trip),
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(by_tag.total, 1);
        assert_eq!(by_tag.transactions[0].guid, a);
        assert_eq!(by_tag.transactions[0].tags[0].name, "Summer trip");

        let by_search = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                search: Some("summer".into()),
                date_from: None,
                date_to: None,
                tag_guid: None,
                payee_guid: None,
                account_guid: None,
                category_guid: None,
            }),
            None,
            None,
        )
        .unwrap();
        assert_eq!(by_search.total, 1);
    }

    #[test]
    fn list_filters_by_account_and_category_take_in_sub_accounts() {
        let conn = setup_bulk();
        conn.execute_batch(
            "INSERT INTO accounts (guid, name, account_type, parent_guid, placeholder, commodity_guid)
             VALUES ('food', 'Food', 'EXPENSE', 'root', 1, 'c-eur'),
                    ('snacks', 'Snacks', 'EXPENSE', 'food', 0, 'c-eur');",
        )
        .unwrap();
        let spend = |category: &str| TxInput {
            splits: vec![
                split("checking", Units::from_cents(-500), None),
                split(category, Units::from_cents(500), None),
            ],
            ..balanced_input()
        };
        let groceries = create_transaction_inner(&conn, spend("groceries")).unwrap();
        let snacks = create_transaction_inner(&conn, spend("snacks")).unwrap();
        create_transaction_inner(&conn, spend("dining")).unwrap();

        let listed = |account: Option<&str>, category: Option<&str>| {
            let filters = Some(Filters {
                account_guid: account.map(str::to_string),
                category_guid: category.map(str::to_string),
                ..Filters::default()
            });
            let mut guids: Vec<String> =
                fetch_transactions_inner(&conn, 1, 50, filters, None, None)
                    .unwrap()
                    .transactions
                    .into_iter()
                    .map(|t| t.guid)
                    .collect();
            guids.sort();
            guids
        };
        let sorted = |mut v: Vec<String>| {
            v.sort();
            v
        };

        // A parent category lists its children's transactions.
        assert_eq!(listed(None, Some("food")), vec![snacks.clone()]);
        // Split amounts stay signed as stored: the paying account is negative,
        // which the list's "from → to" label relies on.
        let food = Some(Filters {
            category_guid: Some("food".to_string()),
            ..Filters::default()
        });
        let row = fetch_transactions_inner(&conn, 1, 50, food, None, None)
            .unwrap()
            .transactions
            .remove(0);
        let amount_in = |account: &str| {
            row.splits
                .iter()
                .find(|s| s.account_guid == account)
                .unwrap()
                .amount
        };
        assert_eq!(amount_in("checking"), Units::from_cents(-500));
        assert_eq!(amount_in("snacks"), Units::from_cents(500));
        // Sorting by amount runs its own query around the same conditions.
        let by_amount = fetch_transactions_inner(
            &conn,
            1,
            50,
            Some(Filters {
                category_guid: Some("food".to_string()),
                ..Filters::default()
            }),
            Some(TxSortKey::Amount),
            None,
        )
        .unwrap();
        assert_eq!(by_amount.total, 1);
        assert_eq!(by_amount.transactions[0].guid, snacks);
        // Both filters must hold at once.
        assert_eq!(
            listed(Some("checking"), Some("groceries")),
            vec![groceries.clone()]
        );
        // Every account hangs off the root, so it lists everything.
        let everything = listed(None, None);
        assert_eq!(listed(Some("root"), None), everything);
        assert!(listed(Some("placeholder"), None).is_empty());
        // Unknown account GUID yields empty cleanly.
        assert!(listed(Some("no-such-account"), None).is_empty());
        // Empty strings mean "any", like the other guid filters.
        assert_eq!(listed(Some(""), Some("")), everything);

        // The heatmap and bulk "all matching" share the same WHERE builder.
        let heat = fetch_transaction_heatmap_inner(
            &conn,
            Some(Filters {
                category_guid: Some("food".to_string()),
                ..Filters::default()
            }),
        )
        .unwrap();
        assert_eq!(heat.iter().map(|p| p.count).sum::<i64>(), 1);
        let matched = resolve_bulk_guids(
            &conn,
            &BulkTarget::Matching {
                filters: Some(Filters {
                    category_guid: Some("food".to_string()),
                    ..Filters::default()
                }),
                expected_count: 1,
            },
        )
        .unwrap();
        assert_eq!(sorted(matched), vec![snacks]);
    }

    #[test]
    fn list_filters_by_payee_and_searches_payee_names() {
        let conn = setup_bulk();
        let a = create_transaction_inner(&conn, payee_input("Corte Inglés")).unwrap();
        create_transaction_inner(&conn, payee_input("Renfe")).unwrap();
        let corte = payees::ensure_payee(&conn, "Corte Inglés").unwrap();

        let filters = |search: Option<&str>, payee_guid: Option<String>| {
            Some(Filters {
                search: search.map(str::to_string),
                date_from: None,
                date_to: None,
                tag_guid: None,
                payee_guid,
                account_guid: None,
                category_guid: None,
            })
        };
        let by_payee =
            fetch_transactions_inner(&conn, 1, 50, filters(None, Some(corte)), None, None).unwrap();
        assert_eq!(by_payee.total, 1);
        assert_eq!(by_payee.transactions[0].guid, a);
        assert_eq!(
            by_payee.transactions[0]
                .payee
                .as_ref()
                .map(|p| p.name.as_str()),
            Some("Corte Inglés")
        );

        let by_search =
            fetch_transactions_inner(&conn, 1, 50, filters(Some("ingl"), None), None, None)
                .unwrap();
        assert_eq!(by_search.total, 1);
    }

    #[test]
    fn list_clamps_out_of_range_pages_in_date_and_amount_sorts() {
        let conn = setup();
        // 2 visible transactions -> page_size=1 gives total_pages=2.
        for sort in [None, Some(TxSortKey::Amount)] {
            let over =
                fetch_transactions_inner(&conn, 99, 1, None, sort, Some(SortDir::Desc)).unwrap();
            assert_eq!(over.total, 2);
            assert_eq!(over.total_pages, 2);
            assert_eq!(over.page, 2);
            assert_eq!(over.transactions.len(), 1);

            let under =
                fetch_transactions_inner(&conn, 0, 1, None, sort, Some(SortDir::Desc)).unwrap();
            assert_eq!(under.page, 1);
            assert_eq!(under.transactions.len(), 1);
        }
    }
}
