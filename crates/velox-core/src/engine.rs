use crate::config::EngineConfig;
use crate::control::PauseCancelControl;
use crate::error::VeloxError;
use crate::fs_util::{auto_rename_path, copy_symlink, preserve_file_metadata};
use crate::io_backend::{SmallFileWork, copy_large_file, copy_small_file_batch, detect_capabilities};
use crate::scanner::scan_job;
use crate::types::{
    ConflictDecision, ConflictPolicy, ConflictPrompt, CopyMethod, FileEntry, FileId, FileStatus,
    JobId, JobSnapshot, JobSpec, JobStatus, Operation,
};
use crate::verify::verify_pair;
use parking_lot::RwLock;
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

pub struct JobRecord {
    pub id: JobId,
    pub spec: JobSpec,
    pub status: JobStatus,
    pub total_files: usize,
    pub total_bytes: u64,
    pub bytes_copied: u64,
    pub bytes_verified: u64,
    pub current_file: Option<String>,
    pub current_method: Option<CopyMethod>,
    pub current_speed_bps: f64,
    pub peak_speed_bps: f64,
    pub elapsed_before_pause_secs: f64,
    pub active_started_at: Option<Instant>,
    pub speed_history: Vec<f64>,
    pub last_sample_bytes: u64,
    pub last_sample_time: Option<Instant>,
    pub active_conflict: Option<ConflictPrompt>,
    pub files: Vec<FileEntry>,
    pub free_space_bytes: Option<u64>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

impl JobRecord {
    pub fn new(id: JobId, spec: JobSpec) -> Self {
        Self {
            id,
            spec,
            status: JobStatus::Queued,
            total_files: 0,
            total_bytes: 0,
            bytes_copied: 0,
            bytes_verified: 0,
            current_file: None,
            current_method: None,
            current_speed_bps: 0.0,
            peak_speed_bps: 0.0,
            elapsed_before_pause_secs: 0.0,
            active_started_at: None,
            speed_history: Vec::with_capacity(64),
            last_sample_bytes: 0,
            last_sample_time: None,
            active_conflict: None,
            files: Vec::new(),
            free_space_bytes: None,
            warnings: Vec::new(),
            error: None,
        }
    }

    pub fn start_clock(&mut self) {
        if self.active_started_at.is_none() {
            let now = Instant::now();
            self.active_started_at = Some(now);
            self.last_sample_time = Some(now);
            self.last_sample_bytes = self.bytes_copied.saturating_add(self.bytes_verified);
        }
    }

    pub fn pause_clock(&mut self) {
        if let Some(started) = self.active_started_at.take() {
            self.elapsed_before_pause_secs += started.elapsed().as_secs_f64();
        }
        self.current_speed_bps = 0.0;
        self.last_sample_time = None;
    }

