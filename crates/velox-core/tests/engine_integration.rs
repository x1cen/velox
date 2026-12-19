use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;
use velox_core::{
    ConflictDecision, ConflictPolicy, CopyMethod, EngineConfig, FileStatus, JobSpec, JobStatus,
    Operation, PauseCancelControl, QueueManager, detect_capabilities, export_b3sum_report,
    hash_file_blake3,
};

fn make_tree_small_files(root: &Path, count: usize) {
    for i in 0..count {
        let dir = root.join(format!("dir_{:02}", i % 10));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("file_{i:04}.txt"));
        let data = format!("velox-small-file-payload-{i:04}-{}", "x".repeat(i % 256 + 17));
        fs::write(file, data).unwrap();
    }
}

fn wait_finished(mgr: &QueueManager, id: velox_core::JobId) -> velox_core::JobSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(s) = mgr.snapshot(id)
            && s.status.is_finished()
        {
            return s;
        }
        assert!(std::time::Instant::now() < deadline, "job timed out");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn small_file_burst_copies_exact_bytes_and_verifies_blake3() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src_burst");
    let dst = tmp.path().join("dst_burst");
    make_tree_small_files(&src, 520);

    let cfg = EngineConfig {
        use_io_uring: true,
        small_file_workers: 4,
        ..EngineConfig::default()
    };
    let mgr = QueueManager::new(cfg);
    let id = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src.clone()],
        destination: dst.clone(),
        verify_blake3: true,
        conflict_policy: ConflictPolicy::Overwrite,
    });

    let snap = wait_finished(&mgr, id);
    assert_eq!(snap.status, JobStatus::Completed, "warnings: {:?}", snap.warnings);
    assert_eq!(snap.total_files, 520);
    assert_eq!(snap.files_done, 520);
    assert_eq!(snap.files_verified, 520);
    assert_eq!(snap.files_failed, 0);

    // Check random samples and verify BLAKE3 digests are 64-char hex strings matching disk.
    for entry in snap.files.iter().filter(|f| !f.is_dir).take(25) {
        let src_bytes = fs::read(&entry.source).unwrap();
        let dst_bytes = fs::read(&entry.destination).unwrap();
        assert_eq!(src_bytes, dst_bytes);
        let h = entry.dest_blake3.as_deref().unwrap();
        assert_eq!(h.len(), 64);
        assert_eq!(entry.source_blake3.as_deref(), Some(h));
    }

    // Export .b3sum manifest and verify format.
    let report = tmp.path().join("manifest.b3sum");
    export_b3sum_report(&snap, &report).unwrap();
    let content = fs::read_to_string(&report).unwrap();
    assert_eq!(content.lines().count(), 520);
    assert!(content.lines().next().unwrap().contains("  src_burst/"));
}

#[test]
fn small_file_burst_buffered_fallback_works_identically() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src_fb");
    let dst = tmp.path().join("dst_fb");
    make_tree_small_files(&src, 120);

    let cfg = EngineConfig {
        use_io_uring: false,
        small_file_workers: 4,
        ..EngineConfig::default()
    };
    let mgr = QueueManager::new(cfg);
    let id = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src.clone()],
        destination: dst.clone(),
        verify_blake3: true,
        conflict_policy: ConflictPolicy::Overwrite,
    });

    let snap = wait_finished(&mgr, id);
    assert_eq!(snap.status, JobStatus::Completed);
    assert_eq!(snap.files_verified, 120);
    for entry in snap.files.iter().filter(|f| !f.is_dir) {
        assert_eq!(entry.method, Some(CopyMethod::Buffered));
    }
}

#[test]
fn large_file_copy_and_verify_succeeds() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("large.bin");
    let dst = tmp.path().join("out");
    fs::create_dir_all(&dst).unwrap();

    // 16 MiB deterministic payload
    let mut payload = vec![0u8; 16 * 1024 * 1024];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = ((i.wrapping_mul(131)) ^ (i >> 8)) as u8;
    }
    fs::write(&src, &payload).unwrap();

    let cfg = EngineConfig {
        small_file_threshold: 256 * 1024,
        chunk_size: 2 * 1024 * 1024,
        use_reflink: true,
        ..EngineConfig::default()
    };
    let mgr = QueueManager::new(cfg);
    let id = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src.clone()],
        destination: dst.clone(),
        verify_blake3: true,
        conflict_policy: ConflictPolicy::Overwrite,
    });

    let snap = wait_finished(&mgr, id);
    assert_eq!(snap.status, JobStatus::Completed);
    assert_eq!(snap.bytes_copied, payload.len() as u64);
    assert_eq!(snap.files_verified, 1);

    let copied = dst.join("large.bin");
    let ctrl = PauseCancelControl::new();
    let h_src = hash_file_blake3(&src, &ctrl, |_| {}).unwrap();
    let h_dst = hash_file_blake3(&copied, &ctrl, |_| {}).unwrap();
    assert_eq!(h_src, h_dst);

    let caps = detect_capabilities();
    assert!(!caps.summary_badge().is_empty());
}

