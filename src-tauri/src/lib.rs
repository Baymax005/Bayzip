#![cfg_attr(test, allow(dead_code, unused_imports))]
// Clippy 0.1.99 false positive on `thread_local! { static ... = const { ... }; }`
#![allow(clippy::missing_const_for_thread_local)]

pub mod types;
pub mod crypto;
pub mod priority;
pub mod registry;
pub mod inspector;
pub mod compressor;
pub mod extractor;
pub mod tester;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use sysinfo::System;
use tauri::{AppHandle, Emitter};

pub use types::*;
pub use priority::ScopedPriorityGuard;
pub use registry::{
    register_context_menu_sync,
    unregister_context_menu_sync,
    ensure_context_menu_registered_on_startup,
};
pub use inspector::{detect_archive_type, inspect_archive, sanitize_archive_path, archive_stem_name, has_instant_bay_toc, safe_atomic_rename, get_single_root_dir, clear_readonly, get_system32_exe};
pub use compressor::{headless_quick_compress, headless_quick_compress_targets, compress_files_sync, compute_path_size};
pub use extractor::{headless_extract_here, headless_extract_to_subfolder, universal_extract, extract_archive_sync};
pub use tester::{test_archive_sync, cancel_test_flag};

#[tauri::command]
async fn get_file_size(path: String) -> u64 {
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
    })
    .await
    .unwrap_or(0)
}

#[tauri::command]
fn get_background_priority_shield() -> bool {
    priority::is_background_shield_enabled()
}

#[tauri::command]
fn set_background_priority_shield(enabled: bool) {
    priority::set_background_shield(enabled);
}

#[tauri::command]
fn get_smart_media_bypass() -> bool {
    compressor::utils::is_smart_bypass_enabled()
}

#[tauri::command]
fn set_smart_media_bypass(app: AppHandle, enabled: bool) {
    compressor::utils::set_smart_bypass(enabled);
    let _ = app.emit("smart_media_bypass_changed", enabled);
}

pub fn collect_system_specs() -> SystemSpecs {
    // Ultra-fast query: only refresh memory, do not scan every process on the OS
    let mut sys = System::new();
    sys.refresh_memory();
    
    let total_ram_gb = sys.total_memory() as f64 / 1024.0 / 1024.0 / 1024.0;
    let free_ram_gb = sys.available_memory() as f64 / 1024.0 / 1024.0 / 1024.0;
    let cpu_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    
    SystemSpecs {
        total_ram_gb,
        free_ram_gb,
        cpu_cores,
    }
}

#[tauri::command]
async fn get_system_specs() -> SystemSpecs {
    tauri::async_runtime::spawn_blocking(collect_system_specs)
        .await
        .unwrap_or(SystemSpecs {
            total_ram_gb: 8.0,
            free_ram_gb: 4.0,
            cpu_cores: 4,
        })
}

pub fn normalize_cli_path_arg(raw: &str) -> String {
    let trimmed = raw.trim_matches('"');
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        format!("{}\\", trimmed)
    } else {
        trimmed.to_string()
    }
}

pub fn parse_cli_args_from<I, S>(args: I) -> StartupCommand
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut action = None;
    let mut format = None;
    let mut paths = Vec::new();
    let mut after_double_dash = false;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        let clean = arg.as_ref().trim_matches('"').to_string();
        if !after_double_dash && clean == "--" {
            after_double_dash = true;
            continue;
        }
        if after_double_dash {
            let norm = normalize_cli_path_arg(&clean);
            if !norm.is_empty() {
                paths.push(norm);
            }
            continue;
        }
        if clean == "--quick-compress" {
            action = Some("quick-compress".to_string());
            if let Some(next_arg) = iter.next() {
                let next_clean = next_arg.as_ref().trim_matches('"').to_string();
                if next_clean == "--" {
                    after_double_dash = true;
                } else if !next_clean.is_empty() {
                    format = Some(next_clean);
                }
            }
        } else if clean == "--gui-compress" {
            action = Some("compress".to_string());
        } else if clean == "--gui-extract" {
            action = Some("extract".to_string());
        } else if clean == "--extract-here" {
            action = Some("extract-here".to_string());
        } else if clean == "--extract-to-folder" {
            action = Some("extract-to-folder".to_string());
        } else if clean == "--mini-extract" {
            action = Some("mini-extract".to_string());
        } else if !clean.starts_with("--") {
            let norm = normalize_cli_path_arg(&clean);
            if !norm.is_empty() {
                paths.push(norm);
            }
        }
    }

    StartupCommand {
        action,
        format,
        paths,
    }
}

