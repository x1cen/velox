use crate::error::VeloxError;
use crate::types::JobSnapshot;
use std::fs::{self, File, FileTimes};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Returns available free bytes on the filesystem backing `path` (or its nearest existing ancestor).
pub fn available_disk_space(path: &Path) -> Option<u64> {
    let mut current = path;
    while !current.exists() {
        current = current.parent()?;
    }
    platform_available_disk_space(current)
}

#[cfg(unix)]
fn platform_available_disk_space(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc == 0 {
        // f_bavail is blocks available to unprivileged users; f_frsize is fundamental block size.
        #[allow(clippy::unnecessary_cast)]
        Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
fn platform_available_disk_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_available: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok != 0 { Some(free_available) } else { None }
}

#[cfg(not(any(unix, target_os = "windows")))]
fn platform_available_disk_space(_path: &Path) -> Option<u64> {
    None
}

/// Validates that `src` is not copied onto itself or into a descendant directory of itself.
pub fn validate_transfer_paths(src: &Path, dst: &Path) -> Result<(), VeloxError> {
    let norm_src = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let norm_dst = canonicalize_with_missing_tail(dst);

    if norm_src == norm_dst {
        return Err(VeloxError::SelfCopy {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
        });
    }

    if src.is_dir() && norm_dst.starts_with(&norm_src) {
        return Err(VeloxError::SelfCopy {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
        });
    }

    Ok(())
}

fn canonicalize_with_missing_tail(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let mut missing = Vec::new();
    let mut cur = path;
    while !cur.exists() {
        if let Some(name) = cur.file_name() {
            missing.push(name.to_os_string());
        } else {
            break;
        }
        if let Some(parent) = cur.parent() {
            cur = parent;
        } else {
            break;
        }
    }
    let mut base = fs::canonicalize(cur).unwrap_or_else(|_| cur.to_path_buf());
    for part in missing.into_iter().rev() {
        base.push(part);
    }
    base
}

/// Computes a non-colliding sibling path like `name (1).ext`, `name (2).ext`, etc.
pub fn auto_rename_path(dst: &Path) -> PathBuf {
    if !dst.exists() {
        return dst.to_path_buf();
    }
    let parent = dst.parent().unwrap_or_else(|| Path::new("."));
    let stem = dst
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let ext = dst.extension().map(|e| e.to_string_lossy().into_owned());

    for idx in 1..10_000u32 {
        let candidate_name = match &ext {
            Some(ext) if !ext.is_empty() => format!("{stem} ({idx}).{ext}"),
            _ => format!("{stem} ({idx})"),
        };
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}_copy"))
}

/// Copies modification time and file permissions from `src` to `dst`.
pub fn preserve_file_metadata(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = fs::metadata(src)?;
    let _ = fs::set_permissions(dst, meta.permissions());
    if let Ok(modified) = meta.modified()
        && let Ok(file) = File::options().write(true).open(dst)
    {
        let times = FileTimes::new().set_modified(modified);
        let _ = file.set_times(times);
    }
    Ok(())
}

/// Writes a standard BLAKE3 checksum manifest (`<hex>  <relative_path>`) for a job.
pub fn export_b3sum_report(job: &JobSnapshot, out_path: &Path) -> std::io::Result<()> {
    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = File::create(out_path)?;
    for entry in &job.files {
        if entry.is_dir {
            continue;
        }
        if let Some(hash) = entry
            .dest_blake3
            .as_deref()
            .or(entry.source_blake3.as_deref())
        {
            let rel = entry.relative_path.to_string_lossy().replace('\\', "/");
            writeln!(file, "{hash}  {rel}")?;
        }
    }
    file.flush()
}

/// Copies a symbolic link without following its target.
pub fn copy_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
    let target = fs::read_link(src)?;
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    if dst.symlink_metadata().is_ok() {
        let _ = fs::remove_file(dst);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, dst)
    }
    #[cfg(target_os = "windows")]
    {
        if src.metadata().map(|m| m.is_dir()).unwrap_or(false) {
            std::os::windows::fs::symlink_dir(target, dst)
        } else {
            std::os::windows::fs::symlink_file(target, dst)
        }
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = target;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Symlinks not supported on this platform",
        ))
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut idx = 0;
    while value >= 1024.0 && idx < UNITS.len() - 1 {
        value /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[idx])
    }
}

pub fn format_speed(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 B/s".to_string();
    }
    const UNITS: [&str; 5] = ["B/s", "KiB/s", "MiB/s", "GiB/s", "TiB/s"];
    let mut value = bytes_per_sec;
    let mut idx = 0;
    while value >= 1024.0 && idx < UNITS.len() - 1 {
        value /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{value:.0} B/s")
    } else {
        format!("{value:.1} {}", UNITS[idx])
    }
}

pub fn format_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}h {m:02}m {s:02}s")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn auto_rename_generates_unique_names() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("photo.jpg");
        assert_eq!(auto_rename_path(&file), file);

        fs::write(&file, b"a").unwrap();
        let first = auto_rename_path(&file);
        assert_eq!(first, dir.path().join("photo (1).jpg"));

        fs::write(&first, b"b").unwrap();
        let second = auto_rename_path(&file);
        assert_eq!(second, dir.path().join("photo (2).jpg"));

        let no_ext = dir.path().join("README");
        fs::write(&no_ext, b"x").unwrap();
        assert_eq!(auto_rename_path(&no_ext), dir.path().join("README (1)"));
    }

    #[test]
    fn validate_rejects_self_and_descendant_copy() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("folder");
        fs::create_dir_all(src.join("nested")).unwrap();

        assert!(validate_transfer_paths(&src, &src).is_err());
        assert!(validate_transfer_paths(&src, &src.join("nested")).is_err());
        assert!(validate_transfer_paths(&src, &src.join("nested/sub")).is_err());
        assert!(validate_transfer_paths(&src, &dir.path().join("other")).is_ok());
    }

    #[test]
    fn formatters_output_clean_strings() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_speed(0.0), "0 B/s");
        assert_eq!(format_speed(1024.0 * 1024.0 * 12.5), "12.5 MiB/s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(125), "2m 05s");
        assert_eq!(format_duration(3723), "1h 02m 03s");
    }
}