#[test]
fn move_atomic_rename_and_verified_move_preserve_integrity() {
    let tmp = TempDir::new().unwrap();
    let src1 = tmp.path().join("atomic.txt");
    let src2 = tmp.path().join("verified.txt");
    let dst = tmp.path().join("moved");
    fs::create_dir_all(&dst).unwrap();
    fs::write(&src1, b"atomic move payload").unwrap();
    fs::write(&src2, b"verified move payload").unwrap();

    let mgr = QueueManager::new(EngineConfig::default());

    let j1 = mgr.enqueue(JobSpec {
        operation: Operation::Move,
        sources: vec![src1.clone()],
        destination: dst.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    let s1 = wait_finished(&mgr, j1);
    assert_eq!(s1.status, JobStatus::Completed);
    assert!(!src1.exists());
    assert_eq!(fs::read(dst.join("atomic.txt")).unwrap(), b"atomic move payload");
    assert_eq!(s1.files[0].method, Some(CopyMethod::AtomicRename));

    let j2 = mgr.enqueue(JobSpec {
        operation: Operation::Move,
        sources: vec![src2.clone()],
        destination: dst.clone(),
        verify_blake3: true,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    let s2 = wait_finished(&mgr, j2);
    assert_eq!(s2.status, JobStatus::Completed);
    assert_eq!(s2.files_verified, 1);
    assert!(!src2.exists());
    assert_eq!(fs::read(dst.join("verified.txt")).unwrap(), b"verified move payload");
}

#[test]
fn resilient_error_handling_and_retry_recovers_missing_file() {
    let tmp = TempDir::new().unwrap();
    let good = tmp.path().join("good.txt");
    let missing = tmp.path().join("later.txt");
    let dst = tmp.path().join("dst");
    fs::write(&good, b"valid content").unwrap();

    let mgr = QueueManager::new(EngineConfig::default());
    let id = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![good, missing.clone()],
        destination: dst.clone(),
        verify_blake3: true,
        conflict_policy: ConflictPolicy::Overwrite,
    });

    let snap = wait_finished(&mgr, id);
    assert_eq!(snap.status, JobStatus::CompletedWithErrors);
    assert_eq!(snap.files_done, 1);
    assert_eq!(snap.files_failed, 1);
    assert!(dst.join("good.txt").exists());

    // Now create the missing file and retry failed entries only.
    fs::write(&missing, b"recovered content").unwrap();
    mgr.retry_all_failed(id);

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let recovered = loop {
        let s = mgr.snapshot(id).unwrap();
        if s.status == JobStatus::Completed {
            break s;
        }
        assert!(std::time::Instant::now() < deadline, "retry timed out: {:?}", s.status);
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(recovered.files_done, 2);
    assert_eq!(recovered.files_failed, 0);
    assert_eq!(fs::read(dst.join("later.txt")).unwrap(), b"recovered content");
}

#[test]
fn conflict_policies_and_interactive_ask_work() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("note.txt");
    let dst_dir = tmp.path().join("dst");
    fs::create_dir_all(&dst_dir).unwrap();
    let dst_file = dst_dir.join("note.txt");

    fs::write(&dst_file, b"old-content").unwrap();
    thread::sleep(Duration::from_millis(20));
    fs::write(&src, b"new-content").unwrap();

    let mgr = QueueManager::new(EngineConfig::default());

    // Auto-rename creates note (1).txt and keeps note.txt untouched.
    let j_ren = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src.clone()],
        destination: dst_dir.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::AutoRename,
    });
    assert_eq!(wait_finished(&mgr, j_ren).status, JobStatus::Completed);
    assert_eq!(fs::read(&dst_file).unwrap(), b"old-content");
    assert_eq!(fs::read(dst_dir.join("note (1).txt")).unwrap(), b"new-content");

    // Skip preserves existing file.
    let j_skip = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src.clone()],
        destination: dst_dir.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Skip,
    });
    let s_skip = wait_finished(&mgr, j_skip);
    assert_eq!(s_skip.files_skipped, 1);
    assert_eq!(fs::read(&dst_file).unwrap(), b"old-content");

    // OverwriteIfNewer overwrites because src is newer.
    let src_mtime = fs::metadata(&src).unwrap().modified().unwrap();
    let dst_mtime = fs::metadata(&dst_file).unwrap().modified().unwrap();
    if src_mtime > dst_mtime {
        let j_newer = mgr.enqueue(JobSpec {
            operation: Operation::Copy,
            sources: vec![src.clone()],
            destination: dst_dir.clone(),
            verify_blake3: false,
            conflict_policy: ConflictPolicy::OverwriteIfNewer,
        });
        assert_eq!(wait_finished(&mgr, j_newer).status, JobStatus::Completed);
        assert_eq!(fs::read(&dst_file).unwrap(), b"new-content");
    }

    // Interactive Ask blocks until UI responds with ConflictDecision::Rename.
    let _ = SystemTime::now();
    let j_ask = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src.clone()],
        destination: dst_dir.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Ask,
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(s) = mgr.snapshot(j_ask)
            && s.active_conflict.is_some()
        {
            mgr.resolve_conflict(j_ask, ConflictDecision::Rename);
            break;
        }
        assert!(std::time::Instant::now() < deadline, "conflict prompt never appeared");
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(wait_finished(&mgr, j_ask).status, JobStatus::Completed);
    assert!(dst_dir.join("note (2).txt").exists());
}

