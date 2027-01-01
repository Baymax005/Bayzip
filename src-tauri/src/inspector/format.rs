use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;
use sevenz_rust2::Password;
use crate::types::ArchiveFormat;

pub const UNSUPPORTED_ENCRYPTED_RAR_MSG: &str =
    "Unsupported archive feature: Encrypted RAR (.rar) archives cannot be decrypted or opened by Bayzip.";

pub fn is_rar_archive(path: &Path) -> bool {
    detect_archive_type(path) == ArchiveFormat::Rar
}

pub fn detect_archive_type(path: &Path) -> ArchiveFormat {
    if path.is_dir() {
        return ArchiveFormat::Unknown;
    }

    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    // Exclude common non-archive document & media formats that might contain ZIP containers
    if matches!(
        ext.as_str(),
        "docx" | "docm" | "dotx" | "dotm" | "xlsx" | "xlsm" | "xlsb" | "xltx" | "xltm"
            | "pptx" | "pptm" | "ppsx" | "potx" | "odt" | "ods" | "odp" | "epub"
            | "pages" | "numbers" | "key" | "pdf" | "doc" | "xls" | "ppt" | "pkt"
            | "txt" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "mp4" | "mkv"
            | "mp3" | "wav" | "flac" | "exe" | "dll"
    ) {
        return ArchiveFormat::Unknown;
    }

    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return ArchiveFormat::Unknown,
    };

    let mut magic = [0u8; 8];
    let bytes_read = file.read(&mut magic).unwrap_or(0);
    if bytes_read == 8
        && (&magic == crate::inspector::bay::BAY_ZSTD_MAGIC
            || &magic == crate::inspector::bay::BAY_BROTLI_MAGIC
            || &magic == crate::inspector::bay::BAY_LZ4_MAGIC
            || &magic == crate::crypto::BAY_ENC_V4_MAGIC)
    {
        return ArchiveFormat::Bay;
    }
    if bytes_read >= 4 && magic[0] == 0x50 && magic[1] == 0x4B && (magic[2] == 0x03 || magic[2] == 0x05 || magic[2] == 0x07) {
        return ArchiveFormat::Zip;
    }
    if bytes_read >= 6 && magic[0..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
        return ArchiveFormat::SevenZip;
    }
    if bytes_read >= 4 && magic[0..4] == [0x52, 0x61, 0x72, 0x21] {
        return ArchiveFormat::Rar;
    }
    if bytes_read >= 2 && magic[0] == 0x1F && magic[1] == 0x8B {
        return ArchiveFormat::TarGz;
    }
    // BZip2: 0x42 0x5A 0x68 ("BZh")
    if bytes_read >= 3 && &magic[0..3] == b"BZh" {
        return ArchiveFormat::Bzip2;
    }
    // XZ: 0xFD 0x37 0x7A 0x58 0x5A 0x00 ("\xFD7zXZ\x00")
    if bytes_read >= 6 && magic[0..6] == [0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00] {
        return ArchiveFormat::Xz;
    }
    // Zstandard: 0x28 0xB5 0x2F 0xFD (0xFD2FB528 Little Endian)
    if bytes_read >= 4 && magic[0..4] == [0x28, 0xB5, 0x2F, 0xFD] {
        return ArchiveFormat::Zstd;
    }
    // Microsoft Cabinet: 0x4D 0x53 0x43 0x46 ("MSCF")
    if bytes_read >= 4 && &magic[0..4] == b"MSCF" {
        return ArchiveFormat::Cab;
    }

    // POSIX TAR (ustar at offset 257)
    if file.seek(std::io::SeekFrom::Start(257)).is_ok() {
        let mut ustar = [0u8; 5];
        if file.read_exact(&mut ustar).is_ok() && &ustar == b"ustar" {
            return ArchiveFormat::Tar;
        }
    }

    // ISO 9660 Disc Image: Sector 16 starts at 32768 (0x8000). Byte 0 is descriptor type, bytes 1..6 are "CD001"
    if file.seek(std::io::SeekFrom::Start(0x8000 + 1)).is_ok() {
        let mut cd001 = [0u8; 5];
        if file.read_exact(&mut cd001).is_ok() && &cd001 == b"CD001" {
            return ArchiveFormat::Iso;
        }
    }

    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    match ext.as_str() {
        "bay" | "bayg" => ArchiveFormat::Bay,
        "zip" => ArchiveFormat::Zip,
        "7z" => ArchiveFormat::SevenZip,
        "rar" => ArchiveFormat::Rar,
        "tar" => ArchiveFormat::Tar,
        "gz" | "tgz" => ArchiveFormat::TarGz,
        "bz2" => ArchiveFormat::Bzip2,
        "xz" => ArchiveFormat::Xz,
        "zst" => ArchiveFormat::Zstd,
        "iso" => ArchiveFormat::Iso,
        "cab" => ArchiveFormat::Cab,
        _ => ArchiveFormat::Unknown,
    }
}

