use std::fs::OpenOptions;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tauri::{AppHandle, Emitter};

#[cfg(all(target_os = "windows", not(test)))]
use std::process::Command;
#[cfg(all(target_os = "windows", not(test)))]
use std::os::windows::process::CommandExt;

#[cfg(all(target_os = "windows", not(test)))]
const CREATE_NO_WINDOW: u32 = 0x08000000;

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

pub mod utils;
pub mod bay;
pub mod zip;
pub mod tar;
pub mod sevenz;

pub use utils::*;
pub use bay::*;
pub use zip::*;
pub use tar::*;
pub use sevenz::*;

use crate::types::{CompressPayload, CompressResponse, CompressProgress, TaskCancelToken};
use crate::priority::ScopedPriorityGuard;
use crate::inspector::archive_stem_name;

thread_local! {
    static CURRENT_COMPRESSION_TOKEN: RefCell<Option<TaskCancelToken>> = const { RefCell::new(None) };
    #[cfg(test)]
    static IN_COMPRESSION_CANCEL_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

static ACTIVE_COMPRESSION_TOKEN: Mutex<Vec<TaskCancelToken>> = Mutex::new(Vec::new());

pub struct CompressionTaskGuard {
    token: TaskCancelToken,
}

impl CompressionTaskGuard {
    pub fn new() -> Self {
        let token = TaskCancelToken::new();
        CURRENT_COMPRESSION_TOKEN.with(|cell| {
            *cell.borrow_mut() = Some(token.clone());
        });
        #[cfg(not(test))]
        if let Ok(mut lock) = ACTIVE_COMPRESSION_TOKEN.lock() {
            lock.push(token.clone());
        }
        #[cfg(test)]
        if IN_COMPRESSION_CANCEL_TEST.with(|c| c.get()) {
            if let Ok(mut lock) = ACTIVE_COMPRESSION_TOKEN.lock() {
                lock.push(token.clone());
            }
        }
        Self { token }
    }

    pub fn token(&self) -> TaskCancelToken {
        self.token.clone()
    }
}

impl Default for CompressionTaskGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CompressionTaskGuard {
    fn drop(&mut self) {
        CURRENT_COMPRESSION_TOKEN.with(|cell| {
            *cell.borrow_mut() = None;
        });
        if let Ok(mut lock) = ACTIVE_COMPRESSION_TOKEN.lock() {
            lock.retain(|t| !Arc::ptr_eq(&t.0, &self.token.0));
        }
    }
}

pub fn cancel_compression_flag() {
    if let Ok(lock) = ACTIVE_COMPRESSION_TOKEN.lock() {
        for token in lock.iter() {
            token.cancel();
        }
    }
}

pub fn is_compression_cancelled() -> bool {
    let thread_cancelled = CURRENT_COMPRESSION_TOKEN.with(|cell| {
        cell.borrow().as_ref().map(|t| t.is_cancelled())
    });
    if let Some(cancelled) = thread_cancelled {
        return cancelled;
    }
    if let Ok(lock) = ACTIVE_COMPRESSION_TOKEN.lock() {
        return lock.iter().any(|t| t.is_cancelled());
    }
    false
}

pub fn reset_compression_cancel_flag() {
    // Retained for backwards compatibility; CompressionTaskGuard provides isolated tokens per task
}

/// Reader adapter that tracks streaming bytes in real-time and detects cancellation
pub struct ProgressReader<'a, R: Read> {
    inner: R,
    bytes_processed: &'a mut u64,
    total_original: u64,
    app: Option<&'a AppHandle>,
    last_emit: &'a mut Instant,
    current_file: &'a str,
    slice_size: usize,
}

impl<'a, R: Read> ProgressReader<'a, R> {
    pub fn new(
        inner: R,
        bytes_processed: &'a mut u64,
        total_original: u64,
        app: Option<&'a AppHandle>,
        last_emit: &'a mut Instant,
        current_file: &'a str,
        slice_size: usize,
    ) -> Self {
        Self {
            inner,
            bytes_processed,
            total_original,
            app,
            last_emit,
            current_file,
            slice_size: if slice_size == 0 { 2 * 1024 * 1024 } else { slice_size },
        }
    }
}

impl<'a, R: Read> Read for ProgressReader<'a, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if is_compression_cancelled() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Compression cancelled by user",
            ));
        }
        let to_read = buf.len().min(self.slice_size);
        let n = self.inner.read(&mut buf[..to_read])?;
        if n > 0 {
            *self.bytes_processed += n as u64;
            if let Some(app_handle) = self.app {
                if self.last_emit.elapsed().as_millis() >= 50 {
                    *self.last_emit = Instant::now();
                    let pct = if self.total_original > 0 {
                        ((*self.bytes_processed as f64 / self.total_original as f64) * 100.0).min(99.0)
                    } else {
                        50.0
                    };
                    let _ = app_handle.emit(
                        "compress_progress",
                        CompressProgress {
                            percent: pct,
                            current_file: self.current_file.to_string(),
                            bytes_processed: *self.bytes_processed,
                            total_bytes: self.total_original,
                        },
                    );
                }
            }
        }
        Ok(n)
    }
}

