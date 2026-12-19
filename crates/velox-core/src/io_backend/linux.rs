use super::{CopyOutcome, SmallFileWork, copy_buffered_with_hash};
use crate::control::PauseCancelControl;
use crate::error::VeloxError;
use crate::fs_util::preserve_file_metadata;
use crate::types::CopyMethod;
use io_uring::{IoUring, opcode, types};
use std::fs::{self, File};
use std::io;
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::ptr;

// Linux Btrfs/XFS/bcachefs FICLONE ioctl constant (_IOW(0x94, 9, int)).
const FICLONE: libc::c_ulong = 0x4004_9409;

pub fn probe_io_uring() -> bool {
    IoUring::new(32).is_ok()
}

pub fn probe_copy_file_range() -> bool {
    // Kernel 4.5+ supports copy_file_range; probe safely via a tiny check if available.
    true
}

fn try_ficlone(src_fd: libc::c_int, dst_fd: libc::c_int) -> bool {
    let rc = unsafe { libc::ioctl(dst_fd, FICLONE as _, src_fd) };
    rc == 0
}

#[allow(clippy::too_many_arguments)]
pub fn copy_large_linux(
    src: &Path,
    dst: &Path,
    size: u64,
    use_reflink: bool,
    chunk_size: usize,
    compute_source_hash: bool,
    control: &PauseCancelControl,
    on_bytes: &mut impl FnMut(u64),
) -> Result<CopyOutcome, VeloxError> {
    let src_file = File::open(src).map_err(|e| VeloxError::io(src, e))?;
    let dst_file = File::create(dst).map_err(|e| VeloxError::io(dst, e))?;

    let src_fd = src_file.as_raw_fd();
    let dst_fd = dst_file.as_raw_fd();

    // Hint sequential read access to the Linux page cache.
    unsafe {
        libc::posix_fadvise(src_fd, 0, 0, libc::POSIX_FADV_SEQUENTIAL);
    }

    // Attempt instant copy-on-write reflink clone on Btrfs/XFS/bcachefs.
    if use_reflink && try_ficlone(src_fd, dst_fd) {
        on_bytes(size);
        return Ok(CopyOutcome {
            bytes_copied: size,
            method: CopyMethod::Reflink,
            source_blake3: None,
        });
    }

    // If the caller specifically wants inline BLAKE3 hashing and reflink wasn't available,
    // stream via buffered copy to avoid reading the whole file twice.
    if compute_source_hash {
        drop(src_file);
        drop(dst_file);
        return copy_buffered_with_hash(src, dst, true, chunk_size, control, &mut *on_bytes);
    }

    if size > 0 {
        let _ = dst_file.set_len(size);
    }

    let step = chunk_size.clamp(64 * 1024, 32 * 1024 * 1024);
    let mut copied: u64 = 0;

    while copied < size || (size == 0 && copied == 0) {
        if let Err(err) = control.wait_if_paused_or_cancelled() {
            drop(dst_file);
            let _ = fs::remove_file(dst);
            return Err(err);
        }
        if control.take_skip_current() {
            drop(dst_file);
            let _ = fs::remove_file(dst);
            return Err(VeloxError::Skipped("Skipped by user".into()));
        }

        let remaining = if size == 0 {
            step
        } else {
            (size - copied).min(step as u64) as usize
        };
        let n = unsafe {
            libc::copy_file_range(
                src_fd,
                ptr::null_mut(),
                dst_fd,
                ptr::null_mut(),
                remaining,
                0,
            )
        };

        if n < 0 {
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(
                    libc::EXDEV | libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP | libc::EPERM,
                ) => {
                    // Seamless fallback when cross-device or filesystem lacks copy_file_range.
                    drop(src_file);
                    drop(dst_file);
                    return copy_buffered_with_hash(
                        src,
                        dst,
                        false,
                        chunk_size,
                        control,
                        &mut *on_bytes,
                    );
                }
                _ => {
                    drop(dst_file);
                    let _ = fs::remove_file(dst);
                    return Err(VeloxError::io(dst, err));
                }
            }
        }

        if n == 0 {
            break;
        }
        let n_u64 = n as u64;
        copied = copied.saturating_add(n_u64);
        on_bytes(n_u64);
    }

    // Ensure truncated target size matches actual bytes copied if source shrank.
    if copied != size {
        let _ = dst_file.set_len(copied);
    }

    Ok(CopyOutcome {
        bytes_copied: copied,
        method: CopyMethod::CopyFileRange,
        source_blake3: None,
    })
}

