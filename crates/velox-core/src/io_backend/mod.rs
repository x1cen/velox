use crate::config::EngineConfig;
use crate::control::PauseCancelControl;
use crate::error::VeloxError;
use crate::fs_util::preserve_file_metadata;
use crate::types::{CopyMethod, EngineCapabilities, FileId};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;

#[derive(Debug, Clone)]
pub struct CopyOutcome {
    pub bytes_copied: u64,
    pub method: CopyMethod,
    pub source_blake3: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SmallFileWork {
    pub id: FileId,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub size: u64,
}

static CAPS: OnceLock<EngineCapabilities> = OnceLock::new();

pub fn detect_capabilities() -> EngineCapabilities {
    CAPS.get_or_init(|| {
        #[cfg(target_os = "linux")]
        {
            let has_io_uring = linux::probe_io_uring();
            let has_copy_file_range = linux::probe_copy_file_range();
            EngineCapabilities {
                os_name: "Linux".to_string(),
                has_io_uring,
                has_copy_file_range,
                has_reflink_support: true,
                has_win32_native: false,
            }
        }
        #[cfg(target_os = "windows")]
        {
            EngineCapabilities {
                os_name: "Windows".to_string(),
                has_io_uring: false,
                has_copy_file_range: false,
                has_reflink_support: false,
                has_win32_native: true,
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            EngineCapabilities {
                os_name: std::env::consts::OS.to_string(),
                has_io_uring: false,
                has_copy_file_range: false,
                has_reflink_support: false,
                has_win32_native: false,
            }
        }
    })
    .clone()
}

/// Copies a single large file using the fastest available OS-native mechanism.
pub fn copy_large_file(
    src: &Path,
    dst: &Path,
    size: u64,
    compute_source_hash: bool,
    cfg: &EngineConfig,
    control: &PauseCancelControl,
    mut on_bytes: impl FnMut(u64),
) -> Result<CopyOutcome, VeloxError> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| VeloxError::io(parent, e))?;
    }

    // When inline BLAKE3 hashing is requested, buffered streaming computes the source digest in a
    // single read pass while writing the destination — avoiding a second full read of huge files.
    // On Linux without inline hashing (or when reflink is desired for instant CoW clones), use
    // native kernel-space paths (`FICLONE` / `copy_file_range`).
    #[cfg(target_os = "linux")]
    {
        if !compute_source_hash || cfg.use_reflink {
            let outcome = linux::copy_large_linux(
                src,
                dst,
                size,
                cfg.use_reflink,
                cfg.chunk_size,
                compute_source_hash,
                control,
                &mut on_bytes,
            )?;
            if cfg.preserve_metadata {
                let _ = preserve_file_metadata(src, dst);
            }
            return Ok(outcome);
        }
    }

    #[cfg(target_os = "windows")]
    {
        if !compute_source_hash {
            let outcome =
                windows::copy_file_ex(src, dst, size, control, &mut on_bytes)?;
            if cfg.preserve_metadata {
                let _ = preserve_file_metadata(src, dst);
            }
            return Ok(outcome);
        }
    }

    let _ = size;
    let outcome = copy_buffered_with_hash(
        src,
        dst,
        compute_source_hash,
        cfg.chunk_size,
        control,
        on_bytes,
    )?;
    if cfg.preserve_metadata {
        let _ = preserve_file_metadata(src, dst);
    }
    Ok(outcome)
}

/// Copies a batch of small files using Linux `io_uring` when enabled & supported,
/// otherwise executes fast buffered/std copies for each file in the slice.
pub fn copy_small_file_batch(
    batch: &[SmallFileWork],
    compute_source_hash: bool,
    cfg: &EngineConfig,
    control: &PauseCancelControl,
    mut on_file_done: impl FnMut(&SmallFileWork, Result<CopyOutcome, VeloxError>),
) {
    #[cfg(target_os = "linux")]
    {
        if cfg.use_io_uring && !compute_source_hash && detect_capabilities().has_io_uring {
            linux::copy_small_batch_io_uring(
                batch,
                cfg.small_file_threshold as usize,
                cfg.preserve_metadata,
                control,
                &mut on_file_done,
            );
            return;
        }
    }

    let buf_size = cfg.chunk_size.clamp(16 * 1024, 512 * 1024);
    for work in batch {
        if let Err(err) = control.check_file(work.id) {
            on_file_done(work, Err(err));
            continue;
        }
        let res = (|| {
            if let Some(parent) = work.destination.parent() {
                fs::create_dir_all(parent).map_err(|e| VeloxError::io(parent, e))?;
            }
            let outcome = copy_buffered_with_hash(
                &work.source,
                &work.destination,
                compute_source_hash,
                buf_size,
                control,
                |_| {},
            )?;
            if cfg.preserve_metadata {
                let _ = preserve_file_metadata(&work.source, &work.destination);
            }
            Ok(outcome)
        })();
        on_file_done(work, res);
    }
}

/// Cross-platform buffered file copy with optional single-pass BLAKE3 hashing of the source bytes.
pub fn copy_buffered_with_hash(
    src: &Path,
    dst: &Path,
    compute_hash: bool,
    chunk_size: usize,
    control: &PauseCancelControl,
    mut on_bytes: impl FnMut(u64),
) -> Result<CopyOutcome, VeloxError> {
    let mut reader = File::open(src).map_err(|e| VeloxError::io(src, e))?;
    let mut writer = File::create(dst).map_err(|e| VeloxError::io(dst, e))?;
    let mut hasher = compute_hash.then(blake3::Hasher::new);

    let alloc = chunk_size.clamp(64 * 1024, 8 * 1024 * 1024);
    let mut buf = vec![0u8; alloc];
    let mut total: u64 = 0;

    loop {
        if let Err(err) = control.wait_if_paused_or_cancelled() {
            drop(writer);
            let _ = fs::remove_file(dst);
            return Err(err);
        }
        if control.take_skip_current() {
            drop(writer);
            let _ = fs::remove_file(dst);
            return Err(VeloxError::Skipped("Skipped by user".into()));
        }

        let n = reader.read(&mut buf).map_err(|e| VeloxError::io(src, e))?;
        if n == 0 {
            break;
        }
        if let Some(h) = hasher.as_mut() {
            if n >= 128 * 1024 {
                h.update_rayon(&buf[..n]);
            } else {
                h.update(&buf[..n]);
            }
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| VeloxError::io(dst, e))?;
        total = total.saturating_add(n as u64);
        on_bytes(n as u64);
    }

    writer.flush().map_err(|e| VeloxError::io(dst, e))?;
    let source_blake3 = hasher.map(|h| h.finalize().to_hex().to_string());

    Ok(CopyOutcome {
        bytes_copied: total,
        method: CopyMethod::Buffered,
        source_blake3,
    })
}
