mod account_detail;
mod accounts;
mod accounts_mut;
mod attachments;
mod backups;
mod book_file;
mod books;
mod budgets;
mod csv_import;
mod db;
mod dividends;
mod ecb;
mod export;
mod fx;
mod home;
mod import_rules;
mod init;
mod launch;
mod logging;
mod lots;
mod manual_prices;
mod migrations;
mod nav;
mod payees;
#[cfg(test)]
mod perf_bench;
mod portfolio;
mod presence;
mod price_source;
mod prices;
mod reconcile;
mod reports;
mod schedules;
mod schema;
mod search;
mod settings;
#[cfg(feature = "smoke")]
mod smoke;
mod spending;
mod sql;
mod statement_files;
mod sync_conflicts;
mod sync_ignore;
mod tags;
mod tax;
mod title_bar;
mod transactions;
mod transit;
mod tree;
mod undo;
mod units;
mod updates;
mod utils;
#[cfg(test)]
mod visibility_tests;
mod yahoo;

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use db::AppState;
use tauri::Manager;

pub fn run() {
    // Share the `ring` crypto provider with `tauri-plugin-updater` so reqwest
    // doesn't pull in a second TLS stack (`aws-lc-rs`).
    let _ = rustls::crypto::ring::default_provider().install_default();
    #[cfg(feature = "smoke")]
    smoke::require_isolation();
    #[cfg(feature = "smoke")]
    let dialog = smoke::dialog_plugin();
    #[cfg(not(feature = "smoke"))]
    let dialog = tauri_plugin_dialog::init();

    #[expect(
        clippy::disallowed_macros,
        reason = "tauri's generated context prints an eprintln! if building it panics"
    )]
    let mut context = tauri::generate_context!();
    // Linux builds the main window in `setup`, once the title bar setting
    // is read, so it never opens with the wrong decorations.
    if cfg!(target_os = "linux") {
        for window in &mut context.config_mut().app.windows {
            window.create = false;
        }
    }
    let builder = specta_builder();
    let mut app = tauri::Builder::default();
    // Dev builds skip it: `tauri:dev` shares the identifier with an installed
    // Spendo (or another checkout's dev run) and would hand over to it and quit.
    if !cfg!(debug_assertions) {
        app = app.plugin(launch::single_instance_plugin());
    }
    app.manage(launch::PendingOpen::default())
        .plugin(logging::plugin())
        .plugin(window_state_plugin())
        .plugin(dialog)
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            log::info!(
                "Spendo {} starting on {} {}",
                app.package_info().version,
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            let app_data_dir = app
                .path()
                .app_data_dir()
                .expect("Failed to get app data dir");
            std::fs::create_dir_all(&app_data_dir).ok();
            // Sweep previews left by an earlier session off the main thread so
            // window creation never waits on cache directory walks.
            let preview_dir = app
                .path()
                .app_cache_dir()
                .expect("Failed to get app cache dir")
                .join(attachments::PREVIEW_DIR_NAME);
            {
                let bg_preview_dir = preview_dir.clone();
                std::thread::spawn(move || attachments::clear_preview_dir(&bg_preview_dir));
            }

            // Document model: start on the lightweight placeholder so the main
            // window paints immediately, while a background thread opens and
            // migrates any remembered book. `StartupGate` holds session/book
            // IPC commands until that open settles so the frontend never sees a
            // false book-less state.
            let presence = Arc::new(presence::Presence::new(presence::Device::load(
                &app_data_dir,
            )));
            // A book this launch was given opens through the frontend like
            // any other switch (recent books, errors as toasts), so the
            // remembered one isn't reopened, and claimed, just to be swapped out.
            let launch_book = launch::launch_book();
            let remembered = match launch_book {
                Some(_) => None,
                None => books::read_last_book(&app_data_dir).filter(|p| p.is_file()),
            };

            let placeholder =
                db::open_placeholder().expect("Failed to initialize placeholder database");
            let book_generation = Arc::new(AtomicU64::new(0));
            let db = Arc::new(db::Database::new(
                placeholder,
                book_generation.clone(),
                db::emit_book_mutated(app.handle().clone()),
            ));
            let db_path = Arc::new(Mutex::new(None));
            let (startup_tx, startup) = if remembered.is_some() {
                let (tx, gate) = db::StartupGate::pending();
                (Some(tx), gate)
            } else {
                (None, db::StartupGate::ready())
            };

            presence::start_heartbeat_thread(presence.clone());
            app.manage(AppState {
                db: db.clone(),
                undo: Arc::new(undo::UndoStack::new(book_generation.clone())),
                book_generation,
                db_path: db_path.clone(),
                app_data_dir: app_data_dir.clone(),
                presence: presence.clone(),
                preview_dir,
                startup,
            });
            if cfg!(target_os = "linux") {
                create_main_window(app)?;
            }
            if let Some(path) = launch_book {
                launch::request_open(app.handle(), path);
            }

            if let Some(path) = remembered {
                std::thread::spawn(move || {
                    struct ReadyGuard(Option<tokio::sync::watch::Sender<bool>>);
                    impl Drop for ReadyGuard {
                        fn drop(&mut self) {
                            if let Some(tx) = self.0.take() {
                                let _ = tx.send(true);
                            }
                        }
                    }
                    let _ready = ReadyGuard(startup_tx);
                    match books::open_book_checked(
                        &path,
                        &app_data_dir,
                        &presence,
                        presence::Claim::Open,
                    ) {
                        Ok((conn, access, identity)) => {
                            let swapped = db::with_swap_conn(
                                &db,
                                "startup::open_remembered_book",
                                |live| {
                                    book_file::stage_verified_watch(&conn, identity.as_ref())?;
                                    *live = conn;
                                    Ok(())
                                },
                            );
                            match swapped {
                                Ok(()) => {
                                    *db::lock(&db_path) = Some(path.clone());
                                    books::write_last_book(&app_data_dir, &path).ok();
                                    presence.adopt(Some(&path), access);
                                }
                                Err(e) => {
                                    log::warn!(
                                        "remembered book changed while opening, starting book-less: {e}"
                                    );
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("remembered book unreadable, starting book-less: {e}");
                            books::clear_last_book(&app_data_dir);
                        }
                    }
                    drop(_ready);
                    backups::start_daily_thread(db, app_data_dir);
                });
            } else {
                log::info!("no book to reopen, starting book-less");
                backups::start_daily_thread(db, app_data_dir);
            }
            Ok(())
        })
        .invoke_handler(builder.invoke_handler())
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| {
            // Finder opening a `.spendo` file, at launch or while running.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                launch::open_urls(app, urls);
            }
            // Quitting lets go of the book: other devices may open it at once
            // instead of waiting for our marker to go stale.
            // Attachment previews don't outlive the session either.
            if let tauri::RunEvent::Exit = event {
                if let Some(state) = app.try_state::<AppState>() {
                    state.presence.release();
                    attachments::clear_preview_dir(&state.preview_dir);
                }
            }
        });
}