    pub fn elapsed_secs(&self) -> f64 {
        let live = self
            .active_started_at
            .map(|s| s.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        self.elapsed_before_pause_secs + live
    }

    pub fn sample_speed(&mut self, now: Instant) {
        if !matches!(self.status, JobStatus::Running | JobStatus::Verifying) {
            self.current_speed_bps = 0.0;
            return;
        }
        let processed = self.bytes_copied.saturating_add(self.bytes_verified);
        if let Some(last_t) = self.last_sample_time {
            let dt = now.duration_since(last_t).as_secs_f64();
            if dt >= 0.45 {
                let db = processed.saturating_sub(self.last_sample_bytes) as f64;
                let instant = db / dt;
                // Mild exponential smoothing for readable speed readout.
                let smoothed = if self.current_speed_bps <= 0.0 {
                    instant
                } else {
                    self.current_speed_bps * 0.45 + instant * 0.55
                };
                self.current_speed_bps = smoothed;
                if smoothed > self.peak_speed_bps {
                    self.peak_speed_bps = smoothed;
                }
                self.speed_history.push(smoothed);
                if self.speed_history.len() > 60 {
                    self.speed_history.remove(0);
                }
                self.last_sample_bytes = processed;
                self.last_sample_time = Some(now);
            }
        } else {
            self.last_sample_time = Some(now);
            self.last_sample_bytes = processed;
        }
    }

    pub fn recompute_counters(&mut self) -> (usize, usize, usize, usize) {
        let mut done = 0usize;
        let mut verified = 0usize;
        let mut failed = 0usize;
        let mut skipped = 0usize;
        for f in &self.files {
            if f.is_dir {
                continue;
            }
            match &f.status {
                FileStatus::Completed => done += 1,
                FileStatus::Verified => {
                    done += 1;
                    verified += 1;
                }
                FileStatus::Failed(_) | FileStatus::VerificationFailed { .. } => failed += 1,
                FileStatus::Skipped(_) => skipped += 1,
                _ => {}
            }
        }
        (done, verified, failed, skipped)
    }

    pub fn snapshot(&mut self) -> JobSnapshot {
        let (files_done, files_verified, files_failed, files_skipped) = self.recompute_counters();
        let elapsed_secs = self.elapsed_secs();
        let avg_speed_bps = if elapsed_secs > 0.05 {
            self.bytes_copied as f64 / elapsed_secs
        } else {
            0.0
        };
        let speed_for_eta = if self.current_speed_bps > 1.0 {
            self.current_speed_bps
        } else {
            avg_speed_bps
        };
        let eta_secs = if speed_for_eta > 1.0 && matches!(self.status, JobStatus::Running) {
            let rem = self.total_bytes.saturating_sub(self.bytes_copied) as f64;
            Some((rem / speed_for_eta).ceil() as u64)
        } else if speed_for_eta > 1.0 && matches!(self.status, JobStatus::Verifying) {
            let rem = self.total_bytes.saturating_sub(self.bytes_verified) as f64;
            Some((rem / speed_for_eta).ceil() as u64)
        } else {
            None
        };

        JobSnapshot {
            id: self.id,
            operation: self.spec.operation,
            sources: self.spec.sources.clone(),
            destination: self.spec.destination.clone(),
            verify_blake3: self.spec.verify_blake3,
            conflict_policy: self.spec.conflict_policy,
            status: self.status,
            total_files: self.total_files,
            total_bytes: self.total_bytes,
            bytes_copied: self.bytes_copied,
            bytes_verified: self.bytes_verified,
            files_done,
            files_verified,
            files_failed,
            files_skipped,
            current_file: self.current_file.clone(),
            current_method: self.current_method,
            current_speed_bps: self.current_speed_bps,
            avg_speed_bps,
            peak_speed_bps: self.peak_speed_bps,
            eta_secs,
            elapsed_secs,
            speed_history: self.speed_history.clone(),
            active_conflict: self.active_conflict.clone(),
            files: self.files.clone(),
            free_space_bytes: self.free_space_bytes,
            warnings: self.warnings.clone(),
            error: self.error.clone(),
        }
    }
}

enum ConflictOutcome {
    Proceed(PathBuf),
    Skip(String),
}

fn resolve_conflict(
    job_id: JobId,
    file_id: FileId,
    src: &Path,
    dst: &Path,
    policy: ConflictPolicy,
    control: &PauseCancelControl,
) -> Result<ConflictOutcome, VeloxError> {
    if !dst.exists() && dst.symlink_metadata().is_err() {
        return Ok(ConflictOutcome::Proceed(dst.to_path_buf()));
    }

    let effective_policy = match control.sticky_conflict_override() {
        Some(ConflictDecision::Overwrite) => ConflictPolicy::Overwrite,
        Some(ConflictDecision::Skip) => ConflictPolicy::Skip,
        _ => policy,
    };

    match effective_policy {
        ConflictPolicy::Overwrite => Ok(ConflictOutcome::Proceed(dst.to_path_buf())),
        ConflictPolicy::Skip => Ok(ConflictOutcome::Skip("Destination already exists".into())),
        ConflictPolicy::AutoRename => Ok(ConflictOutcome::Proceed(auto_rename_path(dst))),
        ConflictPolicy::OverwriteIfNewer => {
            let src_m = fs::metadata(src).and_then(|m| m.modified()).ok();
            let dst_m = fs::metadata(dst).and_then(|m| m.modified()).ok();
            match (src_m, dst_m) {
                (Some(sm), Some(dm)) if sm > dm => Ok(ConflictOutcome::Proceed(dst.to_path_buf())),
                _ => Ok(ConflictOutcome::Skip("Destination is newer or same age".into())),
            }
        }
        ConflictPolicy::Ask => {
            let src_meta = fs::metadata(src).ok();
            let dst_meta = fs::metadata(dst).ok();
            let prompt = ConflictPrompt {
                job_id,
                file_id,
                source: src.to_path_buf(),
                destination: dst.to_path_buf(),
                source_size: src_meta.as_ref().map(|m| m.len()).unwrap_or(0),
                dest_size: dst_meta.as_ref().map(|m| m.len()).unwrap_or(0),
                source_mtime: src_meta.and_then(|m| m.modified().ok()),
                dest_mtime: dst_meta.and_then(|m| m.modified().ok()),
            };
            match control.request_conflict(prompt)? {
                ConflictDecision::Overwrite | ConflictDecision::OverwriteAll => {
                    Ok(ConflictOutcome::Proceed(dst.to_path_buf()))
                }
                ConflictDecision::Rename => Ok(ConflictOutcome::Proceed(auto_rename_path(dst))),
                ConflictDecision::Skip | ConflictDecision::SkipAll => {
                    Ok(ConflictOutcome::Skip("Skipped on conflict".into()))
                }
                ConflictDecision::CancelJob => Err(VeloxError::Cancelled),
            }
        }
    }
}

pub fn execute_job(
    record: Arc<RwLock<JobRecord>>,
    cfg: EngineConfig,
    control: Arc<PauseCancelControl>,
) {
    let spec = {
        let mut r = record.write();
        r.status = JobStatus::Scanning;
        r.error = None;
        r.start_clock();
        r.spec.clone()
    };

    let scan = match scan_job(&spec, &control) {
        Ok(s) => s,
        Err(VeloxError::Cancelled) => {
            let mut r = record.write();
            r.pause_clock();
            r.status = JobStatus::Cancelled;
            return;
        }
        Err(err) => {
            let mut r = record.write();
            r.pause_clock();
            r.status = JobStatus::Failed;
            r.error = Some(err.to_string());
            return;
        }
    };

    {
        let mut r = record.write();
        r.files = scan.entries;
        r.total_bytes = scan.total_bytes;
        r.total_files = scan.total_files;
        r.free_space_bytes = scan.free_space_bytes;
        r.warnings = scan.warnings;
        r.status = JobStatus::Running;
    }

    if let Err(e) = fs::create_dir_all(&spec.destination) {
        let mut r = record.write();
        r.pause_clock();
        r.status = JobStatus::Failed;
        r.error = Some(format!(
            "Cannot create destination '{}': {e}",
            spec.destination.display()
        ));
        return;
    }

    let indices: Vec<usize> = (0..record.read().files.len()).collect();
    run_file_indices(record, &indices, cfg, control, true);
}

pub fn retry_failed_files(
    record: Arc<RwLock<JobRecord>>,
    target_file: Option<FileId>,
    cfg: EngineConfig,
    control: Arc<PauseCancelControl>,
) {
    control.reset_for_retry();

    let indices: Vec<usize> = {
        let mut r = record.write();
        let mut retry_list = Vec::new();
        let mut sub_copied: u64 = 0;
        let mut sub_verified: u64 = 0;
        let mut total_bytes = r.total_bytes;
        for (idx, f) in r.files.iter_mut().enumerate() {
            let matches_target = target_file.map(|t| t == f.id).unwrap_or(true);
            if matches_target && f.status.is_failed() {
                sub_copied = sub_copied.saturating_add(f.bytes_copied);
                sub_verified = sub_verified.saturating_add(f.bytes_verified);
                if let Ok(meta) = fs::symlink_metadata(&f.source) {
                    f.is_symlink = meta.file_type().is_symlink();
                    f.is_dir = meta.is_dir();
                    if meta.is_file() {
                        let new_size = meta.len();
                        if new_size != f.size {
                            total_bytes = total_bytes
                                .saturating_sub(f.size)
                                .saturating_add(new_size);
                            f.size = new_size;
                        }
                    }
                }
                f.bytes_copied = 0;
                f.bytes_verified = 0;
                f.source_blake3 = None;
                f.dest_blake3 = None;
                f.status = FileStatus::Pending;
                retry_list.push(idx);
            }
        }
        r.total_bytes = total_bytes;
        r.bytes_copied = r.bytes_copied.saturating_sub(sub_copied);
        r.bytes_verified = r.bytes_verified.saturating_sub(sub_verified);
        if retry_list.is_empty() {
            return;
        }
        r.status = JobStatus::Running;
        r.error = None;
        r.start_clock();
        retry_list
    };

    run_file_indices(record, &indices, cfg, control, false);
}

pub fn verify_completed_job(
    record: Arc<RwLock<JobRecord>>,
    cfg: EngineConfig,
    control: Arc<PauseCancelControl>,
) {
    control.reset_for_retry();

    let to_verify: Vec<usize> = {
        let mut r = record.write();
        let list: Vec<usize> = r
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.is_dir && !f.is_symlink && f.status.is_done())
            .map(|(i, _)| i)
            .collect();
        if list.is_empty() {
            return;
        }
        r.spec.verify_blake3 = true;
        r.bytes_verified = 0;
        for &idx in &list {
            r.files[idx].bytes_verified = 0;
            r.files[idx].dest_blake3 = None;
        }
        r.status = JobStatus::Verifying;
        r.start_clock();
        list
    };

