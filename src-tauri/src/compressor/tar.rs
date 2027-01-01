use std::fs::File;
use std::io::{Read, Write, BufWriter};
use std::path::Path;
use std::time::Instant;
use tauri::AppHandle;

use crate::inspector::{safe_atomic_rename, get_optimal_read_slice, get_optimal_write_buffer};
use super::{is_compression_cancelled, ProgressReader};
use super::utils::{
    archive_base_and_rel, is_path_excluded, lossy_file_name, make_unique_temp_path,
    OutputArtifactFilter, MAX_WALK_DEPTH,
};

pub fn compress_tar(
    files: &[String],
    output_path: &Path,
    app: &AppHandle,
    total_original: u64,
    excluded: Option<&std::collections::HashSet<String>>,
) -> Result<(), String> {
    compress_tar_inner(Some(app), files, output_path, total_original, excluded)
}

pub(crate) fn compress_tar_inner(
    app: Option<&AppHandle>,
    files: &[String],
    output_path: &Path,
    total_original: u64,
    excluded: Option<&std::collections::HashSet<String>>,
) -> Result<(), String> {
    if is_compression_cancelled() {
        return Err("Compression cancelled by user".to_string());
    }

    if let Some(parent) = output_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let temp_output = make_unique_temp_path(output_path, "archive.tar");
    let artifact_filter = OutputArtifactFilter::new(Some(output_path), Some(&temp_output));

    let res = (|| -> Result<(), String> {
        let write_buf_size = get_optimal_write_buffer(&temp_output, 1024 * 1024);
        let out_file = File::create(&temp_output)
            .map_err(|e| format!("Failed to create tar file: {}", e))?;
        let mut builder = ::tar::Builder::new(BufWriter::with_capacity(write_buf_size, out_file));

        #[allow(clippy::too_many_arguments)]
        fn add_dir_to_tar<W: Write>(
            dir: &Path,
            base: &Path,
            builder: &mut ::tar::Builder<W>,
            bytes_processed: &mut u64,
            total_original: u64,
            app: Option<&AppHandle>,
            last_emit: &mut Instant,
            depth: usize,
            excluded: Option<&std::collections::HashSet<String>>,
            artifact_filter: &OutputArtifactFilter,
        ) -> Result<(), String> {
            if depth > MAX_WALK_DEPTH {
                return Err(format!(
                    "Directory nesting exceeds maximum supported depth ({}) at '{}'",
                    MAX_WALK_DEPTH,
                    dir.display()
                ));
            }
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if is_compression_cancelled() {
                        return Err("Compression cancelled by user".to_string());
                    }
                    let path = entry.path();
                    if artifact_filter.is_excluded(&path) {
                        continue;
                    }
                    if let Ok(m) = std::fs::symlink_metadata(&path) {
                        if m.file_type().is_symlink() {
                            continue;
                        }
                        let rel = path.strip_prefix(base).unwrap_or(&path);
                        let clean = rel.to_string_lossy().replace('\\', "/");
                        let trimmed = clean.trim_start_matches('/').trim_end_matches('/');
                        if trimmed.is_empty() || is_path_excluded(trimmed, excluded) { continue; }

                        if m.is_dir() {
                            builder.append_dir(trimmed, &path)
                                .map_err(|e| format!("Tar append directory error: {}", e))?;
                            add_dir_to_tar(&path, base, builder, bytes_processed, total_original, app, last_emit, depth + 1, excluded, artifact_filter)?;
                        } else if m.is_file() {
                            if let Ok(f) = File::open(&path) {
                                let file_meta = f.metadata().ok();
                                let sz = file_meta.as_ref().map(|fm| fm.len()).unwrap_or(m.len());
                                let mtime = file_meta
                                    .as_ref()
                                    .and_then(|fm| fm.modified().ok())
                                    .or_else(|| m.modified().ok())
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs())
                                    .unwrap_or(0);
                                let mut header = ::tar::Header::new_gnu();
                                header.set_size(sz);
                                header.set_mode(0o644);
                                header.set_mtime(mtime);
                                header.set_cksum();
                                let slice_size = get_optimal_read_slice(&path);
                                let mut prog_reader = ProgressReader::new(f.take(sz), bytes_processed, total_original, app, last_emit, trimmed, slice_size);
                                builder.append_data(&mut header, trimmed, &mut prog_reader)
                                    .map_err(|e| format!("Tar append file error: {}", e))?;
                            }
                        }
                    }
                }
            }
            Ok(())
        }

        let mut bytes_processed = 0u64;
        let mut last_emit = Instant::now();

        for file_str in files {
            if is_compression_cancelled() {
                return Err("Compression cancelled by user".to_string());
            }
            let p = Path::new(file_str);
            if artifact_filter.is_excluded(p) {
                continue;
            }
            let Ok(root_meta) = std::fs::symlink_metadata(p) else {
                continue;
            };
            if root_meta.file_type().is_symlink() {
                continue;
            }
            let (parent, clean_rel) = archive_base_and_rel(p);
            if !clean_rel.is_empty() && is_path_excluded(&clean_rel, excluded) {
                continue;
            }
            if root_meta.is_file() {
                let name = lossy_file_name(p)
                    .ok_or_else(|| format!("Invalid empty filename for '{}'", p.display()))?;
                if let Ok(f) = File::open(p) {
                    let file_meta = f.metadata().ok();
                    let sz = file_meta.as_ref().map(|fm| fm.len()).unwrap_or(root_meta.len());
                    let mtime = file_meta
                        .as_ref()
                        .and_then(|fm| fm.modified().ok())
                        .or_else(|| root_meta.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let mut header = ::tar::Header::new_gnu();
                    header.set_size(sz);
                    header.set_mode(0o644);
                    header.set_mtime(mtime);
                    header.set_cksum();
                    let slice_size = get_optimal_read_slice(p);
                    let mut prog_reader = ProgressReader::new(f.take(sz), &mut bytes_processed, total_original, app, &mut last_emit, &name, slice_size);
                    builder.append_data(&mut header, &name, &mut prog_reader)
                        .map_err(|e| format!("Tar append file error: {}", e))?;
                }
            } else if root_meta.is_dir() {
                if !clean_rel.is_empty() {
                    builder.append_dir(&clean_rel, p)
                        .map_err(|e| format!("Tar append directory error: {}", e))?;
                }
                add_dir_to_tar(p, parent, &mut builder, &mut bytes_processed, total_original, app, &mut last_emit, 0, excluded, &artifact_filter)?;
            }
        }

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        builder.finish().map_err(|e| format!("Tar finalize error: {}", e))?;
        let mut inner = builder.into_inner().map_err(|e| format!("Tar finalize error: {}", e))?;
        inner.flush().map_err(|e| format!("Tar buffer flush error: {}", e))?;
        drop(inner);

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        safe_atomic_rename(&temp_output, output_path)
            .map_err(|e| format!("Failed to rename temporary tar file to destination: {}", e))?;

        Ok(())
    })();

    if res.is_err() && temp_output.exists() {
        let _ = std::fs::remove_file(&temp_output);
    }

    res
}