pub fn is_mini_extract_invocation<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for a in args {
        let clean = a.as_ref().trim_matches('\"');
        if clean == "--" {
            break;
        }
        if clean == "--extract-here" || clean == "--extract-to-folder" || clean == "--mini-extract" {
            return true;
        }
    }
    false
}

pub fn is_quick_compress_invocation<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    for a in args {
        let clean = a.as_ref().trim_matches('"');
        if clean == "--" {
            break;
        }
        if clean == "--quick-compress" {
            return true;
        }
    }
    false
}

#[derive(Default)]
struct PendingStateInner {
    pending: HashMap<String, Vec<StartupCommand>>,
    ready: HashSet<String>,
    closing: HashSet<String>,
}

#[derive(Default)]
pub struct PendingSingleInstanceState(Mutex<PendingStateInner>);

impl PendingSingleInstanceState {
    pub fn push(&self, window_label: &str, cmd: StartupCommand) {
        if let Ok(mut inner) = self.0.lock() {
            inner
                .pending
                .entry(window_label.to_string())
                .or_default()
                .push(cmd);
        }
    }

    /// Atomically checks if `window_label` is ready and not closing.
    /// Returns `true` if the caller should emit `"single_instance_command"` directly,
    /// or `false` after queueing `cmd` into `pending` for later consumption.
    pub fn enqueue_or_dispatch(&self, window_label: &str, cmd: StartupCommand) -> bool {
        if let Ok(mut inner) = self.0.lock() {
            if inner.ready.contains(window_label) && !inner.closing.contains(window_label) {
                return true;
            }
            inner
                .pending
                .entry(window_label.to_string())
                .or_default()
                .push(cmd);
        }
        false
    }

    pub fn consume(&self, window_label: &str) -> Vec<StartupCommand> {
        if let Ok(mut inner) = self.0.lock() {
            inner.closing.remove(window_label);
            inner.ready.insert(window_label.to_string());
            inner.pending.remove(window_label).unwrap_or_default()
        } else {
            Vec::new()
        }
    }

    /// Atomically transitions `window_label` to closing if no pending commands exist.
    /// Returns `false` if pending commands arrived (caller must abort close and re-consume).
    pub fn begin_close(&self, window_label: &str) -> bool {
        if let Ok(mut inner) = self.0.lock() {
            let has_pending = inner
                .pending
                .get(window_label)
                .map(|v| !v.is_empty())
                .unwrap_or(false);
            if has_pending {
                return false;
            }
            inner.ready.remove(window_label);
            inner.closing.insert(window_label.to_string());
            true
        } else {
            true
        }
    }

    /// Cleans up `ready` and `closing` state upon `WindowEvent::Destroyed`.
    /// Returns `true` if pending commands arrived for `window_label` while closing.
    pub fn finish_destroyed(&self, window_label: &str) -> bool {
        if let Ok(mut inner) = self.0.lock() {
            inner.ready.remove(window_label);
            inner.closing.remove(window_label);
            inner
                .pending
                .get(window_label)
                .map(|v| !v.is_empty())
                .unwrap_or(false)
        } else {
            false
        }
    }

    pub fn is_ready(&self, window_label: &str) -> bool {
        self.0
            .lock()
            .map(|inner| inner.ready.contains(window_label))
            .unwrap_or(false)
    }

    pub fn is_closing(&self, window_label: &str) -> bool {
        self.0
            .lock()
            .map(|inner| inner.closing.contains(window_label))
            .unwrap_or(false)
    }
}

pub fn target_window_for_action(action: Option<&str>) -> &'static str {
    match action {
        Some("extract-here") | Some("extract-to-folder") | Some("mini-extract") => "mini-extract",
        Some("quick-compress") => "quick-compress",
        _ => "main",
    }
}

pub fn should_exit_on_window_destroyed(destroyed_label: &str, remaining_labels: &[&str]) -> bool {
    let is_operational =
        |label: &str| matches!(label, "main" | "mini-extract" | "quick-compress");
    if !is_operational(destroyed_label) {
        return false;
    }
    !remaining_labels
        .iter()
        .any(|&label| label != destroyed_label && is_operational(label))
}