    run_verification_phase(&record, &to_verify, &cfg, &control);
    finalize_job(&record, &control, false);
}

fn run_file_indices(
    record: Arc<RwLock<JobRecord>>,
    indices: &[usize],
    cfg: EngineConfig,
    control: Arc<PauseCancelControl>,
    create_dirs: bool,
) {
    let (job_id, spec) = {
        let r = record.read();
        (r.id, r.spec.clone())
    };

    // Phase 2: Pre-create directories
    if create_dirs {
        let dirs: Vec<(usize, PathBuf, PathBuf)> = {
            let r = record.read();
            indices
                .iter()
                .filter_map(|&idx| {
                    let f = &r.files[idx];
                    if f.is_dir && matches!(f.status, FileStatus::Pending) {
                        Some((idx, f.source.clone(), f.destination.clone()))
                    } else {
                        None
                    }
                })
                .collect()
        };
        for (idx, src, dst) in dirs {
            if control.wait_if_paused_or_cancelled().is_err() {
                break;
            }
            let res = fs::create_dir_all(&dst);
            let mut r = record.write();
            match res {
                Ok(()) => {
                    if cfg.preserve_metadata {
                        let _ = preserve_file_metadata(&src, &dst);
                    }
                    r.files[idx].status = FileStatus::Completed;
                    r.files[idx].method = Some(CopyMethod::Directory);
                }
                Err(e) => {
                    r.files[idx].status = FileStatus::Failed(format!("mkdir failed: {e}"));
                }
            }
        }
    }

    // Separate symlinks and regular files
    let mut symlinks: Vec<(usize, FileId, PathBuf, PathBuf)> = Vec::new();
    let mut small_work: Vec<(usize, SmallFileWork)> = Vec::new();
    let mut large_work: Vec<(usize, FileId, PathBuf, PathBuf, u64)> = Vec::new();

    {
        let r = record.read();
        for &idx in indices {
            let f = &r.files[idx];
            if f.is_dir || !matches!(f.status, FileStatus::Pending) {
                continue;
            }
            if f.is_symlink {
                symlinks.push((idx, f.id, f.source.clone(), f.destination.clone()));
            } else if f.size <= cfg.small_file_threshold {
                small_work.push((
                    idx,
                    SmallFileWork {
                        id: f.id,
                        source: f.source.clone(),
                        destination: f.destination.clone(),
                        size: f.size,
                    },
                ));
            } else {
                large_work.push((idx, f.id, f.source.clone(), f.destination.clone(), f.size));
            }
        }
    }

    // Handle symlinks cleanly
    for (idx, file_id, src, dst) in symlinks {
        if control.check_file(file_id).is_err() {
            let mut r = record.write();
            r.files[idx].status = if control.is_cancelled() {
                FileStatus::Pending
            } else {
                FileStatus::Skipped("Skipped by user".into())
            };
            continue;
        }
        let res = copy_symlink(&src, &dst);
        let mut r = record.write();
        match res {
            Ok(()) => {
                r.files[idx].status = FileStatus::Completed;
                r.files[idx].method = Some(CopyMethod::Symlink);
                r.files[idx].attempts += 1;
            }
            Err(e) => {
                r.files[idx].status = FileStatus::Failed(format!("Symlink failed: {e}"));
                r.files[idx].attempts += 1;
            }
        }
    }

    let mut copied_for_verify: Vec<usize> = Vec::new();
    let mut renamed_sources: HashSet<usize> = HashSet::new();

    // Fast path for Move without verification: try atomic rename first.
    let use_atomic_move = spec.operation == Operation::Move && !spec.verify_blake3;
    if use_atomic_move {
        small_work.retain(|(idx, work)| {
            if let Ok(resolved) =
                try_atomic_move_entry(&record, *idx, work.id, &work.source, &work.destination, work.size, spec.conflict_policy, &control)
                && resolved
            {
                renamed_sources.insert(*idx);
                return false;
            }
            true
        });
        large_work.retain(|(idx, fid, src, dst, size)| {
            if let Ok(resolved) =
                try_atomic_move_entry(&record, *idx, *fid, src, dst, *size, spec.conflict_policy, &control)
                && resolved
            {
                renamed_sources.insert(*idx);
                return false;
            }
            true
        });
    }

    // Resolve conflicts for remaining files
    let mut ready_small: Vec<(usize, SmallFileWork)> = Vec::new();
    for (idx, mut work) in small_work {
        if control.is_cancelled() {
            break;
        }
        if control.is_file_skipped(work.id) {
            record.write().files[idx].status = FileStatus::Skipped("Skipped by user".into());
            continue;
        }
        match resolve_conflict(
            job_id,
            work.id,
            &work.source,
            &work.destination,
            spec.conflict_policy,
            &control,
        ) {
            Ok(ConflictOutcome::Proceed(target)) => {
                if target != work.destination {
                    work.destination = target.clone();
                    record.write().files[idx].destination = target;
                }
                ready_small.push((idx, work));
            }
            Ok(ConflictOutcome::Skip(reason)) => {
                let mut r = record.write();
                r.files[idx].status = FileStatus::Skipped(reason);
                r.bytes_copied = r.bytes_copied.saturating_add(work.size);
            }
            Err(VeloxError::Cancelled) => break,
            Err(e) => {
                record.write().files[idx].status = FileStatus::Failed(e.to_string());
            }
        }
    }

    let mut ready_large: Vec<(usize, FileId, PathBuf, PathBuf, u64)> = Vec::new();
    for (idx, fid, src, mut dst, size) in large_work {
        if control.is_cancelled() {
            break;
        }
        if control.is_file_skipped(fid) {
            record.write().files[idx].status = FileStatus::Skipped("Skipped by user".into());
            continue;
        }
        match resolve_conflict(job_id, fid, &src, &dst, spec.conflict_policy, &control) {
            Ok(ConflictOutcome::Proceed(target)) => {
                if target != dst {
                    dst = target.clone();
                    record.write().files[idx].destination = target;
                }
                ready_large.push((idx, fid, src, dst, size));
            }
            Ok(ConflictOutcome::Skip(reason)) => {
                let mut r = record.write();
                r.files[idx].status = FileStatus::Skipped(reason);
                r.bytes_copied = r.bytes_copied.saturating_add(size);
            }
            Err(VeloxError::Cancelled) => break,
            Err(e) => {
                record.write().files[idx].status = FileStatus::Failed(e.to_string());
            }
        }
    }

    // Phase 4a: Small-file parallel burst (io_uring batch per worker on Linux when enabled!)
    let caps = detect_capabilities();
    let compute_hash_small = spec.verify_blake3 && !(cfg!(target_os = "linux") && cfg.use_io_uring && caps.has_io_uring);
    if !ready_small.is_empty() && !control.is_cancelled() {
        let small_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(cfg.small_file_workers.clamp(1, 32))
            .build()
            .ok();
        let chunk_len = (ready_small.len() / cfg.small_file_workers.max(1)).clamp(16, 64);
        let chunks: Vec<Vec<(usize, SmallFileWork)>> = ready_small
            .chunks(chunk_len)
            .map(|c| c.to_vec())
            .collect();

        let verify_collector = parking_lot::Mutex::new(Vec::<usize>::new());
        let run_small = || {
            chunks.par_iter().for_each(|group| {
                if control.is_cancelled() {
                    return;
                }
                let works: Vec<SmallFileWork> = group.iter().map(|(_, w)| w.clone()).collect();
                let mut idx_map = std::collections::HashMap::with_capacity(group.len());
                for (idx, w) in group {
                    idx_map.insert(w.id, *idx);
                }

                copy_small_file_batch(&works, compute_hash_small, &cfg, &control, |work, res| {
                    let Some(&idx) = idx_map.get(&work.id) else {
                        return;
                    };
                    let mut r = record.write();
                    let rel = r.files[idx].relative_path.display().to_string();
                    r.files[idx].attempts += 1;
                    match res {
                        Ok(outcome) => {
                            r.files[idx].bytes_copied = outcome.bytes_copied;
                            r.files[idx].method = Some(outcome.method);
                            r.files[idx].source_blake3 = outcome.source_blake3;
                            r.files[idx].status = FileStatus::Completed;
                            r.bytes_copied = r.bytes_copied.saturating_add(outcome.bytes_copied);
                            r.current_file = Some(rel);
                            r.current_method = Some(outcome.method);
                            if spec.verify_blake3 {
                                verify_collector.lock().push(idx);
                            }
                        }
                        Err(VeloxError::Skipped(msg)) => {
                            r.files[idx].status = FileStatus::Skipped(msg);
                        }
                        Err(VeloxError::Cancelled) => {
                            r.files[idx].status = FileStatus::Pending;
                        }
                        Err(err) => {
                            r.files[idx].status = FileStatus::Failed(err.to_string());
                        }
                    }
                });
            });
        };

        if let Some(pool) = small_pool {
            pool.install(run_small);
        } else {
            run_small();
        }
        copied_for_verify.extend(verify_collector.into_inner());
    }

    // Phase 4b: Large-file bounded pool (copy_file_range / FICLONE on Linux, CopyFileExW on Windows)
    if !ready_large.is_empty() && !control.is_cancelled() {
        let large_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(cfg.large_file_workers.clamp(1, 16))
            .build()
            .ok();
        let verify_collector = parking_lot::Mutex::new(Vec::<usize>::new());
        let compute_hash_large = spec.verify_blake3 && cfg!(not(target_os = "linux"));

        let run_large = || {
            ready_large.par_iter().for_each(|(idx, fid, src, dst, size)| {
                if let Err(err) = control.check_file(*fid) {
                    if let VeloxError::Skipped(msg) = err {
                        record.write().files[*idx].status = FileStatus::Skipped(msg);
                    }
                    return;
                }
                {
                    let mut r = record.write();
                    let rel = r.files[*idx].relative_path.display().to_string();
                    r.files[*idx].status = FileStatus::Copying;
                    r.files[*idx].attempts += 1;
                    r.current_file = Some(rel);
                }

                let mut last_flush = Instant::now();
                let mut pending_bytes: u64 = 0;

                let res = copy_large_file(
                    src,
                    dst,
                    *size,
                    compute_hash_large,
                    &cfg,
                    &control,
                    |delta| {
                        pending_bytes = pending_bytes.saturating_add(delta);
                        if pending_bytes >= 256 * 1024 || last_flush.elapsed().as_millis() >= 60 {
                            let mut r = record.write();
                            r.files[*idx].bytes_copied =
                                r.files[*idx].bytes_copied.saturating_add(pending_bytes);
                            r.bytes_copied = r.bytes_copied.saturating_add(pending_bytes);
                            pending_bytes = 0;
                            last_flush = Instant::now();
                        }
                    },
                );

                let mut r = record.write();
                if pending_bytes > 0 {
                    r.files[*idx].bytes_copied =
                        r.files[*idx].bytes_copied.saturating_add(pending_bytes);
                    r.bytes_copied = r.bytes_copied.saturating_add(pending_bytes);
                }
                match res {
                    Ok(outcome) => {
                        let diff = outcome.bytes_copied.saturating_sub(r.files[*idx].bytes_copied);
                        if diff > 0 {
                            r.files[*idx].bytes_copied = outcome.bytes_copied;
                            r.bytes_copied = r.bytes_copied.saturating_add(diff);
                        }
                        r.files[*idx].method = Some(outcome.method);
                        r.files[*idx].source_blake3 = outcome.source_blake3;
                        r.files[*idx].status = FileStatus::Completed;
                        r.current_method = Some(outcome.method);
                        if spec.verify_blake3 {
                            verify_collector.lock().push(*idx);
                        }
                    }
                    Err(VeloxError::Skipped(msg)) => {
                        r.bytes_copied = r.bytes_copied.saturating_sub(r.files[*idx].bytes_copied);
                        r.files[*idx].bytes_copied = 0;
                        r.files[*idx].status = FileStatus::Skipped(msg);
                    }
                    Err(VeloxError::Cancelled) => {
                        r.bytes_copied = r.bytes_copied.saturating_sub(r.files[*idx].bytes_copied);
                        r.files[*idx].bytes_copied = 0;
                        r.files[*idx].status = FileStatus::Pending;
                    }
                    Err(err) => {
                        r.bytes_copied = r.bytes_copied.saturating_sub(r.files[*idx].bytes_copied);
                        r.files[*idx].bytes_copied = 0;
                        r.files[*idx].status = FileStatus::Failed(err.to_string());
                    }
                }
            });
        };

        if let Some(pool) = large_pool {
            pool.install(run_large);
        } else {
            run_large();
        }
        copied_for_verify.extend(verify_collector.into_inner());
    }

    // Phase 5: BLAKE3 integrity verification
    if spec.verify_blake3 && !copied_for_verify.is_empty() && !control.is_cancelled() {
        record.write().status = JobStatus::Verifying;
        run_verification_phase(&record, &copied_for_verify, &cfg, &control);
    }

    // Phase 6: Move cleanup — ONLY remove sources that copied (and verified if enabled) cleanly!
    if spec.operation == Operation::Move && !control.is_cancelled() {
        let to_remove: Vec<(usize, PathBuf)> = {
            let r = record.read();
            indices
                .iter()
                .filter_map(|&idx| {
                    if renamed_sources.contains(&idx) {
                        return None;
                    }
                    let f = &r.files[idx];
                    if !f.is_dir && f.status.is_done() {
                        Some((idx, f.source.clone()))
                    } else {
                        None
                    }
                })
                .collect()
        };
        for (idx, src) in to_remove {
            if let Err(e) = fs::remove_file(&src) {
                let mut r = record.write();
                r.warnings
                    .push(format!("Could not remove moved source '{}': {e}", src.display()));
                r.files[idx].status = FileStatus::Failed(format!("Source delete failed: {e}"));
            }
        }
        // Remove empty source directories bottom-up
        let mut dirs: Vec<PathBuf> = {
            let r = record.read();
            r.files
                .iter()
                .filter(|f| f.is_dir)
                .map(|f| f.source.clone())
                .collect()
        };
        dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for d in dirs {
            let _ = fs::remove_dir(&d);
        }
    }

    finalize_job(&record, &control, true);
}

#[allow(clippy::too_many_arguments)]
fn try_atomic_move_entry(
    record: &Arc<RwLock<JobRecord>>,
    idx: usize,
    file_id: FileId,
    src: &Path,
    dst: &Path,
    size: u64,
    policy: ConflictPolicy,
    control: &PauseCancelControl,
) -> Result<bool, VeloxError> {
    control.check_file(file_id)?;
    let job_id = record.read().id;
    let target = match resolve_conflict(job_id, file_id, src, dst, policy, control)? {
        ConflictOutcome::Proceed(p) => p,
        ConflictOutcome::Skip(reason) => {
            let mut r = record.write();
            r.files[idx].status = FileStatus::Skipped(reason);
            r.bytes_copied = r.bytes_copied.saturating_add(size);
            return Ok(true);
        }
    };
    if let Some(parent) = target.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if target.exists() {
        let _ = fs::remove_file(&target);
    }
    match fs::rename(src, &target) {
        Ok(()) => {
            let mut r = record.write();
            let rel = r.files[idx].relative_path.display().to_string();
            r.files[idx].destination = target;
            r.files[idx].bytes_copied = size;
            r.files[idx].method = Some(CopyMethod::AtomicRename);
            r.files[idx].status = FileStatus::Completed;
            r.files[idx].attempts += 1;
            r.bytes_copied = r.bytes_copied.saturating_add(size);
            r.current_file = Some(rel);
            r.current_method = Some(CopyMethod::AtomicRename);
            Ok(true)
        }
        Err(_) => Ok(false), // Cross-device EXDEV or other reason -> fall back to copy + delete.
    }
}

fn run_verification_phase(
    record: &Arc<RwLock<JobRecord>>,
    indices: &[usize],
    cfg: &EngineConfig,
    control: &Arc<PauseCancelControl>,
) {
    let workers = cfg.small_file_workers.clamp(2, 16);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).build().ok();

