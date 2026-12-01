//! Owns the portable application's primary-instance mutex and forwards relaunches.

use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::null,
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, SMTO_ABORTIFHUNG,
            SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_APP,
        },
    },
    core::{PCWSTR, w},
};

const MUTEX_NAME: PCWSTR = w!("Local\\WorldClock.Portable.v1");
pub const WINDOW_CLASS: PCWSTR = w!("WorldClock.Desktop.v1");
pub const REOPEN: u32 = WM_APP + 2;
// Previous versions return zero after handling REOPEN. A busy or closing window asks us to retry.
pub const RETRY: isize = 1;

pub fn acquire() -> io::Result<Option<OwnedHandle>> {
    acquire_named(MUTEX_NAME, WINDOW_CLASS)
}

fn acquire_named(mutex_name: PCWSTR, window_class: PCWSTR) -> io::Result<Option<OwnedHandle>> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        // SAFETY: Both callers pass NUL-terminated names valid throughout this call.
        let mutex = unsafe { CreateMutexW(null(), 0, mutex_name) };
        if mutex.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Read the calling thread's status immediately after CreateMutexW.
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        // SAFETY: CreateMutexW returned a new, non-null handle owned by this process.
        let mutex = unsafe { OwnedHandle::from_raw_handle(mutex) };
        if !already_exists {
            // Using the object's lifetime preserves exclusivity with previous portable versions.
            return Ok(Some(mutex));
        }
        // A secondary must not keep the mutex alive after the primary closes its last handle.
        drop(mutex);
        if request_reopen(window_class) {
            return Ok(None);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The running World Clock instance did not accept the request to open Settings.",
            ));
        }
        // The primary may be starting or shutting down. Recheck ownership as well as readiness.
        thread::sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests;

fn request_reopen(window_class: PCWSTR) -> bool {
    // SAFETY: The caller supplies a valid class name; the message has no borrowed data. The
    // timeout bounds each attempt, and Windows detects a window destroyed during the send.
    unsafe {
        let window = FindWindowW(window_class, null());
        if window.is_null() {
            return false;
        }
        let mut process_id = 0;
        if GetWindowThreadProcessId(window, &mut process_id) == 0 {
            return false;
        }
        AllowSetForegroundWindow(process_id);
        let mut result = 0;
        SendMessageTimeoutW(
            window,
            REOPEN,
            0,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            250,
            &mut result,
        ) != 0
            && result != RETRY as usize
    }
}
