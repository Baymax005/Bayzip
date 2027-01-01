use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use bayzip_lib::compressor::{
    compress_files_inner, headless_quick_compress_targets, quick_compress_targets_sync,
};
use bayzip_lib::extractor::io::{make_unique_part_path, DirectoryCache};
use bayzip_lib::extractor::system_tar::extract_with_system_tar;
use bayzip_lib::extractor::utils::allocate_unique_destination_dir;
use bayzip_lib::extractor::{
    headless_extract_here, headless_extract_to_subfolder, universal_extract,
};
use bayzip_lib::inspector::zip::{preview_zip_entry_bytes, MAX_PREVIEW_BYTES};
use bayzip_lib::inspector::{
    inspect_archive, is_archive_encrypted, preview_archive_entry_sync, UNSUPPORTED_ENCRYPTED_RAR_MSG,
};
use bayzip_lib::registry::{
    build_register_reg_content, finalize_registration_pipeline, format_registration_stamp,
    should_skip_startup_registration,
};
use bayzip_lib::tester::test_archive_inner;
use bayzip_lib::types::{CompressPayload, StartupCommand};
use bayzip_lib::{
    is_mini_extract_invocation, is_quick_compress_invocation, parse_cli_args_from,
    should_exit_on_window_destroyed, target_window_for_action, PendingSingleInstanceState,
};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipWriter};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
    junctions: Vec<PathBuf>,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bayzip_p0_accept_{}_{}_{}",
            prefix,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self {
            path: dir,
            junctions: Vec::new(),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn track_junction(&mut self, junction: PathBuf) {
        self.junctions.push(junction);
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        for j in self.junctions.drain(..) {
            let _ = fs::remove_dir(&j);
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(target_os = "windows")]
fn create_ntfs_junction(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("cmd")
        .args([
            "/C",
            "mklink",
            "/J",
            &link.to_string_lossy(),
            &target.to_string_lossy(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .expect("run mklink /J");
    assert!(
        out.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn build_zip_file(
    path: &Path,
    entries: &[(&str, &[u8])],
    method: CompressionMethod,
    aes256_password: Option<&str>,
) {
    let file = File::create(path).expect("create zip file");
    let mut zw = ZipWriter::new(file);
    let mut opts = SimpleFileOptions::default().compression_method(method);
    if let Some(pwd) = aes256_password {
        opts = opts.with_aes_encryption(AesMode::Aes256, pwd);
    }
    for (name, data) in entries {
        zw.start_file(*name, opts).expect("start zip entry");
        zw.write_all(data).expect("write zip entry");
    }
    zw.finish().expect("finish zip");
}

fn build_tar_with_regular_file(path: &Path, entry_name: &str, data: &[u8]) {
    let file = File::create(path).expect("create tar file");
    let mut builder = tar::Builder::new(file);
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, entry_name, data)
        .expect("append tar entry");
    builder.finish().expect("finish tar");
}

fn build_tar_with_symlink(path: &Path, link_name: &str, target_name: &str) {
    let file = File::create(path).expect("create symlink tar");
    let mut builder = tar::Builder::new(file);
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    header
        .set_link_name(target_name)
        .expect("set symlink target");
    header.set_cksum();
    builder
        .append_data(&mut header, link_name, std::io::empty())
        .expect("append symlink entry");
    builder.finish().expect("finish tar");
}

// ============================================================================
// R1: Symlink / Junction Containment in Extraction
// ============================================================================

#[cfg(target_os = "windows")]
#[test]
fn r1_directory_cache_and_zip_extract_reject_intermediate_ntfs_junction() {
    let mut guard = TempDirGuard::new("r1_junction_zip");
    let outside_dir = guard.path().join("outside_secret");
    let dest_dir = guard.path().join("dest");
    fs::create_dir_all(&outside_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();

    // Intermediate junction: dest/sub -> outside_secret
    let sub_junction = dest_dir.join("sub");
    create_ntfs_junction(&sub_junction, &outside_dir);
    guard.track_junction(sub_junction.clone());

    // Direct DirectoryCache::ensure_dir_tracked check on nested path under intermediate junction
    let nested_dir = sub_junction.join("nested").join("deep");
    let mut cache = DirectoryCache::new();
    cache.mark_existing(&dest_dir);
    let mut newly_created = Vec::new();
    let dir_res = cache.ensure_dir_tracked(&nested_dir, &dest_dir, false, &mut newly_created);
    assert!(
        dir_res.is_err(),
        "DirectoryCache::ensure_dir_tracked must reject intermediate NTFS junction"
    );
    assert!(
        dir_res.unwrap_err().to_lowercase().contains("reparse"),
        "expected reparse/symlink security violation"
    );
    assert!(!outside_dir.join("nested").exists());

    // End-to-end extraction of a ZIP containing sub/nested/pwned.txt must fail closed
    let zip_path = guard.path().join("payload.zip");
    build_zip_file(
        &zip_path,
        &[("sub/nested/pwned.txt", b"escaped payload")],
        CompressionMethod::Deflated,
        None,
    );

    let ext_res = universal_extract(&zip_path, &dest_dir, None, None, None, None);
    assert!(
        ext_res.is_err(),
        "universal_extract must reject writing through intermediate NTFS junction"
    );
    assert!(
        !outside_dir.join("nested").exists(),
        "nothing may be created inside outside target via junction"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn r1_system_tar_direct_mode_rejects_junction_and_symlink_tar_fails_closed() {
    let mut guard = TempDirGuard::new("r1_system_tar");
    let outside_dir = guard.path().join("outside_target");
    let dest_dir = guard.path().join("dest_direct");
    fs::create_dir_all(&outside_dir).unwrap();
    fs::create_dir_all(&dest_dir).unwrap();

    // Pre-existing marker file makes dest_was_empty == false (direct mode exercises verify_direct_target_path_safe)
    fs::write(dest_dir.join("existing.txt"), b"keep").unwrap();
    let sub_junction = dest_dir.join("sub");
    create_ntfs_junction(&sub_junction, &outside_dir);
    guard.track_junction(sub_junction);

    // 1. Direct mode (-xvf -C dest_dir) with intermediate junction ancestor must abort before extracting
    let tar_path = guard.path().join("nested.tar");
    build_tar_with_regular_file(&tar_path, "sub/nested/escape.txt", b"owned");

    let res = extract_with_system_tar(&tar_path, &dest_dir, None, None);
    assert!(
        res.is_err(),
        "system_tar direct mode must reject pre-existing intermediate NTFS junction"
    );
    assert!(
        !outside_dir.join("nested").exists(),
        "system_tar must abort before tar.exe writes through junction"
    );

    // 2. Archive containing a symlink entry must fail closed during -tvf inspection
    let clean_dest = guard.path().join("dest_clean");
    fs::create_dir_all(&clean_dest).unwrap();
    let symlink_tar = guard.path().join("symlink.tar");
    build_tar_with_symlink(&symlink_tar, "escape_link", &outside_dir.to_string_lossy());
    let sym_res = extract_with_system_tar(&symlink_tar, &clean_dest, None, None);
    assert!(sym_res.is_err(), "system_tar must reject symlink entry");
    assert!(
        sym_res.unwrap_err().to_lowercase().contains("security violation"),
        "expected security violation on symlink tar"
    );
    assert!(!clean_dest.join("escape_link").exists());

    // 3. Unparseable/corrupt archive must fail closed without falling back to unsafe -xvf
    let corrupt_tar = guard.path().join("corrupt.tar");
    fs::write(&corrupt_tar, b"not a valid tar stream at all 1234567890").unwrap();
    let corrupt_res = extract_with_system_tar(&corrupt_tar, &clean_dest, None, None);
    assert!(corrupt_res.is_err(), "corrupt tar must fail closed");
}

// ============================================================================
// R2: Windows 11 Shell Registration Decoupling
// ============================================================================

#[test]
fn r2_registration_pipeline_decouples_appx_failure_and_startup_stamp_skips_resync() {
    let guard = TempDirGuard::new("r2_reg");
    let app_dir = guard.path().join("BayzipApp");
    fs::create_dir_all(&app_dir).unwrap();

    let stamp = format_registration_stamp("3.0.5", "C:\\Program Files\\Bayzip\\bayzip.exe", 65536);
    let mut notified = false;
    let mut refreshed_icons = false;

    let res = finalize_registration_pipeline(
        &app_dir,
        &stamp,
        || Err("Add-AppxPackage failed: Developer Mode disabled (0x80073CFF)".to_string()),
        || {
            notified = true;
        },
        || {
            refreshed_icons = true;
        },
    )
    .expect("Appx failure must not abort classic shell registration pipeline");

    assert!(notified, "notify_shell_associations_changed must still run");
    assert!(refreshed_icons, "ie4uinit -show callback must still run");
    assert!(
        res.contains("Classic context menu registered"),
        "unexpected pipeline result: {}",
        res
    );

    let saved_stamp = fs::read_to_string(app_dir.join("registration_stamp.txt"))
        .expect("registration_stamp.txt must be persisted even when Appx fails");
    assert_eq!(saved_stamp, stamp);

    // Startup skip logic must avoid re-sync loop when stamp and assets match
    assert!(should_skip_startup_registration(
        Some(&saved_stamp),
        &stamp,
        true,
        true,
        true,
    ));
    assert!(!should_skip_startup_registration(
        Some("version=3.0.4\nexe=old\ndll_len=0"),
        &stamp,
        true,
        true,
        true,
    ));
    assert!(!should_skip_startup_registration(
        Some(&saved_stamp),
        &stamp,
        false,
        true,
        true,
    ));
}

// ============================================================================
// R3: Quick-Compress & Multi-Select / Concurrency Safety
// ============================================================================

#[test]
fn r3_registry_multiselect_and_named_mutex() {
    let reg = build_register_reg_content(
        "C:\\Users\\Test\\AppData\\Local\\Bayzip\\bayzip.exe",
        "C:\\Users\\Test\\AppData\\Local\\Bayzip\\bayzip.ico",
    );

    assert!(reg.contains("[HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive\\shell\\open]\r\n@=\"Open in Bayzip\"\r\n\"Icon\"=\"\\\"C:\\\\Users\\\\Test\\\\AppData\\\\Local\\\\Bayzip\\\\bayzip.exe\\\"\"\r\n\"MultiSelectModel\"=\"Player\""));
    assert!(reg.contains("[HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive\\shell\\open]\r\n@=\"Open in Bayzip\"\r\n\"Icon\"=\"\\\"C:\\\\Users\\\\Test\\\\AppData\\\\Local\\\\Bayzip\\\\bayzip.exe\\\"\"\r\n\"MultiSelectModel\"=\"Player\""));
    assert!(reg.contains("[HKEY_CURRENT_USER\\Software\\Classes\\*\\shell\\BayzipCompress]\r\n\"MUIVerb\"=\"Add to archive with Bayzip\"\r\n\"Icon\"=\"\\\"C:\\\\Users\\\\Test\\\\AppData\\\\Local\\\\Bayzip\\\\bayzip.exe\\\"\"\r\n\"SubCommands\"=\"\"\r\n\"MultiSelectModel\"=\"Player\""));
    assert!(reg.contains("[HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\BayzipCompress\\shell\\00b_bayg]\r\n\"MUIVerb\"=\"Add to .bayg (Gamer Preset)\"\r\n\"Icon\"=\"\\\"C:\\\\Users\\\\Test\\\\AppData\\\\Local\\\\Bayzip\\\\bayzip.exe\\\"\"\r\n\"MultiSelectModel\"=\"Player\""));
    assert!(reg.contains("[HKEY_CURRENT_USER\\Software\\Classes\\SystemFileAssociations\\.zip\\shell\\BayzipExtract\\shell\\02_extract_sub]\r\n\"MUIVerb\"=\"Extract to subfolder\"\r\n\"Icon\"=\"\\\"C:\\\\Users\\\\Test\\\\AppData\\\\Local\\\\Bayzip\\\\bayzip.exe\\\"\"\r\n\"MultiSelectModel\"=\"Player\""));

    #[cfg(target_os = "windows")]
    {
        let mutex_name = format!(
            "Local\\Bayzip_P0_Test_Mutex_{}_{}",
            std::process::id(),
            TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let guard1 = bayzip_lib::registry::acquire_named_sync_mutex(&mutex_name)
            .expect("acquire named mutex");

        let acquired_second = Arc::new(AtomicBool::new(false));
        let acquired_second_bg = Arc::clone(&acquired_second);
        let name_bg = mutex_name.clone();
        let handle = std::thread::spawn(move || {
            let _guard2 = bayzip_lib::registry::acquire_named_sync_mutex(&name_bg)
                .expect("second acquire named mutex");
            acquired_second_bg.store(true, Ordering::SeqCst);
        });

        std::thread::sleep(Duration::from_millis(80));
        assert!(
            !acquired_second.load(Ordering::SeqCst),
            "second thread must block while named mutex is held"
        );
        drop(guard1);

        let deadline = Instant::now() + Duration::from_secs(3);
        while !acquired_second.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            acquired_second.load(Ordering::SeqCst),
            "second thread should acquire mutex after drop"
        );
        handle.join().unwrap();
    }
}

#[test]
fn r3_quick_compress_collision_checked_and_error_reporting_no_orphans() {
    let guard = TempDirGuard::new("r3_quick_compress");
    let work_dir = guard.path().join("MyFolder");
    fs::create_dir_all(&work_dir).unwrap();

    let file_a = work_dir.join("alpha.txt");
    let file_b = work_dir.join("beta.txt");
    fs::write(&file_a, b"alpha content for collision check").unwrap();
    fs::write(&file_b, b"beta content for multi target").unwrap();

    let a_str = file_a.to_string_lossy().to_string();
    let b_str = file_b.to_string_lossy().to_string();

    // 1. Single target: creates alpha.zip, then alpha (1).zip, then alpha (2).zip without overwrite
    let r1 = quick_compress_targets_sync(None, ".zip", &[&a_str]).expect("1st quick compress");
    assert!(r1.success);
    assert_eq!(Path::new(&r1.output_path), work_dir.join("alpha.zip"));

    let r2 = quick_compress_targets_sync(None, ".zip", &[&a_str]).expect("2nd quick compress");
    assert!(r2.success);
    assert_eq!(Path::new(&r2.output_path), work_dir.join("alpha (1).zip"));

    headless_quick_compress_targets(".zip", &[&a_str]).expect("3rd headless quick compress");
    assert!(work_dir.join("alpha (2).zip").is_file());

    // 2. Multi-target: names archive after parent folder (MyFolder.bay), then MyFolder (1).bay
    let m1 = quick_compress_targets_sync(None, ".bay", &[&a_str, &b_str])
        .expect("multi-target quick compress");
    assert_eq!(Path::new(&m1.output_path), work_dir.join("MyFolder.bay"));
    let info = inspect_archive(&m1.output_path, None).expect("inspect multi-target .bay");
    assert_eq!(info.file_count, 2);

    // 3. Missing/empty target list returns Err and leaves no 0-byte orphan archives
    let empty_dir = guard.path().join("empty_targets");
    fs::create_dir_all(&empty_dir).unwrap();
    let missing_file = empty_dir.join("does_not_exist.txt");
    let missing_str = missing_file.to_string_lossy().to_string();

    assert!(quick_compress_targets_sync(None, ".bay", &[]).is_err());
    assert!(quick_compress_targets_sync(None, ".zip", &[&missing_str]).is_err());
    assert_eq!(fs::read_dir(&empty_dir).unwrap().count(), 0);
}

#[test]
fn r3_cli_single_instance_queue_window_exit_and_concurrent_allocators() {
    // 1. CLI parsing & drive-root normalization
    let cmd = parse_cli_args_from([
        "--quick-compress",
        ".bay",
        "--",
        "\"D:\"",
        "C:",
        "\"D:\\Mods\\Pack\"",
    ]);
    assert_eq!(cmd.action.as_deref(), Some("quick-compress"));
    assert_eq!(cmd.format.as_deref(), Some(".bay"));
    assert_eq!(cmd.paths, vec!["D:\\", "C:\\", "D:\\Mods\\Pack"]);
    assert!(is_quick_compress_invocation([
        "--quick-compress",
        ".bayg",
        "--",
        "D:\\"
    ]));
    assert!(is_mini_extract_invocation([
        "--extract-to-folder",
        "--",
        "D:\\a.zip"
    ]));

    // 2. Single-instance pending command queue & window routing/exit guards
    let pending = PendingSingleInstanceState::default();
    let qc1 = StartupCommand {
        action: Some("quick-compress".into()),
        format: Some(".bay".into()),
        paths: vec!["D:\\one.txt".into()],
    };
    let qc2 = StartupCommand {
        action: Some("quick-compress".into()),
        format: Some(".bay".into()),
        paths: vec!["D:\\two.txt".into()],
    };
    pending.push("quick-compress", qc1.clone());
    pending.push("quick-compress", qc2.clone());
    assert!(!pending.is_ready("quick-compress"));
    assert_eq!(pending.consume("quick-compress"), vec![qc1, qc2]);
    assert!(pending.is_ready("quick-compress"));
    assert!(pending.consume("quick-compress").is_empty());

    assert_eq!(target_window_for_action(Some("quick-compress")), "quick-compress");
    assert_eq!(target_window_for_action(Some("extract-here")), "mini-extract");
    assert_eq!(target_window_for_action(Some("compress")), "main");
    assert!(!should_exit_on_window_destroyed("quick-compress", &["main"]));
    assert!(should_exit_on_window_destroyed("quick-compress", &["progress"]));

    // 3. Concurrent destination directory allocation (no TOCTOU overwrite/collision)
    let guard = TempDirGuard::new("r3_alloc");
    let target = guard.path().join("Extracted");
    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let t = target.clone();
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            allocate_unique_destination_dir(&t).unwrap()
        }));
    }
    let mut dirs = HashSet::new();
    for h in handles {
        let d = h.join().unwrap();
        assert!(d.is_dir());
        assert!(dirs.insert(d));
    }
    assert_eq!(dirs.len(), 8);

    // 4. Unique .baypart temp path generation
    let sample = guard.path().join("file.bin");
    let mut parts = HashSet::new();
    for _ in 0..16 {
        let p = make_unique_part_path(&sample);
        assert!(p.to_string_lossy().ends_with(".baypart"));
        assert!(parts.insert(p));
    }
    assert_eq!(parts.len(), 16);
}

// ============================================================================
// R4: ZIP Crate Compatibility & Authenticated Preview
// ============================================================================

#[test]
fn r4_preview_zip_authenticates_full_stream_past_15mib_and_rejects_tamper_truncation() {
    let guard = TempDirGuard::new("r4_zip_auth");
    let pwd = "ZipAuthStrongPassword!2027";

    // 1. Valid <= 15 MiB AES-256 ZIP entry
    let small_payload: Vec<u8> = (0..(64 * 1024)).map(|i| ((i * 19 + 5) % 251) as u8).collect();
    let small_zip = guard.path().join("small_aes256.zip");
    build_zip_file(
        &small_zip,
        &[("notes.bin", &small_payload)],
        CompressionMethod::Deflated,
        Some(pwd),
    );
    let (small_out, small_total) =
        preview_zip_entry_bytes(&small_zip, "notes.bin", Some(pwd)).expect("valid <=15 MiB preview");
    assert_eq!(small_total, small_payload.len() as u64);
    assert_eq!(small_out, small_payload);

    // 2. Valid > 15 MiB AES-256 ZIP entry (Stored, 15 MiB + 128 KiB)
    let large_len = MAX_PREVIEW_BYTES + 128 * 1024;
    let large_payload: Vec<u8> = (0..large_len).map(|i| ((i * 13 + 7) % 251) as u8).collect();
    let large_zip = guard.path().join("large_aes256.zip");
    build_zip_file(
        &large_zip,
        &[("big.bin", &large_payload)],
        CompressionMethod::Stored,
        Some(pwd),
    );
    let (large_out, large_total) =
        preview_zip_entry_bytes(&large_zip, "big.bin", Some(pwd)).expect("valid >15 MiB preview");
    assert_eq!(large_total, large_len as u64);
    assert_eq!(large_out.len(), MAX_PREVIEW_BYTES);
    assert_eq!(large_out.as_slice(), &large_payload[..MAX_PREVIEW_BYTES]);

    // Locate AES data_start & compressed_size on large_zip
    let (data_start, comp_size) = {
        let f = File::open(&large_zip).unwrap();
        let mut za = zip::ZipArchive::new(f).unwrap();
        let e = za.by_index_raw(0).unwrap();
        (e.data_start().unwrap(), e.compressed_size())
    };
    let raw_large = fs::read(&large_zip).unwrap();

    // 3. Tamper ciphertext byte past 15 MiB (inside encrypted payload, before 10-byte HMAC trailer)
    let mut tampered_cipher = raw_large.clone();
    let cipher_idx = (data_start as usize) + 2 + 16 + MAX_PREVIEW_BYTES + 4096;
    assert!(cipher_idx < (data_start + comp_size - 10) as usize);
    tampered_cipher[cipher_idx] ^= 0x5A;
    let tampered_cipher_path = guard.path().join("tampered_past_15mib.zip");
    fs::write(&tampered_cipher_path, &tampered_cipher).unwrap();
    assert!(
        preview_zip_entry_bytes(&tampered_cipher_path, "big.bin", Some(pwd)).is_err(),
        "preview_zip_entry_bytes must reject tampered ciphertext past 15 MiB"
    );
    assert!(
        preview_archive_entry_sync(&tampered_cipher_path.to_string_lossy(), "big.bin", Some(pwd))
            .is_err()
    );

    // 4. Tamper 10-byte HMAC-SHA1-80 trailer
    let mut tampered_hmac = raw_large.clone();
    let hmac_idx = (data_start + comp_size - 1) as usize;
    tampered_hmac[hmac_idx] ^= 0xFF;
    let tampered_hmac_path = guard.path().join("tampered_hmac.zip");
    fs::write(&tampered_hmac_path, &tampered_hmac).unwrap();
    assert!(
        preview_zip_entry_bytes(&tampered_hmac_path, "big.bin", Some(pwd)).is_err(),
        "preview_zip_entry_bytes must reject tampered HMAC trailer"
    );

    // 5. Truncate AES-256 ZIP entry payload (drop last 128 bytes of file)
    let truncated_path = guard.path().join("truncated_aes256.zip");
    let small_raw = fs::read(&small_zip).unwrap();
    fs::write(&truncated_path, &small_raw[..small_raw.len() - 128]).unwrap();
    assert!(
        preview_zip_entry_bytes(&truncated_path, "notes.bin", Some(pwd)).is_err(),
        "preview_zip_entry_bytes must reject truncated AES-256 ZIP"
    );
}

// ============================================================================
// R5: Encrypted RAR Rejection & Encryption Fail-Closed IPC
// ============================================================================

fn build_rar4_main_encrypted() -> Vec<u8> {
    let mut buf = b"Rar!\x1a\x07\x00".to_vec();
    buf.extend_from_slice(&[0x00, 0x00]); // CRC
    buf.push(0x73); // MAIN_HEAD
    buf.extend_from_slice(&0x0080u16.to_le_bytes()); // MHD_PASSWORD
    buf.extend_from_slice(&13u16.to_le_bytes());
    buf.extend_from_slice(&[0u8; 6]);
    buf
}

fn build_rar4_file_encrypted() -> Vec<u8> {
    let mut buf = b"Rar!\x1a\x07\x00".to_vec();
    buf.extend_from_slice(&[0x00, 0x00]);
    buf.push(0x73);
    buf.extend_from_slice(&0x0000u16.to_le_bytes());
    buf.extend_from_slice(&7u16.to_le_bytes());
    buf.extend_from_slice(&[0x00, 0x00]);
    buf.push(0x74); // FILE_HEAD
    buf.extend_from_slice(&0x0004u16.to_le_bytes()); // LHD_PASSWORD
    buf.extend_from_slice(&7u16.to_le_bytes());
    buf
}

fn build_rar5_header_encrypted() -> Vec<u8> {
    let mut buf = b"Rar!\x1a\x07\x01\x00".to_vec();
    buf.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]); // CRC32
    buf.push(2); // header_size = 2
    buf.push(4); // header_type = 4 (H_CRYPT)
    buf.push(0); // flags = 0
    buf
}

fn build_rar5_file_encrypted() -> Vec<u8> {
    // RAR5 MAIN_HEAD + FILE_HEAD with FHEXTRA_CRYPT (0x01) + ENDARC
    let mut buf = b"Rar!\x1a\x07\x01\x00".to_vec();
    // MAIN_HEAD (type 1, flags 0, size 2)
    buf.extend_from_slice(&[0x11, 0x22, 0x33, 0x44, 2, 1, 0]);
    // FILE_HEAD (type 2, flags 0x03 = extra+data, extra_size = 4, data_size = 4, extra = [len=3, type=1, 0, 0], data = "abcd")
    buf.extend_from_slice(&[0x11, 0x22, 0x33, 0x44, 8, 2, 3, 4, 4, 3, 1, 0, 0]);
    buf.extend_from_slice(b"abcd");
    // ENDARC (type 5, flags 0, size 2)
    buf.extend_from_slice(&[0x11, 0x22, 0x33, 0x44, 2, 5, 0]);
    buf
}

#[test]
fn r5_encrypted_rar4_and_rar5_rejected_across_all_entrypoints() {
    let guard = TempDirGuard::new("r5_enc_rar");
    let fixtures = [
        ("rar4_hdr.rar", build_rar4_main_encrypted()),
        ("rar4_file.rar", build_rar4_file_encrypted()),
        ("rar5_hdr.rar", build_rar5_header_encrypted()),
        ("rar5_file.rar", build_rar5_file_encrypted()),
    ];

    for (name, bytes) in fixtures {
        let rar_path = guard.path().join(name);
        fs::write(&rar_path, bytes).unwrap();
        let rar_str = rar_path.to_string_lossy().to_string();

        assert!(is_archive_encrypted(&rar_path), "{} must be detected encrypted", name);

        assert_eq!(
            inspect_archive(&rar_str, None).unwrap_err(),
            UNSUPPORTED_ENCRYPTED_RAR_MSG
        );
        assert_eq!(
            inspect_archive(&rar_str, Some("password")).unwrap_err(),
            UNSUPPORTED_ENCRYPTED_RAR_MSG
        );

        assert_eq!(
            preview_archive_entry_sync(&rar_str, "secret.txt", None).unwrap_err(),
            UNSUPPORTED_ENCRYPTED_RAR_MSG
        );

        let dest = guard.path().join(format!("ext_{}", name));
        assert_eq!(
            universal_extract(&rar_path, &dest, Some("password"), None, None, None).unwrap_err(),
            UNSUPPORTED_ENCRYPTED_RAR_MSG
        );
        assert!(!dest.exists());

        assert_eq!(
            headless_extract_here(&rar_str).unwrap_err(),
            UNSUPPORTED_ENCRYPTED_RAR_MSG
        );
        assert_eq!(
            headless_extract_to_subfolder(&rar_str).unwrap_err(),
            UNSUPPORTED_ENCRYPTED_RAR_MSG
        );

        let test_resp = test_archive_inner(None, rar_str, Some("password".into()))
            .expect("test_archive_inner returns structured TestArchiveResponse");
        assert!(!test_resp.success);
        assert!(!test_resp.is_ok);
        assert_eq!(test_resp.error.as_deref(), Some(UNSUPPORTED_ENCRYPTED_RAR_MSG));
    }
}

#[test]
fn r5_compress_files_inner_fail_closed_encryption_ipc() {
    let guard = TempDirGuard::new("r5_ipc_enc");
    let src_file = guard.path().join("sample.txt");
    fs::write(&src_file, b"confidential payload data 0123456789").unwrap();
    let src_str = src_file.to_string_lossy().to_string();

    // 1. encryption="aes256" with missing/empty/whitespace password MUST error across all formats
    for (fmt, algo) in [
        (".bay", "Zstandard"),
        (".bayg", "gamer"),
        (".zip", "Deflate"),
        (".7z", "LZMA2"),
        (".tar", "Store"),
    ] {
        for bad_pwd in [None, Some(""), Some("   \t ")] {
            let out_dir = guard.path().join(format!("fail_{}", fmt.trim_start_matches('.')));
            let payload = CompressPayload {
                files: vec![src_str.clone()],
                format: fmt.to_string(),
                algorithm: algo.to_string(),
                slider_value: 50,
                custom_name: Some("must_fail".to_string()),
                encryption: Some("aes256".to_string()),
                password: bad_pwd.map(str::to_string),
                output_dir: Some(out_dir.to_string_lossy().to_string()),
                smart_bypass: Some(false),
                excluded_paths: None,
            };
            let res = compress_files_inner(None, payload);
            assert!(
                res.is_err(),
                "aes256 without non-empty password must fail for {}",
                fmt
            );
            assert!(
                !out_dir.join(format!("must_fail{}", fmt)).exists(),
                "no plaintext fallback archive may be created for {}",
                fmt
            );
        }
    }

    // 2. encryption="none" with a non-empty password MUST write plaintext (never silently encrypt)
    for (fmt, algo) in [
        (".bay", "Zstandard"),
        (".bayg", "gamer"),
        (".zip", "Deflate"),
        (".7z", "LZMA2"),
        (".tar", "Store"),
    ] {
        let out_dir = guard.path().join(format!("plain_{}", fmt.trim_start_matches('.')));
        let payload = CompressPayload {
            files: vec![src_str.clone()],
            format: fmt.to_string(),
            algorithm: algo.to_string(),
            slider_value: 50,
            custom_name: Some("plain_out".to_string()),
            encryption: Some("none".to_string()),
            password: Some("ShouldNotEncrypt!123".to_string()),
            output_dir: Some(out_dir.to_string_lossy().to_string()),
            smart_bypass: Some(false),
            excluded_paths: None,
        };
        let resp = compress_files_inner(None, payload)
            .unwrap_or_else(|e| panic!("encryption=none failed for {}: {}", fmt, e));
        assert!(resp.success);
        let out_path = Path::new(&resp.output_path);
        assert!(
            !is_archive_encrypted(out_path),
            "{} must remain plaintext when encryption=none",
            fmt
        );
        let info = inspect_archive(&resp.output_path, None).expect("plaintext inspect");
        assert!(!info.is_encrypted);
        assert_eq!(info.file_count, 1);
    }

    // 3. encryption="aes256" with valid password MUST encrypt (.bay, .bayg, .zip, .7z)
    for (fmt, algo) in [
        (".bay", "Zstandard"),
        (".bayg", "gamer"),
        (".zip", "Deflate"),
        (".7z", "LZMA2"),
    ] {
        let out_dir = guard.path().join(format!("enc_{}", fmt.trim_start_matches('.')));
        let payload = CompressPayload {
            files: vec![src_str.clone()],
            format: fmt.to_string(),
            algorithm: algo.to_string(),
            slider_value: 50,
            custom_name: Some("enc_out".to_string()),
            encryption: Some("aes256".to_string()),
            password: Some("ValidSecret!99".to_string()),
            output_dir: Some(out_dir.to_string_lossy().to_string()),
            smart_bypass: Some(false),
            excluded_paths: None,
        };
        let resp = compress_files_inner(None, payload)
            .unwrap_or_else(|e| panic!("encryption=aes256 failed for {}: {}", fmt, e));
        assert!(resp.success);
        let out_path = Path::new(&resp.output_path);
        assert!(
            is_archive_encrypted(out_path),
            "{} must be encrypted when encryption=aes256 + valid password",
            fmt
        );
    }
}

// ============================================================================
// Gate 2 Regression Tests
// ============================================================================

fn build_rar4_encrypted_second_file_past_4kb() -> Vec<u8> {
    let mut buf = b"Rar!\x1a\x07\x00".to_vec();
    // Plain MAIN_HEAD (0x73), head_size = 7
    buf.extend_from_slice(&[0x00, 0x00]); // CRC
    buf.push(0x73);
    buf.extend_from_slice(&0x0000u16.to_le_bytes());
    buf.extend_from_slice(&7u16.to_le_bytes());

    // File #1: unencrypted FILE_HEAD (0x74) with 10 KB (> 8 KB) payload
    let payload_len = 10 * 1024usize;
    buf.extend_from_slice(&[0x00, 0x00]); // CRC
    buf.push(0x74);
    buf.extend_from_slice(&0x0000u16.to_le_bytes()); // unencrypted
    buf.extend_from_slice(&11u16.to_le_bytes()); // head_size = 11 (includes 4-byte PACK_SIZE)
    buf.extend_from_slice(&(payload_len as u32).to_le_bytes());
    buf.extend(std::iter::repeat_n(0x41u8, payload_len));

    // File #2 (now > 10 KB into the archive, past the old 4 KB scan limit):
    // FILE_HEAD (0x74) with LHD_PASSWORD (0x0004)
    buf.extend_from_slice(&[0x00, 0x00]); // CRC
    buf.push(0x74);
    buf.extend_from_slice(&0x0004u16.to_le_bytes()); // LHD_PASSWORD
    buf.extend_from_slice(&11u16.to_le_bytes());
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(b"enc!");

    // ENDARC_HEAD (0x7b)
    buf.extend_from_slice(&[0x00, 0x00]);
    buf.push(0x7b);
    buf.extend_from_slice(&0x0000u16.to_le_bytes());
    buf.extend_from_slice(&7u16.to_le_bytes());
    buf
}

#[test]
fn r5_rar4_encrypted_file_past_4kb_offset_rejected_across_all_entrypoints() {
    let guard = TempDirGuard::new("r5_rar4_past_4kb");
    let rar_path = guard.path().join("late_enc.rar");
    fs::write(&rar_path, build_rar4_encrypted_second_file_past_4kb()).unwrap();
    let rar_str = rar_path.to_string_lossy().to_string();

    assert!(
        is_archive_encrypted(&rar_path),
        "RAR4 with encrypted File #2 >8 KB into archive must be detected as encrypted"
    );
    assert_eq!(
        inspect_archive(&rar_str, None).unwrap_err(),
        UNSUPPORTED_ENCRYPTED_RAR_MSG
    );
    assert_eq!(
        preview_archive_entry_sync(&rar_str, "secret.txt", None).unwrap_err(),
        UNSUPPORTED_ENCRYPTED_RAR_MSG
    );

    let dest = guard.path().join("ext_late_rar4");
    assert_eq!(
        universal_extract(&rar_path, &dest, Some("secret"), None, None, None).unwrap_err(),
        UNSUPPORTED_ENCRYPTED_RAR_MSG
    );
    assert!(!dest.exists());

    let test_resp = test_archive_inner(None, rar_str, Some("secret".into()))
        .expect("test_archive_inner returns structured TestArchiveResponse");
    assert!(!test_resp.success);
    assert!(!test_resp.is_ok);
    assert_eq!(test_resp.error.as_deref(), Some(UNSUPPORTED_ENCRYPTED_RAR_MSG));
}

#[test]
fn r3_pending_single_instance_atomic_queue_and_close_handshake() {
    let state = PendingSingleInstanceState::default();
    let cmd1 = StartupCommand {
        action: Some("quick-compress".into()),
        format: Some(".bay".into()),
        paths: vec!["D:\\one.txt".into()],
    };
    let cmd2 = StartupCommand {
        action: Some("quick-compress".into()),
        format: Some(".bay".into()),
        paths: vec!["D:\\two.txt".into()],
    };
    let cmd3 = StartupCommand {
        action: Some("quick-compress".into()),
        format: Some(".bay".into()),
        paths: vec!["D:\\three.txt".into()],
    };

    // Before window is ready, enqueue_or_dispatch queues and returns false
    assert!(!state.enqueue_or_dispatch("quick-compress", cmd1.clone()));
    assert!(!state.is_ready("quick-compress"));

    // begin_close refuses to close while pending items exist
    assert!(!state.begin_close("quick-compress"));
    assert!(!state.is_closing("quick-compress"));

    // consume drains queued items once, clears closing, and marks ready
    assert_eq!(state.consume("quick-compress"), vec![cmd1]);
    assert!(state.is_ready("quick-compress"));
    assert!(!state.is_closing("quick-compress"));
    // Subsequent consume does not replay
    assert!(state.consume("quick-compress").is_empty());

    // While ready and not closing, enqueue_or_dispatch returns true (direct dispatch)
    assert!(state.enqueue_or_dispatch("quick-compress", cmd2));

    // begin_close succeeds when queue is empty and transitions window to closing
    assert!(state.begin_close("quick-compress"));
    assert!(!state.is_ready("quick-compress"));
    assert!(state.is_closing("quick-compress"));

    // Enqueue arriving while closing queues rather than dispatching (returns false)
    assert!(!state.enqueue_or_dispatch("quick-compress", cmd3.clone()));

    // finish_destroyed clears closing/ready and returns true because cmd3 arrived while closing
    assert!(state.finish_destroyed("quick-compress"));
    assert!(!state.is_ready("quick-compress"));
    assert!(!state.is_closing("quick-compress"));

    // Recreated window consumes cmd3 once
    assert_eq!(state.consume("quick-compress"), vec![cmd3]);

    // Closing with no arriving commands yields finish_destroyed == false
    assert!(state.begin_close("quick-compress"));
    assert!(!state.finish_destroyed("quick-compress"));
}

struct CwdGuard(PathBuf);

impl CwdGuard {
    fn push(new_cwd: &Path) -> Self {
        let prev = std::env::current_dir().expect("read current_dir");
        std::env::set_current_dir(new_cwd).expect("set current_dir");
        Self(prev)
    }
}

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

#[test]
fn r3_quick_compress_relative_dot_and_dotdot_resolution() {
    let guard = TempDirGuard::new("r3_rel_dots");
    let dot_dir = guard.path().join("RealProjectDir");
    let child_dir = dot_dir.join("nested_sub");
    fs::create_dir_all(&child_dir).unwrap();
    fs::write(dot_dir.join("data.txt"), b"project data").unwrap();

    // 1. "<subpath>/.." resolves via canonicalize to "RealProjectDir" -> "<guard>/RealProjectDir.zip"
    let dotdot_arg = child_dir.join("..").to_string_lossy().to_string();
    let res_dotdot = quick_compress_targets_sync(None, ".zip", &[&dotdot_arg])
        .expect("quick_compress on <subpath>/..");
    assert!(res_dotdot.success);
    assert_eq!(
        Path::new(&res_dotdot.output_path),
        guard.path().join("RealProjectDir.zip")
    );
    assert!(!guard.path().join("extracted.zip").exists());
    assert!(!dot_dir.join("extracted.zip").exists());

    // 2. "." resolves via canonicalize to current directory name -> "<guard>/RealProjectDir (1).zip"
    {
        let _cwd = CwdGuard::push(&dot_dir);
        let res_dot =
            quick_compress_targets_sync(None, ".zip", &["."]).expect("quick_compress on '.'");
        assert!(res_dot.success);
        assert_eq!(
            Path::new(&res_dot.output_path),
            guard.path().join("RealProjectDir (1).zip")
        );
        assert!(!dot_dir.join("extracted.zip").exists());
        assert!(!guard.path().join("extracted.zip").exists());
    }
}
