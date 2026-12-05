#![allow(non_snake_case)]

use std::sync::atomic::{AtomicUsize, Ordering};
use windows::core::{implement, GUID, HRESULT, PWSTR};
use windows_core::Interface;
use windows::Win32::Foundation::{
    BOOL, CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl,
};
use windows::Win32::UI::Shell::{
    IEnumExplorerCommand, IEnumExplorerCommand_Impl, IExplorerCommand, IExplorerCommand_Impl,
    IShellItemArray, ECF_DEFAULT, ECF_HASSUBCOMMANDS, ECS_ENABLED, ECS_HIDDEN, SIGDN_FILESYSPATH,
};

// 44E23C12-5883-4903-9DA9-33D72120C19A
pub const CLSID_BAYZIP_SHELL: GUID = GUID::from_u128(0x44e23c12_5883_4903_9da9_33d72120c19a);

static OBJECT_COUNT: AtomicUsize = AtomicUsize::new(0);
static SERVER_LOCK_COUNT: AtomicUsize = AtomicUsize::new(0);

fn increment_object_count() {
    let _ = OBJECT_COUNT.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_add(1));
}

fn decrement_object_count() {
    let _ = OBJECT_COUNT.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_sub(1));
}

fn increment_server_lock() {
    let _ = SERVER_LOCK_COUNT.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_add(1));
}

fn decrement_server_lock() {
    let _ = SERVER_LOCK_COUNT.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_sub(1));
}

fn can_unload_module() -> bool {
    OBJECT_COUNT.load(Ordering::SeqCst) == 0 && SERVER_LOCK_COUNT.load(Ordering::SeqCst) == 0
}

fn to_co_task_mem_pwstr(s: &str) -> windows::core::Result<PWSTR> {
    let utf16: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    let size_in_bytes = utf16.len() * std::mem::size_of::<u16>();
    unsafe {
        let ptr = CoTaskMemAlloc(size_in_bytes) as *mut u16;
        if ptr.is_null() {
            return Err(windows::core::Error::from_hresult(E_OUTOFMEMORY));
        }
        std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
        Ok(PWSTR(ptr))
    }
}

fn get_bayzip_exe_path() -> std::path::PathBuf {
    // V-SEC-07: Secure binary resolution without plaintext file fallback or relative PATH hijacking.
    // 1. Try %LOCALAPPDATA%\Bayzip\bayzip.exe
    if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
        let candidate = std::path::PathBuf::from(&local_appdata)
            .join("Bayzip")
            .join("bayzip.exe");
        if candidate.exists() {
            return candidate;
        }
    }

    // 2. Try %ProgramFiles%\Bayzip\bayzip.exe
    if let Ok(program_files) = std::env::var("ProgramFiles") {
        let candidate = std::path::PathBuf::from(&program_files)
            .join("Bayzip")
            .join("bayzip.exe");
        if candidate.exists() {
            return candidate;
        }
    }

    // 3. Try %ProgramFiles(x86)%\Bayzip\bayzip.exe
    if let Ok(program_files_x86) = std::env::var("ProgramFiles(x86)") {
        let candidate = std::path::PathBuf::from(&program_files_x86)
            .join("Bayzip")
            .join("bayzip.exe");
        if candidate.exists() {
            return candidate;
        }
    }

    // Fallback securely to absolute LOCALAPPDATA path
    std::env::var("LOCALAPPDATA")
        .map(|p| std::path::PathBuf::from(p).join("Bayzip").join("bayzip.exe"))
        .unwrap_or_else(|_| std::path::PathBuf::from("C:\\Program Files\\Bayzip\\bayzip.exe"))
}

fn get_bayzip_icon_path() -> String {
    if let Ok(local_appdata) = std::env::var("LOCALAPPDATA") {
        let ico = std::path::PathBuf::from(local_appdata)
            .join("Bayzip")
            .join("bayzip.ico");
        if ico.exists() {
            return ico.to_string_lossy().to_string();
        }
    }
    let exe = get_bayzip_exe_path();
    format!("{},0", exe.to_string_lossy())
}

