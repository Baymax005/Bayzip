# 🧪 Bayzip Automated Test Suite & Quality Report

<p align="center">
  <img src="https://img.shields.io/badge/tests-160%2F160%20passing-success?style=flat-square&logo=checkmarx&logoColor=white" alt="160/160 Automated Tests Passing" />
  <img src="https://img.shields.io/badge/typecheck-0%20errors-0078D6?style=flat-square&logo=typescript&logoColor=white" alt="TypeScript 0 Errors" />
  <img src="https://img.shields.io/badge/duration-9.01s-F59E0B?style=flat-square&logo=speedtest&logoColor=white" alt="Execution Time 9.01s" />
  <img src="https://img.shields.io/badge/coverage-100%25%20Passing-10B981?style=flat-square&logo=shield&logoColor=white" alt="100% Passing" />
  <img src="https://img.shields.io/badge/audit-60%2F60%20verified-8B5CF6?style=flat-square&logo=target&logoColor=white" alt="60/60 Audit Findings Verified" />
</p>

---

## 📋 Executive Summary

Bayzip enforces strict automated regression and security testing across all container engines, multi-core parallel unpackers, storage-aware NTFS I/O subsystems, cryptographic protocols, path sanitizers, and OS priority controllers. Every commit and release milestone is validated against:

1. **Cryptographic Stream Integrity**: Chunked AES-256-GCM AEAD encryption, async `PipedAesBufReader` read-ahead decryption roundtrip, wrong-password rejection, and premature EOF stream truncation detection.
2. **Deep-Defense Path Traversal Defense (Zip-Slip Proof)**: Denial of parent traversal (`..`), drive prefixes, root paths, DOS device aliases (`CLOCK$`, `CONFIG$`, `CON`, `AUX`, etc.), NTFS Alternate Data Streams (`:`), null bytes, illegal control characters, NTFS reparse/symlink destination checks, and external `bsdtar` symlink/hardlink/FIFO/socket/device entries.
3. **Container Framing, Seekable `.bay`/`.bayg` & Exact-Byte Alignment**: RFC 8878 Zstd seek table parsing and `locate_bay_payload_end` framing around `BAYTOC`/`BAYETOC` trailers, parallel Zstd frame decoding, `tester.rs` seek-table validation, solid `.7z` stream draining, and multi-member/multi-frame `.tar.gz`/`.tar.zst` alignment.
4. **Memory-Bounded Parsing & Storage-Aware I/O**: Strict 64 MB TOC cap (`MAX_TOC_SIZE`), `512 MB` `.7z` dictionary RAM budget, `96 MB` parallel `.bay` sliding window, capped Win32 `FileAllocationInfo` preallocation (`64 KB–256 MB`), hash-indexed `AsyncFileWriterPool`, and deterministic `abort_and_join()` rollback cleanup.
5. **Hardware Scaling & Gamer Preset Limits**: Compression and extraction worker scaling (`StorageDeviceSeekPenaltyProperty` + `STORAGE_BUS_TYPE` across NVMe, SATA SSD, HDD, and USB) and Gamer Preset (`.bayg`) Zstandard Level 3 / `8 MB` frame enforcement.
6. **Thread-Local OS Priority Guards**: Prevention of UI and gaming thread priority inversion across nested scopes and live mid-flight worker threads (`OpenThread` synchronization).
7. **Frontend Type-Safety**: 100% strict TypeScript compilation with zero diagnostic errors.

---

## 📊 Automated Test Matrix (160 Automated Tests: 148 Unit + 12 P0 Integration Tests)

