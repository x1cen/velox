use crate::control::PauseCancelControl;
use crate::error::VeloxError;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const HASH_BUF_SIZE: usize = 1024 * 1024; // 1 MiB
const RAYON_THRESHOLD: usize = 128 * 1024; // 128 KiB

/// Computes the BLAKE3 hex digest of `path` cooperatively, honoring pause/cancel.
pub fn hash_file_blake3(
    path: &Path,
    control: &PauseCancelControl,
    mut on_bytes: impl FnMut(u64),
) -> Result<String, VeloxError> {
    let mut file = File::open(path).map_err(|e| VeloxError::io(path, e))?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; HASH_BUF_SIZE];

    loop {
        control.wait_if_paused_or_cancelled()?;
        let n = file.read(&mut buf).map_err(|e| VeloxError::io(path, e))?;
        if n == 0 {
            break;
        }
        if n >= RAYON_THRESHOLD {
            hasher.update_rayon(&buf[..n]);
        } else {
            hasher.update(&buf[..n]);
        }
        on_bytes(n as u64);
    }

    Ok(hasher.finalize().to_hex().to_string())
}

/// Verifies that `dst` matches `src` using BLAKE3 checksums.
/// Always freshly hashes `dst` from disk so silent storage corruption is caught.
pub fn verify_pair(
    src: &Path,
    dst: &Path,
    cached_src_hash: Option<&str>,
    control: &PauseCancelControl,
    mut on_bytes: impl FnMut(u64),
) -> Result<(String, String), VeloxError> {
    let src_hash = match cached_src_hash {
        Some(h) if !h.is_empty() => h.to_string(),
        _ => hash_file_blake3(src, control, |_| {})?,
    };
    let dst_hash = hash_file_blake3(dst, control, &mut on_bytes)?;

    if src_hash == dst_hash {
        Ok((src_hash, dst_hash))
    } else {
        Err(VeloxError::ChecksumMismatch {
            expected: src_hash,
            actual: dst_hash,
        })
    }
}
