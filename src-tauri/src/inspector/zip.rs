use std::fs::File;
use std::io::Read;
use std::path::Path;
use zeroize::Zeroize;
use crate::types::ArchiveEntryItem;

pub const MAX_PREVIEW_BYTES: usize = 15 * 1024 * 1024;
pub const MAX_AUTH_DRAIN_BYTES: u64 = 512 * 1024 * 1024;

pub fn list_zip_entries(p: &Path, _password: Option<&str>) -> (Vec<ArchiveEntryItem>, usize, u64) {
    let mut items = Vec::new();
    let mut total_uncompressed: u64 = 0;
    if let Ok(file) = File::open(p) {
        if let Ok(mut zip) = zip::ZipArchive::new(file) {
            for i in 0..zip.len() {
                if let Ok(entry) = zip.by_index_raw(i) {
                    if let Ok(raw_name) = entry.name() {
                        let clean = raw_name.replace('\\', "/");
                        let name = clean.trim_start_matches('/').to_string();
                        if !name.is_empty() {
                            let size = entry.size();
                            let is_dir = entry.is_dir() || clean.ends_with('/');
                            total_uncompressed = total_uncompressed.saturating_add(size);
                            items.push(ArchiveEntryItem { name, size, is_dir });
                        }
                    }
                }
            }
        }
    }
    let count = items.len();
    (items, count, total_uncompressed)
}