impl<'a, R: Read + Seek> Seek for ProgressReader<'a, R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Exact CPU Cores scaling matrix for both .bay and .bayg:
/// 0   -> 1 core
/// 25  -> max(1, total_cores / 4)
/// 50  -> max(1, total_cores / 2)
/// 75  -> max(1, (total_cores * 3) / 4)
/// 100 -> total_cores
pub fn calculate_target_threads(slider_value: i32, total_cores: usize) -> usize {
    match slider_value {
        s if s <= 0 => 1,
        25 => (total_cores / 4).max(1),
        50 => (total_cores / 2).max(1),
        75 => ((total_cores * 3) / 4).max(1),
        100 => total_cores.max(1),
        s if s <= 25 => (total_cores / 4).max(1),
        s if s <= 50 => (total_cores / 2).max(1),
        s if s <= 75 => ((total_cores * 3) / 4).max(1),
        _ => total_cores.max(1),
    }
}

/// Exact Zstd Level matrix:
/// For .bayg: <= 25 -> Level -2 (fast acceleration), 50 -> Level 1, 75 & 100 -> Level 3
/// For standard .bay: 0 -> Level 1, 25 -> Level 3, 50 -> Level 6, 75 -> Level 9, 100 -> Level 19.
pub fn calculate_zstd_level(slider_value: i32, is_gamer: bool) -> i32 {
    if is_gamer {
        match slider_value {
            s if s <= 25 => -2,
            s if s <= 50 => 1,
            _ => 3,
        }
    } else {
        match slider_value {
            s if s <= 0 => 1,
            s if s <= 25 => 3,
            s if s <= 50 => 6,
            s if s <= 75 => 9,
            _ => 19,
        }
    }
}

/// Calibrated I/O Stream Buffers for Smooth Throughput & Responsiveness:
/// Keeps chunks in the optimal sweet spot for modern file systems (NTFS/FAT32/exFAT)
/// and CPU L2/L3 caches, preventing massive dirty-page flushes that stall the UI.
/// Final write buffer size is bounded by the target drive bus via `get_optimal_write_buffer`.
/// 0% - 25%  -> 256 KB read / 512 KB write
/// 50% - 75% -> 512 KB read / 1 MB write
/// 100%      -> 1 MB read / 2 MB write
pub fn get_io_buffers(slider_value: i32) -> (usize, usize) {
    match slider_value {
        s if s <= 25 => (256 * 1024, 512 * 1024),
        s if s <= 75 => (512 * 1024, 1024 * 1024),
        _ => (1024 * 1024, 2 * 1024 * 1024),
    }
}

const DOS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL",
    "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    "CONIN$", "CONOUT$", "CLOCK$", "CONFIG$",
];

/// Normalizes supported archive format strings to `(canonical_name, canonical_extension)`.
pub fn normalize_compress_format(format: &str) -> Result<(&'static str, &'static str), String> {
    let clean = format.trim().trim_start_matches('.').to_ascii_lowercase();
    match clean.as_str() {
        "bay" => Ok(("bay", ".bay")),
        "bayg" | "gamer" => Ok(("bayg", ".bayg")),
        "zip" => Ok(("zip", ".zip")),
        "7z" => Ok(("7z", ".7z")),
        "tar" => Ok(("tar", ".tar")),
        _ => Err(format!("Unsupported archive format: '{}'", format)),
    }
}

/// Validates and sanitizes an archive base filename (blocking path separators, traversal,
/// control/invalid NTFS characters, trailing dots/spaces, and Windows reserved device names).
pub fn sanitize_archive_base_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("Invalid archive name: name cannot be empty, '.', or '..'".into());
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return Err("Invalid archive name: path separators are not allowed".into());
    }
    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err("Invalid archive name: trailing dots or spaces are not allowed".into());
    }
    const INVALID_CHARS: &[char] = &[':', '\0', '<', '>', '"', '|', '?', '*'];
    if trimmed
        .chars()
        .any(|c| INVALID_CHARS.contains(&c) || (c as u32) < 32)
    {
        return Err("Invalid archive name: contains illegal filesystem characters".into());
    }
    let stem = trimmed.split('.').next().unwrap_or("").trim();
    if DOS_RESERVED_NAMES
        .iter()
        .any(|&r| stem.eq_ignore_ascii_case(r))
    {
        return Err(format!(
            "Invalid archive name: '{}' is a Windows reserved device name",
            trimmed
        ));
    }
    Ok(trimmed.to_string())
}

/// Returns true if the requested format or preset corresponds to Gamer Preset (.bayg).
pub fn is_gamer_preset(format: &str) -> bool {
    let clean = format.trim_start_matches('.').to_lowercase();
    matches!(clean.as_str(), "bayg" | "gamer")
}

