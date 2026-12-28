//! C ABI. See include/ltaskmgr.h for ownership and threading rules.
use crate::Monitor;
use std::{
    ffi::{CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    time::Duration,
};

pub const OK: i32 = 0;
pub const INVALID_ARGUMENT: i32 = 1;
pub const COLLECTION_ERROR: i32 = 2;
pub const INTERNAL_ERROR: i32 = 3;

#[unsafe(no_mangle)]
pub extern "C" fn ltaskmgr_abi_version() -> u32 {
    1
}

// SAFETY: callers validate that error points to writable storage (or is null).
unsafe fn set_error(error: *mut *mut c_char, message: &str) {
    if !error.is_null() {
        let text = CString::new(message.replace('\0', "\\0")).expect("NUL escaped");
        unsafe {
            error.write(text.into_raw());
        }
    }
}

/// Creates a monitor. Returns a status code; optional error text is caller-owned.
///
/// # Safety
/// `out` must point to writable pointer storage. `error`, if non-null, must point
/// to distinct writable pointer storage. Do not overwrite an existing owned pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ltaskmgr_create(
    interval_ms: u32,
    out: *mut *mut Monitor,
    error: *mut *mut c_char,
) -> i32 {
    if !error.is_null() {
        unsafe {
            error.write(ptr::null_mut());
        }
    }
    if out.is_null() {
        unsafe {
            set_error(error, "out monitor pointer is null");
        }
        return INVALID_ARGUMENT;
    }
    unsafe {
        out.write(ptr::null_mut());
    }
    if ![500, 1000, 2000, 5000].contains(&interval_ms) {
        unsafe {
            set_error(error, "interval_ms must be 500, 1000, 2000 or 5000");
        }
        return INVALID_ARGUMENT;
    }
    match catch_unwind(AssertUnwindSafe(|| {
        Monitor::new(Duration::from_millis(interval_ms as u64))
    })) {
        Ok(Ok(monitor)) => {
            unsafe {
                out.write(Box::into_raw(Box::new(monitor)));
            }
            OK
        }
        Ok(Err(message)) => {
            unsafe {
                set_error(error, &message);
            }
            COLLECTION_ERROR
        }
        Err(_) => {
            unsafe {
                set_error(error, "panic while creating monitor");
            }
            INTERNAL_ERROR
        }
    }
}

/// Blocks for the next sample and returns UTF-8 JSON without a trailing newline.
///
/// # Safety
/// `monitor` must be a live handle from `ltaskmgr_create`, used on its creating
/// thread with no concurrent calls. `out` must be writable pointer storage;
/// `error`, if non-null, must be distinct writable pointer storage.
/// Release returned strings only with `ltaskmgr_string_free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ltaskmgr_sample_json(
    monitor: *mut Monitor,
    out: *mut *mut c_char,
    error: *mut *mut c_char,
) -> i32 {
    if !error.is_null() {
        unsafe {
            error.write(ptr::null_mut());
        }
    }
    if !out.is_null() {
        unsafe {
            out.write(ptr::null_mut());
        }
    }
    if monitor.is_null() || out.is_null() || out == error {
        unsafe {
            set_error(error, "invalid monitor or output pointer");
        }
        return INVALID_ARGUMENT;
    }
    match catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the caller provides exclusive access to a live monitor.
        CString::new(unsafe { &mut *monitor }.sample_json())
    })) {
        Ok(Ok(json)) => {
            unsafe {
                out.write(json.into_raw());
            }
            OK
        }
        _ => {
            unsafe {
                set_error(error, "failed to serialize monitor snapshot");
            }
            INTERNAL_ERROR
        }
    }
}

/// Frees JSON or error strings returned by this library. Null is a no-op.
///
/// # Safety
/// `text` must be null or an unmodified live pointer returned by this library,
/// and must not already have been freed. Do not use C free() for these strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ltaskmgr_string_free(text: *mut c_char) {
    if !text.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: ownership of this CString returns to Rust exactly once.
            drop(unsafe { CString::from_raw(text) });
        }));
    }
}

/// Destroys a monitor. Null is a no-op.
///
/// # Safety
/// `monitor` must be null or a live handle created by this library, on its creating
/// thread, with no calls in progress. It must not be used or destroyed again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ltaskmgr_destroy(monitor: *mut Monitor) {
    if !monitor.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: ownership of the handle returns to Rust exactly once.
            drop(unsafe { Box::from_raw(monitor) });
        }));
    }
}
