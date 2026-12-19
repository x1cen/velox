use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct JobId(pub u64);

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FileId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Copy,
    Move,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Move => "Move",
        }
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ConflictPolicy {
    #[default]
    Ask,
    Overwrite,
    OverwriteIfNewer,
    Skip,
    AutoRename,
}

impl ConflictPolicy {
    pub const ALL: [Self; 5] = [
        Self::Ask,
        Self::Overwrite,
        Self::OverwriteIfNewer,
        Self::Skip,
        Self::AutoRename,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask each time",
            Self::Overwrite => "Overwrite all",
            Self::OverwriteIfNewer => "Overwrite if newer",
            Self::Skip => "Skip existing",
            Self::AutoRename => "Auto-rename",
        }
    }
}

impl fmt::Display for ConflictPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictDecision {
    Overwrite,
    Skip,
    Rename,
    OverwriteAll,
    SkipAll,
    CancelJob,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictPrompt {
    pub job_id: JobId,
    pub file_id: FileId,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub source_size: u64,
    pub dest_size: u64,
    pub source_mtime: Option<SystemTime>,
    pub dest_mtime: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CopyMethod {
    Reflink,
    IoUring,
    CopyFileRange,
    Win32CopyFileEx,
    Buffered,
    AtomicRename,
    Symlink,
    Directory,
}

impl CopyMethod {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reflink => "reflink",
            Self::IoUring => "io_uring",
            Self::CopyFileRange => "copy_file_range",
            Self::Win32CopyFileEx => "CopyFileExW",
            Self::Buffered => "buffered",
            Self::AtomicRename => "rename",
            Self::Symlink => "symlink",
            Self::Directory => "mkdir",
        }
    }
}

impl fmt::Display for CopyMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobStatus {
    Queued,
    Scanning,
    Running,
    Verifying,
    Paused,
    Completed,
    CompletedWithErrors,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Scanning => "Scanning",
            Self::Running => "Transferring",
            Self::Verifying => "Verifying BLAKE3",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::CompletedWithErrors => "Done (errors)",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Scanning | Self::Running | Self::Verifying | Self::Paused)
    }

    pub fn is_finished(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::CompletedWithErrors | Self::Failed | Self::Cancelled
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileStatus {
    Pending,
    Copying,
    Verifying,
    Completed,
    Verified,
    Skipped(String),
    Failed(String),
    VerificationFailed { expected: String, actual: String },
}

impl FileStatus {
    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::VerificationFailed { .. })
    }

    pub fn is_done(&self) -> bool {
        matches!(self, Self::Completed | Self::Verified)
    }

    pub fn is_skipped(&self) -> bool {
        matches!(self, Self::Skipped(_))
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Copying => "Copying",
            Self::Verifying => "Verifying",
            Self::Completed => "Done",
            Self::Verified => "Verified",
            Self::Skipped(_) => "Skipped",
            Self::Failed(_) => "Failed",
            Self::VerificationFailed { .. } => "Hash mismatch",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub id: FileId,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub relative_path: PathBuf,
    pub source_root: PathBuf,
    pub size: u64,
    pub bytes_copied: u64,
    pub bytes_verified: u64,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub status: FileStatus,
    pub method: Option<CopyMethod>,
    pub source_blake3: Option<String>,
    pub dest_blake3: Option<String>,
    pub attempts: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSpec {
    pub operation: Operation,
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub verify_blake3: bool,
    pub conflict_policy: ConflictPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSnapshot {
    pub id: JobId,
    pub operation: Operation,
    pub sources: Vec<PathBuf>,
    pub destination: PathBuf,
    pub verify_blake3: bool,
    pub conflict_policy: ConflictPolicy,
    pub status: JobStatus,
    pub total_files: usize,
    pub total_bytes: u64,
    pub bytes_copied: u64,
    pub bytes_verified: u64,
    pub files_done: usize,
    pub files_verified: usize,
    pub files_failed: usize,
    pub files_skipped: usize,
    pub current_file: Option<String>,
    pub current_method: Option<CopyMethod>,
    pub current_speed_bps: f64,
    pub avg_speed_bps: f64,
    pub peak_speed_bps: f64,
    pub eta_secs: Option<u64>,
    pub elapsed_secs: f64,
    pub speed_history: Vec<f64>,
    pub active_conflict: Option<ConflictPrompt>,
    pub files: Vec<FileEntry>,
    pub free_space_bytes: Option<u64>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

impl JobSnapshot {
    pub fn progress_ratio(&self) -> f32 {
        if self.status == JobStatus::Completed {
            return 1.0;
        }
        if self.total_bytes == 0 {
            if self.total_files == 0 {
                return 0.0;
            }
            let handled = self.files_done + self.files_failed + self.files_skipped;
            return (handled as f32 / self.total_files as f32).clamp(0.0, 1.0);
        }
        if self.verify_blake3 && matches!(self.status, JobStatus::Verifying) {
            let copy_part = (self.bytes_copied as f64 / self.total_bytes as f64).min(1.0) * 0.7;
            let verify_part = (self.bytes_verified as f64 / self.total_bytes as f64).min(1.0) * 0.3;
            return (copy_part + verify_part).clamp(0.0, 1.0) as f32;
        }
        let ratio = self.bytes_copied as f64 / self.total_bytes as f64;
        ratio.clamp(0.0, 1.0) as f32
    }

    pub fn display_title(&self) -> String {
        if self.sources.is_empty() {
            return format!("{} Job {}", self.operation.label(), self.id);
        }
        let first = self.sources[0]
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.sources[0].display().to_string());
        if self.sources.len() == 1 {
            first
        } else {
            format!("{first} +{} more", self.sources.len() - 1)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineCapabilities {
    pub os_name: String,
    pub has_io_uring: bool,
    pub has_copy_file_range: bool,
    pub has_reflink_support: bool,
    pub has_win32_native: bool,
}

impl EngineCapabilities {
    pub fn summary_badge(&self) -> String {
        if self.has_win32_native {
            return "Win32 CopyFileExW".to_string();
        }
        let mut parts = Vec::new();
        if self.has_io_uring {
            parts.push("io_uring");
        }
        if self.has_copy_file_range {
            parts.push("copy_file_range");
        }
        if self.has_reflink_support {
            parts.push("FICLONE");
        }
        if parts.is_empty() {
            format!("{} • Parallel Buffered", self.os_name)
        } else {
            parts.join(" + ")
        }
    }
}