#[tauri::command]
fn get_cli_args() -> StartupCommand {
    parse_cli_args_from(std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()))
}

#[tauri::command]
fn consume_pending_commands(
    state: tauri::State<'_, PendingSingleInstanceState>,
    window_label: String,
) -> Vec<StartupCommand> {
    state.consume(&window_label)
}

#[tauri::command]
fn begin_window_close(
    state: tauri::State<'_, PendingSingleInstanceState>,
    window_label: String,
) -> bool {
    state.begin_close(&window_label)
}

#[tauri::command]
async fn register_context_menu() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        register_context_menu_sync()
    })
    .await
    .map_err(|e| format!("Registry sync error: {}", e))?
}

#[tauri::command]
async fn unregister_context_menu() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        unregister_context_menu_sync()
    })
    .await
    .map_err(|e| format!("Registry sync error: {}", e))?
}

#[tauri::command]
async fn get_selected_items_info(paths: Vec<String>) -> Result<Vec<SelectedItemInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        paths
            .into_iter()
            .map(|path_str| {
                let p = Path::new(&path_str);
                let name = p
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&path_str)
                    .to_string();
                let (size, is_dir) = compute_path_size(p);
                SelectedItemInfo {
                    path: path_str,
                    name,
                    size,
                    is_dir,
                }
            })
            .collect()
    })
    .await
    .map_err(|e| format!("Query error: {}", e))
}

#[tauri::command]
async fn compress_files(app: AppHandle, payload: CompressPayload) -> Result<CompressResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        compress_files_sync(app, payload)
    })
    .await
    .map_err(|e| format!("Compression task error: {}", e))?
}

#[tauri::command]
async fn quick_compress_targets(
    app: AppHandle,
    format: String,
    paths: Vec<String>,
) -> Result<CompressResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        compressor::quick_compress_targets_sync(Some(&app), &format, &refs)
    })
    .await
    .map_err(|e| format!("Quick compress task error: {}", e))?
}

#[tauri::command]
async fn extract_archive(
    app: AppHandle,
    archive_path: String,
    destination: Option<String>,
    password: Option<String>,
    expected_size: Option<u64>,
    extract_to_subfolder: Option<bool>,
    excluded_paths: Option<Vec<String>>,
) -> Result<ExtractResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        extract_archive_sync(app, archive_path, destination, password, expected_size, extract_to_subfolder, excluded_paths)
    })
    .await
    .map_err(|e| format!("Extraction task error: {}", e))?
}

#[tauri::command]
async fn get_archive_info(path: String, password: Option<String>) -> Result<ArchiveInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        inspect_archive(&path, password.as_deref())
    })
    .await
    .map_err(|e| format!("Archive inspect error: {}", e))?
}

#[tauri::command]
async fn preview_archive_entry(
    archive_path: String,
    entry_name: String,
    password: Option<String>,
) -> Result<ArchiveEntryPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        inspector::preview_archive_entry_sync(&archive_path, &entry_name, password.as_deref())
    })
    .await
    .map_err(|e| format!("Preview task error: {}", e))?
}

#[tauri::command]
async fn inspect_staged_items(paths: Vec<String>) -> Result<Vec<ArchiveEntryItem>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        inspector::inspect_staged_items_sync(&paths)
    })
    .await
    .map_err(|e| format!("Staged items inspection error: {}", e))?
}

#[tauri::command]
async fn preview_staged_file(path: String) -> Result<ArchiveEntryPreview, String> {
    tauri::async_runtime::spawn_blocking(move || {
        inspector::preview_staged_file_sync(&path)
    })
    .await
    .map_err(|e| format!("Staged file preview error: {}", e))?
}

#[tauri::command]
fn cancel_compression(app: AppHandle) {
    crate::compressor::cancel_compression_flag();
    let _ = app.emit("operation_cancelled", "compress");
}

#[tauri::command]
fn cancel_extraction(app: AppHandle) {
    crate::extractor::cancel_extraction_flag();
    let _ = app.emit("operation_cancelled", "extract");
}

#[tauri::command]
async fn test_archive(
    app: AppHandle,
    archive_path: String,
    password: Option<String>,
) -> Result<TestArchiveResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        tester::test_archive_sync(app, archive_path, password)
    })
    .await
    .map_err(|e| format!("Archive testing task panicked: {}", e))?
}

