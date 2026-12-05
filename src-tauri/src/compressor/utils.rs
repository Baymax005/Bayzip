use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub use crate::inspector::{archive_base_and_rel, lossy_file_name, MAX_WALK_DEPTH};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

pub static SMART_BYPASS_ENABLED: AtomicBool = AtomicBool::new(true);

pub fn is_smart_bypass_enabled() -> bool {
    SMART_BYPASS_ENABLED.load(Ordering::Relaxed)
}

pub fn set_smart_bypass(enabled: bool) {
    SMART_BYPASS_ENABLED.store(enabled, Ordering::SeqCst);
}

/// Smart Pre-Compressed Media Bypass:
/// Detects formats that are already compressed with specialized lossless or lossy codecs
/// (e.g. H.264/HEVC/AV1 video, AAC/MP3/FLAC audio, JPEG/PNG/WebP images, and existing archives).
/// Re-compressing these files burns 100% CPU for negligible space savings (0.0% - 0.5%).
/// Bypassing compression and storing them uncompressed allows full saturation of NVMe/SSD speeds.
pub fn is_precompressed_extension(path: &Path) -> bool {
    let ext = match path.extension().and_then(|s| s.to_str()) {
        Some(e) => e.to_ascii_lowercase(),
        None => return false,
    };
    matches!(
        ext.as_str(),
        // Video
        "mp4" | "m4v" | "mkv" | "webm" | "avi" | "mov" | "wmv" | "flv" | "bik" |
        // Audio
        "mp3" | "m4a" | "flac" | "ogg" | "opus" | "aac" | "wma" | "ape" |
        // Images
        "jpg" | "jpeg" | "png" | "webp" | "avif" | "gif" | "heif" | "heic" | "jxl" | "tif" | "tiff" |
        // Archives & Packages
        "zip" | "zipx" | "7z" | "rar" | "gz" | "bz2" | "tbz2" | "xz" | "txz" | "zst" | "tzst" | "cab" | "iso" | "jar" | "apk" | "vpk" | "pak" |
        // Office compressed containers
        "docx" | "xlsx" | "pptx"
    )
}

/// Smart Pre-Compressed Media & Archive Detection:
/// 1. Fast Tier: In-memory file extension check (O(1), zero disk I/O).
/// 2. Deep Tier: For extensionless or generic extensions (.dat, .bin, .pak, .res, .asset),
///    peeks the first 16 bytes for compressed container magic signatures
///    (ZIP PK\x03\x04, 7-Zip, RAR, GZIP, BZIP2, XZ, Zstd, JPEG, PNG, WebP, Matroska, MP4 ftyp).
///
/// Only reads 16 bytes — NEVER reads or scans the entire file.
pub fn is_precompressed_file(path: &Path) -> bool {
    // Guard against symlinks, named pipes, and directories before touching the file.
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }

    // 1. Instant extension check
    if is_precompressed_extension(path) {
        return true;
    }

    // 2. Lightweight 16-byte magic number inspection for custom/missing extensions
    if let Ok(mut f) = File::open(path) {
        let mut header = [0u8; 16];
        if let Ok(n) = f.read(&mut header) {
            if n >= 2 && &header[0..2] == b"\x1f\x8b" {
                return true; // GZIP
            }
            if n >= 3 && &header[0..3] == b"BZh" {
                return true; // BZip2
            }
            if n >= 3 && &header[0..3] == b"\xff\xd8\xff" {
                return true; // JPEG
            }
            if n >= 3 && &header[0..3] == b"ID3" {
                return true; // MP3 with ID3 tag
            }
            if n >= 4 {
                if &header[0..4] == b"PK\x03\x04" || &header[0..4] == b"PK\x05\x06" {
                    return true; // ZIP, APK, JAR, DOCX, XLSX, PPTX
                }
                if &header[0..4] == b"Rar!" {
                    return true; // RAR 4 / RAR 5
                }
                if &header[0..4] == b"\x28\xb5\x2f\xfd" {
                    return true; // Zstandard
                }
                if &header[0..4] == b"\x89PNG" {
                    return true; // PNG
                }
                if &header[0..4] == b"GIF8" {
                    return true; // GIF
                }
                if &header[0..4] == b"\x1a\x45\xdf\xa3" {
                    return true; // Matroska / WebM
                }
                if &header[0..4] == b"OggS" {
                    return true; // OGG / Opus
                }
                if &header[0..4] == b"fLaC" {
                    return true; // FLAC
                }
                if &header[0..4] == b"MSCF" {
                    return true; // Microsoft CAB
                }
            }
            if n >= 6 {
                if &header[0..6] == b"7z\xbc\xaf'\x1c" {
                    return true; // 7-Zip
                }
                if &header[0..6] == b"\xfd7zXZ\x00" {
                    return true; // XZ
                }
            }
            if n >= 8 && &header[4..8] == b"ftyp" {
                return true; // MP4, M4A, MOV, AVIF, HEIC container
            }
            if n >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
                return true; // WebP
            }
        }
    }

    false
}