pub fn has_instant_bay_toc(p: &Path) -> bool {
    let Ok(mut file) = File::open(p) else { return false; };
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len < 24 {
        return false;
    }
    if file.seek(std::io::SeekFrom::End(-8)).is_ok() {
        let mut magic = [0u8; 8];
        if file.read_exact(&mut magic).is_ok() {
            return &magic == crate::inspector::bay::BAY_TOC_MAGIC
                || &magic == crate::crypto::BAY_ETOC_V4_MAGIC;
        }
    }
    false
}

fn check_rar4_encrypted(file: &mut File) -> bool {
    let file_len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => return false,
    };
    let mut pos: u64 = 7; // After RAR4 7-byte signature ("Rar!\x1a\x07\x00")
    for _ in 0..250_000 {
        let Some(hdr_end) = pos.checked_add(7) else {
            break;
        };
        if hdr_end > file_len {
            break;
        }
        if file.seek(std::io::SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut hdr = [0u8; 7];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let head_type = hdr[2];
        let head_flags = u16::from_le_bytes([hdr[3], hdr[4]]);
        let head_size = u16::from_le_bytes([hdr[5], hdr[6]]) as u64;
        if head_size < 7 {
            break;
        }
        // 0x73 is MAIN_HEAD (MHD_PASSWORD = 0x0080)
        if head_type == 0x73 && (head_flags & 0x0080) != 0 {
            return true;
        }
        // 0x74 is FILE_HEAD (LHD_PASSWORD = 0x0004)
        if head_type == 0x74 && (head_flags & 0x0004) != 0 {
            return true;
        }
        // 0x7b is ENDARC_HEAD
        if head_type == 0x7b {
            break;
        }

        let Some(block_hdr_end) = pos.checked_add(head_size) else {
            break;
        };
        if block_hdr_end > file_len {
            break;
        }

        let add_size: u64 = if ((head_flags & 0x8000) != 0 || head_type == 0x74) && head_size >= 11
        {
            let mut low_buf = [0u8; 4];
            if file.read_exact(&mut low_buf).is_err() {
                break;
            }
            let low = u32::from_le_bytes(low_buf) as u64;
            if head_type == 0x74 && (head_flags & 0x0100) != 0 && head_size >= 36 {
                let Some(high_pos) = pos.checked_add(32) else {
                    break;
                };
                if file.seek(std::io::SeekFrom::Start(high_pos)).is_err() {
                    break;
                }
                let mut high_buf = [0u8; 4];
                if file.read_exact(&mut high_buf).is_err() {
                    break;
                }
                let high = u32::from_le_bytes(high_buf) as u64;
                (high << 32) | low
            } else {
                low
            }
        } else {
            0
        };

        pos = match block_hdr_end.checked_add(add_size) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }
    false
}

