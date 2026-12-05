use std::process::Command;
use std::sync::Mutex;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

static REGISTRY_SYNC_MUTEX: Mutex<()> = Mutex::new(());

#[cfg(target_os = "windows")]
#[repr(C)]
struct OsVersionInfoExW {
    dw_os_version_info_size: u32,
    dw_major_version: u32,
    dw_minor_version: u32,
    dw_build_number: u32,
    dw_platform_id: u32,
    sz_csd_version: [u16; 128],
    w_service_pack_major: u16,
    w_service_pack_minor: u16,
    w_suite_mask: u16,
    w_product_type: u8,
    w_reserved: u8,
}

#[cfg(target_os = "windows")]
#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(lpVersionInformation: *mut OsVersionInfoExW) -> i32;
}

#[cfg(target_os = "windows")]
fn is_windows_11() -> bool {
    let mut info: OsVersionInfoExW = unsafe { std::mem::zeroed() };
    info.dw_os_version_info_size = std::mem::size_of::<OsVersionInfoExW>() as u32;
    let status = unsafe { RtlGetVersion(&mut info) };
    status == 0 && info.dw_major_version >= 10 && info.dw_build_number >= 22000
}

#[cfg(target_os = "windows")]
fn resolve_app_data_dir() -> Result<std::path::PathBuf, String> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return Ok(std::path::PathBuf::from(local).join("Bayzip"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return Ok(std::path::PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("Bayzip"));
    }
    Err("Could not resolve LOCALAPPDATA directory for shell registration".into())
}

fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}.{}", std::process::id(), nanos)
}

pub fn cleanup_stale_old_files(dir: &std::path::Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.contains(".old.") {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }
}

pub fn deploy_file_replacing_locked(dest: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if dest.exists() {
        if let Ok(existing) = std::fs::read(dest) {
            if existing == bytes {
                return Ok(());
            }
        }
    }
    let parent = dest
        .parent()
        .ok_or_else(|| format!("Invalid destination path '{}'", dest.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create directory '{}': {}", parent.display(), e))?;

    let base = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "asset".to_string());
    let suffix = unique_suffix();
    let staging = parent.join(format!("{}.new.{}.tmp", base, suffix));
    std::fs::write(&staging, bytes)
        .map_err(|e| format!("Failed writing staging file '{}': {}", staging.display(), e))?;

    if std::fs::rename(&staging, dest).is_ok() {
        return Ok(());
    }

    if dest.exists() {
        let old_aside = parent.join(format!("{}.old.{}", base, suffix));
        if let Err(e) = std::fs::rename(dest, &old_aside) {
            let _ = std::fs::remove_file(&staging);
            return Err(format!(
                "Failed moving locked file '{}' aside: {}",
                dest.display(),
                e
            ));
        }
        let res = std::fs::rename(&staging, dest).map_err(|e| {
            format!(
                "Failed promoting staging file to '{}': {}",
                dest.display(),
                e
            )
        });
        if res.is_err() {
            let _ = std::fs::rename(&old_aside, dest);
            let _ = std::fs::remove_file(&staging);
        }
        return res;
    }

    let _ = std::fs::remove_file(&staging);
    Err(format!("Failed deploying '{}'", dest.display()))
}

#[cfg(target_os = "windows")]
fn deploy_path_replacing_locked(src: &std::path::Path, dest: &std::path::Path) -> Result<(), String> {
    if dest.exists() {
        if let (Ok(sm), Ok(dm)) = (std::fs::metadata(src), std::fs::metadata(dest)) {
            if sm.len() == dm.len()
                && std::fs::read(src).ok() == std::fs::read(dest).ok()
            {
                return Ok(());
            }
        }
    }
    let parent = dest
        .parent()
        .ok_or_else(|| format!("Invalid destination path '{}'", dest.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create directory '{}': {}", parent.display(), e))?;

    let base = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "bayzip.exe".to_string());
    let suffix = unique_suffix();
    let staging = parent.join(format!("{}.new.{}.tmp", base, suffix));
    std::fs::copy(src, &staging).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("Failed copying '{}' to staging: {}", src.display(), e)
    })?;

    if std::fs::rename(&staging, dest).is_ok() {
        return Ok(());
    }

    if dest.exists() {
        let old_aside = parent.join(format!("{}.old.{}", base, suffix));
        if let Err(e) = std::fs::rename(dest, &old_aside) {
            let _ = std::fs::remove_file(&staging);
            return Err(format!(
                "Failed moving locked executable '{}' aside: {}",
                dest.display(),
                e
            ));
        }
        let res = std::fs::rename(&staging, dest).map_err(|e| {
            format!(
                "Failed promoting executable to '{}': {}",
                dest.display(),
                e
            )
        });
        if res.is_err() {
            let _ = std::fs::rename(&old_aside, dest);
            let _ = std::fs::remove_file(&staging);
        }
        return res;
    }

    let _ = std::fs::remove_file(&staging);
    Err(format!("Failed deploying '{}'", dest.display()))
}