pub use crate::inspector::is_path_excluded;

/// Generates a unique `.baytmp` sibling path so concurrent runs targeting the same
/// output path never overwrite or unlink each other's staging file.
pub fn make_unique_temp_path(output_path: &Path, fallback_name: &str) -> PathBuf {
    let base = output_path
        .file_name()
        .map(|n| n.to_string_lossy())
        .filter(|s| !s.is_empty())
        .unwrap_or(std::borrow::Cow::Borrowed(fallback_name));
    let pid = std::process::id();
    let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    output_path.with_file_name(format!("{}.{}.{}.baytmp", base, pid, seq))
}

fn normalize_cmp_path(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    s.strip_prefix("\\\\?\\")
        .unwrap_or(&s)
        .to_ascii_lowercase()
}

fn canonical_or_resolved(p: &Path) -> Option<PathBuf> {
    if let Ok(c) = std::fs::canonicalize(p) {
        return Some(c);
    }
    let name = p.file_name()?;
    let resolved_parent = match p.parent() {
        Some(par) if !par.as_os_str().is_empty() => {
            std::fs::canonicalize(par).unwrap_or_else(|_| par.to_path_buf())
        }
        _ => {
            let cwd = std::env::current_dir().ok()?;
            std::fs::canonicalize(&cwd).unwrap_or(cwd)
        }
    };
    Some(resolved_parent.join(name))
}

/// Precomputed filter for skipping `.baytmp`/`.baypart` staging artifacts and the
/// active `output_path` / `temp_path` without repeating `canonicalize()` syscalls.
pub struct OutputArtifactFilter {
    target_names: HashSet<String>,
    targets: Vec<String>,
}

impl OutputArtifactFilter {
    pub fn new(output_path: Option<&Path>, temp_path: Option<&Path>) -> Self {
        let mut target_names = HashSet::new();
        let mut targets = Vec::new();

        for t in [output_path, temp_path].into_iter().flatten() {
            if let Some(name) = t.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) {
                if !name.is_empty() {
                    target_names.insert(name);
                }
            }
            let raw = normalize_cmp_path(t);
            if !raw.is_empty() && !targets.contains(&raw) {
                targets.push(raw);
            }
            if let Some(resolved) = canonical_or_resolved(t) {
                let norm_res = normalize_cmp_path(&resolved);
                if !norm_res.is_empty() && !targets.contains(&norm_res) {
                    targets.push(norm_res);
                }
            }
        }

        Self {
            target_names,
            targets,
        }
    }

    pub fn is_excluded(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()) else {
            return false;
        };
        if name.ends_with(".baytmp") || name.ends_with(".baypart") {
            return true;
        }
        if self.targets.is_empty() || !self.target_names.contains(&name) {
            return false;
        }

        let norm_raw = normalize_cmp_path(path);
        if self.targets.iter().any(|t| t == &norm_raw) {
            return true;
        }
        if let Some(resolved) = canonical_or_resolved(path) {
            let norm_res = normalize_cmp_path(&resolved);
            if self.targets.iter().any(|t| t == &norm_res) {
                return true;
            }
        }
        false
    }
}

/// Returns `true` if `path` is a Bayzip temporary artifact (`.baytmp`, `.baypart`)
/// or matches `output_path` / `temp_path` to prevent archive self-inclusion.
pub fn is_excluded_or_temp_artifact(
    path: &Path,
    output_path: Option<&Path>,
    temp_path: Option<&Path>,
) -> bool {
    OutputArtifactFilter::new(output_path, temp_path).is_excluded(path)
}

pub fn compute_path_size_filtered(
    p: &Path,
    base_parent: &Path,
    excluded: Option<&std::collections::HashSet<String>>,
) -> (u64, bool) {
    if let Ok(meta) = std::fs::symlink_metadata(p) {
        if meta.file_type().is_symlink() {
            return (0, false);
        }
        if meta.is_file() {
            let rel = p.strip_prefix(base_parent).unwrap_or(p);
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let clean = rel_str.trim_start_matches('/');
            if is_path_excluded(clean, excluded) {
                (0, false)
            } else {
                (meta.len(), false)
            }
        } else if meta.is_dir() {
            let mut total: u64 = 0;
            fn walk_dir(
                dir: &Path,
                base_parent: &Path,
                total: &mut u64,
                depth: usize,
                excluded: Option<&std::collections::HashSet<String>>,
            ) {
                if depth > MAX_WALK_DEPTH {
                    return;
                }
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let ep = entry.path();
                        if is_excluded_or_temp_artifact(&ep, None, None) {
                            continue;
                        }
                        let rel = ep.strip_prefix(base_parent).unwrap_or(&ep);
                        let rel_str = rel.to_string_lossy().replace('\\', "/");
                        let clean = rel_str.trim_start_matches('/');
                        if is_path_excluded(clean, excluded) {
                            continue;
                        }
                        if let Ok(m) = std::fs::symlink_metadata(&ep) {
                            if m.file_type().is_symlink() {
                                continue;
                            }
                            if m.is_file() {
                                *total = total.saturating_add(m.len());
                            } else if m.is_dir() {
                                walk_dir(&ep, base_parent, total, depth + 1, excluded);
                            }
                        }
                    }
                }
            }
            if !is_excluded_or_temp_artifact(p, None, None) {
                let rel = p.strip_prefix(base_parent).unwrap_or(p);
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                let clean = rel_str.trim_start_matches('/');
                if !is_path_excluded(clean, excluded) {
                    walk_dir(p, base_parent, &mut total, 0, excluded);
                }
            }
            (total, true)
        } else {
            (0, false)
        }
    } else {
        (0, false)
    }
}

