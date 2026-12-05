use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use crate::types::ArchiveEntryItem;
use super::get_system32_exe;

const MAX_LIST_STDOUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 250_000;
const MAX_STDERR_BYTES: u64 = 64 * 1024;

pub fn escape_bsdtar_glob(entry_name: &str) -> String {
    let mut out = String::with_capacity(entry_name.len());
    for ch in entry_name.chars() {
        match ch {
            '\\' | '*' | '?' | '[' | ']' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn is_posix_month(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "jan" | "feb" | "mar" | "apr" | "may" | "jun" | "jul" | "aug" | "sep" | "oct" | "nov" | "dec"
    )
}

fn is_posix_day(s: &str) -> bool {
    (1..=2).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_digit())
        && matches!(s.parse::<u8>(), Ok(1..=31))
}

fn is_posix_time_or_year(s: &str) -> bool {
    if let Some((hh, mm)) = s.split_once(':') {
        return !hh.is_empty()
            && mm.len() == 2
            && hh.bytes().all(|b| b.is_ascii_digit())
            && mm.bytes().all(|b| b.is_ascii_digit());
    }
    s.len() == 4
        && s.bytes().all(|b| b.is_ascii_digit())
        && matches!(s.parse::<u16>(), Ok(1900..=2100))
}

fn is_numeric_date(s: &str) -> bool {
    if s.len() < 8 || (!s.contains('-') && !s.contains('/') && !s.contains('.')) {
        return false;
    }
    let digit_count = s.bytes().filter(|b| b.is_ascii_digit()).count();
    digit_count >= 4
        && s.bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'/' || b == b'.')
}

fn is_numeric_time(s: &str) -> bool {
    s.contains(':') && s.bytes().all(|b| b.is_ascii_digit() || b == b':')
}

pub fn parse_bsdtar_verbose_line(line: &str) -> Option<ArchiveEntryItem> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let is_dir_perm = trimmed.starts_with('d');
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() < 6 {
        return None;
    }

    // Prefer scanning from column 4 onward (perm, links, owner, group, size, date...)
    // then fall back to column 3 if group column is omitted.
    let mut matched: Option<(u64, usize)> = None;
    for range in [4..parts.len(), 3..4.min(parts.len())] {
        for d_idx in range {
            if d_idx == 0 {
                continue;
            }
            let Ok(sz) = parts[d_idx - 1].parse::<u64>() else {
                continue;
            };
            if d_idx + 2 < parts.len()
                && is_posix_month(parts[d_idx])
                && is_posix_day(parts[d_idx + 1])
                && is_posix_time_or_year(parts[d_idx + 2])
            {
                matched = Some((sz, d_idx + 3));
                break;
            }
            if d_idx + 1 < parts.len()
                && is_numeric_date(parts[d_idx])
                && is_numeric_time(parts[d_idx + 1])
            {
                matched = Some((sz, d_idx + 2));
                break;
            }
        }
        if matched.is_some() {
            break;
        }
    }

    let (parsed_size, name_start_col) = match matched {
        Some(m) => m,
        None => {
            let mut sz = 0u64;
            let mut start = 8;
            if let Ok(s) = parts[4].parse::<u64>() {
                sz = s;
            } else if parts.len() >= 7 {
                if let Ok(s) = parts[3].parse::<u64>() {
                    sz = s;
                    start = 7;
                } else if let Ok(s) = parts[5].parse::<u64>() {
                    sz = s;
                    start = 9;
                }
            }
            (sz, start.min(parts.len()))
        }
    };

    let mut search_from = 0usize;
    for part in parts.iter().take(name_start_col) {
        if let Some(pos) = trimmed[search_from..].find(part) {
            search_from += pos + part.len();
        }
    }
    let raw_name_slice = trimmed[search_from..].trim_start();
    let raw_name = if !raw_name_slice.is_empty() {
        raw_name_slice.to_string()
    } else if parts.len() > name_start_col {
        parts[name_start_col..].join(" ")
    } else {
        parts.last().unwrap_or(&"").to_string()
    };

    let clean = raw_name.replace('\\', "/");
    let name = clean.trim_start_matches('/').to_string();
    if name.is_empty() {
        return None;
    }
    let is_dir = is_dir_perm || clean.ends_with('/');
    let size = if is_dir { 0 } else { parsed_size };
    Some(ArchiveEntryItem { name, size, is_dir })
}