pub fn preview_zip_entry_bytes(path: &Path, entry_name: &str, password: Option<&str>) -> Result<(Vec<u8>, u64), String> {
    let file = File::open(path).map_err(|e| format!("Failed to open file: {}", e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Invalid zip archive: {}", e))?;
    let target = entry_name.replace('\\', "/").trim_start_matches('/').to_string();

    for i in 0..zip.len() {
        let name_match = {
            if let Ok(entry) = zip.by_index_raw(i) {
                if let Ok(raw_name) = entry.name() {
                    let clean = raw_name.replace('\\', "/").trim_start_matches('/').to_string();
                    clean == target
                } else {
                    false
                }
            } else {
                false
            }
        };

        if name_match {
            let mut entry = match password {
                Some(pwd) if !pwd.trim().is_empty() => {
                    zip.by_index_decrypt(i, pwd.trim().as_bytes())
                        .map_err(|e| format!("Password decryption failed: {}", e))?
                }
                _ => {
                    zip.by_index(i).map_err(|e| {
                        if e.to_string().contains("password") || e.to_string().contains("Password") {
                            "Password required for encrypted ZIP archive".to_string()
                        } else {
                            format!("Failed to open zip entry: {}", e)
                        }
                    })?
                }
            };

            if entry.is_dir() {
                return Err("Cannot preview a folder".into());
            }

            let file_size = entry.size();
            let to_read = usize::try_from(file_size.min(MAX_PREVIEW_BYTES as u64)).unwrap_or(MAX_PREVIEW_BYTES);
            if file_size.saturating_sub(to_read as u64) > MAX_AUTH_DRAIN_BYTES {
                return Err(format!(
                    "Zip entry '{}' exceeds maximum authenticated preview drain limit ({} bytes)",
                    entry_name, MAX_AUTH_DRAIN_BYTES
                ));
            }

            let mut buf = vec![0u8; to_read];
            if let Err(e) = entry.read_exact(&mut buf) {
                buf.zeroize();
                return Err(format!("Failed to read zip entry data: {}", e));
            }

            let mut drain_buf = [0u8; 64 * 1024];
            let mut drained: u64 = 0;
            loop {
                match entry.read(&mut drain_buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        drained = drained.saturating_add(n as u64);
                        if drained > MAX_AUTH_DRAIN_BYTES {
                            drain_buf.zeroize();
                            buf.zeroize();
                            return Err(format!(
                                "Zip entry '{}' exceeds maximum authenticated preview drain limit ({} bytes)",
                                entry_name, MAX_AUTH_DRAIN_BYTES
                            ));
                        }
                    }
                    Err(e) => {
                        drain_buf.zeroize();
                        buf.zeroize();
                        return Err(format!(
                            "Failed to authenticate zip entry data: {}",
                            e
                        ));
                    }
                }
            }
            drain_buf.zeroize();

            return Ok((buf, file_size));
        }
    }

    Err(format!("Entry '{}' not found in zip archive", entry_name))
}

pub fn verify_zip_password(path: &Path, password: &str) -> Result<(), String> {
    let file = File::open(path).map_err(|e| format!("Failed to open zip archive: {}", e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Invalid zip archive: {}", e))?;

    for i in 0..zip.len() {
        let should_test = {
            if let Ok(entry) = zip.by_index_raw(i) {
                !entry.is_dir()
                    && !entry.name().map(|n| n.ends_with('/')).unwrap_or(false)
                    && entry.encrypted()
            } else {
                false
            }
        };

        if should_test {
            let mut dec_file = zip
                .by_index_decrypt(i, password.as_bytes())
                .map_err(|_| "Incorrect password: Could not decrypt ZIP archive.".to_string())?;
            let mut buf = [0u8; 64];
            dec_file
                .read(&mut buf)
                .map_err(|_| "Incorrect password: Could not decrypt ZIP archive.".to_string())?;
            return Ok(());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{AesMode, CompressionMethod, ZipWriter};

    fn test_temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("test_inspector_zip_{}", name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn build_aes256_zip(
        path: &Path,
        entry_name: &str,
        payload: &[u8],
        method: CompressionMethod,
        password: &str,
    ) {
        let file = File::create(path).unwrap();
        let mut zw = ZipWriter::new(file);
        let opts = SimpleFileOptions::default()
            .compression_method(method)
            .with_aes_encryption(AesMode::Aes256, password);
        zw.start_file(entry_name, opts).unwrap();
        zw.write_all(payload).unwrap();
        zw.finish().unwrap();
    }

    fn entry_data_range(path: &Path) -> (u64, u64) {
        let file = File::open(path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let entry = archive.by_index_raw(0).unwrap();
        (entry.data_start().unwrap(), entry.compressed_size())
    }

    #[test]
    fn test_preview_aes256_entries_within_and_above_15mib_succeed() {
        let dir = test_temp_dir("valid_aes256");
        let pwd = "PreviewStrongPassword!123";

        // 1. <= 15 MiB (Deflated & Stored & 0-byte)
        let small_payload: Vec<u8> = (0..(128 * 1024)).map(|i| ((i * 31) % 251) as u8).collect();
        let small_zip = dir.join("small_deflate.zip");
        build_aes256_zip(&small_zip, "secret.bin", &small_payload, CompressionMethod::Deflated, pwd);
        let (buf, total) = preview_zip_entry_bytes(&small_zip, "secret.bin", Some(pwd)).unwrap();
        assert_eq!(total, small_payload.len() as u64);
        assert_eq!(buf, small_payload);

        let empty_zip = dir.join("empty_stored.zip");
        build_aes256_zip(&empty_zip, "empty.txt", b"", CompressionMethod::Stored, pwd);
        let (buf_empty, total_empty) = preview_zip_entry_bytes(&empty_zip, "empty.txt", Some(pwd)).unwrap();
        assert_eq!(total_empty, 0);
        assert!(buf_empty.is_empty());

        // 2. > 15 MiB (Stored, 15 MiB + 256 KiB)
        let large_len = MAX_PREVIEW_BYTES + 256 * 1024;
        let large_payload: Vec<u8> = (0..large_len).map(|i| ((i * 17 + 3) % 251) as u8).collect();
        let large_zip = dir.join("large_stored.zip");
        build_aes256_zip(&large_zip, "big.bin", &large_payload, CompressionMethod::Stored, pwd);
        let (buf_large, total_large) = preview_zip_entry_bytes(&large_zip, "big.bin", Some(pwd)).unwrap();
        assert_eq!(total_large, large_len as u64);
        assert_eq!(buf_large.len(), MAX_PREVIEW_BYTES);
        assert_eq!(buf_large.as_slice(), &large_payload[..MAX_PREVIEW_BYTES]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_preview_aes256_rejects_tampered_hmac_and_tampered_ciphertext_past_15mib() {
        let dir = test_temp_dir("tampered_aes256");
        let pwd = "TamperTestPassword!456";

        // 1. Small entry (<= 15 MiB) with tampered 10-byte HMAC trailer
        let small_payload = vec![0xA5u8; 64 * 1024];
        let small_zip = dir.join("small.zip");
        build_aes256_zip(&small_zip, "doc.txt", &small_payload, CompressionMethod::Deflated, pwd);
        let (small_start, small_comp) = entry_data_range(&small_zip);

        let mut small_tampered_hmac = std::fs::read(&small_zip).unwrap();
        let hmac_byte_idx = (small_start + small_comp - 1) as usize;
        small_tampered_hmac[hmac_byte_idx] ^= 0xFF;
        let small_hmac_path = dir.join("small_tampered_hmac.zip");
        std::fs::write(&small_hmac_path, &small_tampered_hmac).unwrap();
        assert!(preview_zip_entry_bytes(&small_hmac_path, "doc.txt", Some(pwd)).is_err());

        // 2. Large entry (> 15 MiB) with tampered ciphertext past 15 MiB AND tampered HMAC trailer
        let large_len = MAX_PREVIEW_BYTES + 256 * 1024;
        let large_payload: Vec<u8> = (0..large_len).map(|i| ((i * 29 + 7) % 253) as u8).collect();
        let large_zip = dir.join("large.zip");
        build_aes256_zip(&large_zip, "large.bin", &large_payload, CompressionMethod::Stored, pwd);
        let (large_start, large_comp) = entry_data_range(&large_zip);
        let original_bytes = std::fs::read(&large_zip).unwrap();

        // Tamper ciphertext past 15 MiB (16B salt + 2B pw_verify + 15 MiB + 4096B)
        let mut tampered_cipher = original_bytes.clone();
        let cipher_past_15m_idx = (large_start + 18 + MAX_PREVIEW_BYTES as u64 + 4096) as usize;
        assert!(cipher_past_15m_idx < (large_start + large_comp - 10) as usize);
        tampered_cipher[cipher_past_15m_idx] ^= 0x55;
        let tampered_cipher_path = dir.join("large_tampered_cipher.zip");
        std::fs::write(&tampered_cipher_path, &tampered_cipher).unwrap();
        assert!(preview_zip_entry_bytes(&tampered_cipher_path, "large.bin", Some(pwd)).is_err());

        // Tamper 10-byte HMAC trailer on > 15 MiB entry
        let mut tampered_large_hmac = original_bytes;
        let large_hmac_idx = (large_start + large_comp - 3) as usize;
        tampered_large_hmac[large_hmac_idx] ^= 0xFF;
        let tampered_large_hmac_path = dir.join("large_tampered_hmac.zip");
        std::fs::write(&tampered_large_hmac_path, &tampered_large_hmac).unwrap();
        assert!(preview_zip_entry_bytes(&tampered_large_hmac_path, "large.bin", Some(pwd)).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_preview_aes256_rejects_truncated_and_premature_eof_payload() {
        let dir = test_temp_dir("truncated_aes256");
        let pwd = "TruncatedTestPassword!789";

        let large_len = MAX_PREVIEW_BYTES + 256 * 1024;
        let large_payload: Vec<u8> = (0..large_len).map(|i| ((i * 13 + 1) % 251) as u8).collect();
        let large_zip = dir.join("large.zip");
        build_aes256_zip(&large_zip, "large.bin", &large_payload, CompressionMethod::Stored, pwd);
        let (data_start, compressed_size) = entry_data_range(&large_zip);
        let raw = std::fs::read(&large_zip).unwrap();

        // 1. Direct file truncation
        let trunc_path = dir.join("truncated_raw.zip");
        std::fs::write(&trunc_path, &raw[..(data_start as usize + 1024)]).unwrap();
        assert!(preview_zip_entry_bytes(&trunc_path, "large.bin", Some(pwd)).is_err());

        // 2. Relocate CD + EOCD earlier so ZipArchive opens & read_exact succeeds,
        //    but draining hits premature EOF before compressed_size completes.
        let eocd_sig = [0x50u8, 0x4B, 0x05, 0x06];
        let eocd_pos = raw
            .windows(4)
            .rposition(|w| w == eocd_sig)
            .expect("EOCD present");
        let cd_offset = u32::from_le_bytes(raw[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;
        let cd_and_eocd = raw[cd_offset..].to_vec();

        let cut_offset = (data_start as usize) + 18 + MAX_PREVIEW_BYTES + 4096;
        assert!(cut_offset + cd_and_eocd.len() < (data_start + compressed_size) as usize);

        let mut premature_eof_bytes = raw[..cut_offset].to_vec();
        let new_eocd_rel = cd_and_eocd.len() - (raw.len() - eocd_pos);
        premature_eof_bytes.extend_from_slice(&cd_and_eocd);
        let new_eocd_pos = cut_offset + new_eocd_rel;
        premature_eof_bytes[new_eocd_pos + 16..new_eocd_pos + 20]
            .copy_from_slice(&(cut_offset as u32).to_le_bytes());

        let premature_path = dir.join("premature_eof.zip");
        std::fs::write(&premature_path, &premature_eof_bytes).unwrap();
        assert!(preview_zip_entry_bytes(&premature_path, "large.bin", Some(pwd)).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_preview_plaintext_zip_rejects_tampered_crc32() {
        let dir = test_temp_dir("crc32_plaintext");
        let zip_path = dir.join("plain.zip");
        let payload = b"hello world plaintext crc32 integrity test";
        {
            let file = File::create(&zip_path).unwrap();
            let mut zw = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zw.start_file("hello.txt", opts).unwrap();
            zw.write_all(payload).unwrap();
            zw.finish().unwrap();
        }
        let (data_start, compressed_size) = entry_data_range(&zip_path);
        let mut raw = std::fs::read(&zip_path).unwrap();
        assert_eq!(compressed_size as usize, payload.len());
        raw[data_start as usize] ^= 0xFF;
        let bad_crc_path = dir.join("bad_crc.zip");
        std::fs::write(&bad_crc_path, &raw).unwrap();
        assert!(preview_zip_entry_bytes(&bad_crc_path, "hello.txt", None).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

