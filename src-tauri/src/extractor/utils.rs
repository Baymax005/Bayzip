use std::path::{Path, PathBuf};
use std::time::Instant;
use tauri::AppHandle;
#[cfg(not(test))]
use tauri::Emitter;

#[cfg(not(test))]
use crate::types::ExtractProgress;
use crate::inspector::clear_readonly;
use super::is_extraction_cancelled;

pub use crate::inspector::is_path_excluded;

pub fn cleanup_extracted_files(files: &[String]) {
    for file_str in files.iter().rev() {
        let p = Path::new(file_str);
        if p.is_file() {
            clear_readonly(p);
            let _ = std::fs::remove_file(p);
        } else if p.is_dir() {
            let _ = std::fs::remove_dir(p);
        }
        let part_path = {
            let mut s = p.as_os_str().to_os_string();
            s.push(".baypart");
            PathBuf::from(s)
        };
        if part_path.exists() {
            clear_readonly(&part_path);
            let _ = std::fs::remove_file(&part_path);
        }
    }
}

pub fn base_folder_stem(name: &str) -> &str {
    if let Some(pos) = name.rfind(" (") {
        if name.ends_with(')') {
            return &name[..pos];
        }
    }
    name
}

pub fn strip_root_component<'a>(path: &'a Path, root_name: &str) -> Option<&'a Path> {
    let mut components = path.components();
    if let Some(std::path::Component::Normal(first)) = components.next() {
        if first.to_string_lossy().eq_ignore_ascii_case(root_name) {
            return Some(components.as_path());
        }
    }
    None
}

pub fn allocate_unique_destination_dir(target_dir: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = target_dir.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!("Failed to create destination parent {:?}: {}", parent, e)
            })?;
        }
    }

    match std::fs::create_dir(target_dir) {
        Ok(()) => return Ok(target_dir.to_path_buf()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(format!(
                "Failed to create destination directory {:?}: {}",
                target_dir, e
            ));
        }
    }

    let Some(name) = target_dir.file_name().and_then(|s| s.to_str()) else {
        return Err(format!(
            "Failed to allocate unique destination directory for {:?}",
            target_dir
        ));
    };
    let parent = target_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = base_folder_stem(name);
    let mut counter = 1usize;
    loop {
        let candidate = parent.join(format!("{} ({})", stem, counter));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                counter = counter.checked_add(1).ok_or_else(|| {
                    format!(
                        "Exhausted unique destination folder names under {:?}",
                        parent
                    )
                })?;
            }
            Err(e) => {
                return Err(format!(
                    "Failed to create destination directory {:?}: {}",
                    candidate, e
                ));
            }
        }
    }
}

pub fn resolve_unique_folder_name(target_dir: &Path) -> PathBuf {
    let Some(name) = target_dir.file_name().and_then(|s| s.to_str()) else {
        return target_dir.to_path_buf();
    };
    if !target_dir.exists() {
        return target_dir.to_path_buf();
    }
    let parent = target_dir.parent().unwrap_or_else(|| Path::new("."));
    let stem = base_folder_stem(name);
    let mut counter = 1;
    loop {
        let candidate = parent.join(format!("{} ({})", stem, counter));
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

pub fn emit_extract_progress(
    app: Option<&AppHandle>,
    last_emit: &mut Instant,
    current_file: &str,
    total_extracted: u64,
    total_expected_bytes: u64,
) {
    #[cfg(not(test))]
    if let Some(app_handle) = app {
        if last_emit.elapsed().as_millis() >= 50 {
            *last_emit = Instant::now();
            let pct = if total_expected_bytes > 0 {
                ((total_extracted as f64 / total_expected_bytes as f64) * 100.0).min(99.0)
            } else {
                50.0
            };
            let _ = app_handle.emit("extract_progress", ExtractProgress {
                percent: pct,
                current_file: current_file.to_string(),
                bytes_extracted: total_extracted,
                total_bytes: total_expected_bytes,
            });
        }
    }
    #[cfg(test)]
    let _ = (app, last_emit, current_file, total_extracted, total_expected_bytes);
}

pub fn should_abort_fallback(err: &str) -> bool {
    let lower = err.to_lowercase();
    is_extraction_cancelled()
        || lower.contains("cancelled")
        || lower.contains("canceled")
        || lower.contains("password")
        || lower.contains("decrypt")
        || lower.contains("security violation")
        || lower.contains("unsupported archive feature")
        || lower.contains("encrypted rar")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cleanup_extracted_files_safely_removes_created_files() {
        let test_dir = std::env::current_dir().unwrap().join("target").join("test_extract_cleanup");
        let _ = std::fs::create_dir_all(&test_dir);
        let file1 = test_dir.join("test_file.txt");
        let file2 = test_dir.join("test_part.txt.baypart");
        std::fs::write(&file1, b"hello").unwrap();
        std::fs::write(&file2, b"partial").unwrap();

        let files = vec![
            file1.to_string_lossy().to_string(),
            test_dir.join("test_part.txt").to_string_lossy().to_string(),
        ];

        cleanup_extracted_files(&files);

        assert!(!file1.exists());
        assert!(!file2.exists());
        let _ = std::fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn test_should_abort_fallback_on_cancel_and_password() {
        assert!(should_abort_fallback("Extraction cancelled by user"));
        assert!(should_abort_fallback("Operation canceled"));
        assert!(should_abort_fallback("Incorrect password: Could not decrypt file"));
        assert!(should_abort_fallback("Failed to decrypt 7z header"));
        assert!(should_abort_fallback("Security violation: symlink escape"));
        assert!(should_abort_fallback(
            "Unsupported archive feature: Encrypted RAR (.rar) archives cannot be decrypted or opened by Bayzip."
        ));
        assert!(should_abort_fallback("Cannot extract encrypted rar payload"));
        assert!(!should_abort_fallback("Invalid zip archive header"));
    }

    #[test]
    fn test_allocate_unique_destination_dir_atomic_and_concurrent() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_alloc_unique_dest");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let target = base.join("Archive");
        let d0 = allocate_unique_destination_dir(&target).unwrap();
        assert_eq!(d0, target);
        assert!(d0.is_dir());

        let d1 = allocate_unique_destination_dir(&target).unwrap();
        assert_eq!(d1, base.join("Archive (1)"));
        assert!(d1.is_dir());

        // Passing "Archive (1)" strips suffix and allocates "Archive (2)"
        let d2 = allocate_unique_destination_dir(&d1).unwrap();
        assert_eq!(d2, base.join("Archive (2)"));
        assert!(d2.is_dir());

        // Concurrent race: 8 threads allocate simultaneously against the same target
        let race_target = base.join("RaceFolder");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let t = race_target.clone();
                let b = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    b.wait();
                    allocate_unique_destination_dir(&t).unwrap()
                })
            })
            .collect();

        let mut allocated = std::collections::HashSet::new();
        for h in handles {
            let dir = h.join().unwrap();
            assert!(dir.is_dir());
            assert!(allocated.insert(dir), "Collision in concurrent destination allocation");
        }
        assert_eq!(allocated.len(), 8);

        let _ = std::fs::remove_dir_all(&base);
    }
}