pub fn resolve_effective_encryption<'a>(
    format: &str,
    password: Option<&'a str>,
    encryption: Option<&str>,
) -> Result<Option<&'a str>, String> {
    let (fmt_clean, _) = normalize_compress_format(format)?;
    let enc_norm = encryption
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    match enc_norm.as_deref() {
        Some("none") => Ok(None),
        Some("aes256") | Some("aes-256") => {
            if fmt_clean == "tar" {
                return Err(
                    "Encryption is not supported for .tar archives. Please select .bay, .bayg, .zip, or .7z for AES-256 encryption."
                        .to_string(),
                );
            }
            match password.map(str::trim).filter(|s| !s.is_empty()) {
                Some(pwd) => Ok(Some(pwd)),
                None => Err("Password is required when AES-256 encryption is enabled.".to_string()),
            }
        }
        Some("aes-128") => {
            if fmt_clean != "zip" {
                return Err(
                    "AES-128 encryption is only supported for .zip archives.".to_string(),
                );
            }
            match password.map(str::trim).filter(|s| !s.is_empty()) {
                Some(pwd) => Ok(Some(pwd)),
                None => Err("Password is required when AES-128 encryption is enabled.".to_string()),
            }
        }
        Some(unknown) => Err(format!("Unsupported encryption mode: '{}'", unknown)),
        None => match password {
            None => Ok(None),
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    Err("Password cannot be empty or whitespace.".to_string())
                } else if fmt_clean == "tar" {
                    Err(
                        "Encryption is not supported for .tar archives. Please select .bay, .bayg, .zip, or .7z for AES-256 encryption."
                            .to_string(),
                    )
                } else {
                    Ok(Some(trimmed))
                }
            }
        },
    }
}

pub fn validate_encryption_support(
    format: &str,
    password: Option<&str>,
    encryption: Option<&str>,
) -> Result<(), String> {
    resolve_effective_encryption(format, password, encryption).map(|_| ())
}

pub fn should_remove_output_after_cancel(
    compress_succeeded: bool,
    output_existed_before: bool,
    is_cancelled: bool,
) -> bool {
    compress_succeeded && !output_existed_before && is_cancelled
}

pub(crate) fn normalize_quick_target_path(raw: &str) -> String {
    let trimmed = raw.trim_matches('"');
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        format!("{}\\", trimmed)
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn strip_windows_verbatim_prefix(p: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    p
}

pub(crate) fn resolve_quick_target_path(raw: &str) -> Option<PathBuf> {
    let norm = normalize_quick_target_path(raw);
    if norm.is_empty() {
        return None;
    }
    let p = Path::new(&norm);
    if !p.exists() {
        return None;
    }
    let resolved = std::fs::canonicalize(p)
        .map(strip_windows_verbatim_prefix)
        .unwrap_or_else(|_| p.to_path_buf());
    Some(resolved)
}

pub(crate) fn is_drive_root(p: &Path) -> bool {
    p.parent().is_none() && p.file_name().is_none()
}

pub(crate) fn drive_root_stem(p: &Path) -> String {
    for comp in p.components() {
        if let std::path::Component::Prefix(prefix) = comp {
            match prefix.kind() {
                std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d) => {
                    return format!("Drive_{}", (d as char).to_ascii_uppercase());
                }
                _ => {}
            }
        }
    }
    "Archive".to_string()
}

pub(crate) fn compute_quick_compress_output_base(valid_paths: &[&Path]) -> (PathBuf, String) {
    let first = valid_paths[0];
    if is_drive_root(first) {
        return (first.to_path_buf(), drive_root_stem(first));
    }

    let output_dir = first
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let stem = if valid_paths.len() == 1 {
        archive_stem_name(first)
    } else {
        output_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if is_drive_root(&output_dir) {
                    drive_root_stem(&output_dir)
                } else {
                    first
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Archive")
                        .to_string()
                }
            })
    };

    (output_dir, stem)
}

pub fn reserve_unique_archive_path(
    output_dir: &Path,
    stem: &str,
    ext: &str,
) -> Result<PathBuf, String> {
    let norm_ext = if ext.starts_with('.') {
        ext.to_string()
    } else {
        format!(".{}", ext)
    };
    let clean_stem = if stem.trim().is_empty() { "Archive" } else { stem };
    let first_candidate = output_dir.join(format!("{}{}", clean_stem, norm_ext));
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&first_candidate)
    {
        Ok(file) => {
            drop(file);
            return Ok(first_candidate);
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(format!(
                "Failed to reserve output archive path '{}': {}",
                first_candidate.display(),
                e
            ));
        }
    }

    let mut counter = 1usize;
    loop {
        let candidate = output_dir.join(format!("{} ({}){}", clean_stem, counter, norm_ext));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                drop(file);
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                counter = counter.checked_add(1).ok_or_else(|| {
                    format!(
                        "Exhausted unique archive names in '{}'",
                        output_dir.display()
                    )
                })?;
            }
            Err(e) => {
                return Err(format!(
                    "Failed to reserve output archive path '{}': {}",
                    candidate.display(),
                    e
                ));
            }
        }
    }
}