#[tauri::command]
fn cancel_test_archive(app: AppHandle) {
    crate::tester::cancel_test_flag();
    let _ = app.emit("operation_cancelled", "test");
}

#[tauri::command]
async fn open_settings_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        Ok(())
    } else {
        let window = tauri::WebviewWindowBuilder::new(
            &app,
            "settings",
            tauri::WebviewUrl::App("index.html?window=settings".into()),
        )
        .title("Bayzip Settings")
        .inner_size(580.0, 560.0)
        .resizable(false)
        .decorations(false)
        .transparent(false)
        .shadow(true)
        .center()
        .build()
        .map_err(|e| format!("Failed to create settings window: {}", e))?;

        let _ = window.set_focus();
        Ok(())
    }
}

#[tauri::command]
async fn close_settings_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.hide();
    }
    Ok(())
}

#[tauri::command]
async fn minimize_settings_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.minimize();
    }
    Ok(())
}

#[tauri::command]
async fn open_progress_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("progress") {
        let _ = app.emit("progress_window_reset", ());
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        Ok(())
    } else {
        let window = tauri::WebviewWindowBuilder::new(
            &app,
            "progress",
            tauri::WebviewUrl::App("index.html?window=progress".into()),
        )
        .title("Bayzip Progress")
        .inner_size(480.0, 260.0)
        .resizable(false)
        .decorations(false)
        .transparent(false)
        .shadow(true)
        .center()
        .build()
        .map_err(|e| format!("Failed to create progress window: {}", e))?;

        let _ = app.emit("progress_window_reset", ());
        let _ = window.set_focus();
        Ok(())
    }
}

#[tauri::command]
async fn close_progress_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("progress") {
        let _ = window.hide();
    }
    let _ = app.emit("progress_window_closed", ());
    Ok(())
}

#[tauri::command]
async fn minimize_progress_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("progress") {
        let _ = window.minimize();
    }
    Ok(())
}

#[tauri::command]
async fn set_progress_always_on_top(app: tauri::AppHandle, always_on_top: bool) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("progress") {
        let _ = window.set_always_on_top(always_on_top);
    }
    Ok(())
}

#[tauri::command]
async fn focus_main_window(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    Ok(())
}

#[tauri::command]
async fn exit_app(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("quick-compress") {
        let _ = window.destroy();
    }
    if let Some(window) = app.get_webview_window("mini-extract") {
        let _ = window.destroy();
    }
    if let Some(window) = app.get_webview_window("progress") {
        let _ = window.destroy();
    }
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.destroy();
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.destroy();
    }
    app.exit(0);
    Ok(())
}

#[tauri::command]
async fn get_file_icon(extension: String) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        Ok(inspector::get_cached_icon(&extension))
    })
    .await
    .map_err(|e| format!("Icon extraction failed: {}", e))?
}

#[tauri::command]
async fn get_file_icons(extensions: Vec<String>) -> Result<std::collections::HashMap<String, String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        Ok(inspector::get_cached_icons_batch(extensions))
    })
    .await
    .map_err(|e| format!("Batch icon extraction failed: {}", e))?
}

