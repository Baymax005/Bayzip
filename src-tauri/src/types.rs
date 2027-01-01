use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroize;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ArchiveFormat {
    Bay,
    Zip,
    SevenZip,
    Tar,
    TarGz,
    Rar,
    Bzip2,
    Xz,
    Zstd,
    Iso,
    Cab,
    Unknown,
}

#[derive(Serialize, Clone, Debug)]
pub struct SystemSpecs {
    pub total_ram_gb: f64,
    pub free_ram_gb: f64,
    pub cpu_cores: usize,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct StartupCommand {
    pub action: Option<String>,
    pub format: Option<String>,
    pub paths: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SelectedItemInfo {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ArchiveEntryItem {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct ArchiveEntryPreview {
    pub name: String,
    pub size: u64,
    pub preview_type: String,
    pub content: Option<String>,
    pub mime_type: Option<String>,
    pub is_restricted: bool,
    pub warning: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct ArchiveInfo {
    pub path: String,
    pub filename: String,
    pub size: u64,
    pub format: String,
    pub is_archive: bool,
    pub is_encrypted: bool,
    pub file_count: usize,
    pub total_uncompressed_size: u64,
    pub entries: Vec<ArchiveEntryItem>,
}

#[derive(Deserialize, Clone)]
pub struct CompressPayload {
    pub files: Vec<String>,
    pub format: String,
    pub algorithm: String,
    pub slider_value: i32,
    pub custom_name: Option<String>,
    pub encryption: Option<String>,
    pub password: Option<String>,
    pub output_dir: Option<String>,
    pub smart_bypass: Option<bool>,
    pub excluded_paths: Option<Vec<String>>,
}

impl std::fmt::Debug for CompressPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompressPayload")
            .field("files", &self.files)
            .field("format", &self.format)
            .field("algorithm", &self.algorithm)
            .field("slider_value", &self.slider_value)
            .field("custom_name", &self.custom_name)
            .field("encryption", &self.encryption)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("output_dir", &self.output_dir)
            .field("smart_bypass", &self.smart_bypass)
            .field("excluded_paths", &self.excluded_paths)
            .finish()
    }
}

impl Drop for CompressPayload {
    fn drop(&mut self) {
        if let Some(ref mut pwd) = self.password {
            pwd.zeroize();
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct CompressProgress {
    pub percent: f64,
    pub current_file: String,
    pub bytes_processed: u64,
    pub total_bytes: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct CompressResponse {
    pub success: bool,
    pub output_path: String,
    pub original_size: u64,
    pub compressed_size: u64,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct ExtractProgress {
    pub percent: f64,
    pub current_file: String,
    pub bytes_extracted: u64,
    pub total_bytes: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct ExtractResponse {
    pub success: bool,
    pub output_directory: String,
    pub file_count: usize,
    pub bytes_extracted: u64,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct TestArchiveProgress {
    pub percent: f64,
    pub current_file: String,
    pub bytes_tested: u64,
    pub total_bytes: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct TestArchiveErrorItem {
    pub file_name: String,
    pub error: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct TestArchiveResponse {
    pub success: bool,
    pub is_ok: bool,
    pub total_files: usize,
    pub tested_files: usize,
    pub total_bytes: u64,
    pub errors: Vec<TestArchiveErrorItem>,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TaskCancelToken(pub Arc<AtomicBool>);

impl TaskCancelToken {
    pub fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

impl Default for TaskCancelToken {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_task_cancel_token_lifecycle() {
        let token = TaskCancelToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn test_task_cancel_tokens_are_isolated() {
        let token1 = TaskCancelToken::new();
        let token2 = TaskCancelToken::new();
        token1.cancel();
        assert!(token1.is_cancelled());
        assert!(!token2.is_cancelled());
    }

    #[test]
    fn test_compress_payload_debug_redacts_password() {
        let payload = CompressPayload {
            files: vec!["D:\\work\\data.txt".to_string()],
            format: ".bay".to_string(),
            algorithm: "Zstandard".to_string(),
            slider_value: 50,
            custom_name: None,
            encryption: Some("aes256".to_string()),
            password: Some("SuperSecretPassword123!".to_string()),
            output_dir: None,
            smart_bypass: Some(true),
            excluded_paths: None,
        };
        let formatted = format!("{:?}", payload);
        assert!(!formatted.contains("SuperSecretPassword123!"));
        assert!(formatted.contains("[REDACTED]"));
    }
}