fn get_selected_paths(psiitemarray: Option<&IShellItemArray>) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(items) = psiitemarray {
        if let Ok(count) = unsafe { items.GetCount() } {
            for i in 0..count {
                if let Ok(item) = unsafe { items.GetItemAt(i) } {
                    if let Ok(pwstr) = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) } {
                        if let Ok(s) = unsafe { pwstr.to_string() } {
                            paths.push(s);
                        }
                        unsafe { CoTaskMemFree(Some(pwstr.0 as _)) };
                    }
                }
            }
        }
    }
    paths
}

/// Returns true when the given path points to a supported archive file (never a directory).
pub fn is_supported_archive_path(p: &str) -> bool {
    let path = std::path::Path::new(p);
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let matches_ext = matches!(
        ext.as_str(),
        "bay" | "bayg" | "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "tbz2" | "bz2" | "txz" | "xz" | "tzst" | "zst" | "iso" | "cab"
    );
    matches_ext && !path.is_dir()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CommandAction {
    Root,
    CompressGamer,
    CompressBay,
    ExtractToSubfolder,
    ExtractHere,
    OpenGui,
}

#[implement(IExplorerCommand)]
pub struct BayzipExplorerCommand {
    action: CommandAction,
}

impl BayzipExplorerCommand {
    pub fn new(action: CommandAction) -> Self {
        increment_object_count();
        Self { action }
    }
}

impl Drop for BayzipExplorerCommand {
    fn drop(&mut self) {
        decrement_object_count();
    }
}

impl IExplorerCommand_Impl for BayzipExplorerCommand_Impl {
    fn GetTitle(&self, _psiitemarray: Option<&IShellItemArray>) -> windows::core::Result<PWSTR> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let title = match self.action {
                CommandAction::Root => "Bayzip",
                CommandAction::CompressGamer => "Compress to .bayg (Gamer Preset)",
                CommandAction::CompressBay => "Compress to .bay (Ultra-Fast)",
                CommandAction::ExtractToSubfolder => "Extract to Subfolder",
                CommandAction::ExtractHere => "Extract Here",
                CommandAction::OpenGui => "Open in Bayzip",
            };
            to_co_task_mem_pwstr(title)
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn GetIcon(&self, _psiitemarray: Option<&IShellItemArray>) -> windows::core::Result<PWSTR> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let icon_path = get_bayzip_icon_path();
            to_co_task_mem_pwstr(&icon_path)
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn GetToolTip(&self, _psiitemarray: Option<&IShellItemArray>) -> windows::core::Result<PWSTR> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            to_co_task_mem_pwstr("Bayzip Archiver")
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn GetCanonicalName(&self) -> windows::core::Result<GUID> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let u128_id = match self.action {
                CommandAction::Root => 0x44e23c12_5883_4903_9da9_33d72120c19a,
                CommandAction::CompressGamer => 0x44e23c12_5883_4903_9da9_33d72120c19b,
                CommandAction::CompressBay => 0x44e23c12_5883_4903_9da9_33d72120c19c,
                CommandAction::ExtractHere => 0x44e23c12_5883_4903_9da9_33d72120c19d,
                CommandAction::OpenGui => 0x44e23c12_5883_4903_9da9_33d72120c19e,
                CommandAction::ExtractToSubfolder => 0x44e23c12_5883_4903_9da9_33d72120c19f,
            };
            Ok(GUID::from_u128(u128_id))
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn GetState(
        &self,
        psiitemarray: Option<&IShellItemArray>,
        _foktousetickedstate: BOOL,
    ) -> windows::core::Result<u32> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let paths = get_selected_paths(psiitemarray);
            if matches!(
                self.action,
                CommandAction::ExtractHere | CommandAction::ExtractToSubfolder
            ) {
                if paths.is_empty() || !paths.iter().all(|p| is_supported_archive_path(p)) {
                    return Ok(ECS_HIDDEN.0 as u32);
                }
            } else if psiitemarray.is_some() && paths.is_empty() {
                return Ok(ECS_HIDDEN.0 as u32);
            }
            Ok(ECS_ENABLED.0 as u32)
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn Invoke(
        &self,
        psiitemarray: Option<&IShellItemArray>,
        _pbc: Option<&IBindCtx>,
    ) -> windows::core::Result<()> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let paths = get_selected_paths(psiitemarray);
            if paths.is_empty() {
                return Ok(());
            }

            let exe = get_bayzip_exe_path();
            let mut cmd = std::process::Command::new(exe);

            match self.action {
                CommandAction::Root | CommandAction::OpenGui => {
                    let is_all_archives = !paths.is_empty() && paths.iter().all(|p| is_supported_archive_path(p));

                    if is_all_archives {
                        cmd.arg("--gui-extract");
                    } else {
                        cmd.arg("--gui-compress");
                    }
                    cmd.arg("--");
                    for p in &paths {
                        cmd.arg(p);
                    }
                }
                CommandAction::CompressGamer => {
                    cmd.arg("--quick-compress");
                    cmd.arg(".bayg");
                    cmd.arg("--");
                    for p in &paths {
                        cmd.arg(p);
                    }
                }
                CommandAction::CompressBay => {
                    cmd.arg("--quick-compress");
                    cmd.arg(".bay");
                    cmd.arg("--");
                    for p in &paths {
                        cmd.arg(p);
                    }
                }
                CommandAction::ExtractToSubfolder => {
                    cmd.arg("--extract-to-folder");
                    cmd.arg("--");
                    for p in &paths {
                        cmd.arg(p);
                    }
                }
                CommandAction::ExtractHere => {
                    cmd.arg("--extract-here");
                    cmd.arg("--");
                    for p in &paths {
                        cmd.arg(p);
                    }
                }
            }

            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
            }

            cmd.spawn()
                .map(|_| ())
                .map_err(|_| windows::core::Error::from_hresult(E_FAIL))
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn GetFlags(&self) -> windows::core::Result<u32> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if self.action == CommandAction::Root {
                Ok(ECF_HASSUBCOMMANDS.0 as u32)
            } else {
                Ok(ECF_DEFAULT.0 as u32)
            }
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn EnumSubCommands(&self) -> windows::core::Result<IEnumExplorerCommand> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if self.action == CommandAction::Root {
                let sub_commands = vec![
                    BayzipExplorerCommand::new(CommandAction::CompressGamer).into(),
                    BayzipExplorerCommand::new(CommandAction::CompressBay).into(),
                    BayzipExplorerCommand::new(CommandAction::ExtractToSubfolder).into(),
                    BayzipExplorerCommand::new(CommandAction::ExtractHere).into(),
                    BayzipExplorerCommand::new(CommandAction::OpenGui).into(),
                ];
                Ok(BayzipEnumExplorerCommand::new(sub_commands).into())
            } else {
                Err(windows::core::Error::from_hresult(E_NOTIMPL))
            }
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }
}

