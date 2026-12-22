//! MyLore — Tauri application (library crate).
//!
//! Layers (spec §83): `commands` (thin IPC) → `application` (services) →
//! `domain` (pure) ⇐ `infrastructure` (sqlx repos, providers, fs, keyring).

pub mod application;
pub mod commands;
pub mod domain;
pub mod error;
pub mod infrastructure;

use std::sync::Arc;

use tauri::Emitter;
use tauri::Manager;

use crate::application::app_health::AppHealth;
use crate::application::backup_service::BackupService;
use crate::application::image_service::ImageService;
use crate::application::providers::settings::ProviderSettingsService;
use crate::application::task_service::TaskManager;
use crate::infrastructure::keyring::{FileSecretStore, SecretStore};
use crate::infrastructure::providers::StdEntryBuilder;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_panic_hook();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Startup timing (MISSION-094): the database phase is the bulk of
            // pre-window work; log its duration so regressions surface.
            let startup = std::time::Instant::now();
            let data_dir = app.path().app_data_dir()?;
            infrastructure::logging::init(&data_dir.join("logs"));
            // AniList OAuth client secret lives OUTSIDE the repo (MISSION-130):
            // `{data_dir}/anilist.client-secret` or ANILIST_CLIENT_SECRET env.
            application::providers::oauth::init_secret(&data_dir);

            let db_path = data_dir.join("mylore.db");
            // Managed so `db_security_status` can locate the file for header
            // sniffing (MISSION-138): the pool alone doesn't expose its path.
            app.manage(db_path.clone());
            // Shared secret pipeline (provider keys + DB passphrase).
            let secret_store = Arc::new(FileSecretStore::load(data_dir.join("api_keys.json")));
            app.manage(secret_store.clone() as Arc<dyn SecretStore>);
            // Encryption key precedence: env override → stored passphrase.
            let db_key = infrastructure::db::encryption_key_from_env().or_else(|| {
                secret_store
                    .get(commands::db_security::DB_KEY_ENTRY)
                    .ok()
                    .flatten()
            });
            if db_key.is_some() {
                tracing::info!("database encryption enabled (SQLCipher)");
            }

            // Pre-migration safety backup (MISSION-087): when the schema is
            // about to move forward, snapshot the old database first. Best
            // effort — a failed backup logs a warning and startup continues.
            match tauri::async_runtime::block_on(BackupService::pre_migration_backup(
                &db_path,
                db_key.as_deref(),
            )) {
                Ok(Some(report)) => {
                    tracing::info!(path = %report.path, "pre-migration backup created")
                }
                Ok(None) => {}
                Err(error) => tracing::warn!(%error, "pre-migration backup failed; continuing"),
            }

            // MISSION-088 / MISSION-179 (code-review #10): a database that is
            // corrupt *or cannot be opened at all* must not abort setup — the
            // window has to appear so the recovery screen can offer a restore
            // or a fresh start. `open_for_startup` reports `healthy = false`
            // with an inert pool instead of failing.
            let opened = tauri::async_runtime::block_on(infrastructure::db::open_for_startup(
                &db_path,
                db_key.as_deref(),
            ));
            let pool = opened.pool;
            let database_ok = opened.healthy;
            if database_ok {
                tracing::info!(
                    db = %db_path.display(),
                    ms = startup.elapsed().as_millis() as u64,
                    "database opened"
                );
                if let Err(error) =
                    tauri::async_runtime::block_on(infrastructure::db::migrate(&pool))
                {
                    // Refusing to touch a schema that does not match is right;
                    // dying silently is not. Log it (so the reason is on disk),
                    // say it on stderr, show it, then exit non-zero.
                    fatal_startup_error(
                        app,
                        "The database schema could not be updated, so MyLore stopped \
                         before touching your data.",
                        &format!(
                            "{error}\n\nDatabase: {}\nBackups: {}\nLogs: {}",
                            db_path.display(),
                            data_dir.join("backups").display(),
                            data_dir.join("logs").display()
                        ),
                    );
                }
            } else {
                tracing::error!("database unavailable; starting in recovery mode");
            }
            app.manage(pool.clone());
            app.manage(Arc::new(AppHealth::new(database_ok)));

            // Provider set: default configs, layered with persisted enabled
            // flags + keyring keys. Rebuilt on settings changes (MISSION-063).
            let settings = Arc::new(
                ProviderSettingsService::load(
                    infrastructure::providers::default_provider_configs(),
                    data_dir.join("providers.json"),
                    // Shared secret pipeline (MISSION-139): the SAME Arc handle
                    // the db-security commands use, so a provider-key write and
                    // a passphrase write can never clobber each other.
                    secret_store.clone(),
                    Arc::new(StdEntryBuilder),
                )
                .map_err(std::io::Error::other)?,
            );
            app.manage(settings);

            let images_dir = data_dir.join("images");
            app.manage(Arc::new(ImageService::new(pool.clone(), &images_dir)));

            // Backup service (MISSION-084): archives under
            // `{data_dir}/backups`, cached assets from `{data_dir}/images`.
            let backups = Arc::new(BackupService::new(pool, &data_dir).with_encryption_key(db_key));

            // Automatic backup check (MISSION-086): shortly after startup,
            // create a backup when the preference is on and the newest
            // archive is older than the configured interval. Skipped in
            // recovery mode — the pool is inert and the library unreadable.
            if database_ok {
                let auto_backups = backups.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                    match auto_backups.auto_backup_if_due().await {
                        Ok(Some(report)) => {
                            tracing::info!(path = %report.path, "automatic backup created")
                        }
                        Ok(None) => {}
                        Err(error) => tracing::warn!(%error, "automatic backup failed"),
                    }
                });
            }
            app.manage(backups);

            // NovelUpdates fetch bridge (MISSION-129): a visible mini webview
            // lives on novelupdates.com; provider requests run inside it via
            // same-origin fetch (HttpOnly clearance rides automatically) and
            // answers come back through an intercepted navigation. The window
            // hides itself after the first successful round-trip.
            let nu_state = Arc::new(infrastructure::nu_bridge::BridgeState::default());
            infrastructure::nu_bridge::init_global(nu_state.clone());
            {
                use tauri::WebviewUrl;
                let nav_state = nu_state.clone();
                match tauri::WebviewWindowBuilder::new(
                    app,
                    infrastructure::nu_bridge::WINDOW_LABEL,
                    WebviewUrl::External(
                        infrastructure::nu_bridge::TARGET_URL
                            .parse()
                            .expect("nu url"),
                    ),
                )
                .inner_size(340.0, 220.0)
                // Lifecycle that actually works (field-tested): the window
                // must be SHOWN at creation or WebView2 never starts the
                // page; but it is hidden again on this same setup tick, long
                // before the first frame paints, so users never see it. A
                // shown-then-hidden webview keeps executing scripts, fetches
                // included. skip_taskbar keeps the taskbar clean for the
                // brief moment and while a challenge re-surfaces it.
                .skip_taskbar(true)
                .on_navigation(move |url| {
                    infrastructure::nu_bridge::handle_report_navigation(&nav_state, url)
                })
                .title("MyLore · NovelUpdates link")
                .build()
                {
                    Ok(window) => {
                        infrastructure::nu_bridge::attach_window(&window);
                        let _ = window.hide(); // never visible to the user
                        tracing::info!(
                            window = %window.label(),
                            "NovelUpdates bridge window started"
                        );
                    }
                    Err(error) => {
                        tracing::error!(
                            %error,
                            "failed to create the NovelUpdates bridge window"
                        );
                    }
                }
            }

            tracing::info!(
                ms = startup.elapsed().as_millis() as u64,
                "startup services ready"
            );

            // Background task manager (MISSION-070): every long operation runs
            // as a cancelable task; changes stream to the UI as `task_changed`.
            let task_manager = TaskManager::with_emitter({
                let handle = app.handle().clone();
                move |snapshot| {
                    let _ = handle.emit("task-changed", snapshot);
                }
            });
            app.manage(Arc::new(task_manager));

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::media::media_create,
            commands::media::media_list,
            commands::media::media_facets,
            commands::media::media_count,
            commands::media::media_get,
            commands::media::media_update,
            commands::media::media_overrides,
            commands::images::media_set_cover,
            commands::media::media_search,
            commands::discover::search_external,
            commands::discover::provider_get_details,
            commands::import::import_provider,
            commands::import::import_file_preview,
            commands::import::import_file_detect,
            commands::import::import_commit,
            commands::import::import_csv_headers,
            commands::enrich::media_enrich,
            commands::export::export_media,
            commands::backup::backup_create,
            commands::backup::backup_validate,
            commands::backup::backup_restore,
            commands::backup::backup_prefs_get,
            commands::backup::backup_prefs_set,
            commands::backup::backup_list,
            commands::backup::backup_delete,
            commands::recovery::app_health,
            commands::recovery::recover_start_fresh,
            commands::recovery::recover_restore,
            commands::providers::providers_list,
            commands::providers::provider_set_enabled,
            commands::providers::provider_set_key,
            commands::providers::provider_test_connection,
            commands::providers::anilist_oauth_start,
            commands::db_security::db_security_status,
            commands::db_security::db_enable_encryption,
            commands::db_security::db_disable_encryption,
            commands::db_security::db_get_passphrase,
            commands::images::asset_resolve,
            commands::images::assets_resolve,
            commands::dashboard::dashboard_summary,
            commands::node::media_nodes,
            commands::node::node_progress_set,
            commands::node::node_progress_range,
            commands::node::node_progress_next,
            commands::trash::media_delete,
            commands::trash::trash_list,
            commands::trash::trash_restore,
            commands::trash::trash_purge,
            commands::tasks::task_list,
            commands::tasks::task_get,
            commands::tasks::task_cancel,
            commands::bulk::tracking_bulk_set_status,
            commands::bulk::media_bulk_add_tag,
            commands::bulk::media_bulk_delete,
            commands::collection::collection_list,
            commands::collection::collection_create,
            commands::collection::collection_create_smart,
            commands::collection::collection_update_smart,
            commands::collection::collection_rename,
            commands::collection::collection_delete,
            commands::collection::collection_members,
            commands::collection::collection_bulk_add,
            commands::collection::collection_remove_member,
            commands::collection::collection_reorder,
            commands::tracking::tracking_get,
            commands::tracking::tracking_set_status,
            commands::tracking::tracking_set_auto_track,
            commands::review::review_get,
            commands::review::review_list,
            commands::review::review_save,
            commands::review::review_acknowledge_warnings,
            commands::review::review_delete,
            commands::stats::stats_summary,
            commands::calendar::calendar_month,
            commands::recap::recap_year,
            commands::reading::reading_recap,
            commands::reading_group::reading_group_prefs_get,
            commands::reading_group::reading_group_prefs_set,
            commands::reading_group::reading_group_list,
            commands::reading_group::reading_group_create,
            commands::reading_group::reading_group_rename,
            commands::reading_group::reading_group_delete,
            commands::reading_group::reading_group_view,
            commands::reading_group::reading_group_add_member,
            commands::reading_group::reading_group_remove_member,
            commands::reading_group::reading_group_shelf,
            commands::reading_group::reading_group_set_shelf,
            commands::reading_group::reading_group_copy_work,
            commands::reading_group::reading_group_notes,
            commands::reading_group::reading_group_add_note,
            commands::reading_group::reading_group_update_note,
            commands::reading_group::reading_group_delete_note,
            commands::reading_group::reading_group_export,
            commands::reading_group::reading_group_import,
            commands::reading_group::reading_group_work_key,
            commands::reading_group_p2p::reading_group_key_status,
            commands::reading_group_p2p::reading_group_key_rotate,
            commands::reading_group_p2p::reading_group_invite_create,
            commands::reading_group_p2p::reading_group_invite_accept,
            commands::reading_group_p2p::reading_group_note_state,
            commands::reading_group_p2p::reading_group_note_edit,
            commands::reading_group_p2p::reading_group_note_sync,
            commands::reading_group_p2p::reading_group_relays_get,
            commands::reading_group_p2p::reading_group_relays_set,
            commands::reading_group_p2p::reading_group_sync_now,
            commands::media::media_tags,
            commands::media::media_add_tag,
            commands::media::media_remove_tag,
            commands::merge::merge_plan,
            commands::merge::merge_apply
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Write every panic to the log as well as to stderr.
///
/// A release build has no console (`windows_subsystem = "windows"` in
/// `main.rs`), so a panic that only reaches stderr is invisible to the user *and*
/// absent from the log file — which is how a rejected migration turned into "the
/// window flashes and nothing is written anywhere". The hook runs before the
/// subscriber exists only for the very earliest failures, which still reach
/// stderr.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|location| location.to_string())
            .unwrap_or_else(|| "unknown location".to_string());
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-text panic payload".to_string());
        tracing::error!(%location, %message, "panic");
        previous(info);
    }));
}

/// A failure that stops the process with no window to show: log it, flush the
/// log, print it, show it, and exit non-zero (MISSION-118).
fn fatal_startup_error(app: &tauri::App, summary: &str, detail: &str) -> ! {
    tracing::error!(summary, detail, "startup failed; exiting");
    // Flush before the dialog: the writer is non-blocking, and someone may kill
    // the process while the box is on screen. Nothing else will be logged — the
    // process is on its way out.
    infrastructure::logging::shutdown();
    eprintln!("MyLore could not start: {summary}\n{detail}");

    // `blocking_show` must not run on the main thread, and `setup` runs there:
    // a worker thread shows the modal box while this one waits for it.
    let handle = app.handle().clone();
    let body = format!("{summary}\n\n{detail}");
    let _ = std::thread::spawn(move || {
        use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
        handle
            .dialog()
            .message(body)
            .title("MyLore could not start")
            .kind(MessageDialogKind::Error)
            .blocking_show();
    })
    .join();

    std::process::exit(1);
}
