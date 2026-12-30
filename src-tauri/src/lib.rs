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

use std::path::Path;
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

pub fn parse_cli_args_from<I, S>(args: I) -> StartupCommand
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut action = None;
    let mut paths = Vec::new();
    let mut after_double_dash = false;

    for arg in args {
        let clean = arg.as_ref().trim_matches('\"').to_string();
        if !after_double_dash && clean == "--" {
            after_double_dash = true;
            continue;
        }
        if after_double_dash {
            if !clean.is_empty() {
                paths.push(clean);
            }
            continue;
        }
        if clean == "--gui-compress" {
            action = Some("compress".to_string());
        } else if clean == "--gui-extract" {
            action = Some("extract".to_string());
        } else if clean == "--extract-here" {
            action = Some("extract-here".to_string());
        } else if clean == "--extract-to-folder" {
            action = Some("extract-to-folder".to_string());
        } else if clean == "--mini-extract" {
            action = Some("mini-extract".to_string());
        } else if !clean.starts_with("--") && !clean.is_empty() {
            paths.push(clean);
        }
    }

    StartupCommand { action, paths }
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

#[tauri::command]
fn get_cli_args() -> StartupCommand {
    parse_cli_args_from(std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()))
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(not(test))]
    {
        let is_mini_extract = is_mini_extract_invocation(
            std::env::args_os()
                .skip(1)
                .map(|a| a.to_string_lossy().into_owned()),
        );

        #[cfg(target_os = "windows")]
        if !is_mini_extract {
            // Auto-register and sync context menu in background on startup
            std::thread::spawn(|| {
                let _ = ensure_context_menu_registered_on_startup();
            });
        }

        tauri::Builder::default()
            .plugin(tauri_plugin_dialog::init())
            .plugin(tauri_plugin_opener::init())
            .on_window_event(|window, event| {
                if matches!(event, tauri::WindowEvent::Destroyed)
                    && matches!(window.label(), "main" | "mini-extract")
                {
                    use tauri::Manager;
                    window.app_handle().exit(0);
                }
            })
            .setup(move |app| {
                if is_mini_extract {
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
                } else {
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
                }
                Ok(())
            })
            .invoke_handler(tauri::generate_handler![
                get_system_specs,
                get_cli_args,
                register_context_menu,
                unregister_context_menu,
                compress_files,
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
        assert_eq!(cmd.paths, vec!["--weird.zip", "--extract-here"]);
    }
}