pub fn quick_compress_targets_sync(
    app: Option<&AppHandle>,
    format: &str,
    targets: &[&str],
) -> Result<CompressResponse, String> {
    let _task_guard = CompressionTaskGuard::new();
    reset_compression_cancel_flag();
    let _priority_guard = ScopedPriorityGuard::new();

    let (fmt_clean, ext) = normalize_compress_format(format)?;
    let valid_path_bufs: Vec<PathBuf> = targets
        .iter()
        .copied()
        .filter_map(resolve_quick_target_path)
        .collect();
    let valid_path_strings: Vec<String> = valid_path_bufs
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    if valid_path_strings.is_empty() {
        return Err("No valid target paths exist to compress".into());
    }

    let valid_path_refs: Vec<&Path> = valid_path_bufs.iter().map(PathBuf::as_path).collect();
    let (output_dir, stem) = compute_quick_compress_output_base(&valid_path_refs);
    let output_path = reserve_unique_archive_path(&output_dir, &stem, ext)?;

    let start_time = Instant::now();
    let mut total_original: u64 = 0;
    for p in &valid_path_refs {
        let (parent, _) = archive_base_and_rel(p);
        let (s, _) = compute_path_size_filtered(p, parent, None);
        total_original = total_original.saturating_add(s);
    }

    if let Some(app_handle) = app {
        let _ = app_handle.emit("compress_progress", CompressProgress {
            percent: 0.0,
            current_file: "Preparing files...".into(),
            bytes_processed: 0,
            total_bytes: total_original,
        });
    }

    let compress_res = match fmt_clean {
        "zip" => compress_zip_inner(
            app,
            &valid_path_strings,
            &output_path,
            "Deflate",
            50,
            None,
            None,
            total_original,
            true,
            None,
        ),
        "7z" => compress_7z_inner(
            app,
            &valid_path_strings,
            &output_path,
            "LZMA2",
            50,
            None,
            total_original,
            None,
        ),
        "tar" => compress_tar_inner(
            app,
            &valid_path_strings,
            &output_path,
            total_original,
            None,
        ),
        "bayg" => compress_bay_inner(
            app,
            &valid_path_strings,
            &output_path,
            "gamer",
            50,
            None,
            total_original,
            None,
        ),
        _ => compress_bay_inner(
            app,
            &valid_path_strings,
            &output_path,
            "Zstandard",
            50,
            None,
            total_original,
            None,
        ),
    };

    if let Err(e) = compress_res {
        if output_path.exists() {
            let _ = std::fs::remove_file(&output_path);
        }
        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }
        return Err(e);
    }

    if is_compression_cancelled() {
        if output_path.exists() {
            let _ = std::fs::remove_file(&output_path);
        }
        return Err("Compression cancelled by user".to_string());
    }

    if let Some(app_handle) = app {
        let _ = app_handle.emit("compress_progress", CompressProgress {
            percent: 100.0,
            current_file: "Completed".into(),
            bytes_processed: total_original,
            total_bytes: total_original,
        });
    }

    #[cfg(all(target_os = "windows", not(test)))]
    {
        let mut refresh_cmd = Command::new(crate::inspector::get_system32_exe("ie4uinit.exe"));
        refresh_cmd.arg("-show");
        refresh_cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = refresh_cmd.output();
    }

    let compressed_size = std::fs::metadata(&output_path)
        .map(|m| m.len())
        .unwrap_or(0);

    Ok(CompressResponse {
        success: true,
        output_path: output_path.to_string_lossy().to_string(),
        original_size: total_original,
        compressed_size,
        elapsed_ms: start_time.elapsed().as_millis() as u64,
        error: None,
    })
}

pub fn headless_quick_compress(format: &str, target_path_str: &str) -> Result<(), String> {
    headless_quick_compress_targets(format, &[target_path_str])
}

pub fn headless_quick_compress_targets(format: &str, targets: &[&str]) -> Result<(), String> {
    quick_compress_targets_sync(None, format, targets).map(|_| ())
}

pub fn compress_files_sync(app: AppHandle, payload: CompressPayload) -> Result<CompressResponse, String> {
    compress_files_inner(Some(&app), payload)
}