pub fn compute_path_size(p: &Path) -> (u64, bool) {
    let (base, _) = archive_base_and_rel(p);
    compute_path_size_filtered(p, base, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn test_is_path_excluded_dot_slash_prefix() {
        let mut excluded = HashSet::new();
        excluded.insert("folder/secret.txt".to_string());
        excluded.insert("sub".to_string());

        assert!(is_path_excluded("./folder/secret.txt", Some(&excluded)));
        assert!(is_path_excluded("/folder/secret.txt", Some(&excluded)));
        assert!(is_path_excluded("folder\\secret.txt", Some(&excluded)));
        assert!(is_path_excluded("./sub/nested/file.bin", Some(&excluded)));
        assert!(!is_path_excluded("./folder/public.txt", Some(&excluded)));
    }

    #[test]
    fn test_is_excluded_or_temp_artifact() {
        let out = Path::new("D:\\Archives\\bundle.bay");
        let tmp = Path::new("D:\\Archives\\bundle.bay.baytmp");

        assert!(is_excluded_or_temp_artifact(Path::new("D:\\Work\\foo.baytmp"), None, None));
        assert!(is_excluded_or_temp_artifact(Path::new("D:\\Work\\foo.BAYPART"), None, None));
        assert!(is_excluded_or_temp_artifact(Path::new("d:/archives/bundle.bay"), Some(out), Some(tmp)));
        assert!(is_excluded_or_temp_artifact(Path::new("D:\\Archives\\bundle.bay.baytmp"), Some(out), Some(tmp)));
        assert!(!is_excluded_or_temp_artifact(Path::new("D:\\Archives\\data.txt"), Some(out), Some(tmp)));
    }

    #[test]
    fn test_archive_base_and_rel_drive_root_and_normal_paths() {
        let (base_root, rel_root) = archive_base_and_rel(Path::new("D:\\"));
        assert_eq!(base_root, Path::new("D:\\"));
        assert_eq!(rel_root, "");
        assert_eq!(
            Path::new("D:\\sub\\item.txt")
                .strip_prefix(base_root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/"),
            "sub/item.txt"
        );

        let (base_file, rel_file) = archive_base_and_rel(Path::new("D:\\Work\\a.txt"));
        assert_eq!(base_file, Path::new("D:\\Work"));
        assert_eq!(rel_file, "a.txt");

        let (base_dir, rel_dir) = archive_base_and_rel(Path::new("D:\\Work\\dir"));
        assert_eq!(base_dir, Path::new("D:\\Work"));
        assert_eq!(rel_dir, "dir");

        let (base_bare, rel_bare) = archive_base_and_rel(Path::new("a.txt"));
        assert_eq!(base_bare, Path::new(""));
        assert_eq!(rel_bare, "a.txt");
    }

    #[test]
    fn test_output_artifact_filter_bare_relative_output_self_inclusion() {
        let cwd = std::env::current_dir().unwrap();
        let abs_out = cwd.join("out.bay");
        let filter = OutputArtifactFilter::new(Some(Path::new("out.bay")), None);
        assert!(filter.is_excluded(&abs_out));
        assert!(filter.is_excluded(Path::new("out.bay")));
        assert!(!filter.is_excluded(&cwd.join("other.txt")));
    }

    #[test]
    fn test_make_unique_temp_path_distinct_and_baytmp_suffix() {
        let out = Path::new("D:\\Archives\\bundle.bay");
        let t1 = make_unique_temp_path(out, "archive.bay");
        let t2 = make_unique_temp_path(out, "archive.bay");
        assert_ne!(t1, t2);
        assert!(t1.to_string_lossy().ends_with(".baytmp"));
        assert!(t2.to_string_lossy().ends_with(".baytmp"));
        assert_eq!(t1.parent(), out.parent());
    }
}