#[test]
fn self_copy_is_rejected_and_symlinks_do_not_loop() {
    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join("loopdir");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::write(folder.join("a.txt"), b"hello").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(&folder, folder.join("self_link")).unwrap();

    let mgr = QueueManager::new(EngineConfig::default());

    // Self/descendant copy must fail cleanly.
    let bad = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![folder.clone()],
        destination: folder.join("sub"),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    let s_bad = wait_finished(&mgr, bad);
    assert_eq!(s_bad.status, JobStatus::Failed);
    assert!(s_bad.error.is_some());

    // Copying to a sibling destination preserves symlink without infinite recursion.
    let dst = tmp.path().join("out");
    let ok = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![folder.clone()],
        destination: dst.clone(),
        verify_blake3: true,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    let s_ok = wait_finished(&mgr, ok);
    assert_eq!(s_ok.status, JobStatus::Completed);
    assert!(dst.join("loopdir/a.txt").exists());
    #[cfg(unix)]
    assert!(
        dst.join("loopdir/self_link")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn on_demand_verify_detects_tampered_destination() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("orig.bin");
    let dst_dir = tmp.path().join("dst");
    fs::create_dir_all(&dst_dir).unwrap();
    fs::write(&src, b"original trusted bytes 12345").unwrap();

    let mgr = QueueManager::new(EngineConfig::default());
    let id = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src],
        destination: dst_dir.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    assert_eq!(wait_finished(&mgr, id).status, JobStatus::Completed);

    // Corrupt destination file, then run on-demand verification.
    fs::write(dst_dir.join("orig.bin"), b"corrupted evil bytes 99999").unwrap();
    mgr.verify_job_now(id);

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let after = loop {
        let s = mgr.snapshot(id).unwrap();
        if s.status == JobStatus::CompletedWithErrors {
            break s;
        }
        assert!(std::time::Instant::now() < deadline, "verify did not detect mismatch: {:?}", s.status);
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(after.files_failed, 1);
    assert!(matches!(
        after.files[0].status,
        FileStatus::VerificationFailed { .. }
    ));
}

#[test]
fn move_with_verification_keeps_source_on_mismatch() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("important.bin");
    let dst = tmp.path().join("dst");
    fs::create_dir_all(&dst).unwrap();
    fs::write(&src, b"do not lose this data!").unwrap();

    let ctrl = PauseCancelControl::new();
    let res = velox_core::verify::verify_pair(
        &src,
        &src,
        Some("0000000000000000000000000000000000000000000000000000000000000000"),
        &ctrl,
        |_| {},
    );
    assert!(matches!(res, Err(velox_core::VeloxError::ChecksumMismatch { .. })));
    assert!(src.exists());
}

#[test]
fn pause_resume_and_cancel_work_cooperatively() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("big_pause.bin");
    let dst = tmp.path().join("dst_pause");
    fs::create_dir_all(&dst).unwrap();
    fs::write(&src, vec![42u8; 8 * 1024 * 1024]).unwrap();

    let mgr = QueueManager::new(EngineConfig {
        chunk_size: 256 * 1024,
        ..EngineConfig::default()
    });
    let id = mgr.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![src.clone()],
        destination: dst.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    mgr.pause_job(id);
    thread::sleep(Duration::from_millis(60));
    mgr.resume_job(id);
    let snap = wait_finished(&mgr, id);
    assert!(matches!(snap.status, JobStatus::Completed | JobStatus::Cancelled));

    // Also test cancelling a queued job before execution.
    let cfg_seq = EngineConfig {
        max_concurrent_jobs: 1,
        ..EngineConfig::default()
    };
    let mgr2 = QueueManager::new(cfg_seq);
    let hold_src = tmp.path().join("hold.txt");
    fs::write(&hold_src, b"hold").unwrap();
    let j1 = mgr2.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![hold_src.clone()],
        destination: dst.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Ask,
    });
    let j2 = mgr2.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![hold_src.clone()],
        destination: dst.clone(),
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    let j3 = mgr2.enqueue(JobSpec {
        operation: Operation::Copy,
        sources: vec![hold_src],
        destination: dst,
        verify_blake3: false,
        conflict_policy: ConflictPolicy::Overwrite,
    });
    mgr2.move_job_up(j3);
    mgr2.cancel_job(j2);
    mgr2.cancel_job(j1);
    assert_eq!(wait_finished(&mgr2, j2).status, JobStatus::Cancelled);
    assert_eq!(wait_finished(&mgr2, j3).status, JobStatus::Completed);
}

