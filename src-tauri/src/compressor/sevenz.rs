use std::fs::File;
use std::io::{Write, Seek, BufWriter};
use std::path::Path;
use std::time::Instant;
use tauri::AppHandle;
use sevenz_rust2::{ArchiveWriter, ArchiveEntry, EncoderConfiguration};

use crate::inspector::{safe_atomic_rename, get_optimal_read_slice, get_optimal_write_buffer};
use super::{is_compression_cancelled, calculate_target_threads, ProgressReader};
use super::utils::{
    archive_base_and_rel, is_path_excluded, is_precompressed_file, lossy_file_name,
    make_unique_temp_path, OutputArtifactFilter, MAX_WALK_DEPTH,
};

pub fn compress_7z(
    files: &[String],
    output_path: &Path,
    slider_value: i32,
    password: Option<&str>,
    app: &AppHandle,
    total_original: u64,
    excluded: Option<&std::collections::HashSet<String>>,
) -> Result<(), String> {
    if is_compression_cancelled() {
        return Err("Compression cancelled by user".to_string());
    }

    if let Some(parent) = output_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let temp_output = make_unique_temp_path(output_path, "archive.7z");
    let artifact_filter = OutputArtifactFilter::new(Some(output_path), Some(&temp_output));

    let res = (|| -> Result<(), String> {
        let write_buf_size = get_optimal_write_buffer(&temp_output, 1024 * 1024);
        let out_file = File::create(&temp_output)
            .map_err(|e| format!("Failed to create 7z archive: {}", e))?;
        let buf_writer = BufWriter::with_capacity(write_buf_size, out_file);
        let mut sz = ArchiveWriter::new(buf_writer)
            .map_err(|e| format!("Failed to create 7z writer: {}", e))?;

        let pwd_opt = password.map(|p| p.trim()).filter(|p| !p.is_empty());
        let mut methods: Vec<EncoderConfiguration> = Vec::new();
        if let Some(pwd) = pwd_opt {
            methods.push(sevenz_rust2::encoder_options::AesEncoderOptions::new(pwd.into()).into());
            sz.set_encrypt_header(true);
        } else {
            sz.set_encrypt_header(false);
        }

        let total_cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let threads = calculate_target_threads(slider_value, total_cores) as u32;
        let lzma_level = match slider_value {
            s if s <= 0 => 1,
            s if s <= 25 => 2,
            s if s <= 50 => 3,
            s if s <= 75 => 5,
            _ => 9,
        };

        let lzma2_opt = if threads > 1 {
            sevenz_rust2::encoder_options::Lzma2Options::from_level_mt(lzma_level, threads, 4 * 1024 * 1024)
        } else {
            sevenz_rust2::encoder_options::Lzma2Options::from_level(lzma_level)
        };
        methods.push(lzma2_opt.into());
        sz.set_content_methods(methods);

        let mut bytes_processed: u64 = 0;
        let mut last_emit = Instant::now();

        // Solid archiving heuristic: group compressible text/code/binaries together first,
        // placing high-entropy pre-compressed media at the end.
        let mut ordered_files = files.to_vec();
        ordered_files.sort_by_cached_key(|f| {
            std::fs::symlink_metadata(f)
                .map(|m| !m.file_type().is_symlink() && m.is_file() && is_precompressed_file(Path::new(f)))
                .unwrap_or(false)
        });

        for file_str in &ordered_files {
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
            let (parent, clean_root) = archive_base_and_rel(p);
            if !clean_root.is_empty() && is_path_excluded(&clean_root, excluded) {
                continue;
            }

            if root_meta.is_file() {
                let name = lossy_file_name(p)
                    .ok_or_else(|| format!("Invalid empty filename for '{}'", p.display()))?;
                let mut entry = ArchiveEntry::from_path(p, name.clone());
                entry.is_directory = false;
                entry.has_stream = true;
                let f = File::open(p).map_err(|e| format!("Failed to open file {:?}: {}", p, e))?;
                let slice_size = get_optimal_read_slice(p);
                let prog_reader = ProgressReader::new(f, &mut bytes_processed, total_original, app, &mut last_emit, &name, slice_size);
                sz.push_archive_entry(entry, Some(prog_reader))
                    .map_err(|e| format!("7z entry error: {}", e))?;
            } else if root_meta.is_dir() {
                if !clean_root.is_empty() {
                    let mut dir_entry = ArchiveEntry::from_path(p, format!("{}/", clean_root));
                    dir_entry.is_directory = true;
                    dir_entry.has_stream = false;
                    sz.push_archive_entry::<&[u8]>(dir_entry, None)
                        .map_err(|e| format!("7z directory entry error: {}", e))?;
                }

                #[allow(clippy::too_many_arguments)]
                fn add_dir_7z<W: Write + Seek>(
                    dir: &Path,
                    base: &Path,
                    sz: &mut ArchiveWriter<W>,
                    bytes_processed: &mut u64,
                    total_original: u64,
                    app: &AppHandle,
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
                    if let Ok(read_dir) = std::fs::read_dir(dir) {
                        let mut entries = Vec::new();
                        for entry in read_dir.flatten() {
                            if is_compression_cancelled() {
                                return Err("Compression cancelled by user".to_string());
                            }
                            let path = entry.path();
                            if artifact_filter.is_excluded(&path) {
                                continue;
                            }
                            let rel = path.strip_prefix(base).unwrap_or(&path);
                            let clean = rel.to_string_lossy().replace('\\', "/");
                            let trimmed = clean.trim_start_matches('/').to_string();
                            if trimmed.is_empty() || is_path_excluded(&trimmed, excluded) {
                                continue;
                            }
                            if let Ok(m) = std::fs::symlink_metadata(&path) {
                                if m.file_type().is_symlink() {
                                    continue;
                                }
                                entries.push((path, trimmed, m));
                            }
                        }
                        entries.sort_by_cached_key(|(ep, _, m)| m.is_file() && is_precompressed_file(ep));
                        for (path, trimmed, m) in entries {
                            if is_compression_cancelled() {
                                return Err("Compression cancelled by user".to_string());
                            }
                            if m.is_dir() {
                                let mut d_entry = ArchiveEntry::from_path(&path, format!("{}/", trimmed.trim_end_matches('/')));
                                d_entry.is_directory = true;
                                d_entry.has_stream = false;
                                sz.push_archive_entry::<&[u8]>(d_entry, None)
                                    .map_err(|e| format!("7z directory entry error: {}", e))?;
                                add_dir_7z(&path, base, sz, bytes_processed, total_original, app, last_emit, depth + 1, excluded, artifact_filter)?;
                            } else if m.is_file() {
                                let mut f_entry = ArchiveEntry::from_path(&path, trimmed.clone());
                                f_entry.is_directory = false;
                                f_entry.has_stream = true;
                                let f = File::open(&path).map_err(|e| format!("Failed to open file: {}", e))?;
                                let slice_size = get_optimal_read_slice(&path);
                                let prog_reader = ProgressReader::new(f, bytes_processed, total_original, app, last_emit, &trimmed, slice_size);
                                sz.push_archive_entry(f_entry, Some(prog_reader))
                                    .map_err(|e| format!("7z entry error: {}", e))?;
                            }
                        }
                    }
                    Ok(())
                }
                add_dir_7z(p, parent, &mut sz, &mut bytes_processed, total_original, app, &mut last_emit, 0, excluded, &artifact_filter)?;
            }
        }

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        let mut inner = sz.finish().map_err(|e| format!("7z finalize error: {}", e))?;
        inner.flush().map_err(|e| format!("7z buffer flush error: {}", e))?;
        drop(inner);

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        safe_atomic_rename(&temp_output, output_path)
            .map_err(|e| format!("Failed to rename temporary 7z file to destination: {}", e))?;

        Ok(())
    })();

    if res.is_err() && temp_output.exists() {
        let _ = std::fs::remove_file(&temp_output);
    }

    res
}

