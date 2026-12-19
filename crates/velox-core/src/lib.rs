pub mod config;
pub mod control;
pub mod engine;
pub mod error;
pub mod fs_util;
pub mod integration;
pub mod io_backend;
pub mod power;
pub mod queue;
pub mod scanner;
pub mod types;
pub mod verify;

pub use config::EngineConfig;
pub use control::PauseCancelControl;
pub use error::VeloxError;
pub use fs_util::{
    auto_rename_path, available_disk_space, export_b3sum_report, format_bytes, format_duration,
    format_speed, validate_transfer_paths,
};
pub use integration::{
    FileManagerKind, IntegrationStatus, detect_integrations, generate_windows_reg,
    install_integration, uninstall_integration,
};
pub use io_backend::detect_capabilities;
pub use power::{AutoPowerController, PowerAction, PowerExecutor, PowerState};
pub use queue::QueueManager;
pub use types::{
    ConflictDecision, ConflictPolicy, ConflictPrompt, CopyMethod, EngineCapabilities, FileEntry,
    FileId, FileStatus, JobId, JobSnapshot, JobSpec, JobStatus, Operation,
};
pub use verify::hash_file_blake3;
