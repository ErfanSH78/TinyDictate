//! Win32 clipboard helpers for plain text.
//!
//! `OpenClipboard` and `GlobalLock` are wrapped in RAII guards. Ownership of a
//! `HGLOBAL` only moves to the system after a successful `SetClipboardData`;
//! on any failure it is freed by the guard.

use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

const CF_UNICODETEXT: u32 = 13;
const OPEN_ATTEMPTS: u32 = 25;

/// Names Microsoft documents for keeping a clipboard payload out of Win+V
/// history and out of clipboard cloud/OCR processing.
const EXCLUDE_MONITOR_FORMAT: &str = "ExcludeClipboardContentFromMonitorProcessing";
const CAN_INCLUDE_HISTORY_FORMAT: &str = "CanIncludeInClipboardHistory";

/// Opens the clipboard for `owner` and closes it on drop.
struct ClipboardGuard;

impl ClipboardGuard {
    fn open(owner: HWND) -> Result<Self, String> {
        for _ in 0..OPEN_ATTEMPTS {
            // SAFETY: owner is null or a valid window handle owned by this process.
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        Err("clipboard is busy".to_string())
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: the clipboard was opened by ClipboardGuard::open on this thread.
        unsafe { CloseClipboard() };
    }
}

/// Owns a global memory block until handed to the clipboard or dropped.
struct GlobalMem {
    handle: HGLOBAL,
}

impl GlobalMem {
    fn alloc(bytes: &[u8]) -> Result<Self, String> {
        // SAFETY: allocating a moveable global block is always valid.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) };
        if handle.is_null() {
            return Err("GlobalAlloc failed".to_string());
        }
        let mem = Self { handle };
        {
            let lock = mem.lock()?;
            // SAFETY: lock.ptr points to a block of at least bytes.len() bytes.
            unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), lock.ptr, bytes.len()) };
        }
        Ok(mem)
    }

    fn lock(&self) -> Result<GlobalLockGuard, String> {
        // SAFETY: self.handle is a live global allocation owned by self.
        let ptr = unsafe { GlobalLock(self.handle) } as *mut u8;
        if ptr.is_null() {
            return Err("GlobalLock failed".to_string());
        }
        Ok(GlobalLockGuard {
            handle: self.handle,
            ptr,
        })
    }

    /// Transfers ownership to the clipboard after `SetClipboardData` succeeded.
    fn release_to_system(mut self) {
        self.handle = ptr::null_mut();
    }
}

impl Drop for GlobalMem {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: the block was allocated by GlobalMem::alloc and never
            // handed to the clipboard.
            unsafe { GlobalFree(self.handle) };
        }
    }
}

struct GlobalLockGuard {
    handle: HGLOBAL,
    ptr: *mut u8,
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: the block was locked by GlobalMem::lock on this thread.
        unsafe { GlobalUnlock(self.handle) };
    }
}

/// UTF-16LE bytes including the terminating NUL, ready for `CF_UNICODETEXT`.
fn wide_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16().chain(std::iter::once(0)) {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn excluded_formats() -> [u32; 2] {
    static FORMATS: OnceLock<[u32; 2]> = OnceLock::new();
    *FORMATS.get_or_init(|| {
        fn register(name: &str) -> u32 {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: wide is a valid NUL-terminated UTF-16 string for the call.
            unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
        }
        [
            register(EXCLUDE_MONITOR_FORMAT),
            register(CAN_INCLUDE_HISTORY_FORMAT),
        ]
    })
}

/// Replaces the clipboard contents with the given `(format, bytes)` entries.
/// The clipboard must be opened by the caller's guard.
fn write_formats(entries: &[(u32, Vec<u8>)]) -> Result<(), String> {
    // SAFETY: the caller holds an open ClipboardGuard on this thread.
    if unsafe { EmptyClipboard() } == 0 {
        return Err("EmptyClipboard failed".to_string());
    }
    for (format, bytes) in entries {
        if *format == 0 {
            continue;
        }
        let mem = GlobalMem::alloc(bytes)?;
        // SAFETY: the clipboard is open; on success the system owns the handle.
        let result = unsafe { SetClipboardData(*format, mem.handle) };
        if result.is_null() {
            return Err(format!("SetClipboardData({format}) failed"));
        }
        mem.release_to_system();
    }
    Ok(())
}

/// Reads the clipboard as plain text, if it currently holds text.
pub fn get_text(owner: HWND) -> Option<String> {
    // SAFETY: plain query with a constant clipboard format.
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) } == 0 {
        return None;
    }
    let _clipboard = ClipboardGuard::open(owner).ok()?;
    // SAFETY: the clipboard is open on this thread.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: CF_UNICODETEXT is a global memory handle owned by the clipboard.
    let ptr = unsafe { GlobalLock(handle) } as *const u16;
    if ptr.is_null() {
        return None;
    }
    let lock = GlobalLockGuard {
        handle,
        ptr: ptr as *mut u8,
    };
    let mut len = 0usize;
    // SAFETY: CF_UNICODETEXT is NUL-terminated UTF-16.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
    }
    // SAFETY: reading len u16 values starting at ptr while the block is locked.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) });
    drop(lock);
    Some(text)
}

/// Replaces the clipboard contents with plain text.
pub fn set_text(owner: HWND, text: &str) -> Result<(), String> {
    let entries = [(CF_UNICODETEXT, wide_bytes(text))];
    let _clipboard = ClipboardGuard::open(owner)?;
    write_formats(&entries)
}

/// Replaces the clipboard with plain text marked as "do not include in
/// clipboard history / monitor processing" (Win+V cloud history, OCR, etc.).
pub fn set_excluded_text(owner: HWND, text: &str) -> Result<(), String> {
    let zero = [0u8; 4]; // DWORD = 0 disables history inclusion and monitoring
    let [exclude, can_include] = excluded_formats();
    let entries = [
        (CF_UNICODETEXT, wide_bytes(text)),
        (exclude, zero.to_vec()),
        (can_include, zero.to_vec()),
    ];
    let _clipboard = ClipboardGuard::open(owner)?;
    write_formats(&entries)
}

/// Monotonic clipboard sequence number; changes whenever the clipboard is updated.
pub fn sequence_number() -> u32 {
    // SAFETY: no preconditions; returns the current sequence number.
    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_bytes_is_nul_terminated_utf16le() {
        let bytes = wide_bytes("سلام!");
        assert_eq!(bytes.len() % 2, 0);
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        assert_eq!(units.last(), Some(&0));
        let decoded = String::from_utf16_lossy(&units[..units.len() - 1]);
        assert_eq!(decoded, "سلام!");
    }
}