/// Builds the main window from its config (the label stays `main`, so
/// capabilities, single-instance focus and window state apply as before),
/// decorated unless this device chose Spendo's own title bar
/// (`title_bar.rs`). Linux only, but compiled everywhere so macOS builds
/// check it too.
fn create_main_window(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let style = match app.path().app_config_dir() {
        Ok(dir) => title_bar::load(&dir),
        Err(e) => {
            log::warn!("no app config dir for the title bar setting: {e}");
            title_bar::TitleBarStyle::default()
        }
    };
    log::info!("opening the window with the {style:?} title bar");
    app.manage(title_bar::LaunchTitleBar(style));
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .cloned()
        .ok_or("no main window in the config")?;
    tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?
        .decorations(style.decorated())
        .build()?;
    Ok(())
}

/// Restores the window's size, position and maximized state from the last
/// graceful quit. The state lives per device in the app config dir
/// (`.window-state.json`), never in the book: books sync between screens of
/// different sizes. A saved position on no connected monitor is skipped and
/// the window system places the window. Decorations and visibility stay with
/// the platform: macOS's Overlay title bar from its config, Linux's from the
/// title bar setting (`create_main_window`).
fn window_state_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    use tauri_plugin_window_state::{Builder, StateFlags};
    Builder::new()
        .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
        .build()
}