pub fn render_appx_manifest(pkg_version: &str, arch: &str) -> String {
    let numeric = pkg_version
        .trim()
        .split(['-', '+'])
        .next()
        .unwrap_or("1.0.0");
    let mut parts = numeric.split('.');
    let major = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
    let minor = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let quad_version = format!("{}.{}.{}.0", major, minor, patch);

    let mapped_arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };

    include_str!("../crates/bayzip_shell/AppxManifest.xml")
        .replace("Version=\"1.0.0.0\"", &format!("Version=\"{}\"", quad_version))
        .replace(
            "ProcessorArchitecture=\"x64\"",
            &format!("ProcessorArchitecture=\"{}\"", mapped_arch),
        )
}

#[cfg(target_os = "windows")]
#[link(name = "shell32")]
extern "system" {
    fn SHChangeNotify(
        w_event_id: i32,
        u_flags: u32,
        dw_item1: *const std::ffi::c_void,
        dw_item2: *const std::ffi::c_void,
    );
}

#[cfg(target_os = "windows")]
fn get_powershell_exe() -> std::path::PathBuf {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let ps = std::path::PathBuf::from(&system_root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    if ps.exists() {
        ps
    } else {
        std::path::PathBuf::from("powershell.exe")
    }
}

#[cfg(target_os = "windows")]
fn build_register_appx_command(manifest_file: &std::path::Path, app_dir: &std::path::Path) -> Command {
    let mut ps_cmd = Command::new(get_powershell_exe());
    ps_cmd.env("BAYZIP_MANIFEST", manifest_file);
    ps_cmd.env("BAYZIP_APP_DIR", app_dir);
    ps_cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Add-AppxPackage -Register $env:BAYZIP_MANIFEST -ExternalLocation $env:BAYZIP_APP_DIR -ErrorAction Stop",
    ]);
    ps_cmd.creation_flags(CREATE_NO_WINDOW);
    ps_cmd
}

#[cfg(target_os = "windows")]
pub fn notify_shell_associations_changed() {
    unsafe {
        // SHCNE_ASSOCCHANGED = 0x08000000, SHCNF_FLUSH = 0x1000
        SHChangeNotify(0x0800_0000, 0x1000, std::ptr::null(), std::ptr::null());
    }
}

pub fn format_registration_stamp(version: &str, exe_path: &str, dll_len: usize) -> String {
    format!(
        "version={}\nexe={}\ndll_len={}",
        version.trim(),
        exe_path.trim(),
        dll_len
    )
}

pub fn should_skip_startup_registration(
    stamp_content: Option<&str>,
    expected_stamp: &str,
    dest_exe_exists: bool,
    icon_exists: bool,
    dll_valid: bool,
) -> bool {
    dest_exe_exists
        && icon_exists
        && dll_valid
        && stamp_content
            .map(|s| s.trim() == expected_stamp.trim())
            .unwrap_or(false)
}

pub fn ensure_context_menu_registered_on_startup() -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let _guard = REGISTRY_SYNC_MUTEX
            .lock()
            .map_err(|_| "Registry sync mutex poisoned".to_string())?;
        if let Ok(exe_path) = std::env::current_exe() {
            let exe_str = exe_path.to_string_lossy().to_string();
            let app_dir = resolve_app_data_dir()?;

            let dest_exe = app_dir.join("bayzip.exe");
            let icon_file = app_dir.join("bayzip.ico");
            let dest_dll = app_dir.join("bayzip_shell.dll");
            let embedded_dll = include_bytes!(concat!(env!("OUT_DIR"), "/bayzip_shell.dll"));

            let expected_stamp =
                format_registration_stamp(env!("CARGO_PKG_VERSION"), &exe_str, embedded_dll.len());
            let dll_valid = embedded_dll.len() <= 1024
                || dest_dll
                    .metadata()
                    .map(|m| m.len() == embedded_dll.len() as u64)
                    .unwrap_or(false);
            let stamp_content =
                std::fs::read_to_string(app_dir.join("registration_stamp.txt")).ok();

            if should_skip_startup_registration(
                stamp_content.as_deref(),
                &expected_stamp,
                dest_exe.exists(),
                icon_file.exists(),
                dll_valid,
            ) {
                cleanup_stale_old_files(&app_dir);
                return Ok("Context menu already up-to-date.".into());
            }
        }
        register_context_menu_locked()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok("Context menu not applicable on non-Windows OS".into())
    }
}

