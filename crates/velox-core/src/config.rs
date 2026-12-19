use crate::error::VeloxError;
use crate::types::ConflictPolicy;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineConfig {
    pub small_file_threshold: u64,
    pub small_file_workers: usize,
    pub large_file_workers: usize,
    pub chunk_size: usize,
    pub use_io_uring: bool,
    pub use_reflink: bool,
    pub default_verify_blake3: bool,
    pub default_conflict_policy: ConflictPolicy,
    pub preserve_metadata: bool,
    pub max_concurrent_jobs: usize,
    pub auto_power_countdown_secs: u64,
}

impl Default for EngineConfig {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        Self {
            small_file_threshold: 256 * 1024, // 256 KiB
            small_file_workers: cpus.clamp(4, 16),
            large_file_workers: (cpus / 2).clamp(2, 4),
            chunk_size: 4 * 1024 * 1024, // 4 MiB
            use_io_uring: true,
            use_reflink: true,
            default_verify_blake3: true,
            default_conflict_policy: ConflictPolicy::Ask,
            preserve_metadata: true,
            max_concurrent_jobs: 1,
            auto_power_countdown_secs: 30,
        }
    }
}

impl EngineConfig {
    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("velox").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&content).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), VeloxError> {
        let path = Self::config_path()
            .ok_or_else(|| VeloxError::Config("Could not determine OS config directory".into()))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| VeloxError::io(parent, e))?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|e| VeloxError::Config(e.to_string()))?;
        fs::write(&path, json).map_err(|e| VeloxError::io(&path, e))
    }

    pub fn normalized(&self) -> Self {
        let mut cfg = self.clone();
        cfg.small_file_workers = cfg.small_file_workers.clamp(1, 64);
        cfg.large_file_workers = cfg.large_file_workers.clamp(1, 16);
        cfg.chunk_size = cfg.chunk_size.clamp(64 * 1024, 64 * 1024 * 1024);
        cfg.max_concurrent_jobs = cfg.max_concurrent_jobs.clamp(1, 8);
        cfg.auto_power_countdown_secs = cfg.auto_power_countdown_secs.clamp(5, 300);
        cfg
    }
}