#[cfg(not(test))]
fn build_main_window(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let main_window = tauri::WebviewWindowBuilder::new(
        app,
        "main",
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("Bayzip")
    .inner_size(800.0, 700.0)
    .decorations(false)
    .transparent(false)
    .shadow(true)
    .visible(true)
    .build()?;
    let _ = main_window.set_focus();
    Ok(main_window)
}

#[cfg(not(test))]
fn build_mini_extract_window(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let mini_window = tauri::WebviewWindowBuilder::new(
        app,
        "mini-extract",
        tauri::WebviewUrl::App("index.html?window=mini-extract".into()),
    )
    .title("Bayzip Extract")
    .inner_size(480.0, 260.0)
    .resizable(false)
    .decorations(false)
    .transparent(false)
    .shadow(true)
    .center()
    .visible(true)
    .build()?;
    let _ = mini_window.set_focus();
    Ok(mini_window)
}

#[cfg(not(test))]
fn build_quick_compress_window(app: &AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let quick_window = tauri::WebviewWindowBuilder::new(
        app,
        "quick-compress",
        tauri::WebviewUrl::App("index.html?window=quick-compress".into()),
    )
    .title("Bayzip Quick Compress")
    .inner_size(480.0, 260.0)
    .resizable(false)
    .decorations(false)
    .transparent(false)
    .shadow(true)
    .center()
    .visible(true)
    .build()?;
    let _ = quick_window.set_focus();
    Ok(quick_window)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(not(test))]
    {
        let raw_args: Vec<String> = std::env::args_os()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let is_mini_extract = is_mini_extract_invocation(raw_args.iter());
        let is_quick_compress = is_quick_compress_invocation(raw_args.iter());
        let initial_cmd = parse_cli_args_from(raw_args.iter());

        #[cfg(target_os = "windows")]
        if !is_mini_extract && !is_quick_compress {
            // Auto-register and sync context menu in background on startup
            std::thread::spawn(|| {
                let _ = ensure_context_menu_registered_on_startup();
            });
        }

        tauri::Builder::default()
            .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
                use tauri::Manager;
                let cmd = parse_cli_args_from(argv.iter().skip(1));
                let target_label = target_window_for_action(cmd.action.as_deref());
                let has_payload = cmd.action.is_some() || !cmd.paths.is_empty();

                if let Some(window) = app.get_webview_window(target_label) {
                    if has_payload {
                        let should_emit = app
                            .try_state::<PendingSingleInstanceState>()
                            .map(|s| s.enqueue_or_dispatch(target_label, cmd.clone()))
                            .unwrap_or(false);
                        if should_emit {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                            let _ = window.emit("single_instance_command", &cmd);
                        }
                    } else {
                        let is_closing = app
                            .try_state::<PendingSingleInstanceState>()
                            .map(|s| s.is_closing(target_label))
                            .unwrap_or(false);
                        if !is_closing {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                        }
                    }
                } else {
                    if has_payload {
                        if let Some(state) = app.try_state::<PendingSingleInstanceState>() {
                            let _ = state.enqueue_or_dispatch(target_label, cmd);
                        }
                    }
                    let _ = match target_label {
                        "mini-extract" => build_mini_extract_window(app),
                        "quick-compress" => build_quick_compress_window(app),
                        _ => build_main_window(app),
                    };
                }
            }))
            .manage(PendingSingleInstanceState::default())
            .plugin(tauri_plugin_dialog::init())
            .plugin(tauri_plugin_opener::init())
            .on_window_event(|window, event| {
                if matches!(event, tauri::WindowEvent::Destroyed) {
                    use tauri::Manager;
                    let app = window.app_handle();
                    let label = window.label().to_string();
                    let has_pending_for_label = app
                        .try_state::<PendingSingleInstanceState>()
                        .map(|state| state.finish_destroyed(&label))
                        .unwrap_or(false);

                    if has_pending_for_label {
                        if app.get_webview_window(&label).is_none() {
                            match label.as_str() {
                                "mini-extract" => {
                                    let _ = build_mini_extract_window(app);
                                }
                                "quick-compress" => {
                                    let _ = build_quick_compress_window(app);
                                }
                                "main" => {
                                    let _ = build_main_window(app);
                                }
                                _ => {}
                            }
                        } else {
                            let app_handle = app.clone();
                            let recreate_label = label.clone();
                            let _ = app.run_on_main_thread(move || {
                                if app_handle.get_webview_window(&recreate_label).is_none() {
                                    let _ = match recreate_label.as_str() {
                                        "mini-extract" => build_mini_extract_window(&app_handle),
                                        "quick-compress" => build_quick_compress_window(&app_handle),
                                        "main" => build_main_window(&app_handle),
                                        _ => return,
                                    };
                                }
                            });
                        }
                        return;
                    }

                    let windows = app.webview_windows();
                    let remaining: Vec<&str> = windows.keys().map(String::as_str).collect();
                    if should_exit_on_window_destroyed(&label, &remaining) {
                        app.exit(0);
                    }
                }
            })
            .setup(move |app| {
                use tauri::Manager;
                let initial_has_payload =
                    initial_cmd.action.is_some() || !initial_cmd.paths.is_empty();
                let initial_target = if is_mini_extract {
                    "mini-extract"
                } else if is_quick_compress {
                    "quick-compress"
                } else {
                    "main"
                };
                if initial_has_payload {
                    if let Some(state) = app.try_state::<PendingSingleInstanceState>() {
                        let _ = state.enqueue_or_dispatch(initial_target, initial_cmd.clone());
                    }
                }
                if is_mini_extract {
                    build_mini_extract_window(app.handle())?;
                } else if is_quick_compress {
                    build_quick_compress_window(app.handle())?;
                } else {
                    build_main_window(app.handle())?;
                }
                Ok(())
            })
            .invoke_handler(tauri::generate_handler![
                get_system_specs,
                get_cli_args,
                consume_pending_commands,
                begin_window_close,
                register_context_menu,
                unregister_context_menu,
                compress_files,
                quick_compress_targets,
                cancel_compression,
                cancel_extraction,
                test_archive,
                cancel_test_archive,
                get_selected_items_info,
                extract_archive,
                get_archive_info,
                get_file_size,
                preview_archive_entry,
                inspect_staged_items,
                preview_staged_file,
                get_file_icon,
                get_file_icons,
                get_background_priority_shield,
                set_background_priority_shield,
                get_smart_media_bypass,
                set_smart_media_bypass,
                open_settings_window,
                close_settings_window,
                minimize_settings_window,
                open_progress_window,
                close_progress_window,
                minimize_progress_window,
                set_progress_always_on_top,
                focus_main_window,
                exit_app
            ])
            .run(tauri::generate_context!())
            .expect("error while running tauri application");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_collect_system_specs() {
        let specs = collect_system_specs();
        assert!(specs.cpu_cores >= 1);
        assert!(specs.total_ram_gb > 0.0);
        assert!(specs.free_ram_gb >= 0.0);
    }

    #[test]
    fn test_parse_cli_args_gui_compress_and_extract() {
        let compress_cmd = parse_cli_args_from([
            "\"--gui-compress\"",
            "\"D:\\Work\\Folder A\"",
            "D:\\Work\\file.txt",
        ]);
        assert_eq!(compress_cmd.action.as_deref(), Some("compress"));
        assert_eq!(
            compress_cmd.paths,
            vec!["D:\\Work\\Folder A", "D:\\Work\\file.txt"]
        );

        let extract_cmd = parse_cli_args_from([
            "--extract-to-folder",
            "\"D:\\Archives\\a.bay\"",
            "\"D:\\Archives\\b.zip\"",
        ]);
        assert_eq!(extract_cmd.action.as_deref(), Some("extract-to-folder"));
        assert_eq!(
            extract_cmd.paths,
            vec!["D:\\Archives\\a.bay", "D:\\Archives\\b.zip"]
        );
    }

    #[test]
    fn test_is_mini_extract_invocation_skips_startup_sync() {
        assert!(is_mini_extract_invocation(["--extract-here", "test.bay"]));
        assert!(is_mini_extract_invocation(["\"--extract-to-folder\"", "test.zip"]));
        assert!(is_mini_extract_invocation(["--mini-extract", "test.7z"]));
        assert!(!is_mini_extract_invocation(["--gui-compress", "folder"]));
        assert!(!is_mini_extract_invocation(["--gui-extract", "test.bay"]));
        assert!(!is_mini_extract_invocation(["--", "--extract-here"]));
        assert!(!is_mini_extract_invocation::<[&str; 0], &str>([]));
    }

    #[test]
    fn test_parse_cli_args_double_dash_preserves_flag_like_filenames() {
        let cmd = parse_cli_args_from(["--gui-extract", "--", "--weird.zip", "--extract-here"]);
        assert_eq!(cmd.action.as_deref(), Some("extract"));
        assert_eq!(cmd.format, None);
        assert_eq!(cmd.paths, vec!["--weird.zip", "--extract-here"]);
    }

    #[test]
    fn test_parse_cli_args_quick_compress_and_drive_root_normalization() {
        let cmd = parse_cli_args_from([
            "--quick-compress",
            ".bay",
            "--",
            "\"D:\"",
            "C:",
            "\"D:\\Work\\file.txt\"",
        ]);
        assert_eq!(cmd.action.as_deref(), Some("quick-compress"));
        assert_eq!(cmd.format.as_deref(), Some(".bay"));
        assert_eq!(cmd.paths, vec!["D:\\", "C:\\", "D:\\Work\\file.txt"]);

        assert!(is_quick_compress_invocation(["--quick-compress", ".bayg", "--", "D:\\Mods"]));
        assert!(!is_quick_compress_invocation(["--gui-compress", "--", "--quick-compress"]));
    }

    #[test]
    fn test_pending_single_instance_state_queue_consume_and_close_handshake() {
        let state = PendingSingleInstanceState::default();
        assert!(!state.is_ready("quick-compress"));
        assert!(!state.is_closing("quick-compress"));

        let cmd1 = StartupCommand {
            action: Some("quick-compress".to_string()),
            format: Some(".bay".to_string()),
            paths: vec!["D:\\a.txt".to_string()],
        };
        let cmd2 = StartupCommand {
            action: Some("quick-compress".to_string()),
            format: Some(".bay".to_string()),
            paths: vec!["D:\\b.txt".to_string()],
        };
        let cmd3 = StartupCommand {
            action: Some("quick-compress".to_string()),
            format: Some(".zip".to_string()),
            paths: vec!["D:\\c.txt".to_string()],
        };
        let main_cmd = StartupCommand {
            action: Some("compress".to_string()),
            format: None,
            paths: vec!["D:\\d.txt".to_string()],
        };

        // Before window calls consume(), commands queue instead of dispatching
        assert!(!state.enqueue_or_dispatch("quick-compress", cmd1.clone()));
        assert!(!state.enqueue_or_dispatch("quick-compress", cmd2.clone()));
        assert!(!state.enqueue_or_dispatch("main", main_cmd.clone()));

        // consume() drains pending and marks ready; second consume() is empty (no replay)
        let drained_qc = state.consume("quick-compress");
        assert_eq!(drained_qc, vec![cmd1, cmd2]);
        assert!(state.is_ready("quick-compress"));
        assert!(state.consume("quick-compress").is_empty());

        // While ready and not closing, enqueue_or_dispatch returns true (emit directly)
        assert!(state.enqueue_or_dispatch("quick-compress", cmd3.clone()));

        // begin_close succeeds when no pending items exist
        assert!(state.begin_close("quick-compress"));
        assert!(!state.is_ready("quick-compress"));
        assert!(state.is_closing("quick-compress"));

        // Mid-close arrival MUST queue (return false) rather than emit to closing window
        assert!(!state.enqueue_or_dispatch("quick-compress", cmd3.clone()));
        // Re-checking begin_close before destroy returns false while pending items exist
        assert!(!state.begin_close("quick-compress"));

        // finish_destroyed clears ready/closing and reports pending work so window is recreated
        assert!(state.finish_destroyed("quick-compress"));
        assert!(!state.is_ready("quick-compress"));
        assert!(!state.is_closing("quick-compress"));

        // Recreated window consumes only cmd3; initial cmd1/cmd2 never replay
        assert_eq!(state.consume("quick-compress"), vec![cmd3]);

        // Clean destroy with empty pending returns false
        assert!(state.begin_close("quick-compress"));
        assert!(!state.finish_destroyed("quick-compress"));
        assert!(!state.is_ready("quick-compress"));
        assert!(!state.is_closing("quick-compress"));

        // Main queue remains isolated
        assert!(!state.is_ready("main"));
        assert_eq!(state.consume("main"), vec![main_cmd]);
        assert!(state.is_ready("main"));
    }

    #[test]
    fn test_should_exit_on_window_destroyed_and_target_routing() {
        assert_eq!(target_window_for_action(Some("extract-here")), "mini-extract");
        assert_eq!(target_window_for_action(Some("extract-to-folder")), "mini-extract");
        assert_eq!(target_window_for_action(Some("mini-extract")), "mini-extract");
        assert_eq!(target_window_for_action(Some("quick-compress")), "quick-compress");
        assert_eq!(target_window_for_action(Some("compress")), "main");
        assert_eq!(target_window_for_action(Some("extract")), "main");
        assert_eq!(target_window_for_action(None), "main");

        // Non-operational helper windows never trigger exit
        assert!(!should_exit_on_window_destroyed("settings", &[]));
        assert!(!should_exit_on_window_destroyed("progress", &["main"]));

        // Operational window closes while another operational window remains -> keep running
        assert!(!should_exit_on_window_destroyed("quick-compress", &["main"]));
        assert!(!should_exit_on_window_destroyed("mini-extract", &["main", "progress"]));
        assert!(!should_exit_on_window_destroyed("main", &["quick-compress"]));

        // Last operational window closes -> exit (even if helper windows remain or closing label is still listed)
        assert!(should_exit_on_window_destroyed("quick-compress", &[]));
        assert!(should_exit_on_window_destroyed("quick-compress", &["quick-compress"]));
        assert!(should_exit_on_window_destroyed("mini-extract", &["progress", "settings"]));
        assert!(should_exit_on_window_destroyed("main", &["settings"]));
    }
}