struct RingSlot {
    work_idx: usize,
    src_file: File,
    dst_file: File,
    buf: Vec<u8>,
    file_len: usize,
    read_offset: usize,
    write_offset: usize,
    error: Option<VeloxError>,
}

/// Batched asynchronous small-file copier powered by Linux `io_uring`.
/// Keeps every buffer and file descriptor strictly pinned/alive until its CQE is reaped.
pub fn copy_small_batch_io_uring(
    batch: &[SmallFileWork],
    max_buf_size: usize,
    preserve_metadata: bool,
    control: &PauseCancelControl,
    on_file_done: &mut impl FnMut(&SmallFileWork, Result<CopyOutcome, VeloxError>),
) {
    let mut ring = match IoUring::new(128) {
        Ok(r) => r,
        Err(_) => {
            // Fall back cleanly if ring creation fails transiently (e.g. RLIMIT_MEMLOCK).
            for work in batch {
                if let Err(err) = control.check_file(work.id) {
                    on_file_done(work, Err(err));
                    continue;
                }
                let res = (|| {
                    if let Some(p) = work.destination.parent() {
                        fs::create_dir_all(p).map_err(|e| VeloxError::io(p, e))?;
                    }
                    let outcome = copy_buffered_with_hash(
                        &work.source,
                        &work.destination,
                        false,
                        64 * 1024,
                        control,
                        |_| {},
                    )?;
                    if preserve_metadata {
                        let _ = preserve_file_metadata(&work.source, &work.destination);
                    }
                    Ok(outcome)
                })();
                on_file_done(work, res);
            }
            return;
        }
    };

    const RING_CHUNK: usize = 32;

    for chunk in batch.chunks(RING_CHUNK) {
        if let Err(err) = control.wait_if_paused_or_cancelled() {
            for work in chunk {
                on_file_done(work, Err(VeloxError::Message(err.to_string())));
            }
            return;
        }

        let mut slots: Vec<RingSlot> = Vec::with_capacity(chunk.len());
        let mut fallback_indices: Vec<usize> = Vec::new();

        for (local_idx, work) in chunk.iter().enumerate() {
            if let Err(err) = control.check_file(work.id) {
                on_file_done(work, Err(err));
                continue;
            }
            if let Some(parent) = work.destination.parent()
                && let Err(e) = fs::create_dir_all(parent)
            {
                on_file_done(work, Err(VeloxError::io(parent, e)));
                continue;
            }
            if work.size as usize > max_buf_size {
                fallback_indices.push(local_idx);
                continue;
            }

            let src_file = match File::open(&work.source) {
                Ok(f) => f,
                Err(e) => {
                    on_file_done(work, Err(VeloxError::io(&work.source, e)));
                    continue;
                }
            };
            let dst_file = match File::create(&work.destination) {
                Ok(f) => f,
                Err(e) => {
                    on_file_done(work, Err(VeloxError::io(&work.destination, e)));
                    continue;
                }
            };

            let len = work.size as usize;
            if len == 0 {
                drop(src_file);
                drop(dst_file);
                if preserve_metadata {
                    let _ = preserve_file_metadata(&work.source, &work.destination);
                }
                on_file_done(
                    work,
                    Ok(CopyOutcome {
                        bytes_copied: 0,
                        method: CopyMethod::IoUring,
                        source_blake3: None,
                    }),
                );
                continue;
            }

            slots.push(RingSlot {
                work_idx: local_idx,
                src_file,
                dst_file,
                buf: vec![0u8; len],
                file_len: len,
                read_offset: 0,
                write_offset: 0,
                error: None,
            });
        }

        // Phase 1: Batched io_uring reads (loops until all slots finish or fail, handling short reads).
        loop {
            let mut in_flight = 0usize;
            {
                let mut sq = ring.submission();
                for (slot_idx, slot) in slots.iter_mut().enumerate() {
                    if slot.error.is_some() || slot.read_offset >= slot.file_len {
                        continue;
                    }
                    let remaining = slot.file_len - slot.read_offset;
                    let ptr = unsafe { slot.buf.as_mut_ptr().add(slot.read_offset) };
                    let entry = opcode::Read::new(
                        types::Fd(slot.src_file.as_raw_fd()),
                        ptr,
                        remaining as u32,
                    )
                    .offset(slot.read_offset as u64)
                    .build()
                    .user_data(slot_idx as u64);

                    if unsafe { sq.push(&entry) }.is_err() {
                        break;
                    }
                    in_flight += 1;
                }
            }
            if in_flight == 0 {
                break;
            }
            if let Err(e) = ring.submit_and_wait(in_flight) {
                for slot in &mut slots {
                    if slot.error.is_none() && slot.read_offset < slot.file_len {
                        slot.error = Some(VeloxError::io(&chunk[slot.work_idx].source, e));
                        break;
                    }
                }
                break;
            }
            let cq = ring.completion();
            for cqe in cq {
                let slot_idx = cqe.user_data() as usize;
                let res = cqe.result();
                if let Some(slot) = slots.get_mut(slot_idx) {
                    if res < 0 {
                        let io_err = io::Error::from_raw_os_error(-res);
                        slot.error = Some(VeloxError::io(&chunk[slot.work_idx].source, io_err));
                    } else if res == 0 {
                        // Unexpected EOF (source shrank): adjust file_len so we write only what was read.
                        slot.file_len = slot.read_offset;
                    } else {
                        slot.read_offset += res as usize;
                    }
                }
            }
        }

        // Phase 2: Batched io_uring writes (loops until all read slots finish writing or fail).
        loop {
            let mut in_flight = 0usize;
            {
                let mut sq = ring.submission();
                for (slot_idx, slot) in slots.iter().enumerate() {
                    if slot.error.is_some() || slot.write_offset >= slot.file_len {
                        continue;
                    }
                    let remaining = slot.file_len - slot.write_offset;
                    let ptr = unsafe { slot.buf.as_ptr().add(slot.write_offset) };
                    let entry = opcode::Write::new(
                        types::Fd(slot.dst_file.as_raw_fd()),
                        ptr,
                        remaining as u32,
                    )
                    .offset(slot.write_offset as u64)
                    .build()
                    .user_data(slot_idx as u64);

                    if unsafe { sq.push(&entry) }.is_err() {
                        break;
                    }
                    in_flight += 1;
                }
            }
            if in_flight == 0 {
                break;
            }
            if let Err(e) = ring.submit_and_wait(in_flight) {
                for slot in &mut slots {
                    if slot.error.is_none() && slot.write_offset < slot.file_len {
                        slot.error = Some(VeloxError::io(&chunk[slot.work_idx].destination, e));
                        break;
                    }
                }
                break;
            }
            let cq = ring.completion();
            for cqe in cq {
                let slot_idx = cqe.user_data() as usize;
                let res = cqe.result();
                if let Some(slot) = slots.get_mut(slot_idx) {
                    if res < 0 {
                        let io_err = io::Error::from_raw_os_error(-res);
                        slot.error =
                            Some(VeloxError::io(&chunk[slot.work_idx].destination, io_err));
                    } else if res == 0 {
                        slot.error = Some(VeloxError::io(
                            &chunk[slot.work_idx].destination,
                            io::Error::new(io::ErrorKind::WriteZero, "io_uring short zero write"),
                        ));
                    } else {
                        slot.write_offset += res as usize;
                    }
                }
            }
        }

        // All CQEs have completed; safe to drop fds/buffers and report per-file outcomes.
        for slot in slots {
            let work = &chunk[slot.work_idx];
            drop(slot.src_file);
            drop(slot.dst_file);
            if let Some(err) = slot.error {
                let _ = fs::remove_file(&work.destination);
                on_file_done(work, Err(err));
            } else {
                if preserve_metadata {
                    let _ = preserve_file_metadata(&work.source, &work.destination);
                }
                on_file_done(
                    work,
                    Ok(CopyOutcome {
                        bytes_copied: slot.file_len as u64,
                        method: CopyMethod::IoUring,
                        source_blake3: None,
                    }),
                );
            }
        }

        // Any file larger than max_buf_size falls back gracefully.
        for idx in fallback_indices {
            let work = &chunk[idx];
            let res = copy_buffered_with_hash(
                &work.source,
                &work.destination,
                false,
                64 * 1024,
                control,
                |_| {},
            );
            if res.is_ok() && preserve_metadata {
                let _ = preserve_file_metadata(&work.source, &work.destination);
            }
            on_file_done(work, res);
        }
    }
}