fn configure_bsdtar_env_and_flags(cmd: &mut Command) {
    cmd.env("LC_ALL", "C");
    cmd.env("LANG", "C");
    cmd.stdin(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(crate::priority::get_child_process_creation_flags());
}

fn run_bsdtar_list_lines<F>(p: &Path, flag: &str, mut on_line: F) -> bool
where
    F: FnMut(&str),
{
    let mut cmd = Command::new(get_system32_exe("tar.exe"));
    cmd.args([flag, &p.to_string_lossy()]);
    configure_bsdtar_env_and_flags(&mut cmd);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::null());

    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    };

    let mut reader = BufReader::new(stdout);
    let mut line_buf = Vec::with_capacity(512);
    let mut total_bytes = 0usize;
    let mut count = 0usize;
    let mut hit_cap = false;

    loop {
        line_buf.clear();
        match reader.read_until(b'\n', &mut line_buf) {
            Ok(0) => break,
            Ok(n) => {
                total_bytes = total_bytes.saturating_add(n);
                if total_bytes > MAX_LIST_STDOUT_BYTES || count >= MAX_LIST_ENTRIES {
                    hit_cap = true;
                    break;
                }
                let line = String::from_utf8_lossy(&line_buf);
                if !line.trim().is_empty() {
                    count += 1;
                    on_line(&line);
                }
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }

    drop(reader);
    if hit_cap {
        let _ = child.kill();
        let _ = child.wait();
        return true;
    }

    child.wait().map(|s| s.success()).unwrap_or(false)
}

pub fn list_rar_entries(p: &Path) -> (Vec<ArchiveEntryItem>, usize, u64) {
    let mut items = Vec::new();
    let mut total_uncompressed = 0u64;

    let verbose_ok = run_bsdtar_list_lines(p, "-tvf", |line| {
        if let Some(entry) = parse_bsdtar_verbose_line(line) {
            total_uncompressed = total_uncompressed.saturating_add(entry.size);
            items.push(entry);
        }
    });
    if !verbose_ok {
        items.clear();
        total_uncompressed = 0;
    }

    // Fallback to standard -tf if verbose parsing failed or produced no entries
    if items.is_empty() {
        let mut fallback_items = Vec::new();
        let tf_ok = run_bsdtar_list_lines(p, "-tf", |line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return;
            }
            let clean = trimmed.replace('\\', "/");
            let name = clean.trim_start_matches('/').to_string();
            if !name.is_empty() {
                let is_dir = clean.ends_with('/');
                fallback_items.push(ArchiveEntryItem {
                    name,
                    size: 0,
                    is_dir,
                });
            }
        });
        if tf_ok {
            items = fallback_items;
        }
    }

    let count = items.len();
    (items, count, total_uncompressed)
}