#[implement(IEnumExplorerCommand)]
pub struct BayzipEnumExplorerCommand {
    commands: Vec<IExplorerCommand>,
    index: AtomicUsize,
}

impl BayzipEnumExplorerCommand {
    pub fn new(commands: Vec<IExplorerCommand>) -> Self {
        increment_object_count();
        Self {
            commands,
            index: AtomicUsize::new(0),
        }
    }
}

impl Drop for BayzipEnumExplorerCommand {
    fn drop(&mut self) {
        decrement_object_count();
    }
}

impl IEnumExplorerCommand_Impl for BayzipEnumExplorerCommand_Impl {
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    fn Next(
        &self,
        celt: u32,
        ppelem: *mut Option<IExplorerCommand>,
        pcfetched: *mut u32,
    ) -> HRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Defensive validation of COM out-parameters
            if ppelem.is_null() || (celt > 1 && pcfetched.is_null()) {
                return E_POINTER;
            }

            if !pcfetched.is_null() {
                unsafe { *pcfetched = 0 };
            }

            let total = self.commands.len();
            let start = self
                .index
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                    if cur >= total || celt == 0 {
                        None
                    } else {
                        Some(cur.saturating_add(celt as usize).min(total))
                    }
                })
                .unwrap_or_else(|cur| cur);
            let end = start.saturating_add(celt as usize).min(total);
            let fetched = (end - start) as u32;

            // F-01 Fix: Use std::ptr::write to initialize raw memory without dropping
            // uninitialized content, preventing 0xC0000005 access violation in explorer.exe.
            for (slot, cmd_idx) in (start..end).enumerate() {
                unsafe {
                    std::ptr::write(ppelem.add(slot), Some(self.commands[cmd_idx].clone()));
                }
            }

            // Explicitly initialize any remaining requested slots to None
            for i in (fetched as usize)..(celt as usize) {
                unsafe {
                    std::ptr::write(ppelem.add(i), None);
                }
            }

            if !pcfetched.is_null() {
                unsafe { *pcfetched = fetched };
            }

            if fetched == celt {
                S_OK
            } else {
                S_FALSE
            }
        }))
        .unwrap_or(E_FAIL)
    }

    fn Skip(&self, celt: u32) -> windows::core::Result<()> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let total = self.commands.len();
            let start = self
                .index
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                    if cur >= total || celt == 0 {
                        None
                    } else {
                        Some(cur.saturating_add(celt as usize).min(total))
                    }
                })
                .unwrap_or_else(|cur| cur);
            let end = start.saturating_add(celt as usize).min(total);
            let skipped = end - start;
            if skipped == celt as usize {
                Ok(())
            } else {
                Err(windows::core::Error::from_hresult(S_FALSE))
            }
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn Reset(&self) -> windows::core::Result<()> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.index.store(0, Ordering::SeqCst);
            Ok(())
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn Clone(&self) -> windows::core::Result<IEnumExplorerCommand> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let cloned = BayzipEnumExplorerCommand::new(self.commands.clone());
            cloned.index.store(self.index.load(Ordering::SeqCst), Ordering::SeqCst);
            Ok(cloned.into())
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }
}