/// Every command the frontend can call. The same list feeds the IPC handler
/// and the generated TypeScript bindings (`src/lib/bindings.ts`).
pub fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            home::bootstrap_session,
            home::fetch_home_data,
            home::fetch_net_worth_trend,
            books::fetch_active_book,
            books::book_files_exist,
            launch::take_pending_book_open,
            books::open_book,
            books::create_book_at,
            books::save_book_as,
            books::close_book,
            books::reload_changed_book,
            books::take_over_book,
            books::fetch_book_holder,
            sync_conflicts::list_sync_conflicts,
            sync_conflicts::review_sync_conflict,
            sync_ignore::check_journal_ignore,
            backups::fetch_backups,
            backups::create_backup,
            backups::delete_backup,
            backups::restore_backup,
            init::set_base_currency,
            settings::clear_app_db,
            settings::get_book_settings,
            settings::set_book_setting,
            csv_import::csv_detect,
            csv_import::csv_preview,
            csv_import::csv_commit,
            csv_import::delete_csv_preset,
            csv_import::parse_statement_csv,
            import_rules::fetch_import_rules,
            import_rules::create_import_rule,
            import_rules::update_import_rule,
            import_rules::delete_import_rule,
            import_rules::move_import_rule,
            accounts::fetch_accounts,
            accounts::fetch_account_list,
            accounts::fetch_balance_sheet,
            accounts::fetch_nav_roots,
            accounts::fetch_book_currencies,
            nav::fetch_nav_badges,
            accounts_mut::create_account,
            accounts_mut::update_account,
            accounts_mut::delete_account,
            transactions::fetch_transactions,
            transactions::fetch_transaction,
            transactions::fetch_payee_template,
            transactions::fetch_transaction_heatmap,
            transactions::create_transaction,
            transactions::update_transaction,
            transactions::delete_transaction,
            transactions::bulk_edit_transactions,
            undo::undo_change,
            tags::fetch_tags,
            tags::rename_tag,
            tags::delete_tag,
            payees::fetch_payees,
            payees::rename_payee,
            payees::delete_payee,
            tax::fetch_tax_summary,
            tax::fetch_tax_roles,
            tax::save_tax_roles,
            export::export_tax_summary_csv,
            attachments::fetch_attachments,
            attachments::add_attachments,
            attachments::delete_attachment,
            attachments::export_attachment,
            attachments::open_attachment,
            reconcile::fetch_reconcile_info,
            reconcile::mark_reconcile_splits,
            reconcile::finish_reconciliation,
            reconcile::reopen_last_reconciliation,
            reconcile::fetch_reconcile_summaries,
            statement_files::fetch_reconcile_statements,
            statement_files::add_reconcile_statement_files,
            statement_files::delete_reconcile_statement_file,
            statement_files::open_reconcile_statement_file,
            export::export_transactions_csv,
            export::export_accounts_csv,
            prices::refresh_prices,
            account_detail::fetch_account_detail,
            account_detail::fetch_account_overview,
            account_detail::fetch_account_transactions,
            account_detail::fetch_account_balance_trend,
            reports::fetch_pnl_report,
            reports::fetch_pnl_trend,
            spending::fetch_spending_report,
            prices::fetch_symbol_overrides,
            prices::set_symbol_override,
            prices::delete_symbol_override,
            manual_prices::save_manual_price,
            manual_prices::delete_manual_price,
            manual_prices::set_manual_prices_only,
            budgets::set_budget_year_amount,
            budgets::fetch_budget_years,
            budgets::delete_budget_year,
            budgets::fetch_budget_vs_actual,
            budgets::fetch_budget_detail,
            budgets::fetch_budget_date_range,
            schedules::create_schedule,
            schedules::update_schedule,
            schedules::delete_schedule,
            schedules::set_schedule_active,
            schedules::fetch_schedules,
            schedules::fetch_schedule,
            schedules::post_schedule_occurrence,
            schedules::skip_schedule_occurrence,
            schedules::post_due_schedules,
            transit::fetch_transit_check,
            portfolio::fetch_portfolio_data,
            portfolio::fetch_holding_detail,
            portfolio::fetch_holding_overview,
            portfolio::fetch_holding_transactions,
            portfolio::fetch_holding_meta,
            portfolio::fetch_allocation_targets,
            portfolio::save_allocation_targets,
            dividends::set_dividend_links,
            portfolio::fetch_realized_gains,
            export::export_realized_gains_csv,
            search::search_global,
            logging::open_logs_folder,
            updates::fetch_install_kind,
            title_bar::fetch_title_bar,
            title_bar::set_title_bar_style,
        ])
        // Counts and ids are far below 2^53; they already cross IPC as numbers.
        .dangerously_cast_bigints_to_number()
        .disable_serde_phases()
        .semantic_types(
            specta_typescript::semantic::Configuration::empty().enable_lossless_floats(),
        )
}

#[cfg(test)]
mod bindings {
    use std::path::PathBuf;

    const HEADER: &str =
        "// Generated by `bun run bindings` from the Rust commands; do not edit.\n";

    fn committed_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/lib/bindings.ts")
    }

    fn render() -> String {
        let dir = std::env::temp_dir().join(format!("spendo-bindings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bindings.ts");
        super::specta_builder()
            .export(
                specta_typescript::Typescript::default().header(HEADER),
                &path,
            )
            .expect("export TypeScript bindings");
        let out = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        out
    }

    /// CI runs this: the committed bindings must match the Rust commands.
    #[test]
    fn bindings_are_current() {
        let committed = std::fs::read_to_string(committed_path()).unwrap_or_default();
        assert!(
            committed == render(),
            "src/lib/bindings.ts is stale: run `bun run bindings` and commit the result"
        );
    }

    /// `bun run bindings` (ignored by a plain `cargo test`).
    #[test]
    #[ignore]
    fn export_bindings() {
        std::fs::write(committed_path(), render()).unwrap();
    }
}