pub fn headless_quick_compress_tar(p: &Path, output_path: &Path) -> Result<(), String> {
    headless_quick_compress_tar_items(&[p], output_path)
}

pub fn headless_quick_compress_tar_items(paths: &[&Path], output_path: &Path) -> Result<(), String> {
    if is_compression_cancelled() {
        return Err("Compression cancelled by user".to_string());
    }
    let temp_output = make_unique_temp_path(output_path, "archive.tar");
    let artifact_filter = OutputArtifactFilter::new(Some(output_path), Some(&temp_output));

    let res = (|| -> Result<(), String> {
        let write_buf_size = get_optimal_write_buffer(&temp_output, 1024 * 1024);
        let out_file = File::create(&temp_output)
            .map_err(|e| format!("Failed to create temporary tar file: {}", e))?;
        let mut builder = ::tar::Builder::new(BufWriter::with_capacity(write_buf_size, out_file));

        fn add_dir_headless<W: Write>(
            dir: &Path,
            base: &Path,
            builder: &mut ::tar::Builder<W>,
            depth: usize,
            artifact_filter: &OutputArtifactFilter,
        ) -> Result<(), String> {
            if depth > MAX_WALK_DEPTH {
                return Err(format!(
                    "Directory nesting exceeds maximum supported depth ({}) at '{}'",
                    MAX_WALK_DEPTH,
                    dir.display()
                ));
            }
            if is_compression_cancelled() {
                return Err("Compression cancelled by user".to_string());
            }
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    if is_compression_cancelled() {
                        return Err("Compression cancelled by user".to_string());
                    }
                    let path = entry.path();
                    if artifact_filter.is_excluded(&path) {
                        continue;
                    }
                    if let Ok(m) = std::fs::symlink_metadata(&path) {
                        if m.file_type().is_symlink() {
                            continue;
                        }
                        let rel = path.strip_prefix(base).unwrap_or(&path);
                        let clean = rel.to_string_lossy().replace('\\', "/");
                        let trimmed = clean.trim_start_matches('/').trim_end_matches('/');
                        if trimmed.is_empty() { continue; }

                        if m.is_dir() {
                            builder.append_dir(trimmed, &path)
                                .map_err(|e| format!("Tar append directory error: {}", e))?;
                            add_dir_headless(&path, base, builder, depth + 1, artifact_filter)?;
                        } else if m.is_file() {
                            builder.append_path_with_name(&path, trimmed)
                                .map_err(|e| format!("Tar append file error: {}", e))?;
                        }
                    }
                }
            }
            Ok(())
        }

        for &p in paths {
            if is_compression_cancelled() {
                return Err("Compression cancelled by user".to_string());
            }
            if artifact_filter.is_excluded(p) {
                continue;
            }
            let Ok(root_meta) = std::fs::symlink_metadata(p) else {
                continue;
            };
            if root_meta.file_type().is_symlink() {
                continue;
            }
            let (parent, clean_rel) = archive_base_and_rel(p);
            if root_meta.is_file() {
                let name = lossy_file_name(p)
                    .ok_or_else(|| format!("Invalid empty filename for '{}'", p.display()))?;
                builder.append_path_with_name(p, &name)
                    .map_err(|e| format!("Tar append file error: {}", e))?;
            } else if root_meta.is_dir() {
                if !clean_rel.is_empty() {
                    builder.append_dir(&clean_rel, p)
                        .map_err(|e| format!("Tar append directory error: {}", e))?;
                }
                add_dir_headless(p, parent, &mut builder, 0, &artifact_filter)?;
            }
        }

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        builder.finish().map_err(|e| format!("Tar finalize error: {}", e))?;
        let mut inner = builder.into_inner().map_err(|e| format!("Tar finalize error: {}", e))?;
        inner.flush().map_err(|e| format!("Tar buffer flush error: {}", e))?;
        drop(inner);

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        safe_atomic_rename(&temp_output, output_path)
            .map_err(|e| format!("Failed to rename temporary tar file to destination: {}", e))?;

        Ok(())
    })();

    if res.is_err() && temp_output.exists() {
        let _ = std::fs::remove_file(&temp_output);
    }

    res
}