pub fn headless_quick_compress_7z(p: &Path, output_path: &Path) -> Result<(), String> {
    headless_quick_compress_7z_items(&[p], output_path)
}

pub fn headless_quick_compress_7z_items(paths: &[&Path], output_path: &Path) -> Result<(), String> {
    if is_compression_cancelled() {
        return Err("Compression cancelled by user".to_string());
    }
    let temp_output = make_unique_temp_path(output_path, "archive.7z");
    let artifact_filter = OutputArtifactFilter::new(Some(output_path), Some(&temp_output));

    let res = (|| -> Result<(), String> {
        let write_buf_size = get_optimal_write_buffer(&temp_output, 1024 * 1024);
        let out_file = File::create(&temp_output)
            .map_err(|e| format!("Failed to create 7z: {}", e))?;
        let buf_writer = BufWriter::with_capacity(write_buf_size, out_file);
        let mut sz = ArchiveWriter::new(buf_writer)
            .map_err(|e| format!("Failed to create 7z: {}", e))?;
        sz.set_encrypt_header(false);

        let total_cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let threads = calculate_target_threads(50, total_cores) as u32;
        let lzma2_opt = if threads > 1 {
            sevenz_rust2::encoder_options::Lzma2Options::from_level_mt(3, threads, 4 * 1024 * 1024)
        } else {
            sevenz_rust2::encoder_options::Lzma2Options::from_level(3)
        };
        sz.set_content_methods(vec![lzma2_opt.into()]);

        fn add_dir_7z_quick<W: Write + Seek>(
            dir: &Path,
            base: &Path,
            sz: &mut ArchiveWriter<W>,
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
                        let trimmed = clean.trim_start_matches('/');
                        if trimmed.is_empty() { continue; }

                        if m.is_dir() {
                            let mut d_entry = ArchiveEntry::from_path(&path, format!("{}/", trimmed.trim_end_matches('/')));
                            d_entry.is_directory = true;
                            d_entry.has_stream = false;
                            sz.push_archive_entry::<&[u8]>(d_entry, None)
                                .map_err(|e| format!("7z directory entry error: {}", e))?;
                            add_dir_7z_quick(&path, base, sz, depth + 1, artifact_filter)?;
                        } else if m.is_file() {
                            let mut f_entry = ArchiveEntry::from_path(&path, trimmed.to_string());
                            f_entry.is_directory = false;
                            f_entry.has_stream = true;
                            if let Ok(f) = File::open(&path) {
                                sz.push_archive_entry(f_entry, Some(f))
                                    .map_err(|e| format!("7z entry error: {}", e))?;
                            }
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
            let (parent, clean_root) = archive_base_and_rel(p);
            if root_meta.is_file() {
                let name = lossy_file_name(p)
                    .ok_or_else(|| format!("Invalid empty filename for '{}'", p.display()))?;
                let mut entry = ArchiveEntry::from_path(p, name);
                entry.is_directory = false;
                entry.has_stream = true;
                let f = File::open(p).map_err(|e| format!("Failed to open file: {}", e))?;
                sz.push_archive_entry(entry, Some(f))
                    .map_err(|e| format!("7z entry error: {}", e))?;
            } else if root_meta.is_dir() {
                if !clean_root.is_empty() {
                    let mut dir_entry = ArchiveEntry::from_path(p, format!("{}/", clean_root));
                    dir_entry.is_directory = true;
                    dir_entry.has_stream = false;
                    sz.push_archive_entry::<&[u8]>(dir_entry, None)
                        .map_err(|e| format!("7z directory entry error: {}", e))?;
                }
                add_dir_7z_quick(p, parent, &mut sz, 0, &artifact_filter)?;
            }
        }

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        let mut inner = sz.finish().map_err(|e| format!("7z finalize error: {}", e))?;
        inner.flush().map_err(|e| format!("7z buffer flush error: {}", e))?;
        drop(inner);

        if is_compression_cancelled() {
            return Err("Compression cancelled by user".to_string());
        }

        safe_atomic_rename(&temp_output, output_path)
            .map_err(|e| format!("Failed to rename temporary 7z file to destination: {}", e))?;

        Ok(())
    })();

    if res.is_err() && temp_output.exists() {
        let _ = std::fs::remove_file(&temp_output);
    }

    res
}