// F-02 Fix: Track BayzipClassFactory lifetime with OBJECT_COUNT
// to prevent premature DLL unloads and Use-After-Free crashes in Windows Explorer.
#[implement(IClassFactory)]
pub struct BayzipClassFactory;

impl BayzipClassFactory {
    pub fn new() -> Self {
        increment_object_count();
        Self
    }
}

impl Default for BayzipClassFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BayzipClassFactory {
    fn drop(&mut self) {
        decrement_object_count();
    }
}

impl IClassFactory_Impl for BayzipClassFactory_Impl {
    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    fn CreateInstance(
        &self,
        punkouter: Option<&windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut std::ffi::c_void,
    ) -> windows::core::Result<()> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if ppvobject.is_null() {
                return Err(windows::core::Error::from_hresult(E_POINTER));
            }
            unsafe { *ppvobject = std::ptr::null_mut(); }

            if punkouter.is_some() {
                return Err(windows::core::Error::from_hresult(CLASS_E_NOAGGREGATION));
            }
            if riid.is_null() {
                return Err(windows::core::Error::from_hresult(E_POINTER));
            }

            let command: IExplorerCommand = BayzipExplorerCommand::new(CommandAction::Root).into();
            unsafe { command.query(riid, ppvobject).ok() }
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }

    fn LockServer(&self, flock: BOOL) -> windows::core::Result<()> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if flock.as_bool() {
                increment_server_lock();
            } else {
                decrement_server_lock();
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err(windows::core::Error::from_hresult(E_FAIL)))
    }
}

/// COM entry point returning the `IClassFactory` for `CLSID_BAYZIP_SHELL`.
///
/// # Safety
/// The caller must pass valid pointers (or null, which returns `E_POINTER`) for `rclsid`, `riid`,
/// and `ppv` according to the standard Windows COM `DllGetClassObject` ABI contract.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut std::ffi::c_void,
) -> HRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe { *ppv = std::ptr::null_mut(); }

        if rclsid.is_null() || riid.is_null() {
            return E_POINTER;
        }

        if unsafe { *rclsid } != CLSID_BAYZIP_SHELL {
            return CLASS_E_CLASSNOTAVAILABLE;
        }

        let factory: IClassFactory = BayzipClassFactory::new().into();
        unsafe { factory.query(riid, ppv) }
    }))
    .unwrap_or(E_FAIL)
}

