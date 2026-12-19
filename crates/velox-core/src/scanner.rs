use crate::control::PauseCancelControl;
use crate::error::VeloxError;
use crate::fs_util::{available_disk_space, validate_transfer_paths};
use crate::types::{FileEntry, FileId, FileStatus, JobSpec};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub struct ScanResult {
    pub entries: Vec<FileEntry>,
    pub total_bytes: u64,
    pub total_files: usize,
    pub free_space_bytes: Option<u64>,
    pub warnings: Vec<String>,
}

pub fn scan_job(
    spec: &JobSpec,
    control: &PauseCancelControl,
) -> Result<ScanResult, VeloxError> {
    let mut entries = Vec::new();
    let mut warnings = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut next_id: usize = 0;

    let dest_root = &spec.destination;

    for src in &spec.sources {
        control.wait_if_paused_or_cancelled()?;

        let meta = match fs::symlink_metadata(src) {
            Ok(m) => m,
            Err(e) => {
                warnings.push(format!("Cannot read source '{}': {e}", src.display()));
                entries.push(FileEntry {
                    id: FileId(next_id),
                    source: src.clone(),
                    destination: dest_root.join(src.file_name().unwrap_or_default()),
                    relative_path: PathBuf::from(src.file_name().unwrap_or_default()),
                    source_root: src.clone(),
                    size: 0,
                    bytes_copied: 0,
                    bytes_verified: 0,
                    is_dir: false,
                    is_symlink: false,
                    status: FileStatus::Failed(format!("Source unavailable: {e}")),
                    method: None,
                    source_blake3: None,
                    dest_blake3: None,
                    attempts: 1,
                });
                next_id += 1;
                continue;
            }
        };

        let root_name = src
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("item"));
        let target_base = dest_root.join(&root_name);

        validate_transfer_paths(src, &target_base)?;

        if meta.file_type().is_symlink() {
            entries.push(FileEntry {
                id: FileId(next_id),
                source: src.clone(),
                destination: target_base,
                relative_path: root_name,
                source_root: src.clone(),
                size: 0,
                bytes_copied: 0,
                bytes_verified: 0,
                is_dir: false,
                is_symlink: true,
                status: FileStatus::Pending,
                method: None,
                source_blake3: None,
                dest_blake3: None,
                attempts: 0,
            });
            next_id += 1;
            continue;
        }

        if meta.is_file() {
            let size = meta.len();
            total_bytes = total_bytes.saturating_add(size);
            entries.push(FileEntry {
                id: FileId(next_id),
                source: src.clone(),
                destination: target_base,
                relative_path: root_name,
                source_root: src.clone(),
                size,
                bytes_copied: 0,
                bytes_verified: 0,
                is_dir: false,
                is_symlink: false,
                status: FileStatus::Pending,
                method: None,
                source_blake3: None,
                dest_blake3: None,
                attempts: 0,
            });
            next_id += 1;
            continue;
        }

        if meta.is_dir() {
            let mut dir_entries = Vec::new();
            let mut file_entries = Vec::new();

            for item in WalkDir::new(src).follow_links(false) {
                control.wait_if_paused_or_cancelled()?;

                match item {
                    Ok(dent) => {
                        let path = dent.path();
                        let rel_from_src = path.strip_prefix(src).unwrap_or(Path::new(""));
                        let relative_path = if rel_from_src.as_os_str().is_empty() {
                            root_name.clone()
                        } else {
                            root_name.join(rel_from_src)
                        };
                        let destination = dest_root.join(&relative_path);
                        let ft = dent.file_type();

                        if ft.is_dir() {
                            dir_entries.push(FileEntry {
                                id: FileId(0),
                                source: path.to_path_buf(),
                                destination,
                                relative_path,
                                source_root: src.clone(),
                                size: 0,
                                bytes_copied: 0,
                                bytes_verified: 0,
                                is_dir: true,
                                is_symlink: false,
                                status: FileStatus::Pending,
                                method: None,
                                source_blake3: None,
                                dest_blake3: None,
                                attempts: 0,
                            });
                        } else if ft.is_symlink() {
                            file_entries.push(FileEntry {
                                id: FileId(0),
                                source: path.to_path_buf(),
                                destination,
                                relative_path,
                                source_root: src.clone(),
                                size: 0,
                                bytes_copied: 0,
                                bytes_verified: 0,
                                is_dir: false,
                                is_symlink: true,
                                status: FileStatus::Pending,
                                method: None,
                                source_blake3: None,
                                dest_blake3: None,
                                attempts: 0,
                            });
                        } else if ft.is_file() {
                            let (size, status) = match dent.metadata() {
                                Ok(m) => (m.len(), FileStatus::Pending),
                                Err(e) => (0, FileStatus::Failed(format!("Metadata error: {e}"))),
                            };
                            total_bytes = total_bytes.saturating_add(size);
                            file_entries.push(FileEntry {
                                id: FileId(0),
                                source: path.to_path_buf(),
                                destination,
                                relative_path,
                                source_root: src.clone(),
                                size,
                                bytes_copied: 0,
                                bytes_verified: 0,
                                is_dir: false,
                                is_symlink: false,
                                status,
                                method: None,
                                source_blake3: None,
                                dest_blake3: None,
                                attempts: 0,
                            });
                        }
                    }
                    Err(err) => {
                        let bad_path = err
                            .path()
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| src.clone());
                        warnings.push(format!("Walk error at '{}': {err}", bad_path.display()));
                        file_entries.push(FileEntry {
                            id: FileId(0),
                            source: bad_path.clone(),
                            destination: dest_root.join(bad_path.file_name().unwrap_or_default()),
                            relative_path: PathBuf::from(bad_path.file_name().unwrap_or_default()),
                            source_root: src.clone(),
                            size: 0,
                            bytes_copied: 0,
                            bytes_verified: 0,
                            is_dir: false,
                            is_symlink: false,
                            status: FileStatus::Failed(format!("Read error: {err}")),
                            method: None,
                            source_blake3: None,
                            dest_blake3: None,
                            attempts: 1,
                        });
                    }
                }
            }

            // Directories first so parent hierarchy exists before parallel file copies begin.
            for mut d in dir_entries {
                d.id = FileId(next_id);
                next_id += 1;
                entries.push(d);
            }
            for mut f in file_entries {
                f.id = FileId(next_id);
                next_id += 1;
                entries.push(f);
            }
        }
    }

    let free_space_bytes = available_disk_space(dest_root);
    if let Some(free) = free_space_bytes
        && total_bytes > free
    {
        warnings.push(format!(
            "Destination may not have enough free space (need {}, available {})",
            crate::fs_util::format_bytes(total_bytes),
            crate::fs_util::format_bytes(free)
        ));
    }

    let total_files = entries.iter().filter(|e| !e.is_dir).count();
    Ok(ScanResult {
        entries,
        total_bytes,
        total_files,
        free_space_bytes,
        warnings,
    })
}