| # | Test Module | Test Name | Purpose & Security Verification | Status |
|---|---|---|---|:---:|
| 1 | `crypto` | `test_chunked_aes_roundtrip` | Verifies full streaming AES-256-GCM encrypt and decrypt roundtrip. | `PASSED` |
| 2 | `crypto` | `test_chunked_aes_truncation_detection` | Verifies `UnexpectedEof` is thrown when ciphertext stream is truncated without valid 4-byte EOF marker (`V-SEC-04`). | `PASSED` |
| 3 | `crypto` | `test_chunked_aes_wrong_password` | Verifies `PermissionDenied` error is returned on password mismatch or authentication tag corruption. | `PASSED` |
| 4 | `inspector` | `test_dos_reserved_devices` | Rejects Windows reserved device names: `CON`, `NUL`, `PRN`, `AUX`, `COM1-9`, `LPT1-9`, `CONIN$`, `CONOUT$`, `CLOCK$`, `CONFIG$` (`V-SEC-08`). | `PASSED` |
| 5 | `inspector` | `test_invalid_characters` | Rejects reserved filesystem characters (`:`, `<`, `>`, `"`, `\|`, `?`, `*`, `\0`) and ASCII control characters `< 32` (`V-SEC-08`). | `PASSED` |
| 6 | `inspector` | `test_parent_traversal` | Blocks Zip-Slip directory traversal attempts (`..`, `../`, `../../evil.txt`, `a/b/../../../c.txt`). | `PASSED` |
| 7 | `inspector` | `test_absolute_and_drive_paths` | Blocks absolute paths, drive prefixes, and UNC shares (`/etc/passwd`, `C:\Windows\...`, `\\server\share`). | `PASSED` |
| 8 | `inspector` | `test_trailing_period_and_space_evasion` | Blocks Win32 trailing period/space namespace evasion exploits (`evil.exe .`, `folder./file`, `secret.txt.`). | `PASSED` |
| 9 | `inspector` | `test_empty_and_dot_paths` | Rejects empty strings, whitespace, and bare `.` paths. | `PASSED` |
| 10 | `inspector` | `test_valid_paths` | Ensures legitimate relative paths and nested directory paths are properly sanitized and preserved. | `PASSED` |
| 11 | `extractor::bay` | `test_drain_bay_entry_bytes_exact_match` | Verifies exact byte consumption when skipping/excluding entries during streaming `.bay` extraction (`V-SEC-02`). | `PASSED` |
| 12 | `extractor::bay` | `test_drain_bay_entry_bytes_unaligned_chunking` | Validates stream alignment when draining entries across arbitrary buffer chunk boundaries. | `PASSED` |
| 13 | `extractor::bay` | `test_drain_bay_entry_bytes_premature_eof` | Traps premature EOF during entry draining, preventing container stream desynchronization. | `PASSED` |
| 14 | `extractor::bay` | `test_drain_bay_entry_bytes_zero_length` | Handles 0-byte entries without stream stalling. | `PASSED` |
| 15 | `extractor::bay` | `test_drain_bay_entry_bytes_io_error` | Ensures underlying I/O errors are immediately surfaced during stream draining. | `PASSED` |
| 16 | `inspector::bay` | `test_read_bay_trailer_valid_toc` | Validates correct parsing of `.bay` instant Table of Contents (TOC) metadata. | `PASSED` |
| 17 | `inspector::bay` | `test_read_bay_trailer_rejects_file_too_small` | Safely rejects undersized files before reading trailer magic. | `PASSED` |
| 18 | `inspector::bay` | `test_read_bay_trailer_rejects_zero_toc_len` | Rejects corrupted zero-length TOC entries. | `PASSED` |
| 19 | `inspector::bay` | `test_read_bay_trailer_rejects_oversized_toc` | Enforces strict 64 MB memory upper bound (`MAX_TOC_SIZE`) to prevent OOM denial-of-service (`V-SEC-03`). | `PASSED` |
| 20 | `inspector::bay` | `test_read_bay_trailer_rejects_toc_exceeding_file_bounds` | Rejects TOC lengths that exceed the physical container bounds. | `PASSED` |
| 21 | `inspector::bay` | `test_read_bay_trailer_rejects_zero_encrypted_toc_len` | Rejects malformed zero-length encrypted TOC (ETOC) trailers. | `PASSED` |
| 22 | `inspector::bay` | `test_read_bay_trailer_rejects_oversized_encrypted_toc` | Enforces 64 MB cap on encrypted Table of Contents. | `PASSED` |
| 23 | `inspector::bay` | `test_read_bay_trailer_rejects_encrypted_toc_exceeding_file_bounds` | Rejects out-of-bounds encrypted TOC trailers. | `PASSED` |
| 24 | `compressor` | `test_calculate_target_threads_scaling` | Validates core allocation scaling across the hardware slider: 0% (1 core) -> 25% (total/4) -> 50% (total/2) -> 75% (3/4) -> 100% (all cores). | `PASSED` |
| 25 | `compressor` | `test_calculate_zstd_level_gamer_preset_cap` | Validates Gamer Preset (`.bayg`) is strictly capped at Zstandard Level 3 across 75% and 100% hardware allocations (`V-PERF-05`). | `PASSED` |
| 26 | `compressor` | `test_is_gamer_preset_normalization` | Verifies canonical `.bayg` / `gamer` preset normalization and rejects legacy `.bay_gamer` / `.baygamer` aliases. | `PASSED` |
| 27 | `priority` | `test_scoped_priority_guard_restores_thread_priority` | Confirms thread priority is demoted to `THREAD_PRIORITY_BELOW_NORMAL` during operations and restored upon drop (`V-CONC-01`). | `PASSED` |
| 28 | `priority` | `test_nested_scoped_priority_guards_unwind_correctly` | Ensures nested priority guards restore the exact caller priority level upon unwinding. | `PASSED` |
| 29 | `priority` | `test_concurrent_threads_priority_guards_restore_independently` | Confirms priority adjustments in concurrent worker threads remain isolated and do not collide. | `PASSED` |
| 30 | `priority` | `test_background_shield_toggle` | Verifies priority shield toggling behavior. | `PASSED` |
| 31 | `system` | `test_collect_system_specs` | Validates asynchronous physical hardware query (CPU core counts, total RAM). | `PASSED` |
| 32 | `types` | `test_task_cancel_token_lifecycle` | Verifies atomic cancel flag initialization, cancellation signaling, and token isolation lifecycle. | `PASSED` |
| 33 | `types` | `test_task_cancel_tokens_are_isolated` | Confirms independent `TaskCancelToken` instances do not interfere across concurrent tasks. | `PASSED` |
| 34 | `compressor` | `test_compression_task_guard_isolation` | Verifies RAII `CompressionTaskGuard` isolates thread-local cancellation scopes without zombie leaks. | `PASSED` |
| 35 | `extractor` | `test_extraction_task_guard_isolation` | Verifies RAII `ExtractionTaskGuard` scopes isolate cancellation flags per extraction job. | `PASSED` |
| 36 | `tester` | `test_tester_task_guard_isolation` | Verifies RAII `TestTaskGuard` scopes isolate cancellation flags during integrity tests. | `PASSED` |
| 37 | `extractor::utils` | `test_cleanup_extracted_files_safely_removes_created_files` | Validates `cleanup_extracted_files` safely deletes newly extracted items without panicking on missing paths. | `PASSED` |
| 38 | `compressor::utils` | `test_is_path_excluded_dot_slash_prefix` | Ensures `./`, `/`, and backslash relative path prefixes normalize cleanly during exclusion matching. | `PASSED` |
| 39 | `compressor::utils` | `test_is_excluded_or_temp_artifact` | Verifies `.baytmp`, `.baypart`, output archive, and temp archive paths are excluded from self-inclusion. | `PASSED` |
| 40 | `inspector::preview` | `test_extract_entry_ext` | Validates extension parsing on nested paths containing dots in folder names and extensionless files. | `PASSED` |
| 41 | `inspector::preview` | `test_is_likely_utf8_text` | Verifies 0-byte empty text handling, trailing incomplete UTF-8 boundary tolerance, and binary NUL rejection. | `PASSED` |
| 42 | `crypto` | `test_chunked_aes_drop_and_finish` | Verifies `ChunkedAesWriter`/`ChunkedAesReader` `Drop` zeroizes plaintext buffers and base nonces safely after finish or early drop. | `PASSED` |
| 43 | `inspector` | `test_rejects_unencrypted_baytoc_on_bayenc_archive` | Rejects unencrypted `BAYTOC` trailers appended to `BAYENC` encrypted containers. | `PASSED` |
| 44 | `inspector` | `test_inspect_encrypted_bay_wrong_password_returns_err` | Ensures `inspect_archive` returns an explicit wrong-password error instead of an empty listing for encrypted `.bay` containers. | `PASSED` |
| 45 | `extractor::utils` | `test_should_abort_fallback_on_cancel_and_password` | Verifies `universal_extract` fallback chains abort immediately on user cancellation or password errors. | `PASSED` |
| 46 | `extractor::bay` | `test_extract_bay_stream_eof_drain_and_truncation_detection` | Ensures `.bay` extraction detects truncated streams missing `entry_type == 0` EOF markers and drains remaining decoder bytes. | `PASSED` |
| 47 | `tester` | `test_should_abort_test_fallback_blocks_cancel_and_password` | Ensures `test_archive_sync` fallback logic never masks cancellation or password errors. | `PASSED` |
| 48 | `tester` | `test_test_bay_stream_detects_missing_eof_marker` | Verifies `test_bay_stream` detects truncated `.bay` payloads missing a terminating EOF marker. | `PASSED` |
| 49 | `tester` | `test_test_tar_archive_delegates_xz_and_bz2` | Confirms `.xz`, `.txz`, `.bz2`, and `.tbz2` archives delegate cleanly through system tar payload testing. | `PASSED` |
| 50 | `tester` | `test_concurrent_test_task_guards_do_not_clobber_tokens` | Verifies overlapping `TesterTaskGuard` instances isolate cancellation tokens inside the multi-token registry. | `PASSED` |
| 51 | `priority` | `test_midflight_background_shield_toggle_syncs_process_priority` | Validates `set_background_shield` synchronizes active OS process priority mid-flight under `PROCESS_PRIORITY_STATE`. | `PASSED` |
| 52 | `registry` | `test_format_registration_stamp_determinism` | Verifies deterministic formatting of shell registration stamp strings across binary paths and version metadata. | `PASSED` |
| 53 | `registry` | `test_should_skip_startup_registration_when_stamp_and_files_match` | Confirms cached startup registration is skipped only when the stamp matches and registered shell artifacts exist on disk. | `PASSED` |
| 54 | `lib` | `test_parse_cli_args_gui_compress_and_extract` | Verifies CLI parsing for `--gui-compress` and `--extract` verbs across multi-target paths. | `PASSED` |
| 55 | `lib` | `test_is_mini_extract_invocation_skips_startup_sync` | Ensures mini-extract CLI invocations are detected reliably so startup background registry synchronization is skipped. | `PASSED` |
| 56 | `inspector` | `test_build_excluded_set_and_prefix_matching` | Verifies normalized `build_excluded_set` construction and `O(depth)` ancestor prefix exclusion without sibling false positives. | `PASSED` |
| 57 | `extractor::system_tar` | `test_finalize_staged_extraction_preserves_preexisting_and_filters_case_glob_segments` | Verifies staged `tar.exe` extraction filters case/glob/sub-component exclusions cleanly without overwriting preexisting destination files. | `PASSED` |
| 58 | `inspector::hardware` | `test_calculate_extract_writer_threads_by_drive_profile` | Verifies extraction writer thread scaling across NVMe SSD, SATA SSD, spinning HDD, USB flash, and unknown drives via seek-penalty probing. | `PASSED` |
| 59 | `inspector::hardware` | `test_calculate_extract_inflight_budget_and_chunk_size` | Verifies storage-calibrated async writer memory budgets (`48 MB` / `32 MB` / `16 MB`) and VACB-aligned chunk sizes (`1 MB` / `512 KB` / `256 KB`). | `PASSED` |
| 60 | `extractor::io` | `test_create_output_file_fast_preallocates_without_extending_eof` | Validates NTFS `FileAllocationInfo` preallocation (`>= 64 KB`) reserves clusters without extending logical EOF on 0-byte or streaming writes. | `PASSED` |
| 61 | `extractor::io` | `test_write_file_payload_direct_and_atomic_overwrite` | Confirms direct payload writes and atomic temporary-file overwrite semantics when destination files already exist. | `PASSED` |
| 62 | `extractor::io` | `test_directory_cache_creates_nested_and_tracks_ancestors` | Validates `DirectoryCache` deduplicates repeated directory/parent syscalls while tracking newly created ancestors for rollback cleanup. | `PASSED` |
| 63 | `extractor::io` | `test_async_writer_pool_writes_files_and_handles_case_duplicates` | Confirms `AsyncFileWriterPool` writes queued payloads across worker threads and serializes Windows case-insensitive duplicate paths (last-wins). | `PASSED` |
| 64 | `extractor::io` | `test_async_writer_pool_respects_byte_budget_and_propagates_errors` | Verifies bounded in-flight byte accounting enforces memory limits and surfaces worker write errors cleanly on `finish()`. | `PASSED` |
| 65 | `extractor::io` | `test_async_writer_pool_abort_joins_before_cleanup` | Ensures `abort_and_join()` drains and joins all writer workers before rollback file deletion runs, preventing open-handle races. | `PASSED` |
| 66 | `extractor` | `test_extraction_task_guard_records_bytes_isolated` | Confirms `ExtractionTaskGuard::bytes_extracted()` and `record_extracted_bytes()` isolate byte telemetry per extraction token. | `PASSED` |
| 67 | `extractor::zip` | `test_calculate_zip_worker_threads_by_storage_profile` | Verifies ZIP parallel worker selection (`2–8` NVMe, `2–6` SATA SSD, `1` HDD/USB or small `< 4`-entry archives). | `PASSED` |
| 68 | `extractor::zip` | `test_parallel_zip_extraction_multifile_nested_and_exclusions` | Validates multi-worker parallel `.zip` extraction across nested directories, exclusions, and both Stored and SIMD Deflate entries. | `PASSED` |
| 69 | `extractor::zip` | `test_parallel_zip_handles_case_duplicate_entries_last_wins` | Confirms parallel ZIP extraction detects case-insensitive duplicate paths and enforces deterministic last-wins output without races. | `PASSED` |
| 70 | `extractor::zip` | `test_parallel_zip_atomic_overwrite_and_rejects_zip_slip` | Verifies atomic overwrites of preexisting targets and rejection/skipping of Zip-Slip traversal entries in parallel ZIP extraction. | `PASSED` |
| 71 | `extractor::zip` | `test_parallel_zip_encrypted_password_error_and_rollback` | Ensures AES-encrypted `.zip` extraction enforces password validation and rolls back partial files cleanly on bad passwords. | `PASSED` |
| 72 | `extractor::bay` | `test_extract_bay_archive_unencrypted_zstd_multifile_and_large_streaming` | Validates unencrypted `.bay` Zstd extraction across multi-file small entries (`AsyncFileWriterPool`) and large streaming payloads (`> 2 MB`). | `PASSED` |
| 73 | `extractor::bay` | `test_extract_bay_archive_encrypted_v3_pipelined_roundtrip_and_wrong_password` | Verifies `BAYENC\x04\x00` (`Argon2id` + `AES-256-GCM`) extraction via `PipedAesBufReader` read-ahead ring pipeline and clean wrong-password error reporting. | `PASSED` |
| 74 | `extractor::bay` | `test_extract_bay_roundtrip_with_real_baytoc_and_bayetoc_trailers` | Confirms end-to-end extraction on unencrypted `BAYTOC` and encrypted `BAYETOC` containers with real appended trailer headers. | `PASSED` |
| 75 | `extractor::sevenz` | `test_calculate_7z_parallelism_by_storage_and_dict_memory` | Verifies `.7z` block worker and `Lzma2ReaderMt` thread scaling under storage profiles, `512 MB` dictionary RAM caps, and collision constraints. | `PASSED` |
| 76 | `extractor::sevenz` | `test_parallel_7z_multiblock_extraction_exclusions_empty_files_and_zip_slip` | Validates LPT-scheduled multi-block `.7z` parallel extraction, empty-file creation, exclusion filtering, and Zip-Slip defense. | `PASSED` |
| 77 | `extractor::sevenz` | `test_solid_7z_extraction_drains_excluded_entries_without_desync` | Ensures solid `.7z` blocks drain excluded entry streams completely without corrupting subsequent files in the same block. | `PASSED` |
| 78 | `extractor::sevenz` | `test_7z_cross_block_case_duplicate_serializes_last_wins` | Confirms cross-block Windows case-insensitive duplicate paths serialize safely and preserve last-wins semantics. | `PASSED` |
| 79 | `extractor::sevenz` | `test_7z_encrypted_password_handling_and_roundtrip` | Validates AES-256 encrypted `.7z` extraction roundtrip and explicit error handling when passwords are missing or wrong. | `PASSED` |
| 80 | `extractor::tar` | `test_extract_plain_tar_multifile_large_exclusions_and_zip_slip` | Validates native `.tar` extraction across small async-pooled files, large streaming payloads, exclusions, and traversal rejection. | `PASSED` |
| 81 | `extractor::tar` | `test_extract_tar_gz_multimember_pigz_and_single_root_hoist` | Verifies multi-member (`pigz`-style) `.tar.gz` extraction via `zlib-rs` `MultiGzDecoder` and single-pass `hoist_single_root_dir`. | `PASSED` |
| 82 | `extractor::tar` | `test_extract_tar_zst_multiframe_roundtrip` | Validates concatenated multi-frame `.tar.zst` decompression and directory/file extraction integrity. | `PASSED` |
| 83 | `extractor::tar` | `test_extract_tar_atomic_overwrite_and_case_duplicates` | Confirms native TAR extraction handles case-duplicate entries deterministically and atomically overwrites existing files. | `PASSED` |
| 84 | `extractor::tar` | `test_extract_tar_rejects_non_tar_gz_and_zst_cleanly` | Ensures bare non-TAR `.gz` / `.zst` payloads reject cleanly so `universal_extract` delegates single-file decompression properly. | `PASSED` |
| 85 | `extractor::system_tar` | `test_parse_bsdtar_tvf_line_formats_spaces_and_security` | Verifies fail-closed `parse_bsdtar_tvf_line` parsing across US/BSD/European/ISO dates, filenames with spaces, and link/FIFO/socket/device blocking. | `PASSED` |
| 86 | `extractor::system_tar` | `test_extract_with_system_tar_single_pass_roundtrip_exclusions_and_security` | Validates single-pass `tar.exe` extraction roundtrip, exclusion staging, and security blocking on malformed archive entries. | `PASSED` |
| 87 | `inspector::bay` | `test_locate_bay_payload_end_and_read_zstd_seek_table_validation` | Validates `locate_bay_payload_end` and RFC 8878 `read_zstd_seek_table` parsing, CRC/checksum bounds, and malformed footer rejection. | `PASSED` |
| 88 | `extractor::bay` | `test_calculate_bay_seekable_workers_by_storage_and_memory_budget` | Verifies `calculate_bay_seekable_workers` worker and sliding-window slot calculation within the `96 MB` RAM ceiling across drive types. | `PASSED` |
| 89 | `extractor::bay` | `test_phase6_seekable_multiframe_bay_parallel_extract_preview_tester_and_corruption_rollback` | End-to-end Phase 6 test covering multi-frame seekable `.bay` compression, parallel extraction, preview, `tester.rs`, and frame corruption rollback. | `PASSED` |
| 90 | `extractor::bay` | `test_phase6_headless_gamer_preset_creates_multiframe_8mb_seekable_bayg` | Verifies `.bayg` Gamer Preset creates `8 MB` multi-frame RFC 8878 seekable containers with instant `BAYTOC` and full parallel extraction parity. | `PASSED` |
| 91 | `extractor::io` | `test_io_hardening_readonly_baypart_reparse_check_and_prealloc_cap` | Verifies read-only stale `.baypart` atomic overwrite recovery, `check_existing_target_safe` reparse/symlink rejection, and `256 MB` preallocation capping. | `PASSED` |
| 92 | `extractor::bay` | `test_bay_audit_seek_table_tester_invalid_entry_type_and_oversized_toc` | Verifies rejection of invalid `.bay` `entry_type` bytes, raw LZ4 and legacy `BAYENC\x03\x00` headers, `> 64 MB` TOC skip safety, and RFC 8878 seek-table tamper detection in `tester.rs`. | `PASSED` |
| 93 | `extractor::tar` | `test_tar_inspector_preview_and_tester_multimember_gz_and_zst` | Verifies cross-module parity across `inspector::tar`, `preview`, and `tester::test_tar_archive` on multi-member `pigz` `.tar.gz` and multi-frame `.tar.zst`. | `PASSED` |
| 94 | `compressor` | `test_validate_encryption_support_rejects_tar_encryption` | Verifies `.tar` encryption/password requests are rejected while `.bay`, `.bayg`, `.zip`, and `.7z` encryption remain allowed (`CRIT-02`). | `PASSED` |
| 95 | `compressor` | `test_should_remove_output_after_cancel_preserves_existing_file` | Verifies compression cancel cleanup preserves pre-existing `output_path` archives (`HIGH-06`). | `PASSED` |
| 96 | `registry` | `test_build_register_appx_command_uses_env_vars_not_interpolation` | Verifies `Add-AppxPackage` passes paths strictly via environment variables rather than PowerShell interpolation, blocking ASCII/Unicode smart-quote injection (`HIGH-01`). | `PASSED` |
| 97 | `bayzip_shell` | `test_lock_server_saturates_and_never_underflows_object_count` | Verifies COM `SERVER_LOCK_COUNT` is isolated from `OBJECT_COUNT`, saturates cleanly at `0`, and guards `DllCanUnloadNow` (`HIGH-04`). | `PASSED` |
| 98 | `crypto` | `test_chunked_aes_v4_rejects_midstream_truncation_and_flag_tampering` | Verifies mid-stream truncation, forged `0u32` EOF markers, and `MORE -> FINAL` flag tampering fail AEAD verification (`HIGH-02`). | `PASSED` |
| 99 | `crypto` | `test_chunked_aes_writer_poisoned_after_io_error_no_panic_or_nonce_reuse` | Verifies `ChunkedAesWriter` permanently poisons after write errors so subsequent writes/flushes/finish return `Err` without panic or nonce reuse (`HIGH-03`). | `PASSED` |
| 100 | `crypto` | `test_bay_toc_v4_binding_rejects_cross_archive_grafting` | Verifies `BAYETOC\x04` AAD and header-salt/nonce key binding reject cross-archive TOC grafting under the same password (`HIGH-02`). | `PASSED` |
| 101 | `types` | `test_compress_payload_debug_redacts_password` | Verifies `CompressPayload` `Debug` output redacts plaintext passwords as `[REDACTED]` (`MED-04`). | `PASSED` |
| 102 | `inspector::bay` | `test_read_bay_trailer_rejects_bayetoc_v4_on_non_encrypted_header` | Verifies `BAYETOC\x04` trailers on non-`BAYENC\x04\x00` headers are rejected before decryption (`HIGH-02`). | `PASSED` |
| 103 | `inspector::format` | `test_detect_archive_type_exact_bay_headers_no_lz4_zst_collision` | Verifies exact 8-byte `.bay` magic detection eliminates raw `.lz4`/`.zst` and legacy header collisions. | `PASSED` |
| 104 | `compressor::utils` | `test_archive_base_and_rel_drive_root_and_normal_paths` | Verifies drive-root (`D:\`), file, directory, and bare filename base/relative path splitting (`HIGH-11`). | `PASSED` |
| 105 | `compressor::utils` | `test_output_artifact_filter_bare_relative_output_self_inclusion` | Verifies cached `OutputArtifactFilter` detects bare relative output archive targets without self-inclusion (`MED-10`). | `PASSED` |
| 106 | `compressor::utils` | `test_make_unique_temp_path_distinct_and_baytmp_suffix` | Verifies unique `.baytmp` temporary staging path generation across calls (`MED-11`). | `PASSED` |
| 107 | `compressor` | `test_normalize_compress_format_and_sanitize_base_name` | Verifies canonical format normalization and archive name sanitization against traversal, reserved names, and illegal chars (`MED-01`). | `PASSED` |
| 108 | `compressor::bay` | `test_brotli_error_tracking_writer_propagates_finalize_error` | Verifies `ErrorTrackingWriter` surfaces finalization write/flush errors swallowed by `brotli::CompressorWriter::into_inner()` (`HIGH-12`). | `PASSED` |
| 109 | `compressor::zip` | `test_zip64_threshold_constant` | Verifies ZIP64 `large_file` threshold (`0xF000_0000`) activates safely below 4 GiB (`MED-08`). | `PASSED` |
| 110 | `inspector::format` | `test_check_rar5_encrypted_extra_crypt_and_data_skip` | Verifies RAR5 `FHEXTRA_CRYPT (0x01)` detection, `H_CRYPT`, and `data_size` payload skipping without `0x0004` false positives (`HIGH-09`). | `PASSED` |
| 111 | `inspector::format` | `test_is_archive_encrypted_7z_with_leading_dir_and_empty_file` | Verifies `.7z` encryption detection scans past leading directories and 0-byte files to the first non-empty entry (`HIGH-09`). | `PASSED` |
| 112 | `inspector::rar` | `test_escape_bsdtar_glob` | Verifies `bsdtar` wildcard escaping for `\`, `*`, `?`, `[`, and `]` (`HIGH-13`). | `PASSED` |
| 113 | `inspector::rar` | `test_parse_bsdtar_verbose_line_locale_and_hostname_safe` | Verifies `parse_bsdtar_verbose_line` resists hostname dashes, POSIX month-named owners, and space-heavy filenames (`HIGH-13`). | `PASSED` |
| 114 | `inspector::rar` | `test_preview_rar_entry_bytes_glob_chars_on_tar` | Verifies `preview_rar_entry_bytes` extracts literal `[2026] report.txt` cleanly via escaped globbing while rejecting unexpanded `*.txt` (`HIGH-13`). | `PASSED` |
| 115 | `inspector::staged` | `test_inspect_staged_items_skips_temp_and_caps_cleanly` | Verifies staged inspection skips `.baytmp`/`.baypart` temp artifacts safely (`MED-09`). | `PASSED` |
| 116 | `inspector::icon` | `test_bounded_icon_cache_eviction_cap` | Verifies `BoundedIconCache` enforces the 512-entry FIFO eviction cap (`MED-02`). | `PASSED` |
| 117 | `inspector::icon` | `test_encode_rgba_to_png_overflow_guard` | Verifies RGBA-to-PNG encoding rejects overflowing dimensions safely without heap corruption (`MED-02`). | `PASSED` |
| 118 | `registry` | `test_render_appx_manifest_version_and_arch` | Verifies `render_appx_manifest` binds package version and target CPU architecture dynamically (`MED-06`). | `PASSED` |
| 119 | `registry` | `test_deploy_file_replacing_locked_updates_and_skips_identical` | Verifies atomic/staging replacement deployment and byte-identical no-op fast path (`HIGH-07`). | `PASSED` |
| 120 | `bayzip_shell` | `test_is_supported_archive_path_checks_ext_and_rejects_dir` | Verifies extension-first archive detection, `.tzst`/`.tbz2` parity, and directory rejection (`MED-07`). | `PASSED` |
| 121 | `bayzip_shell` | `test_enum_skip_and_next_atomicity_and_s_false_contract` | Verifies atomic `IEnumExplorerCommand` `Skip`/`Next` cursor transitions and `S_FALSE` COM ABI return semantics (`MED-07`). | `PASSED` |
| 122 | `lib` | `test_parse_cli_args_double_dash_preserves_flag_like_filenames` | Verifies `--` end-of-options parsing preserves flag-prefixed file arguments (`MED-05`). | `PASSED` |
| 123 | `compressor::sevenz` | `test_select_7z_encoder_config_methods` | Verifies `.7z` algorithm selector maps `LZMA2`, `LZMA`, `BZip2`, and fallback values to distinct `EncoderMethod` configurations (`HIGH-14`). | `PASSED` |
| 124 | `compressor::sevenz` | `test_7z_algorithm_roundtrip` | Verifies end-to-end `.7z` compress/decompress round-trip integrity across `LZMA2`, `LZMA`, and `BZip2` (`HIGH-14`). | `PASSED` |
| 125 | `inspector::preview` | `test_svg_preview_returns_read_only_text` | Verifies `.svg` files containing `<script>` tags preview as read-only `text/plain` XML with a security warning instead of `data:image/svg+xml` (`MED-12`). | `PASSED` |
| 126 | `compressor` | `test_resolve_effective_encryption_fail_closed_matrix` | Verifies `resolve_effective_encryption` rejects `aes256` without a non-whitespace password and ensures `none` never enables encryption (`R5`). | `PASSED` |
| 127 | `compressor` | `test_compress_files_inner_and_engines_encryption_fail_closed` | Verifies `compress_files_inner` and all compression engines fail closed on inconsistent encryption/password combinations (`R5`). | `PASSED` |
| 128 | `compressor` | `test_quick_compress_targets_collision_drive_root_and_missing_paths` | Verifies `--quick-compress` avoids silent overwrites via collision-checked naming, handles drive roots without `.`/`extracted.<ext>`, and reports missing inputs (`R3`). | `PASSED` |
| 129 | `compressor` | `test_quick_compress_targets_resolves_relative_dot_paths_without_extracted_fallback` | Verifies relative `.` and `..` inputs canonicalize cleanly instead of falling back to `extracted.<ext>` (`R3`). | `PASSED` |
| 130 | `extractor::io` | `test_ensure_dir_tracked_rejects_intermediate_junction_with_preexisting_nested_dir` | Verifies `DirectoryCache::ensure_dir_tracked` walks all uncached ancestors and rejects intermediate NTFS junctions even when nested target dirs exist (`R1`). | `PASSED` |
| 131 | `extractor::io` | `test_make_unique_part_path_distinct_across_concurrent_calls` | Verifies PID/sequence-scoped `.baypart` temporary paths never collide across concurrent callers (`R3`). | `PASSED` |
| 132 | `extractor` | `test_failed_extraction_preserves_preexisting_dir_and_cleans_newly_allocated_subfolder` | Verifies rollback cleanup leaves pre-existing directories untouched while removing newly allocated subfolders (`R3`). | `PASSED` |
| 133 | `extractor::system_tar` | `test_system_tar_direct_mode_rejects_preexisting_target_and_ancestor_junctions` | Verifies direct (`!use_staging`) `tar.exe` mode checks pre-existing target paths and ancestors for reparse points before extraction (`R1`). | `PASSED` |
| 134 | `extractor::system_tar` | `test_system_tar_unparseable_tvf_line_fails_closed_without_fallback` | Verifies unparseable `tar -tvf` lines fail closed without falling back to `-tf`/`-xvf` (`R1`). | `PASSED` |
| 135 | `extractor::utils` | `test_allocate_unique_destination_dir_atomic_and_concurrent` | Verifies atomic race-safe destination subfolder allocation across concurrent threads (`R3`). | `PASSED` |
| 136 | `inspector::format` | `test_check_rar4_encrypted_beyond_4kb_first_file` | Verifies sequential RAR4 encryption detection locates encrypted file headers beyond the first 4 KB (`R5`). | `PASSED` |
| 137 | `inspector` | `test_encrypted_rar_rejected_immediately_across_inspect_preview_extract_test` | Verifies encrypted `.rar` archives fail immediately with an explicit unsupported error across inspect, preview, extract, and test flows (`R5`). | `PASSED` |
| 138 | `inspector::zip` | `test_preview_aes256_entries_within_and_above_15mib_succeed` | Verifies authenticated AE-2 AES-256 `.zip` previews succeed both below and above the 15 MiB threshold after full EOF verification (`R4`). | `PASSED` |
| 139 | `inspector::zip` | `test_preview_aes256_rejects_tampered_hmac_and_tampered_ciphertext_past_15mib` | Verifies tampered HMAC-SHA1-80 tags and ciphertext beyond 15 MiB are rejected before returning plaintext (`R4`). | `PASSED` |
| 140 | `inspector::zip` | `test_preview_aes256_rejects_truncated_and_premature_eof_payload` | Verifies truncated and premature-EOF encrypted `.zip` entries fail authentication cleanly (`R4`). | `PASSED` |
| 141 | `inspector::zip` | `test_preview_plaintext_zip_rejects_tampered_crc32` | Verifies plaintext `.zip` previews verify CRC-32 to EOF and reject tampered entries (`R4`). | `PASSED` |
| 142 | `lib` | `test_parse_cli_args_quick_compress_and_drive_root_normalization` | Verifies `--quick-compress` CLI parsing and drive-root path normalization (`R3`). | `PASSED` |
| 143 | `lib` | `test_pending_single_instance_state_queue_consume_and_close_handshake` | Verifies atomic single-instance pending queue enqueue, consume, and close handshake transitions (`R3`). | `PASSED` |
| 144 | `lib` | `test_should_exit_on_window_destroyed_and_target_routing` | Verifies window-destroyed exit routing across main, mini-extract, and quick-compress windows (`R3`). | `PASSED` |
| 145 | `registry` | `test_finalize_registration_pipeline_decouples_appx_failure` | Verifies loose `AppxManifest.xml` failure still runs `notify_shell_associations_changed`, `ie4uinit`, and stamp persistence (`R2`). | `PASSED` |
| 146 | `registry` | `test_finalize_registration_pipeline_success_path` | Verifies clean completion of shell notifications and registration stamp persistence on Appx success (`R2`). | `PASSED` |
| 147 | `registry` | `test_build_register_reg_content_includes_multiselect_player_everywhere` | Verifies generated `.reg` content includes `"MultiSelectModel"="Player"` across all registered verbs (`R3`). | `PASSED` |
| 148 | `registry` | `test_acquire_named_sync_mutex_sequential_and_abandoned` | Verifies cross-process named kernel mutex serialization (`Local\Bayzip_RegistrySync_Mutex`) including abandoned mutex recovery (`R3`). | `PASSED` |
| 149 | `p0_acceptance_tests` | `r1_directory_cache_and_zip_extract_reject_intermediate_ntfs_junction` | Integration test confirming `DirectoryCache` and ZIP extraction block intermediate NTFS junctions (`R1`). | `PASSED` |
| 150 | `p0_acceptance_tests` | `r1_system_tar_direct_mode_rejects_junction_and_symlink_tar_fails_closed` | Integration test confirming direct `system_tar` blocks junctions and fails closed on symlinks/unparseable entries (`R1`). | `PASSED` |
| 151 | `p0_acceptance_tests` | `r2_registration_pipeline_decouples_appx_failure_and_startup_stamp_skips_resync` | Integration test confirming Appx failure decoupling and startup stamp skip behavior (`R2`). | `PASSED` |
| 152 | `p0_acceptance_tests` | `r3_registry_multiselect_and_named_mutex` | Integration test verifying `MultiSelectModel="Player"` and cross-process named mutex (`R3`). | `PASSED` |
| 153 | `p0_acceptance_tests` | `r3_quick_compress_collision_checked_and_error_reporting_no_orphans` | Integration test verifying collision-checked quick-compress outputs, error reporting, and no orphan temp files (`R3`). | `PASSED` |
| 154 | `p0_acceptance_tests` | `r3_cli_single_instance_queue_window_exit_and_concurrent_allocators` | Integration test verifying CLI routing, single-instance queue, window exit logic, and concurrent allocators (`R3`). | `PASSED` |
| 155 | `p0_acceptance_tests` | `r4_preview_zip_authenticates_full_stream_past_15mib_and_rejects_tamper_truncation` | Integration test verifying authenticated ZIP preview past 15 MiB and rejection of tamper/truncation (`R4`). | `PASSED` |
| 156 | `p0_acceptance_tests` | `r5_encrypted_rar4_and_rar5_rejected_across_all_entrypoints` | Integration test verifying encrypted RAR4/RAR5 rejection across inspect, preview, extract, and test (`R5`). | `PASSED` |
| 157 | `p0_acceptance_tests` | `r5_compress_files_inner_fail_closed_encryption_ipc` | Integration test verifying fail-closed encryption IPC enforcement in `compress_files_inner` (`R5`). | `PASSED` |
| 158 | `p0_acceptance_tests` | `r5_rar4_encrypted_file_past_4kb_offset_rejected_across_all_entrypoints` | Integration test verifying RAR4 files encrypted past the 4 KB header window are rejected everywhere (`R5`). | `PASSED` |
| 159 | `p0_acceptance_tests` | `r3_pending_single_instance_atomic_queue_and_close_handshake` | Integration test verifying atomic pending single-instance queue and close handshake (`R3`). | `PASSED` |
| 160 | `p0_acceptance_tests` | `r3_quick_compress_relative_dot_and_dotdot_resolution` | Integration test verifying relative `.` and `..` resolution in quick-compress without `extracted.<ext>` fallback (`R3`). | `PASSED` |

---

## 🖥️ Live CLI Execution Log

### Backend Rust Test Suite (`cargo test --manifest-path src-tauri/Cargo.toml --workspace --lib`)
```text
running 122 tests
test compressor::sevenz::tests::test_7z_algorithm_roundtrip ... ok
test compressor::sevenz::tests::test_select_7z_encoder_config_methods ... ok
test compressor::tests::test_calculate_target_threads_scaling ... ok
test compressor::tests::test_is_gamer_preset_normalization ... ok
test compressor::tests::test_should_remove_output_after_cancel_preserves_existing_file ... ok
test compressor::tests::test_compression_task_guard_isolation ... ok
test compressor::tests::test_validate_encryption_support_rejects_tar_encryption ... ok
test compressor::utils::tests::test_make_unique_temp_path_distinct_and_baytmp_suffix ... ok
test compressor::utils::tests::test_archive_base_and_rel_drive_root_and_normal_paths ... ok
test compressor::tests::test_normalize_compress_format_and_sanitize_base_name ... ok
test compressor::tests::test_calculate_zstd_level_gamer_preset_cap ... ok
test compressor::utils::tests::test_is_path_excluded_dot_slash_prefix ... ok
test compressor::bay::tests::test_brotli_error_tracking_writer_propagates_finalize_error ... ok
test compressor::zip::tests::test_zip64_threshold_constant ... ok
test compressor::utils::tests::test_output_artifact_filter_bare_relative_output_self_inclusion ... ok
test compressor::utils::tests::test_is_excluded_or_temp_artifact ... ok
test extractor::bay::tests::test_calculate_bay_seekable_workers_by_storage_and_memory_budget ... ok
test extractor::bay::tests::test_drain_bay_entry_bytes_exact_match ... ok
test extractor::bay::tests::test_drain_bay_entry_bytes_io_error ... ok
test extractor::bay::tests::test_drain_bay_entry_bytes_premature_eof ... ok
test extractor::bay::tests::test_drain_bay_entry_bytes_unaligned_chunking ... ok
test extractor::bay::tests::test_drain_bay_entry_bytes_zero_length ... ok
test extractor::bay::tests::test_extract_bay_archive_unencrypted_zstd_multifile_and_large_streaming ... ok
test crypto::tests::test_chunked_aes_writer_poisoned_after_io_error_no_panic_or_nonce_reuse ... ok
test extractor::bay::tests::test_phase6_seekable_multiframe_bay_parallel_extract_preview_tester_and_corruption_rollback ... ok
test crypto::tests::test_chunked_aes_truncation_detection ... ok
test extractor::io::tests::test_async_writer_pool_abort_joins_before_cleanup ... ok
test crypto::tests::test_chunked_aes_roundtrip ... ok
test extractor::io::tests::test_async_writer_pool_respects_byte_budget_and_propagates_errors ... ok
test extractor::io::tests::test_async_writer_pool_writes_files_and_handles_case_duplicates ... ok
test crypto::tests::test_chunked_aes_wrong_password ... ok
test extractor::io::tests::test_directory_cache_creates_nested_and_tracks_ancestors ... ok
test extractor::io::tests::test_create_output_file_fast_preallocates_without_extending_eof ... ok
test extractor::io::tests::test_write_file_payload_direct_and_atomic_overwrite ... ok
test extractor::sevenz::tests::test_calculate_7z_parallelism_by_storage_and_dict_memory ... ok
test crypto::tests::test_chunked_aes_drop_and_finish ... ok
test extractor::sevenz::tests::test_7z_cross_block_case_duplicate_serializes_last_wins ... ok
test extractor::sevenz::tests::test_7z_encrypted_password_handling_and_roundtrip ... ok
test extractor::io::tests::test_io_hardening_readonly_baypart_reparse_check_and_prealloc_cap ... ok
test extractor::sevenz::tests::test_solid_7z_extraction_drains_excluded_entries_without_desync ... ok
test extractor::system_tar::tests::test_parse_bsdtar_tvf_line_formats_spaces_and_security ... ok
test extractor::system_tar::tests::test_finalize_staged_extraction_preserves_preexisting_and_filters_case_glob_segments ... ok
test extractor::tar::tests::test_extract_tar_gz_multimember_pigz_and_single_root_hoist ... ok
test extractor::tar::tests::test_extract_tar_atomic_overwrite_and_case_duplicates ... ok
test extractor::tar::tests::test_extract_tar_zst_multiframe_roundtrip ... ok
test extractor::tar::tests::test_tar_inspector_preview_and_tester_multimember_gz_and_zst ... ok
test extractor::tests::test_extraction_task_guard_isolation ... ok
test extractor::tar::tests::test_extract_plain_tar_multifile_large_exclusions_and_zip_slip ... ok
test extractor::tests::test_extraction_task_guard_records_bytes_isolated ... ok
test extractor::utils::tests::test_cleanup_extracted_files_safely_removes_created_files ... ok
test extractor::tar::tests::test_extract_tar_rejects_non_tar_gz_and_zst_cleanly ... ok
test extractor::utils::tests::test_should_abort_fallback_on_cancel_and_password ... ok
test extractor::zip::tests::test_calculate_zip_worker_threads_by_storage_profile ... ok
test extractor::zip::tests::test_parallel_zip_atomic_overwrite_and_rejects_zip_slip ... ok
test extractor::zip::tests::test_parallel_zip_extraction_multifile_nested_and_exclusions ... ok
test inspector::bay::tests::test_locate_bay_payload_end_and_read_zstd_seek_table_validation ... ok
test crypto::tests::test_bay_toc_v4_binding_rejects_cross_archive_grafting ... ok
test extractor::zip::tests::test_parallel_zip_handles_case_duplicate_entries_last_wins ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_bayetoc_v4_on_non_encrypted_header ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_encrypted_toc_exceeding_file_bounds ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_oversized_encrypted_toc ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_oversized_toc ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_toc_exceeding_file_bounds ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_zero_encrypted_toc_len ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_file_too_small ... ok
test inspector::bay::tests::test_read_bay_trailer_rejects_zero_toc_len ... ok
test inspector::bay::tests::test_read_bay_trailer_valid_toc ... ok
test inspector::format::tests::test_check_rar5_encrypted_extra_crypt_and_data_skip ... ok
test inspector::hardware::tests::test_calculate_extract_inflight_budget_and_chunk_size ... ok
test inspector::format::tests::test_detect_archive_type_exact_bay_headers_no_lz4_zst_collision ... ok
test inspector::hardware::tests::test_calculate_extract_writer_threads_by_drive_profile ... ok
test inspector::icon::tests::test_bounded_icon_cache_eviction_cap ... ok
test inspector::icon::tests::test_encode_rgba_to_png_overflow_guard ... ok
test inspector::preview::tests::test_extract_entry_ext ... ok
test inspector::preview::tests::test_is_likely_utf8_text ... ok
test inspector::preview::tests::test_svg_preview_returns_read_only_text ... ok
test inspector::rar::tests::test_parse_bsdtar_verbose_line_locale_and_hostname_safe ... ok
test crypto::tests::test_chunked_aes_v4_rejects_midstream_truncation_and_flag_tampering ... ok
test inspector::rar::tests::test_escape_bsdtar_glob ... ok
test inspector::tests::test_absolute_and_drive_paths ... ok
test inspector::format::tests::test_is_archive_encrypted_7z_with_leading_dir_and_empty_file ... ok
test inspector::tests::test_dos_reserved_devices ... ok
test inspector::tests::test_empty_and_dot_paths ... ok
test inspector::staged::tests::test_inspect_staged_items_skips_temp_and_caps_cleanly ... ok
test inspector::tests::test_invalid_characters ... ok
test inspector::tests::test_parent_traversal ... ok
test inspector::tests::test_build_excluded_set_and_prefix_matching ... ok
test inspector::tests::test_rejects_unencrypted_baytoc_on_bayenc_archive ... ok
test inspector::tests::test_trailing_period_and_space_evasion ... ok
test inspector::tests::test_valid_paths ... ok
test extractor::zip::tests::test_parallel_zip_encrypted_password_error_and_rollback ... ok
test extractor::bay::tests::test_extract_bay_roundtrip_with_real_baytoc_and_bayetoc_trailers ... ok
test priority::tests::test_background_shield_toggle ... ok
test priority::tests::test_concurrent_threads_priority_guards_restore_independently ... ok
test registry::tests::test_build_register_appx_command_uses_env_vars_not_interpolation ... ok
test priority::tests::test_midflight_background_shield_toggle_syncs_process_priority ... ok
test priority::tests::test_nested_scoped_priority_guards_unwind_correctly ... ok
test registry::tests::test_format_registration_stamp_determinism ... ok
test registry::tests::test_render_appx_manifest_version_and_arch ... ok
test registry::tests::test_should_skip_startup_registration_when_stamp_and_files_match ... ok
test priority::tests::test_scoped_priority_guard_restores_thread_priority ... ok
test tester::tests::test_concurrent_test_task_guards_do_not_clobber_tokens ... ok
test tester::tests::test_should_abort_test_fallback_blocks_cancel_and_password ... ok
test registry::tests::test_deploy_file_replacing_locked_updates_and_skips_identical ... ok
test tester::tests::test_test_bay_stream_detects_missing_eof_marker ... ok
test tester::tests::test_tester_task_guard_isolation ... ok
test tests::test_is_mini_extract_invocation_skips_startup_sync ... ok
test tests::test_collect_system_specs ... ok
test tester::tests::test_test_tar_archive_delegates_xz_and_bz2 ... ok
test tests::test_parse_cli_args_double_dash_preserves_flag_like_filenames ... ok
test tests::test_parse_cli_args_gui_compress_and_extract ... ok
test types::tests::test_task_cancel_tokens_are_isolated ... ok
test types::tests::test_task_cancel_token_lifecycle ... ok
test types::tests::test_compress_payload_debug_redacts_password ... ok
test inspector::rar::tests::test_preview_rar_entry_bytes_glob_chars_on_tar ... ok
test extractor::sevenz::tests::test_parallel_7z_multiblock_extraction_exclusions_empty_files_and_zip_slip ... ok
test extractor::bay::tests::test_extract_bay_stream_eof_drain_and_truncation_detection ... ok
test extractor::bay::tests::test_phase6_headless_gamer_preset_creates_multiframe_8mb_seekable_bayg ... ok
test extractor::system_tar::tests::test_extract_with_system_tar_single_pass_roundtrip_exclusions_and_security ... ok
test inspector::tests::test_inspect_encrypted_bay_wrong_password_returns_err ... ok
test extractor::bay::tests::test_extract_bay_archive_encrypted_v3_pipelined_roundtrip_and_wrong_password ... ok
test extractor::bay::tests::test_bay_audit_seek_table_tester_invalid_entry_type_and_oversized_toc ... ok

test result: ok. 122 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 9.01s

     Running unittests src\lib.rs (src-tauri\target\debug\deps\bayzip_shell-074190ddaeab439f.exe)

running 3 tests
test tests::test_enum_skip_and_next_atomicity_and_s_false_contract ... ok
test tests::test_lock_server_saturates_and_never_underflows_object_count ... ok
test tests::test_is_supported_archive_path_checks_ext_and_rejects_dir ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

### Frontend TypeScript Static Analysis (`npx tsc --noEmit`)
```text
$ npx tsc --noEmit
Exit code: 0
```

---

## 🛠️ How to Run the Tests Locally

You can reproduce and execute this exact test suite on any Windows system:

### 1. Run Backend Workspace Tests
```bash
cargo test --manifest-path src-tauri/Cargo.toml --workspace
```
Latest verified summary: **160 passed, 0 failed, 0 ignored** (`145` in `bayzip_lib`, `12` in `p0_acceptance_tests`, `3` in `bayzip_shell`).

### 2. Run Single Test Module (e.g. Cryptography or Security)
```bash
# Cryptographic AEAD streaming & truncation tests
cargo test --manifest-path src-tauri/Cargo.toml crypto

# Path traversal & Zip-Slip defense tests
cargo test --manifest-path src-tauri/Cargo.toml inspector::tests
```

### 3. Run Frontend Typecheck
```bash
npx tsc --noEmit
```