pub fn preview_rar_entry_bytes(path: &Path, entry_name: &str) -> Result<(Vec<u8>, u64), String> {
    let normalized_name = entry_name.trim().replace('\\', "/");
    let clean_name = normalized_name.trim_start_matches('/');
    if clean_name.is_empty() || clean_name.starts_with('-') {
        return Err("Invalid entry name for archive preview".into());
    }
    let escaped_pattern = escape_bsdtar_glob(clean_name);

    let mut cmd = Command::new(get_system32_exe("tar.exe"));
    // Use -- delimiter before pattern and escape glob metacharacters to select exact entry only.
    cmd.args(["-xf", &path.to_string_lossy(), "-O", "-q", "--", &escaped_pattern]);
    configure_bsdtar_env_and_flags(&mut cmd);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("Failed to run tar command: {}", e))?;
    let mut stdout = child.stdout.take().ok_or_else(|| "Failed to capture stdout".to_string())?;
    let err_handle = child.stderr.take().map(|err_pipe| {
        std::thread::spawn(move || {
            let mut msg = Vec::new();
            let _ = err_pipe.take(MAX_STDERR_BYTES).read_to_end(&mut msg);
            String::from_utf8_lossy(&msg).into_owned()
        })
    });

    let max_preview = 15 * 1024 * 1024; // Strict 15 MB limit matching other preview formats
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];

    while buf.len() < max_preview {
        let to_read = (max_preview - buf.len()).min(chunk.len());
        match stdout.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) => {
                drop(stdout);
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = err_handle {
                    let _ = h.join();
                }
                return Err(format!("Failed reading archive preview stream: {}", e));
            }
        }
    }

    let hit_limit = buf.len() >= max_preview;
    drop(stdout);
    if hit_limit {
        let _ = child.kill();
    }
    let exit_status = child.wait().ok();
    let stderr_msg = err_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !hit_limit && !exit_status.map(|s| s.success()).unwrap_or(false) {
        let detail = stderr_msg.trim();
        return Err(if !detail.is_empty() {
            format!("Failed to preview entry: {}", detail)
        } else {
            format!("Entry '{}' could not be extracted cleanly", entry_name)
        });
    }

    if buf.is_empty() {
        let succeeded = exit_status.map(|s| s.success()).unwrap_or(false);
        if succeeded && stderr_msg.trim().is_empty() {
            return Ok((buf, 0));
        }
        let err = if !stderr_msg.trim().is_empty() {
            format!("Failed to preview entry: {}", stderr_msg.trim())
        } else {
            format!("Entry '{}' not found or unreadable in archive", entry_name)
        };
        return Err(err);
    }

    let size = buf.len() as u64;
    Ok((buf, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_bsdtar_glob() {
        assert_eq!(escape_bsdtar_glob("[2026] report?.txt"), "\\[2026\\] report\\?.txt");
        assert_eq!(escape_bsdtar_glob("docs/*.txt"), "docs/\\*.txt");
        assert_eq!(escape_bsdtar_glob("plain/file name.txt"), "plain/file name.txt");
    }

    #[test]
    fn test_parse_bsdtar_verbose_line_locale_and_hostname_safe() {
        let line1 = "-rw-r--r--  0 DESKTOP-1A2B none     4096 2026-10-18 04:11 Oct 18  notes.txt";
        let e1 = parse_bsdtar_verbose_line(line1).unwrap();
        assert_eq!(e1.name, "Oct 18  notes.txt");
        assert_eq!(e1.size, 4096);
        assert!(!e1.is_dir);

        let line2 = "drwxrwxrwx  0 mar    staff       0 Oct 18  2026 folder with   spaces/";
        let e2 = parse_bsdtar_verbose_line(line2).unwrap();
        assert_eq!(e2.name, "folder with   spaces/");
        assert_eq!(e2.size, 0);
        assert!(e2.is_dir);

        let line3 = "-rw-rw-rw-  0 user   group   12345 Jan  5 09:30 data.bin";
        let e3 = parse_bsdtar_verbose_line(line3).unwrap();
        assert_eq!(e3.name, "data.bin");
        assert_eq!(e3.size, 12345);
        assert!(!e3.is_dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_preview_rar_entry_bytes_glob_chars_on_tar() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_rar_preview");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let tar_path = base.join("glob_test.tar");
        {
            let file = std::fs::File::create(&tar_path).unwrap();
            let mut builder = ::tar::Builder::new(file);

            let add_entry = |builder: &mut ::tar::Builder<std::fs::File>, name: &str, body: &[u8]| {
                let mut hdr = ::tar::Header::new_gnu();
                hdr.set_size(body.len() as u64);
                hdr.set_mode(0o644);
                hdr.set_cksum();
                builder.append_data(&mut hdr, name, body).unwrap();
            };

            add_entry(&mut builder, "[2026] report.txt", b"exact report bytes");
            add_entry(&mut builder, "a.txt", b"aaa");
            add_entry(&mut builder, "b.txt", b"bbb");
            builder.finish().unwrap();
        }

        let (bytes, sz) = preview_rar_entry_bytes(&tar_path, "[2026] report.txt").unwrap();
        assert_eq!(bytes, b"exact report bytes");
        assert_eq!(sz, b"exact report bytes".len() as u64);

        // Escaped *.txt must NOT match a.txt + b.txt
        let wildcard_res = preview_rar_entry_bytes(&tar_path, "*.txt");
        assert!(wildcard_res.is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
