use super::CopyOutcome;
use crate::control::PauseCancelControl;
use crate::error::VeloxError;
use crate::types::CopyMethod;
use std::ffi::c_void;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{
    COPY_FILE_ALLOW_DECRYPTED_DESTINATION, CopyFileExW, PROGRESS_CANCEL, PROGRESS_CONTINUE,
};

struct ProgressCtx<'a> {
    control: &'a PauseCancelControl,
    last_bytes: u64,
    on_bytes: &'a mut dyn FnMut(u64),
}

unsafe extern "system" fn progress_routine(
    _total_file_size: i64,
    total_bytes_transferred: i64,
    _stream_size: i64,
    _stream_bytes_transferred: i64,
    _stream_number: u32,
    _callback_reason: u32,
    _source_file: HANDLE,
    _destination_file: HANDLE,
    data: *const c_void,
) -> u32 {
    if data.is_null() {
        return PROGRESS_CONTINUE;
    }
    let ctx = unsafe { &mut *(data as *mut ProgressCtx<'_>) };
    let current = total_bytes_transferred.max(0) as u64;
    if current > ctx.last_bytes {
        (ctx.on_bytes)(current - ctx.last_bytes);
        ctx.last_bytes = current;
    }
    if ctx.control.is_cancelled() || ctx.control.take_skip_current() {
        return PROGRESS_CANCEL;
    }
    if ctx.control.wait_if_paused_or_cancelled().is_err() {
        return PROGRESS_CANCEL;
    }
    PROGRESS_CONTINUE
}

fn to_wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn copy_file_ex(
    src: &Path,
    dst: &Path,
    size: u64,
    control: &PauseCancelControl,
    on_bytes: &mut impl FnMut(u64),
) -> Result<CopyOutcome, VeloxError> {
    let src_w = to_wide(src);
    let dst_w = to_wide(dst);
    let mut cancel_flag: i32 = 0;

    let mut ctx = ProgressCtx {
        control,
        last_bytes: 0,
        on_bytes,
    };
    let ctx_ptr: *const c_void = (&mut ctx as *mut ProgressCtx<'_>) as *const c_void;

    let ok = unsafe {
        CopyFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            Some(progress_routine),
            ctx_ptr,
            &mut cancel_flag,
            COPY_FILE_ALLOW_DECRYPTED_DESTINATION,
        )
    };

    if ok != 0 {
        let reported = ctx.last_bytes;
        if size > reported {
            (ctx.on_bytes)(size - reported);
        }
        Ok(CopyOutcome {
            bytes_copied: size.max(reported),
            method: CopyMethod::Win32CopyFileEx,
            source_blake3: None,
        })
    } else if control.is_cancelled() {
        let _ = fs::remove_file(dst);
        Err(VeloxError::Cancelled)
    } else {
        let err = io::Error::last_os_error();
        let _ = fs::remove_file(dst);
        Err(VeloxError::io(dst, err))
    }
}