pub fn register_context_menu_sync() -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let _guard = REGISTRY_SYNC_MUTEX
            .lock()
            .map_err(|_| "Registry sync mutex poisoned".to_string())?;
        register_context_menu_locked()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok("Context menu not applicable on non-Windows OS".into())
    }
}

#[cfg(target_os = "windows")]
fn register_context_menu_locked() -> Result<String, String> {
    let exe_path =
        std::env::current_exe().map_err(|e| format!("Could not determine executable path: {}", e))?;
    let exe_str = exe_path.to_string_lossy().to_string();
    let escaped_exe = exe_str.replace('\\', "\\\\").replace('"', "\\\"");

    let app_dir = resolve_app_data_dir()?;
    std::fs::create_dir_all(&app_dir)
        .map_err(|e| format!("Failed creating '{}': {}", app_dir.display(), e))?;
    cleanup_stale_old_files(&app_dir);

    let icon_file = app_dir.join("bayzip.ico");
    deploy_file_replacing_locked(&icon_file, include_bytes!("../icons/icon.ico"))?;
    let icon_path_str = icon_file.to_string_lossy().replace('\\', "\\\\");

    // Deploy Modern Windows 11 sparse package files
    let manifest_file = app_dir.join("AppxManifest.xml");
    let rendered_manifest = render_appx_manifest(env!("CARGO_PKG_VERSION"), std::env::consts::ARCH);
    deploy_file_replacing_locked(&manifest_file, rendered_manifest.as_bytes())?;

    let icons_dir = app_dir.join("icons");
    deploy_file_replacing_locked(&icons_dir.join("StoreLogo.png"), include_bytes!("../icons/StoreLogo.png"))?;
    deploy_file_replacing_locked(&icons_dir.join("Square150x150Logo.png"), include_bytes!("../icons/Square150x150Logo.png"))?;
    deploy_file_replacing_locked(&icons_dir.join("Square44x44Logo.png"), include_bytes!("../icons/Square44x44Logo.png"))?;

    // Copy binary to app directory if separate (moving aside if currently in use)
    let dest_exe = app_dir.join("bayzip.exe");
    if exe_path != dest_exe {
        deploy_path_replacing_locked(&exe_path, &dest_exe)?;
    }

    // Deploy bayzip_shell.dll to %LOCALAPPDATA%\Bayzip\bayzip_shell.dll
    let dest_dll = app_dir.join("bayzip_shell.dll");
    let embedded_dll = include_bytes!(concat!(env!("OUT_DIR"), "/bayzip_shell.dll"));
    if embedded_dll.len() > 1024 {
        deploy_file_replacing_locked(&dest_dll, embedded_dll)?;
    } else if !dest_dll.exists()
        || dest_dll
            .metadata()
            .map(|m| m.len() <= 1024)
            .unwrap_or(true)
    {
        if let Some(exe_parent) = exe_path.parent() {
            let candidates = [
                exe_parent.join("bayzip_shell.dll"),
                exe_parent.join("target").join("release").join("bayzip_shell.dll"),
                exe_parent
                    .join("crates")
                    .join("bayzip_shell")
                    .join("target")
                    .join("release")
                    .join("bayzip_shell.dll"),
            ];
            for candidate in &candidates {
                if candidate
                    .metadata()
                    .map(|m| m.len() > 1024)
                    .unwrap_or(false)
                {
                    deploy_path_replacing_locked(candidate, &dest_dll)?;
                    break;
                }
            }
        }
    }

    let archive_exts = [
        ".bay", ".bayg", ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".tbz2", ".bz2", ".txz",
        ".xz", ".tzst", ".zst", ".iso", ".cab",
    ];

    let mut reg_content = String::from("Windows Registry Editor Version 5.00\r\n\r\n");

    // 1. File Association for .bay and .bayg (with clean DefaultIcon and ShellEx purging)
    reg_content.push_str(&format!(
        "[-HKEY_CURRENT_USER\\Software\\Classes\\.bay\\ShellEx]\r\n\
        [-HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive\\ShellEx]\r\n\
        [-HKEY_CURRENT_USER\\Software\\Classes\\.bayg\\ShellEx]\r\n\
        [-HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive\\ShellEx]\r\n\
        [-HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.bay\\OpenWithList]\r\n\
        [-HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.bayg\\OpenWithList]\r\n\
        [-HKEY_CURRENT_USER\\Software\\Classes\\.bay\\OpenWithProgids]\r\n\
        [-HKEY_CURRENT_USER\\Software\\Classes\\.bayg\\OpenWithProgids]\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\.bay]\r\n\
        @=\"Bayzip.Archive\"\r\n\
        \"Content Type\"=\"application/x-bayzip\"\r\n\
        \"PerceivedType\"=\"compressed\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\.bay\\DefaultIcon]\r\n\
        @=\"\\\"{icon_path_str}\\\",0\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\.bay\\OpenWithProgids]\r\n\
        \"Bayzip.Archive\"=\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive]\r\n\
        @=\"Bayzip Archive\"\r\n\
        \"FriendlyTypeName\"=\"Bayzip Archive\"\r\n\
        \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive\\DefaultIcon]\r\n\
        @=\"\\\"{icon_path_str}\\\",0\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive\\shell]\r\n\
        @=\"open\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive\\shell\\open]\r\n\
        @=\"Open in Bayzip\"\r\n\
        \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive\\shell\\open\\command]\r\n\
        @=\"\\\"{escaped_exe}\\\" --gui-extract -- \\\"%1\\\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\.bayg]\r\n\
        @=\"Bayzip.GamerArchive\"\r\n\
        \"Content Type\"=\"application/x-bayzip-gamer\"\r\n\
        \"PerceivedType\"=\"compressed\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\.bayg\\DefaultIcon]\r\n\
        @=\"\\\"{icon_path_str}\\\",0\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\.bayg\\OpenWithProgids]\r\n\
        \"Bayzip.GamerArchive\"=\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive]\r\n\
        @=\"Bayzip Gamer Mod Pack\"\r\n\
        \"FriendlyTypeName\"=\"Bayzip Gamer Mod Pack\"\r\n\
        \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive\\DefaultIcon]\r\n\
        @=\"\\\"{icon_path_str}\\\",0\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive\\shell]\r\n\
        @=\"open\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive\\shell\\open]\r\n\
        @=\"Open in Bayzip\"\r\n\
        \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive\\shell\\open\\command]\r\n\
        @=\"\\\"{escaped_exe}\\\" --gui-extract -- \\\"%1\\\"\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.bay\\OpenWithProgids]\r\n\
        \"Bayzip.Archive\"=hex(0):\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.bayg\\OpenWithProgids]\r\n\
        \"Bayzip.GamerArchive\"=hex(0):\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Bayzip\\Capabilities]\r\n\
        \"ApplicationDescription\"=\"Bayzip Archiver\"\r\n\
        \"ApplicationName\"=\"Bayzip\"\r\n\r\n\
        [-HKEY_CURRENT_USER\\Software\\Bayzip\\Capabilities\\FileAssociations]\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\Bayzip\\Capabilities\\FileAssociations]\r\n\
        \".bay\"=\"Bayzip.Archive\"\r\n\
        \".bayg\"=\"Bayzip.GamerArchive\"\r\n\r\n\
        [HKEY_CURRENT_USER\\Software\\RegisteredApplications]\r\n\
        \"Bayzip\"=\"Software\\\\Bayzip\\\\Capabilities\"\r\n\r\n"
    ));

    // 2. Register "Extract with Bayzip" for each archive format under SystemFileAssociations and Bayzip ProgIDs
    let mut extract_targets = vec!["Bayzip.Archive".to_string(), "Bayzip.GamerArchive".to_string()];
    for ext in &archive_exts {
        extract_targets.push(format!("SystemFileAssociations\\{}", ext));
    }

    for target in extract_targets {
        reg_content.push_str(&format!(
            "[-HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract]\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract]\r\n\
            \"MUIVerb\"=\"Extract with Bayzip\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\
            \"SubCommands\"=\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell]\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\01_extract_dialog]\r\n\
            \"MUIVerb\"=\"Extract files...\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\01_extract_dialog\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --gui-extract -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\02_extract_sub]\r\n\
            \"MUIVerb\"=\"Extract to subfolder\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\02_extract_sub\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --extract-to-folder -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\03_extract_here]\r\n\
            \"MUIVerb\"=\"Extract Here\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\03_extract_here\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --extract-here -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\04_open]\r\n\
            \"MUIVerb\"=\"Open in Bayzip\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipExtract\\shell\\04_open\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --gui-extract -- \\\"%1\\\"\"\r\n\r\n"
        ));
    }

    // 3. Register "Add to archive with Bayzip" for * (all files) and Directory (folders)
    for target in &["*", "Directory"] {
        reg_content.push_str(&format!(
            "[-HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress]\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress]\r\n\
            \"MUIVerb\"=\"Add to archive with Bayzip\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\
            \"SubCommands\"=\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell]\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\00_options]\r\n\
            \"MUIVerb\"=\"Add to archive...\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\00_options\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --gui-compress -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\00b_bayg]\r\n\
            \"MUIVerb\"=\"Add to .bayg (Gamer Preset)\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\00b_bayg\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --quick-compress .bayg -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\01_bay]\r\n\
            \"MUIVerb\"=\"Add to .bay (Ultra-Fast)\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\01_bay\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --quick-compress .bay -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\02_zip]\r\n\
            \"MUIVerb\"=\"Add to .zip (Standard)\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\02_zip\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --quick-compress .zip -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\03_7z]\r\n\
            \"MUIVerb\"=\"Add to .7z (High Ratio)\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\03_7z\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --quick-compress .7z -- \\\"%1\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\04_tar]\r\n\
            \"MUIVerb\"=\"Add to .tar (Universal)\"\r\n\
            \"Icon\"=\"\\\"{escaped_exe}\\\"\"\r\n\r\n\
            [HKEY_CURRENT_USER\\Software\\Classes\\{target}\\shell\\BayzipCompress\\shell\\04_tar\\command]\r\n\
            @=\"\\\"{escaped_exe}\\\" --quick-compress .tar -- \\\"%1\\\"\"\r\n\r\n"
        ));
    }

    // Write as UTF-16 LE with BOM (Required by Windows reg.exe) in private app directory
    let temp_reg = app_dir.join(format!("bayzip_reg_{}.reg", unique_suffix()));
    let mut utf16_bytes: Vec<u8> = vec![0xFF, 0xFE];
    for u in reg_content.encode_utf16() {
        utf16_bytes.extend_from_slice(&u.to_le_bytes());
    }

    std::fs::write(&temp_reg, utf16_bytes)
        .map_err(|e| format!("Failed writing registry import script: {}", e))?;

    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let reg_exe = std::path::PathBuf::from(&system_root).join("System32\\reg.exe");
    let mut cmd = Command::new(if reg_exe.exists() { reg_exe } else { std::path::PathBuf::from("reg.exe") });
    cmd.args(["import", &temp_reg.to_string_lossy()]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let reg_out = cmd.output();
    let _ = std::fs::remove_file(&temp_reg);
    let reg_out = reg_out.map_err(|e| format!("Failed executing reg.exe: {}", e))?;
    if !reg_out.status.success() {
        let stderr = String::from_utf8_lossy(&reg_out.stderr).trim().to_string();
        return Err(format!(
            "Registry import failed ({}): {}",
            reg_out.status,
            if stderr.is_empty() { "unknown error" } else { &stderr }
        ));
    }

    // Register Windows 11 Modern Context Menu (Sparse Package Identity)
    let dll_ready = dest_dll
        .metadata()
        .map(|m| m.len() > 1024)
        .unwrap_or(false);
    if is_windows_11() && dll_ready && manifest_file.exists() {
        let mut ps_cmd = build_register_appx_command(&manifest_file, &app_dir);
        let appx_out = ps_cmd
            .output()
            .map_err(|e| format!("Failed invoking Add-AppxPackage: {}", e))?;
        if !appx_out.status.success() {
            let stderr = String::from_utf8_lossy(&appx_out.stderr).trim().to_string();
            return Err(format!(
                "Modern Windows 11 shell registration failed ({}): {}",
                appx_out.status,
                if stderr.is_empty() { "unknown error" } else { &stderr }
            ));
        }
    }

    // Force Windows Shell and File Explorer to flush icon cache and reload associations once
    notify_shell_associations_changed();

    let mut refresh_cmd = Command::new(crate::inspector::get_system32_exe("ie4uinit.exe"));
    refresh_cmd.arg("-show");
    refresh_cmd.creation_flags(CREATE_NO_WINDOW);
    let _ = refresh_cmd.output();

    // Only persist registration_stamp.txt after all deployment and OS steps succeed.
    let stamp = format_registration_stamp(
        env!("CARGO_PKG_VERSION"),
        &exe_str,
        embedded_dll.len(),
    );
    std::fs::write(app_dir.join("registration_stamp.txt"), stamp)
        .map_err(|e| format!("Failed writing registration stamp: {}", e))?;

    Ok("Context menu registered successfully!".into())
}

pub fn unregister_context_menu_sync() -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        let _guard = REGISTRY_SYNC_MUTEX
            .lock()
            .map_err(|_| "Registry sync mutex poisoned".to_string())?;

        // 1. Unregister Windows 11 Modern Context Menu Sparse Package
        let mut ps_cmd = Command::new(get_powershell_exe());
        ps_cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-AppxPackage -Name 'Bayzip.ShellExtension' | Remove-AppxPackage -ErrorAction Stop",
        ]);
        ps_cmd.creation_flags(CREATE_NO_WINDOW);
        let appx_out = ps_cmd
            .output()
            .map_err(|e| format!("Failed executing Remove-AppxPackage: {}", e))?;
        if !appx_out.status.success() {
            let stderr = String::from_utf8_lossy(&appx_out.stderr).trim().to_string();
            return Err(format!(
                "Failed removing Windows 11 shell package: {}",
                if stderr.is_empty() { "unknown error" } else { &stderr }
            ));
        }

        // 2. Unregister Classic Registry Shell Integration
        let mut reg_content = String::from("Windows Registry Editor Version 5.00\r\n\r\n");
        reg_content.push_str(
            "[-HKEY_CURRENT_USER\\Software\\Bayzip]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Classes\\*\\shell\\BayzipCompress]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\BayzipCompress]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Classes\\.bay]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.Archive]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Classes\\.bayg]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Classes\\Bayzip.GamerArchive]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.bay]\r\n\
            [-HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.bayg]\r\n\
            [HKEY_CURRENT_USER\\Software\\RegisteredApplications]\r\n\
            \"Bayzip\"=-\r\n\r\n"
        );

        let archive_exts = [
            ".bay", ".bayg", ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".tbz2", ".bz2", ".txz",
            ".xz", ".tzst", ".zst", ".iso", ".cab",
        ];
        for ext in &archive_exts {
            reg_content.push_str(&format!(
                "[-HKEY_CURRENT_USER\\Software\\Classes\\SystemFileAssociations\\{ext}\\shell\\BayzipExtract]\r\n"
            ));
        }

        let app_dir = resolve_app_data_dir()?;
        std::fs::create_dir_all(&app_dir)
            .map_err(|e| format!("Failed accessing '{}': {}", app_dir.display(), e))?;
        let temp_reg = app_dir.join(format!("bayzip_unreg_{}.reg", unique_suffix()));
        let mut utf16_bytes: Vec<u8> = vec![0xFF, 0xFE];
        for u in reg_content.encode_utf16() {
            utf16_bytes.extend_from_slice(&u.to_le_bytes());
        }

        std::fs::write(&temp_reg, utf16_bytes)
            .map_err(|e| format!("Failed writing unregister registry script: {}", e))?;

        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let reg_exe = std::path::PathBuf::from(&system_root).join("System32\\reg.exe");
        let mut cmd = Command::new(if reg_exe.exists() { reg_exe } else { std::path::PathBuf::from("reg.exe") });
        cmd.args(["import", &temp_reg.to_string_lossy()]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let reg_out = cmd.output();
        let _ = std::fs::remove_file(&temp_reg);
        let reg_out = reg_out.map_err(|e| format!("Failed executing reg.exe: {}", e))?;
        if !reg_out.status.success() {
            let stderr = String::from_utf8_lossy(&reg_out.stderr).trim().to_string();
            return Err(format!(
                "Could not unregister context menu ({}): {}",
                reg_out.status,
                if stderr.is_empty() { "unknown error" } else { &stderr }
            ));
        }

        let _ = std::fs::remove_file(app_dir.join("registration_stamp.txt"));
        let _ = std::fs::remove_file(app_dir.join("AppxManifest.xml"));
        let _ = std::fs::remove_file(app_dir.join("bayzip.ico"));
        let _ = std::fs::remove_file(app_dir.join("bayzip_shell.dll"));
        let _ = std::fs::remove_dir_all(app_dir.join("icons"));
        cleanup_stale_old_files(&app_dir);
        let _ = std::fs::remove_dir(&app_dir);

        notify_shell_associations_changed();

        Ok("Context menu unregistered successfully!".into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok("Context menu not applicable on non-Windows OS".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn test_build_register_appx_command_uses_env_vars_not_interpolation() {
        let manifest = std::path::PathBuf::from("C:\\Users\\O’Brien's $(calc)\\AppxManifest.xml");
        let app_dir = std::path::PathBuf::from("C:\\Users\\O’Brien's $(calc)\\Bayzip");
        let cmd = build_register_appx_command(&manifest, &app_dir);

        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        for arg in &args {
            assert!(!arg.contains('\u{2019}'), "arg leaked curly quote: {}", arg);
            assert!(!arg.contains('\''), "arg leaked ASCII quote: {}", arg);
            assert!(!arg.contains("$(calc)"), "arg leaked command sub: {}", arg);
        }
        assert!(args.iter().any(|a| a.contains("-ErrorAction Stop") && a.contains("$env:BAYZIP_MANIFEST") && a.contains("$env:BAYZIP_APP_DIR")));

        let mut found_manifest = None;
        let mut found_app_dir = None;
        for (k, v) in cmd.get_envs() {
            if k == "BAYZIP_MANIFEST" {
                found_manifest = v.map(std::path::PathBuf::from);
            } else if k == "BAYZIP_APP_DIR" {
                found_app_dir = v.map(std::path::PathBuf::from);
            }
        }
        assert_eq!(found_manifest.as_ref(), Some(&manifest));
        assert_eq!(found_app_dir.as_ref(), Some(&app_dir));
    }

    #[test]
    fn test_render_appx_manifest_version_and_arch() {
        let rendered = render_appx_manifest("3.0.3-beta.1", "aarch64");
        assert!(rendered.contains("Version=\"3.0.3.0\""));
        assert!(rendered.contains("ProcessorArchitecture=\"arm64\""));
        assert!(!rendered.contains("Version=\"1.0.0.0\""));
    }

    #[test]
    fn test_deploy_file_replacing_locked_updates_and_skips_identical() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_registry_deploy");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let target = base.join("bayzip_shell.dll");
        deploy_file_replacing_locked(&target, b"version-1").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"version-1");

        // Identical content should be a fast no-op
        deploy_file_replacing_locked(&target, b"version-1").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"version-1");

        // New bytes replace atomically
        deploy_file_replacing_locked(&target, b"version-2").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"version-2");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_format_registration_stamp_determinism() {
        let s1 = format_registration_stamp(" 2.4.8 ", " D:\\Bayzip\\bayzip.exe ", 4096);
        let s2 = format_registration_stamp("2.4.8", "D:\\Bayzip\\bayzip.exe", 4096);
        assert_eq!(s1, s2);
        assert_eq!(s1, "version=2.4.8\nexe=D:\\Bayzip\\bayzip.exe\ndll_len=4096");
    }

    #[test]
    fn test_should_skip_startup_registration_when_stamp_and_files_match() {
        let expected = format_registration_stamp("2.4.8", "C:\\Apps\\Bayzip\\bayzip.exe", 65536);
        assert!(should_skip_startup_registration(
            Some(&expected),
            &expected,
            true,
            true,
            true
        ));
        assert!(!should_skip_startup_registration(
            Some("version=2.4.7\nexe=C:\\Apps\\Bayzip\\bayzip.exe\ndll_len=65536"),
            &expected,
            true,
            true,
            true
        ));
        assert!(!should_skip_startup_registration(
            None,
            &expected,
            true,
            true,
            true
        ));
        assert!(!should_skip_startup_registration(
            Some(&expected),
            &expected,
            false,
            true,
            true
        ));
        assert!(!should_skip_startup_registration(
            Some(&expected),
            &expected,
            true,
            false,
            true
        ));
        assert!(!should_skip_startup_registration(
            Some(&expected),
            &expected,
            true,
            true,
            false
        ));
    }
}
