use std::path::Path;
use crate::types::ArchiveEntryItem;
use super::{archive_base_and_rel, MAX_WALK_DEPTH};

pub const MAX_STAGED_ENTRIES: usize = 250_000;

pub fn inspect_staged_items_sync(paths: &[String]) -> Result<Vec<ArchiveEntryItem>, String> {
    let mut entries = Vec::new();
    for path_str in paths {
        if entries.len() >= MAX_STAGED_ENTRIES {
            break;
        }
        let p = Path::new(path_str);
        let Ok(meta) = std::fs::symlink_metadata(p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let (_base, clean_rel) = archive_base_and_rel(p);
        if meta.is_file() {
            let base_name = p
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "item".to_string());
            entries.push(ArchiveEntryItem {
                name: base_name,
                size: meta.len(),
                is_dir: false,
            });
        } else if meta.is_dir() {
            if !clean_rel.is_empty() {
                entries.push(ArchiveEntryItem {
                    name: format!("{}/", clean_rel),
                    size: 0,
                    is_dir: true,
                });
            }

            fn walk_staged_dir(
                dir: &Path,
                rel_prefix: &str,
                entries: &mut Vec<ArchiveEntryItem>,
                depth: usize,
            ) {
                if depth > MAX_WALK_DEPTH || entries.len() >= MAX_STAGED_ENTRIES {
                    return;
                }
                if let Ok(rd) = std::fs::read_dir(dir) {
                    for entry in rd.flatten() {
                        if entries.len() >= MAX_STAGED_ENTRIES {
                            break;
                        }
                        let path = entry.path();
                        let file_name = match path.file_name().map(|s| s.to_string_lossy().into_owned()) {
                            Some(s) if !s.is_empty() => s,
                            _ => continue,
                        };
                        let lower_name = file_name.to_ascii_lowercase();
                        if lower_name.ends_with(".baytmp") || lower_name.ends_with(".baypart") {
                            continue;
                        }
                        let rel = if rel_prefix.is_empty() {
                            file_name
                        } else {
                            format!("{}/{}", rel_prefix, file_name)
                        };
                        if let Ok(m) = std::fs::symlink_metadata(&path) {
                            if m.file_type().is_symlink() {
                                continue;
                            }
                            if m.is_dir() {
                                entries.push(ArchiveEntryItem {
                                    name: format!("{}/", rel),
                                    size: 0,
                                    is_dir: true,
                                });
                                walk_staged_dir(&path, &rel, entries, depth + 1);
                            } else if m.is_file() {
                                entries.push(ArchiveEntryItem {
                                    name: rel,
                                    size: m.len(),
                                    is_dir: false,
                                });
                            }
                        }
                    }
                }
            }
            walk_staged_dir(p, &clean_rel, &mut entries, 0);
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_inspect_staged_items_skips_temp_and_caps_cleanly() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_staged_inspect");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("sub").join("hello.txt"), b"hi").unwrap();
        std::fs::write(base.join("sub").join("ignore.baytmp"), b"tmp").unwrap();
        std::fs::write(base.join("sub").join("ignore.BAYPART"), b"part").unwrap();

        let res = inspect_staged_items_sync(&[base.to_string_lossy().into_owned()]).unwrap();
        let names: Vec<&str> = res.iter().map(|i| i.name.as_str()).collect();
        assert!(names.contains(&"test_staged_inspect/"));
        assert!(names.contains(&"test_staged_inspect/sub/"));
        assert!(names.contains(&"test_staged_inspect/sub/hello.txt"));
        assert!(!names.iter().any(|n| n.ends_with(".baytmp") || n.ends_with(".BAYPART")));

        let _ = std::fs::remove_dir_all(&base);
    }
}