    let exec = || {
        indices.par_iter().for_each(|&idx| {
            if control.is_cancelled() {
                return;
            }
            let (fid, src, dst, cached_src, rel) = {
                let mut r = record.write();
                let f = &mut r.files[idx];
                if f.is_dir || f.is_symlink || !f.status.is_done() {
                    return;
                }
                f.status = FileStatus::Verifying;
                (
                    f.id,
                    f.source.clone(),
                    f.destination.clone(),
                    f.source_blake3.clone(),
                    f.relative_path.display().to_string(),
                )
            };

            if control.check_file(fid).is_err() {
                return;
            }

            {
                let mut r = record.write();
                r.current_file = Some(format!("Verify {rel}"));
            }

            let mut pending: u64 = 0;
            let mut last_flush = Instant::now();
            let res = verify_pair(&src, &dst, cached_src.as_deref(), control, |delta| {
                pending = pending.saturating_add(delta);
                if pending >= 256 * 1024 || last_flush.elapsed().as_millis() >= 60 {
                    let mut r = record.write();
                    r.files[idx].bytes_verified =
                        r.files[idx].bytes_verified.saturating_add(pending);
                    r.bytes_verified = r.bytes_verified.saturating_add(pending);
                    pending = 0;
                    last_flush = Instant::now();
                }
            });

            let mut r = record.write();
            if pending > 0 {
                r.files[idx].bytes_verified = r.files[idx].bytes_verified.saturating_add(pending);
                r.bytes_verified = r.bytes_verified.saturating_add(pending);
            }
            match res {
                Ok((src_h, dst_h)) => {
                    r.files[idx].source_blake3 = Some(src_h);
                    r.files[idx].dest_blake3 = Some(dst_h);
                    r.files[idx].status = FileStatus::Verified;
                }
                Err(VeloxError::ChecksumMismatch { expected, actual }) => {
                    r.files[idx].source_blake3 = Some(expected.clone());
                    r.files[idx].dest_blake3 = Some(actual.clone());
                    r.files[idx].status = FileStatus::VerificationFailed { expected, actual };
                }
                Err(VeloxError::Cancelled) => {
                    r.files[idx].status = FileStatus::Completed;
                }
                Err(err) => {
                    r.files[idx].status =
                        FileStatus::Failed(format!("Verification read error: {err}"));
                }
            }
        });
    };

    if let Some(p) = pool {
        p.install(exec);
    } else {
        exec();
    }
}

fn finalize_job(record: &Arc<RwLock<JobRecord>>, control: &PauseCancelControl, _is_transfer: bool) {
    let mut r = record.write();
    r.pause_clock();
    r.active_conflict = None;
    r.current_file = None;
    if control.is_cancelled() {
        r.status = JobStatus::Cancelled;
    } else {
        let (_done, _verified, failed, _skipped) = r.recompute_counters();
        r.status = if failed > 0 {
            JobStatus::CompletedWithErrors
        } else {
            JobStatus::Completed
        };
    }
}

pub fn file_mtime_secs(time: Option<SystemTime>) -> Option<u64> {
    time?.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_secs())
}
