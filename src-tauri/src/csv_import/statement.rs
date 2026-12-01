use super::*;

// ── Statement rows for reconcile ─────────────────────────────────────────────
//
// The reconcile page matches a bank statement CSV against its candidates. It
// reuses the importer's detection, mapping and cell parsers, but posts
// nothing: rows only need a date, a description, the signed amount and (when
// mapped) the running balance. Matching itself happens in the frontend
// (`$lib/features/reconcile/statement-match.ts`).

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StatementCsvInput {
    pub path: String,
    /// Hash from `csv_detect`; parsing refuses a file that changed since.
    pub file_sha256: String,
    #[serde(default)]
    pub encoding: Option<String>,
    #[serde(default)]
    pub delimiter: Option<String>,
    #[serde(default)]
    pub has_header: Option<bool>,
    pub mapping: CsvMapping,
    /// `"dmy"` (default) or `"mdy"`, as in the importer.
    #[serde(default)]
    pub date_preference: Option<String>,
    /// Remember the mapping as this header layout's preset, with this account
    /// as its target (the importer's category fallback is kept).
    #[serde(default)]
    pub remember_for_account: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StatementCsvRow {
    /// 0-based data row index (header excluded), in file order.
    pub key: i64,
    pub post_date: Option<String>,
    pub description: String,
    /// Signed amount as the statement shows it (money in is positive).
    pub amount: Option<Units>,
    /// Running balance after this row, when a balance column is mapped and
    /// the cell reads as a number.
    pub balance: Option<Units>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StatementCsvResult {
    pub filename: String,
    pub rows: Vec<StatementCsvRow>,
}

/// Parse every data row of a statement file with the given mapping.
fn parse_statement_rows(
    records: &[Vec<String>],
    has_header: bool,
    mapping: &CsvMapping,
    date_preference: &str,
) -> Result<Vec<StatementCsvRow>, AppError> {
    let column_count = records.iter().map(|r| r.len()).max().unwrap_or(0);
    if column_count == 0 {
        return Err(AppError::Validation(
            "That CSV has no columns. Check the delimiter and try again".to_string(),
        ));
    }
    let use_pair = validate_mapping(mapping, column_count)?;
    let data: &[Vec<String>] = if has_header {
        records.get(1..).unwrap_or(&[])
    } else {
        records
    };
    let dot_is_thousands = detect_dot_thousands(data, use_pair, mapping);

    let rows = data
        .iter()
        .enumerate()
        .map(|(i, cells)| {
            let description = cell_at(cells, Some(mapping.desc_col)).trim().to_string();
            let balance = {
                let raw = cell_at(cells, mapping.balance_col);
                if raw.trim().is_empty() {
                    None
                } else {
                    parse_csv_amount(&raw, dot_is_thousands).ok()
                }
            };
            let date = parse_date_cell(cells, mapping.date_col, date_preference);
            let amount = parse_amount_cell(cells, use_pair, mapping, dot_is_thousands);
            let error = match (&date, &amount) {
                (Err(e), _) | (_, Err(e)) => Some(e.to_string()),
                _ => None,
            };
            StatementCsvRow {
                key: i as i64,
                post_date: date.ok(),
                description,
                amount: amount.ok(),
                balance,
                error,
            }
        })
        .collect();
    Ok(rows)
}

/// Decoded records plus the effective header flag and delimiter.
struct StatementFile {
    records: Vec<Vec<String>>,
    has_header: bool,
    delimiter: String,
}

fn read_statement_file(input: &StatementCsvInput, bytes: &[u8]) -> Result<StatementFile, AppError> {
    ensure_unchanged_file(bytes, &input.file_sha256)?;
    let (text, _) = decode_bytes(bytes, input.encoding.as_deref());
    let (delim_byte, delimiter) = parse_delimiter(input.delimiter.as_deref(), &text)?;
    let records = parse_records(&text, delim_byte)?;
    let has_header = input.has_header.unwrap_or_else(|| {
        records
            .first()
            .map(|r| looks_like_header(r))
            .unwrap_or(false)
    });
    Ok(StatementFile {
        records,
        has_header,
        delimiter,
    })
}

/// Upsert the statement's mapping as its header layout's preset. The
/// importer's category fallback survives; a new preset has none yet.
fn remember_statement_mapping(
    conn: &Connection,
    input: &StatementCsvInput,
    file: &StatementFile,
    account_guid: &str,
) -> Result<(), AppError> {
    let headers = if file.has_header {
        file.records.first().cloned().unwrap_or_default()
    } else {
        Vec::new()
    };
    let Some(signature) = preset_signature(&headers, file.has_header) else {
        return Ok(());
    };
    let offset_account_guid = load_preset(conn, &signature)?
        .map(|p| p.offset_account_guid)
        .unwrap_or_default();
    save_preset(
        conn,
        &CsvPreset {
            signature,
            name: preset_name(&headers),
            encoding: input.encoding.clone(),
            delimiter: file.delimiter.clone(),
            has_header: file.has_header,
            date_preference: input
                .date_preference
                .clone()
                .unwrap_or_else(|| "dmy".to_string()),
            mapping: input.mapping.clone(),
            target_account_guid: account_guid.to_string(),
            offset_account_guid,
        },
    )
}

/// Read a bank statement CSV for reconcile. Nothing is posted; with
/// `rememberForAccount` the mapping is saved like an import's.
#[tauri::command]
#[specta::specta]
pub async fn parse_statement_csv(
    state: State<'_, AppState>,
    input: StatementCsvInput,
) -> Result<StatementCsvResult, AppError> {
    let path = input.path.clone();
    let (input, file, rows) = run_io(move || {
        let bytes = read_file_bytes(&path)?;
        let file = read_statement_file(&input, &bytes)?;
        let date_preference = input.date_preference.as_deref().unwrap_or("dmy");
        let rows = parse_statement_rows(
            &file.records,
            file.has_header,
            &input.mapping,
            date_preference,
        )?;
        Ok((input, file, rows))
    })
    .await?;
    let filename = filename_of(&input.path);
    if let Some(account_guid) = input.remember_for_account.clone() {
        run_blocking(state.db.clone(), move |conn| {
            remember_statement_mapping(conn, &input, &file, &account_guid)
        })
        .await?;
    }
    Ok(StatementCsvResult { filename, rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(text: &str) -> Vec<Vec<String>> {
        parse_records(text, b',').unwrap()
    }

    fn mapping(amount: usize, balance: Option<usize>) -> CsvMapping {
        CsvMapping {
            date_col: 0,
            desc_col: 1,
            amount_col: Some(amount),
            debit_col: None,
            credit_col: None,
            num_col: None,
            notes_col: None,
            balance_col: balance,
        }
    }

    #[test]
    fn statement_rows_carry_amount_and_balance() {
        let recs = records(
            "Date,Description,Amount,Balance\n\
             02/03/2026,Market,-12.50,987.50\n\
             01/03/2026,Salary,1000.00,1000.00\n",
        );
        let rows = parse_statement_rows(&recs, true, &mapping(2, Some(3)), "dmy").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, 0);
        assert_eq!(rows[0].post_date.as_deref(), Some("2026-03-02"));
        assert_eq!(rows[0].description, "Market");
        assert_eq!(rows[0].amount, Some(Units::from_cents(-1_250)));
        assert_eq!(rows[0].balance, Some(Units::from_cents(98_750)));
        assert_eq!(rows[1].amount, Some(Units::from_cents(100_000)));
        assert!(rows.iter().all(|r| r.error.is_none()));
    }

    #[test]
    fn bad_rows_report_an_error_and_keep_the_rest() {
        let recs = records(
            "Date,Description,Amount,Balance\n\
             not a date,Market,-12.50,\n\
             01/03/2026,Opening,0.00,n/a\n\
             01/03/2026,Salary,1000.00,\n",
        );
        let rows = parse_statement_rows(&recs, true, &mapping(2, Some(3)), "dmy").unwrap();
        assert!(rows[0].error.is_some());
        assert_eq!(rows[0].amount, Some(Units::from_cents(-1_250)));
        // A zero amount is no statement line; an unreadable balance is just absent.
        assert!(rows[1].error.is_some());
        assert_eq!(rows[1].balance, None);
        assert!(rows[2].error.is_none());
        assert_eq!(rows[2].balance, None);
    }

    #[test]
    fn balance_column_out_of_range_is_refused() {
        let recs = records("Date,Description,Amount\n01/03/2026,Salary,10\n");
        assert!(matches!(
            parse_statement_rows(&recs, true, &mapping(2, Some(5)), "dmy"),
            Err(AppError::Validation(_))
        ));
    }

    #[test]
    fn remembering_keeps_the_importer_category() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::init_db(&conn).unwrap();
        let file = StatementFile {
            records: records("Date,Description,Amount\n01/03/2026,Salary,10\n"),
            has_header: true,
            delimiter: ",".to_string(),
        };
        let headers = file.records[0].clone();
        let signature = preset_signature(&headers, true).unwrap();
        save_preset(
            &conn,
            &CsvPreset {
                signature: signature.clone(),
                name: "old".to_string(),
                encoding: None,
                delimiter: ",".to_string(),
                has_header: true,
                date_preference: "dmy".to_string(),
                mapping: mapping(2, None),
                target_account_guid: "old-bank".to_string(),
                offset_account_guid: "groceries".to_string(),
            },
        )
        .unwrap();
        let input = StatementCsvInput {
            path: "statement.csv".to_string(),
            file_sha256: String::new(),
            encoding: None,
            delimiter: None,
            has_header: None,
            mapping: mapping(2, Some(1)),
            date_preference: Some("mdy".to_string()),
            remember_for_account: Some("bank".to_string()),
        };
        remember_statement_mapping(&conn, &input, &file, "bank").unwrap();
        let preset = load_preset(&conn, &signature).unwrap().unwrap();
        assert_eq!(preset.target_account_guid, "bank");
        assert_eq!(preset.offset_account_guid, "groceries");
        assert_eq!(preset.mapping.balance_col, Some(1));
        assert_eq!(preset.date_preference, "mdy");
    }
}