pub fn compress_files_inner(app: Option<&AppHandle>, payload: CompressPayload) -> Result<CompressResponse, String> {
    let _task_guard = CompressionTaskGuard::new();
    reset_compression_cancel_flag();
    let _priority_guard = ScopedPriorityGuard::new();

    if payload.files.is_empty() {
        return Err("No files selected to compress".to_string());
    }

    let (fmt_clean, ext) = normalize_compress_format(&payload.format)?;
    let pwd_ref = payload.password.as_deref();
    let enc_ref = payload.encryption.as_deref();
    let effective_pwd = resolve_effective_encryption(fmt_clean, pwd_ref, enc_ref)?;

    let start_time = Instant::now();
    let first_path = Path::new(&payload.files[0]);

    let fallback_single_stem = || -> String {
        first_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .and_then(|s| sanitize_archive_base_name(&s).ok())
            .unwrap_or_else(|| "archive".to_string())
    };

    let base_name = if let Some(ref name) = payload.custom_name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            sanitize_archive_base_name(trimmed)?
        } else if payload.files.len() == 1 {
            fallback_single_stem()
        } else {
            "bayzip_archive".to_string()
        }
    } else if payload.files.len() == 1 {
        fallback_single_stem()
    } else {
        "bayzip_archive".to_string()
    };

    let parent_dir = if let Some(ref out_dir) = payload.output_dir {
        let trimmed = out_dir.trim();
        if !trimmed.is_empty() {
            let p = Path::new(trimmed);
            std::fs::create_dir_all(p)
                .map_err(|e| format!("Failed to create output directory '{}': {}", p.display(), e))?;
            p.to_path_buf()
        } else {
            first_path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf()
        }
    } else {
        first_path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf()
    };

    let archive_name = format!("{}{}", base_name, ext);
    let output_path = parent_dir.join(&archive_name);

    let excluded_set: Option<std::collections::HashSet<String>> = payload
        .excluded_paths
        .as_deref()
        .and_then(crate::inspector::build_excluded_set);
    let excluded_ref = excluded_set.as_ref();

    // Calculate total original size across files & folders (accounting for excluded paths)
    let mut total_original: u64 = 0;
    for file_str in &payload.files {
        let p = Path::new(file_str);
        let (parent, _) = archive_base_and_rel(p);
        let (s, _) = compute_path_size_filtered(p, parent, excluded_ref);
        total_original += s;
    }

    // Initial 0% progress event
    if let Some(app_handle) = app {
        let _ = app_handle.emit("compress_progress", CompressProgress {
            percent: 0.0,
            current_file: "Preparing files...".into(),
            bytes_processed: 0,
            total_bytes: total_original,
        });
    }

    let smart_bypass = payload.smart_bypass.unwrap_or_else(utils::is_smart_bypass_enabled);
    let output_existed_before = output_path.exists();
    let compress_res = match fmt_clean {
        "zip" => {
            compress_zip_inner(
                app,
                &payload.files,
                &output_path,
                &payload.algorithm,
                payload.slider_value,
                effective_pwd,
                enc_ref,
                total_original,
                smart_bypass,
                excluded_ref,
            )
        },
        "tar" => {
            compress_tar_inner(app, &payload.files, &output_path, total_original, excluded_ref)
        },
        "7z" => {
            compress_7z_inner(
                app,
                &payload.files,
                &output_path,
                &payload.algorithm,
                payload.slider_value,
                effective_pwd,
                total_original,
                excluded_ref,
            )
        },
        "bayg" => {
            compress_bay_inner(
                app,
                &payload.files,
                &output_path,
                "gamer",
                payload.slider_value,
                effective_pwd,
                total_original,
                excluded_ref,
            )
        },
        _ => {
            compress_bay_inner(
                app,
                &payload.files,
                &output_path,
                &payload.algorithm,
                payload.slider_value,
                effective_pwd,
                total_original,
                excluded_ref,
            )
        }
    };

    if let Err(e) = compress_res {
        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }
        return Err(e);
    }

    if is_compression_cancelled() {
        if should_remove_output_after_cancel(true, output_existed_before, true) && output_path.exists() {
            let _ = std::fs::remove_file(&output_path);
        }
        return Err("Compression cancelled by user".to_string());
    }

    // Final 100% progress event
    if let Some(app_handle) = app {
        let _ = app_handle.emit("compress_progress", CompressProgress {
            percent: 100.0,
            current_file: "Completed".into(),
            bytes_processed: total_original,
            total_bytes: total_original,
        });
    }

    let compressed_size = std::fs::metadata(&output_path)
        .map(|m| m.len())
        .unwrap_or(0);

    Ok(CompressResponse {
        success: true,
        output_path: output_path.to_string_lossy().to_string(),
        original_size: total_original,
        compressed_size,
        elapsed_ms: start_time.elapsed().as_millis() as u64,
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_gamer_preset_normalization() {
        assert!(is_gamer_preset("bayg"));
        assert!(is_gamer_preset(".bayg"));
        assert!(is_gamer_preset("gamer"));
        assert!(is_gamer_preset(".gamer"));
        assert!(is_gamer_preset("BAYG"));

        assert!(!is_gamer_preset("bay_gamer"));
        assert!(!is_gamer_preset(".bay_gamer"));
        assert!(!is_gamer_preset("baygamer"));
        assert!(!is_gamer_preset(".baygamer"));
        assert!(!is_gamer_preset("bay"));
        assert!(!is_gamer_preset(".bay"));
        assert!(!is_gamer_preset("zip"));
        assert!(!is_gamer_preset("7z"));
        assert!(!is_gamer_preset("tar"));
    }

    #[test]
    fn test_should_remove_output_after_cancel_preserves_existing_file() {
        assert!(!should_remove_output_after_cancel(false, true, true));
        assert!(!should_remove_output_after_cancel(false, false, true));
        assert!(!should_remove_output_after_cancel(true, true, true));
        assert!(!should_remove_output_after_cancel(true, false, false));
        assert!(!should_remove_output_after_cancel(true, true, false));
        assert!(should_remove_output_after_cancel(true, false, true));
    }

    #[test]
    fn test_calculate_zstd_level_gamer_preset_cap() {
        // Gamer preset capped at Level 3 across 75% and 100%
        assert_eq!(calculate_zstd_level(0, true), -2);
        assert_eq!(calculate_zstd_level(25, true), -2);
        assert_eq!(calculate_zstd_level(50, true), 1);
        assert_eq!(calculate_zstd_level(75, true), 3);
        assert_eq!(calculate_zstd_level(100, true), 3);

        // Standard .bay scales up to 19
        assert_eq!(calculate_zstd_level(0, false), 1);
        assert_eq!(calculate_zstd_level(25, false), 3);
        assert_eq!(calculate_zstd_level(50, false), 6);
        assert_eq!(calculate_zstd_level(75, false), 9);
        assert_eq!(calculate_zstd_level(100, false), 19);
    }

    #[test]
    fn test_calculate_target_threads_scaling() {
        let total_cores = 16;
        assert_eq!(calculate_target_threads(0, total_cores), 1);
        assert_eq!(calculate_target_threads(25, total_cores), 4);
        assert_eq!(calculate_target_threads(50, total_cores), 8);
        assert_eq!(calculate_target_threads(75, total_cores), 12);
        assert_eq!(calculate_target_threads(100, total_cores), 16);
    }

    #[test]
    fn test_validate_encryption_support_rejects_tar_encryption() {
        assert!(validate_encryption_support("tar", Some("secret"), None).is_err());
        assert!(validate_encryption_support(".tar", None, Some("aes256")).is_err());
        assert!(validate_encryption_support("TAR", Some("secret"), Some("aes256")).is_err());
        assert!(validate_encryption_support(".tar", None, None).is_ok());
        assert!(validate_encryption_support(".tar", Some("   "), Some("none")).is_ok());
        assert!(validate_encryption_support(".bay", Some("secret"), Some("aes256")).is_ok());
        assert!(validate_encryption_support(".bayg", Some("secret"), Some("aes256")).is_ok());
        assert!(validate_encryption_support(".zip", Some("secret"), Some("aes256")).is_ok());
        assert!(validate_encryption_support(".7z", Some("secret"), Some("aes256")).is_ok());
    }

    #[test]
    fn test_compression_task_guard_isolation() {
        struct CancelTestScope;
        impl Drop for CancelTestScope {
            fn drop(&mut self) {
                IN_COMPRESSION_CANCEL_TEST.with(|c| c.set(false));
            }
        }
        IN_COMPRESSION_CANCEL_TEST.with(|c| c.set(true));
        let _scope = CancelTestScope;

        {
            let guard1 = CompressionTaskGuard::new();
            assert!(!is_compression_cancelled());
            cancel_compression_flag();
            assert!(is_compression_cancelled());
            assert!(guard1.token().is_cancelled());
        }
        {
            let guard2 = CompressionTaskGuard::new();
            assert!(!is_compression_cancelled());
            assert!(!guard2.token().is_cancelled());
        }
    }

    #[test]
    fn test_normalize_compress_format_and_sanitize_base_name() {
        assert_eq!(normalize_compress_format("bay").unwrap(), ("bay", ".bay"));
        assert_eq!(normalize_compress_format(".BAY").unwrap(), ("bay", ".bay"));
        assert_eq!(normalize_compress_format("bayg").unwrap(), ("bayg", ".bayg"));
        assert_eq!(normalize_compress_format("gamer").unwrap(), ("bayg", ".bayg"));
        assert_eq!(normalize_compress_format(".gamer").unwrap(), ("bayg", ".bayg"));
        assert_eq!(normalize_compress_format("zip").unwrap(), ("zip", ".zip"));
        assert_eq!(normalize_compress_format(".7z").unwrap(), ("7z", ".7z"));
        assert_eq!(normalize_compress_format("tar").unwrap(), ("tar", ".tar"));
        assert!(normalize_compress_format("rar").is_err());
        assert!(normalize_compress_format("../zip").is_err());

        assert_eq!(sanitize_archive_base_name("  My Archive 2026 ").unwrap(), "My Archive 2026");
        assert!(sanitize_archive_base_name("").is_err());
        assert!(sanitize_archive_base_name(".").is_err());
        assert!(sanitize_archive_base_name("..").is_err());
        assert!(sanitize_archive_base_name("../evil").is_err());
        assert!(sanitize_archive_base_name("sub\\a").is_err());
        assert!(sanitize_archive_base_name("sub/a").is_err());
        assert!(sanitize_archive_base_name("CON").is_err());
        assert!(sanitize_archive_base_name("NUL.txt").is_err());
        assert!(sanitize_archive_base_name("bad*name").is_err());
        assert!(sanitize_archive_base_name("trailing.").is_err());
        assert!(sanitize_archive_base_name("trailing .").is_err());
        assert_eq!(sanitize_archive_base_name("trailing ").unwrap(), "trailing");
    }

    #[test]
    fn test_resolve_effective_encryption_fail_closed_matrix() {
        // Explicit "none" NEVER encrypts even if a password is supplied
        assert_eq!(
            resolve_effective_encryption("zip", Some("Secret123"), Some("none")).unwrap(),
            None
        );
        assert_eq!(
            resolve_effective_encryption("bay", Some("Secret123"), Some("NONE")).unwrap(),
            None
        );
        assert_eq!(
            resolve_effective_encryption("tar", Some("   "), Some("none")).unwrap(),
            None
        );

        // aes256 / aes-256 requires non-empty/non-whitespace password and rejects tar
        assert!(resolve_effective_encryption("zip", None, Some("aes256")).is_err());
        assert!(resolve_effective_encryption("zip", Some(""), Some("aes256")).is_err());
        assert!(resolve_effective_encryption("zip", Some("   "), Some("aes-256")).is_err());
        assert!(resolve_effective_encryption("bay", None, Some("aes256")).is_err());
        assert!(resolve_effective_encryption("7z", Some("  "), Some("aes256")).is_err());
        assert!(resolve_effective_encryption("tar", Some("Secret"), Some("aes256")).is_err());
        assert_eq!(
            resolve_effective_encryption("bay", Some(" Secret "), Some("aes256")).unwrap(),
            Some("Secret")
        );

        // aes-128 is valid only for zip with non-empty password
        assert_eq!(
            resolve_effective_encryption("zip", Some("Secret"), Some("aes-128")).unwrap(),
            Some("Secret")
        );
        assert!(resolve_effective_encryption("zip", Some("   "), Some("aes-128")).is_err());
        assert!(resolve_effective_encryption("bay", Some("Secret"), Some("aes-128")).is_err());
        assert!(resolve_effective_encryption("7z", Some("Secret"), Some("aes-128")).is_err());
        assert!(resolve_effective_encryption("tar", Some("Secret"), Some("aes-128")).is_err());

        // Unknown encryption modes fail closed
        assert!(resolve_effective_encryption("zip", Some("Secret"), Some("zipcrypto")).is_err());

        // Empty/whitespace encryption normalizes to None
        assert_eq!(resolve_effective_encryption("zip", None, Some("   ")).unwrap(), None);
        assert!(resolve_effective_encryption("zip", Some("   "), Some("")).is_err());
        assert!(resolve_effective_encryption("bay", Some(""), None).is_err());
        assert!(resolve_effective_encryption("tar", Some("Secret"), Some("")).is_err());
        assert_eq!(
            resolve_effective_encryption("7z", Some("Secret"), Some("")).unwrap(),
            Some("Secret")
        );
    }

    #[test]
    fn test_compress_files_inner_and_engines_encryption_fail_closed() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_fail_closed_enc");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let src_file = base.join("sample.txt");
        std::fs::write(&src_file, b"Sensitive test payload for Bayzip encryption matrix!").unwrap();
        let src_str = src_file.to_string_lossy().to_string();

        // 1. aes256 with None / "" / "   " must fail across bay, bayg, 7z, zip, tar
        for fmt in [".bay", ".bayg", ".7z", ".zip", ".tar"] {
            for bad_pwd in [None, Some(""), Some("   ")] {
                let out_name = format!("fail_{}_{}", fmt.trim_start_matches('.'), bad_pwd.unwrap_or("none").len());
                let payload = CompressPayload {
                    files: vec![src_str.clone()],
                    format: fmt.to_string(),
                    algorithm: "default".to_string(),
                    slider_value: 25,
                    custom_name: Some(out_name.clone()),
                    encryption: Some("aes256".to_string()),
                    password: bad_pwd.map(str::to_string),
                    output_dir: Some(base.to_string_lossy().to_string()),
                    smart_bypass: Some(true),
                    excluded_paths: None,
                };
                assert!(
                    compress_files_inner(None, payload).is_err(),
                    "Expected error for {} with bad password {:?}",
                    fmt,
                    bad_pwd
                );
                assert!(!base.join(format!("{}{}", out_name, fmt)).exists());
            }
        }

        // 2. encryption = "none" with password must produce an UNENCRYPTED archive (!is_archive_encrypted)
        for fmt in [".bay", ".7z", ".zip"] {
            let out_name = format!("plain_{}", fmt.trim_start_matches('.'));
            let payload = CompressPayload {
                files: vec![src_str.clone()],
                format: fmt.to_string(),
                algorithm: "default".to_string(),
                slider_value: 25,
                custom_name: Some(out_name.clone()),
                encryption: Some("none".to_string()),
                password: Some("ShouldNotEncrypt123".to_string()),
                output_dir: Some(base.to_string_lossy().to_string()),
                smart_bypass: Some(true),
                excluded_paths: None,
            };
            let resp = compress_files_inner(None, payload).unwrap();
            let out_path = PathBuf::from(&resp.output_path);
            assert!(out_path.exists());
            assert!(
                !crate::inspector::is_archive_encrypted(&out_path),
                "Archive {} should NOT be encrypted when encryption=none",
                out_path.display()
            );
        }

        // 3. encryption = "aes256" with valid password must produce an ENCRYPTED archive
        for fmt in [".bay", ".7z", ".zip"] {
            let out_name = format!("enc_{}", fmt.trim_start_matches('.'));
            let payload = CompressPayload {
                files: vec![src_str.clone()],
                format: fmt.to_string(),
                algorithm: "default".to_string(),
                slider_value: 25,
                custom_name: Some(out_name.clone()),
                encryption: Some("aes256".to_string()),
                password: Some("StrongPass123!".to_string()),
                output_dir: Some(base.to_string_lossy().to_string()),
                smart_bypass: Some(true),
                excluded_paths: None,
            };
            let resp = compress_files_inner(None, payload).unwrap();
            let out_path = PathBuf::from(&resp.output_path);
            assert!(out_path.exists());
            assert!(
                crate::inspector::is_archive_encrypted(&out_path),
                "Archive {} MUST be encrypted when encryption=aes256",
                out_path.display()
            );
        }

        // 4. Direct engine defense-in-depth checks
        let files_vec = vec![src_str];
        assert!(bay::compress_bay_inner(
            None,
            &files_vec,
            &base.join("direct_empty.bay"),
            "Zstandard",
            25,
            Some("   "),
            10,
            None,
        )
        .is_err());
        assert!(sevenz::compress_7z_inner(
            None,
            &files_vec,
            &base.join("direct_empty.7z"),
            "LZMA2",
            25,
            Some(""),
            10,
            None,
        )
        .is_err());
        assert!(zip::compress_zip_inner(
            None,
            &files_vec,
            &base.join("direct_missing.zip"),
            "Deflate",
            25,
            None,
            Some("aes256"),
            10,
            true,
            None,
        )
        .is_err());
        let zip_none_out = base.join("direct_none.zip");
        zip::compress_zip_inner(
            None,
            &files_vec,
            &zip_none_out,
            "Deflate",
            25,
            Some("IgnoredPassword"),
            Some("none"),
            10,
            true,
            None,
        )
        .unwrap();
        assert!(!crate::inspector::is_archive_encrypted(&zip_none_out));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_quick_compress_targets_collision_drive_root_and_missing_paths() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_quick_compress_targets");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // 1. Missing/invalid paths return Err without leaving 0-byte placeholder files
        let missing = base.join("does_not_exist.txt");
        let missing_str = missing.to_string_lossy().to_string();
        assert!(quick_compress_targets_sync(None, "zip", &[&missing_str]).is_err());
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 0);

        // 2. Drive-root normalization & Drive_<LETTER> stem calculation
        assert_eq!(normalize_quick_target_path("D:"), "D:\\");
        assert_eq!(normalize_quick_target_path("\"d:\""), "d:\\");
        assert_eq!(normalize_quick_target_path("D:\\"), "D:\\");
        let (dr_out, dr_stem) = compute_quick_compress_output_base(&[Path::new("D:\\")]);
        assert_eq!(dr_out, PathBuf::from("D:\\"));
        assert_eq!(dr_stem, "Drive_D");
        assert_ne!(dr_stem, "extracted");

        // 3. Existing <stem><ext> creates <stem> (1)<ext> and <stem> (2)<ext> without overwriting
        let report = base.join("report.txt");
        std::fs::write(&report, b"Quick compress target content").unwrap();
        let report_str = report.to_string_lossy().to_string();

        let r0 = quick_compress_targets_sync(None, "zip", &[&report_str]).unwrap();
        let p0 = PathBuf::from(&r0.output_path);
        assert_eq!(p0, base.join("report.zip"));
        let sentinel = b"PRESERVED_SENTINEL_BYTES";
        std::fs::write(&p0, sentinel).unwrap();

        let r1 = quick_compress_targets_sync(None, "zip", &[&report_str]).unwrap();
        let p1 = PathBuf::from(&r1.output_path);
        assert_eq!(p1, base.join("report (1).zip"));
        assert_eq!(std::fs::read(&p0).unwrap(), sentinel);

        headless_quick_compress_targets("zip", &[&report_str]).unwrap();
        let p2 = base.join("report (2).zip");
        assert!(p2.exists());
        assert_eq!(std::fs::read(&p0).unwrap(), sentinel);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_quick_compress_targets_resolves_relative_dot_paths_without_extracted_fallback() {
        // Verbatim prefix stripping (disk & UNC)
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"\\?\D:\Work\sub")),
            PathBuf::from(r"D:\Work\sub")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\dir")),
            PathBuf::from(r"\\server\share\dir")
        );

        // "." and ".." resolve cleanly to canonical paths with real folder stems (never "extracted")
        for dot_target in [".", ".."] {
            let resolved = resolve_quick_target_path(dot_target).unwrap();
            let (out_dir, stem) = compute_quick_compress_output_base(&[resolved.as_path()]);
            assert_ne!(out_dir, Path::new(""));
            assert_ne!(out_dir, Path::new("."));
            assert_ne!(stem, "extracted");
        }

        // End-to-end quick_compress_targets_sync on relative path ending with "/.."
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_quick_compress_rel_dot");
        let _ = std::fs::remove_dir_all(&base);
        let folder = base.join("MyProject");
        let sub = folder.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(folder.join("readme.txt"), b"hello relative path").unwrap();

        let rel_target = r"target\test_quick_compress_rel_dot\MyProject\nested\..";
        let resp = quick_compress_targets_sync(None, "zip", &[rel_target]).unwrap();
        let out_path = PathBuf::from(&resp.output_path);
        assert_eq!(out_path, base.join("MyProject.zip"));
        assert!(out_path.exists());
        assert!(!sub.join("extracted.zip").exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}