/// COM entry point reporting whether the DLL can be safely unloaded from memory.
///
/// # Safety
/// Must be called by the Windows COM runtime under the standard `DllCanUnloadNow` ABI contract.
#[no_mangle]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if can_unload_module() {
            S_OK
        } else {
            S_FALSE
        }
    }))
    .unwrap_or(S_FALSE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn reset_counters() {
        OBJECT_COUNT.store(0, Ordering::SeqCst);
        SERVER_LOCK_COUNT.store(0, Ordering::SeqCst);
    }

    #[test]
    fn test_lock_server_saturates_and_never_underflows_object_count() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_counters();

        decrement_server_lock();
        decrement_server_lock();
        assert_eq!(SERVER_LOCK_COUNT.load(Ordering::SeqCst), 0);
        assert_eq!(OBJECT_COUNT.load(Ordering::SeqCst), 0);

        increment_object_count();
        decrement_server_lock();
        decrement_server_lock();
        assert_eq!(OBJECT_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(SERVER_LOCK_COUNT.load(Ordering::SeqCst), 0);
        assert!(!can_unload_module());

        decrement_object_count();
        assert!(can_unload_module());

        increment_server_lock();
        assert!(!can_unload_module());
        decrement_server_lock();
        assert!(can_unload_module());

        reset_counters();
    }

    #[test]
    fn test_is_supported_archive_path_checks_ext_and_rejects_dir() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("test_shell_paths");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("folder.zip")).unwrap();

        assert!(is_supported_archive_path("D:\\Archives\\pack.bay"));
        assert!(is_supported_archive_path("D:\\Archives\\pack.bayg"));
        assert!(is_supported_archive_path("D:\\Archives\\pack.tzst"));
        assert!(is_supported_archive_path("D:\\Archives\\pack.tbz2"));
        assert!(!is_supported_archive_path("D:\\Archives\\readme.txt"));
        assert!(!is_supported_archive_path(&base.join("folder.zip").to_string_lossy()));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_enum_skip_and_next_atomicity_and_s_false_contract() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_counters();

        {
            let cmds: Vec<IExplorerCommand> = vec![
                BayzipExplorerCommand::new(CommandAction::CompressGamer).into(),
                BayzipExplorerCommand::new(CommandAction::CompressBay).into(),
                BayzipExplorerCommand::new(CommandAction::ExtractHere).into(),
            ];
            let enumerator: IEnumExplorerCommand = BayzipEnumExplorerCommand::new(cmds).into();
            let vtbl = enumerator.vtable();

            // Skip 2 items cleanly -> S_OK
            let hr_skip_ok = unsafe { (vtbl.Skip)(enumerator.as_raw(), 2) };
            assert_eq!(hr_skip_ok, S_OK);

            // Requesting 2 more when only 1 remains -> S_FALSE (fetched == 1)
            let mut slots: [Option<IExplorerCommand>; 2] = [None, None];
            let mut fetched = 0u32;
            let hr = unsafe { enumerator.Next(&mut slots, Some(&mut fetched)) };
            assert_eq!(hr, S_FALSE);
            assert_eq!(fetched, 1);
            assert!(slots[0].is_some());
            assert!(slots[1].is_none());

            // Skipping at EOF returns S_FALSE
            let hr_skip_eof = unsafe { (vtbl.Skip)(enumerator.as_raw(), 1) };
            assert_eq!(hr_skip_eof, S_FALSE);

            // Reset restores cursor; Skip(0) returns S_OK; Skip past end returns S_FALSE
            assert!(unsafe { enumerator.Reset() }.is_ok());
            assert_eq!(unsafe { (vtbl.Skip)(enumerator.as_raw(), 0) }, S_OK);
            assert_eq!(unsafe { (vtbl.Skip)(enumerator.as_raw(), 10) }, S_FALSE);

            // After Skip(10), cursor is at end (len = 3), Reset restores to 0
            assert!(unsafe { enumerator.Reset() }.is_ok());
            let mut one: [Option<IExplorerCommand>; 1] = [None];
            let mut fetched1 = 0u32;
            assert_eq!(unsafe { enumerator.Next(&mut one, Some(&mut fetched1)) }, S_OK);
            assert_eq!(fetched1, 1);
        }

        assert!(can_unload_module());
        reset_counters();
    }
}