fn read_rar5_vint(buf: &[u8], offset: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0;
    while *offset < buf.len() {
        let b = buf[*offset];
        *offset += 1;
        val |= ((b & 0x7F) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
        if shift > 56 {
            return None;
        }
    }
    None
}

fn check_rar5_encrypted(file: &mut File) -> bool {
    let file_len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => return false,
    };
    let mut pos: u64 = 8; // After RAR5 8-byte signature ("Rar!\x1a\x07\x01\x00")
    for _ in 0..512 {
        if pos.saturating_add(6) > file_len {
            break;
        }
        if file.seek(std::io::SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut prefix = [0u8; 14];
        let read_n = match file.read(&mut prefix) {
            Ok(n) if n >= 6 => n,
            _ => break,
        };
        let mut off = 4usize; // Skip 4-byte CRC32
        let header_size = match read_rar5_vint(&prefix[..read_n], &mut off) {
            Some(sz) if sz > 0 && sz <= 2 * 1024 * 1024 => sz,
            _ => break,
        };
        let header_start = pos + off as u64;
        let header_end = match header_start.checked_add(header_size) {
            Some(end) if end <= file_len => end,
            _ => break,
        };
        if file.seek(std::io::SeekFrom::Start(header_start)).is_err() {
            break;
        }
        let mut header_buf = vec![0u8; header_size as usize];
        if file.read_exact(&mut header_buf).is_err() {
            break;
        }

        let mut h_off = 0usize;
        let header_type = match read_rar5_vint(&header_buf, &mut h_off) {
            Some(t) => t,
            None => break,
        };
        // Header type 4 is H_CRYPT (entire archive header is encrypted)
        if header_type == 4 {
            return true;
        }
        // Header type 5 is End of archive
        if header_type == 5 {
            break;
        }
        let header_flags = match read_rar5_vint(&header_buf, &mut h_off) {
            Some(f) => f,
            None => break,
        };
        let extra_size = if (header_flags & 0x0001) != 0 {
            match read_rar5_vint(&header_buf, &mut h_off) {
                Some(sz) => sz,
                None => break,
            }
        } else {
            0
        };
        let data_size = if (header_flags & 0x0002) != 0 {
            match read_rar5_vint(&header_buf, &mut h_off) {
                Some(sz) => sz,
                None => break,
            }
        } else {
            0
        };

        // Header type 2 is File header: per-file encryption uses Extra Area record FHEXTRA_CRYPT (0x01)
        if header_type == 2 && (header_flags & 0x0001) != 0 && extra_size > 0 {
            if let Ok(extra_sz_usize) = usize::try_from(extra_size) {
                if extra_sz_usize <= header_buf.len()
                    && h_off <= header_buf.len() - extra_sz_usize
                {
                    let mut e_off = header_buf.len() - extra_sz_usize;
                    while e_off < header_buf.len() {
                        let rec_size = match read_rar5_vint(&header_buf, &mut e_off) {
                            Some(sz) if sz > 0 => sz,
                            _ => break,
                        };
                        let rec_start = e_off;
                        let rec_end = match usize::try_from(rec_size)
                            .ok()
                            .and_then(|s| rec_start.checked_add(s))
                        {
                            Some(end) if end <= header_buf.len() => end,
                            _ => break,
                        };
                        if let Some(rec_type) = read_rar5_vint(&header_buf[..rec_end], &mut e_off) {
                            if rec_type == 0x01 {
                                return true; // FHEXTRA_CRYPT
                            }
                        }
                        e_off = rec_end;
                    }
                }
            }
        }

        pos = match header_end.checked_add(data_size) {
            Some(next) if next > pos => next,
            _ => break,
        };
    }
    false
}

pub fn is_archive_encrypted(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else { return false; };
    let mut header = [0u8; 16];
    let n = file.read(&mut header).unwrap_or(0);
    if n >= 8 && &header[0..8] == crate::crypto::BAY_ENC_V4_MAGIC {
        return true;
    }
    if file.seek(std::io::SeekFrom::End(-8)).is_ok() {
        let mut trailer = [0u8; 8];
        if file.read_exact(&mut trailer).is_ok() && &trailer == crate::crypto::BAY_ETOC_V4_MAGIC {
            return true;
        }
    }
    // Check ZIP encryption
    if n >= 4 && header[0] == 0x50 && header[1] == 0x4B {
        if let Ok(file_for_zip) = File::open(path) {
            if let Ok(mut zip) = zip::ZipArchive::new(file_for_zip) {
                for i in 0..zip.len() {
                    match zip.by_index(i) {
                        Ok(entry) => {
                            if entry.encrypted() {
                                return true;
                            }
                        },
                        Err(zip::result::ZipError::UnsupportedArchive(zip::result::ZipError::PASSWORD_REQUIRED)) => {
                            return true;
                        },
                        Err(zip::result::ZipError::InvalidPassword) => {
                            return true;
                        },
                        _ => {}
                    }
                }
            }
        }
    }
    // Check 7z encryption
    if n >= 6 && header[0..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C] {
        if let Ok(file) = File::open(path) {
            match sevenz_rust2::ArchiveReader::new(file, Password::empty()) {
                Ok(mut reader) => {
                    let res = reader.for_each_entries(|entry, r| {
                        if entry.is_directory() || entry.size() == 0 {
                            return Ok(true);
                        }
                        let mut b = [0u8; 1];
                        let _ = r.read(&mut b).map_err(sevenz_rust2::Error::from)?;
                        Ok(false)
                    });
                    if matches!(
                        res,
                        Err(sevenz_rust2::Error::PasswordRequired)
                            | Err(sevenz_rust2::Error::MaybeBadPassword(_))
                    ) {
                        return true;
                    }
                }
                Err(sevenz_rust2::Error::PasswordRequired)
                | Err(sevenz_rust2::Error::MaybeBadPassword(_)) => {
                    return true;
                }
                _ => {}
            }
        }
    }
    // Check RAR encryption (RAR4 and RAR5)
    if n >= 7 && &header[0..7] == b"Rar!\x1a\x07\x00" {
        if check_rar4_encrypted(&mut file) {
            return true;
        }
    } else if n >= 8 && &header[0..8] == b"Rar!\x1a\x07\x01\x00" && check_rar5_encrypted(&mut file) {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_archive_type_exact_bay_headers_no_lz4_zst_collision() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_format_detect");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let write_bytes = |name: &str, bytes: &[u8]| {
            let p = base.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };

        // Raw LZ4 frame must not masquerade as ArchiveFormat::Bay
        let raw_lz4 = write_bytes("raw_frame.lz4", &[0x04, 0x22, 0x4D, 0x18, 0x60, 0x40, 0x82, 0x00]);
        assert_ne!(detect_archive_type(&raw_lz4), ArchiveFormat::Bay);

        // Raw Zstd frame must be Zstd, not Bay
        let raw_zst = write_bytes("raw_frame.zst", &[0x28, 0xB5, 0x2F, 0xFD, 0x00, 0x58, 0x00, 0x00]);
        assert_eq!(detect_archive_type(&raw_zst), ArchiveFormat::Zstd);

        // Legacy BAYENC\x03\x00 and 7-byte headers must not match Bay
        let legacy_enc = write_bytes("legacy.dat", b"BAYENC\x03\x00");
        assert_eq!(detect_archive_type(&legacy_enc), ArchiveFormat::Unknown);
        let short_hdr = write_bytes("short.dat", b"BAYZIP\x02");
        assert_eq!(detect_archive_type(&short_hdr), ArchiveFormat::Unknown);

        // Exact 8-byte modern Bay headers must all resolve to ArchiveFormat::Bay
        for (idx, magic) in [
            crate::inspector::bay::BAY_ZSTD_MAGIC,
            crate::inspector::bay::BAY_BROTLI_MAGIC,
            crate::inspector::bay::BAY_LZ4_MAGIC,
            crate::crypto::BAY_ENC_V4_MAGIC,
        ]
        .iter()
        .enumerate()
        {
            let p = write_bytes(&format!("valid_{}.dat", idx), *magic);
            assert_eq!(detect_archive_type(&p), ArchiveFormat::Bay);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    fn encode_rar5_vint(mut val: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let mut byte = (val & 0x7F) as u8;
            val >>= 7;
            if val != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if val == 0 {
                break;
            }
        }
        out
    }

    fn build_rar5_block(header_type: u64, flags: u64, extra: Option<&[u8]>, data: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&encode_rar5_vint(header_type));
        body.extend_from_slice(&encode_rar5_vint(flags));
        if (flags & 0x0001) != 0 {
            let ex_len = extra.map(|e| e.len()).unwrap_or(0) as u64;
            body.extend_from_slice(&encode_rar5_vint(ex_len));
        }
        if (flags & 0x0002) != 0 {
            body.extend_from_slice(&encode_rar5_vint(data.len() as u64));
        }
        if let Some(ex) = extra {
            body.extend_from_slice(ex);
        }

        let mut block = Vec::new();
        block.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]); // Dummy CRC32
        block.extend_from_slice(&encode_rar5_vint(body.len() as u64));
        block.extend_from_slice(&body);
        block.extend_from_slice(data);
        block
    }

    #[test]
    fn test_check_rar5_encrypted_extra_crypt_and_data_skip() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_rar5_encrypt_detect");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let rar5_sig = b"Rar!\x1a\x07\x01\x00";

        // 1. Unencrypted file whose data payload contains spoofed H_CRYPT (type 4) bytes,
        // plus HFL_SKIPIFUNKNOWN (0x0004) in header_flags — must return false.
        let mut unenc = rar5_sig.to_vec();
        let spoof_payload = build_rar5_block(4, 0, None, &[]);
        unenc.extend_from_slice(&build_rar5_block(2, 0x0002 | 0x0004, None, &spoof_payload));
        unenc.extend_from_slice(&build_rar5_block(5, 0, None, &[]));
        let unenc_path = base.join("unenc.rar");
        std::fs::write(&unenc_path, &unenc).unwrap();
        assert!(!is_archive_encrypted(&unenc_path));

        // 2. Non-header-encrypted RAR5 file with FHEXTRA_CRYPT (0x01) in extra area — must return true.
        let mut extra_rec = Vec::new();
        let rec_body = [0x01u8, 0x00u8, 0x00u8]; // rec_type = 0x01 (FHEXTRA_CRYPT) + payload
        extra_rec.extend_from_slice(&encode_rar5_vint(rec_body.len() as u64));
        extra_rec.extend_from_slice(&rec_body);

        let mut file_enc = rar5_sig.to_vec();
        file_enc.extend_from_slice(&build_rar5_block(1, 0, None, &[])); // MAIN_HEAD
        file_enc.extend_from_slice(&build_rar5_block(2, 0x0001 | 0x0002, Some(&extra_rec), b"cipher"));
        file_enc.extend_from_slice(&build_rar5_block(5, 0, None, &[]));
        let file_enc_path = base.join("file_enc.rar");
        std::fs::write(&file_enc_path, &file_enc).unwrap();
        assert!(is_archive_encrypted(&file_enc_path));

        // 3. Header-encrypted RAR5 (H_CRYPT type 4) — must return true.
        let mut hdr_enc = rar5_sig.to_vec();
        hdr_enc.extend_from_slice(&build_rar5_block(4, 0, None, &[]));
        let hdr_enc_path = base.join("hdr_enc.rar");
        std::fs::write(&hdr_enc_path, &hdr_enc).unwrap();
        assert!(is_archive_encrypted(&hdr_enc_path));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_is_archive_encrypted_7z_with_leading_dir_and_empty_file() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_7z_encrypt_detect");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let write_7z = |name: &str, pwd: Option<&str>| -> std::path::PathBuf {
            let p = base.join(name);
            let f = File::create(&p).unwrap();
            let mut sz = sevenz_rust2::ArchiveWriter::new(f).unwrap();
            let mut methods: Vec<sevenz_rust2::EncoderConfiguration> = Vec::new();
            if let Some(pw) = pwd {
                methods.push(sevenz_rust2::encoder_options::AesEncoderOptions::new(pw.into()).into());
            }
            methods.push(sevenz_rust2::encoder_options::Lzma2Options::from_level(1).into());
            sz.set_content_methods(methods);
            sz.set_encrypt_header(false);

            let mut dir_entry = sevenz_rust2::ArchiveEntry::new_directory("empty_dir/");
            dir_entry.has_stream = false;
            sz.push_archive_entry::<&[u8]>(dir_entry, None).unwrap();

            let empty_file = sevenz_rust2::ArchiveEntry::new_file("zero.txt");
            sz.push_archive_entry(empty_file, Some(std::io::Cursor::new(b"".as_slice())))
                .unwrap();

            let secret_file = sevenz_rust2::ArchiveEntry::new_file("payload.txt");
            sz.push_archive_entry(
                secret_file,
                Some(std::io::Cursor::new(b"sensitive content".as_slice())),
            )
            .unwrap();
            sz.finish().unwrap();
            p
        };

        let enc_7z = write_7z("locked_plain_hdr.7z", Some("Secret123"));
        assert!(is_archive_encrypted(&enc_7z));

        let plain_7z = write_7z("plain.7z", None);
        assert!(!is_archive_encrypted(&plain_7z));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_check_rar4_encrypted_beyond_4kb_first_file() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_rar4_beyond_4kb");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let make_rar4_file_block = |flags: u16, pack_size: u32, payload: &[u8]| -> Vec<u8> {
            let mut blk = vec![0u8; 32];
            blk[2] = 0x74; // FILE_HEAD
            blk[3..5].copy_from_slice(&flags.to_le_bytes());
            blk[5..7].copy_from_slice(&32u16.to_le_bytes());
            blk[7..11].copy_from_slice(&pack_size.to_le_bytes());
            blk.extend_from_slice(payload);
            blk
        };

        let mut rar4 = b"Rar!\x1a\x07\x00".to_vec();
        // Plain MAIN_HEAD (7 bytes)
        rar4.extend_from_slice(&[0x00, 0x00, 0x73, 0x00, 0x00, 0x07, 0x00]);
        // File #1: unencrypted 8 KB payload (> 4096 bytes)
        let payload1 = vec![0x41u8; 8192];
        rar4.extend_from_slice(&make_rar4_file_block(0x8000, payload1.len() as u32, &payload1));
        // File #2: encrypted (LHD_PASSWORD = 0x0004 | LONG_BLOCK = 0x8000)
        rar4.extend_from_slice(&make_rar4_file_block(0x8004, 16, &[0xBBu8; 16]));
        // ENDARC_HEAD (0x7b)
        rar4.extend_from_slice(&[0x00, 0x00, 0x7b, 0x00, 0x00, 0x07, 0x00]);

        let rar_path = base.join("large_then_encrypted.rar");
        std::fs::write(&rar_path, &rar4).unwrap();
        assert!(is_archive_encrypted(&rar_path));

        // Unencrypted multi-file RAR4 (> 8 KB) must still return false
        let mut plain_rar4 = b"Rar!\x1a\x07\x00".to_vec();
        plain_rar4.extend_from_slice(&[0x00, 0x00, 0x73, 0x00, 0x00, 0x07, 0x00]);
        plain_rar4.extend_from_slice(&make_rar4_file_block(0x8000, payload1.len() as u32, &payload1));
        plain_rar4.extend_from_slice(&make_rar4_file_block(0x8000, 16, &[0xCCu8; 16]));
        plain_rar4.extend_from_slice(&[0x00, 0x00, 0x7b, 0x00, 0x00, 0x07, 0x00]);
        let plain_path = base.join("large_plain.rar");
        std::fs::write(&plain_path, &plain_rar4).unwrap();
        assert!(!is_archive_encrypted(&plain_path));

        // LHD_LARGE (0x0100) with non-zero ATTR (0x20) at bytes 28..32 and HIGH_PACK_SIZE = 0 at 32..36
        let make_lhd_large_block = |flags: u16, pack_size: u32, attr: u32, high_pack_size: u32, payload: &[u8]| -> Vec<u8> {
            let mut blk = vec![0u8; 40];
            blk[2] = 0x74; // FILE_HEAD
            blk[3..5].copy_from_slice(&(flags | 0x0100 | 0x8000).to_le_bytes());
            blk[5..7].copy_from_slice(&40u16.to_le_bytes());
            blk[7..11].copy_from_slice(&pack_size.to_le_bytes());
            blk[28..32].copy_from_slice(&attr.to_le_bytes());
            blk[32..36].copy_from_slice(&high_pack_size.to_le_bytes());
            blk.extend_from_slice(payload);
            blk
        };

        let mut lhd_large_enc = b"Rar!\x1a\x07\x00".to_vec();
        lhd_large_enc.extend_from_slice(&[0x00, 0x00, 0x73, 0x00, 0x00, 0x07, 0x00]);
        lhd_large_enc.extend_from_slice(&make_lhd_large_block(0x0000, 64, 0x20, 0, &[0x55u8; 64]));
        lhd_large_enc.extend_from_slice(&make_rar4_file_block(0x8004, 16, &[0xAAu8; 16]));
        lhd_large_enc.extend_from_slice(&[0x00, 0x00, 0x7b, 0x00, 0x00, 0x07, 0x00]);
        let lhd_large_enc_path = base.join("lhd_large_then_encrypted.rar");
        std::fs::write(&lhd_large_enc_path, &lhd_large_enc).unwrap();
        assert!(is_archive_encrypted(&lhd_large_enc_path));

        let mut lhd_large_plain = b"Rar!\x1a\x07\x00".to_vec();
        lhd_large_plain.extend_from_slice(&[0x00, 0x00, 0x73, 0x00, 0x00, 0x07, 0x00]);
        lhd_large_plain.extend_from_slice(&make_lhd_large_block(0x0000, 64, 0x20, 0, &[0x55u8; 64]));
        lhd_large_plain.extend_from_slice(&make_rar4_file_block(0x8000, 16, &[0xBBu8; 16]));
        lhd_large_plain.extend_from_slice(&[0x00, 0x00, 0x7b, 0x00, 0x00, 0x07, 0x00]);
        let lhd_large_plain_path = base.join("lhd_large_plain.rar");
        std::fs::write(&lhd_large_plain_path, &lhd_large_plain).unwrap();
        assert!(!is_archive_encrypted(&lhd_large_plain_path));

        let _ = std::fs::remove_dir_all(&base);
    }
}
