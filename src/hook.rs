//! Global low-level keyboard hook (`WH_KEYBOARD_LL`) on its own thread.
//!
//! The hook callback is intentionally tiny: it filters injected events, asks
//! the pure [`KeyMachine`] what to do, forwards the resulting action over a
//! channel and swallows the key when requested. No I/O, spawning or blocking
//! happens inside the callback. The hook thread runs its own message loop so
//! the tray thread blocked inside `TrackPopupMenu` can never trigger the
//! low-level hook timeout.

use std::ptr;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::keylogic::{KeyEvent, KeyMachine, TimeoutAction};

struct Shared {
    machine: Mutex<KeyMachine>,
    emit: Box<dyn Fn(KeyEvent) + Send + Sync>,
    start: Instant,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

/// Installs the global keyboard hook on a dedicated thread.
pub fn install(
    hotkey_vk: i32,
    emit: impl Fn(KeyEvent) + Send + Sync + 'static,
) -> Result<(), String> {
    let shared = Shared {
        machine: Mutex::new(KeyMachine::new(hotkey_vk)),
        emit: Box::new(emit),
        start: Instant::now(),
    };
    SHARED
        .set(shared)
        .map_err(|_| "keyboard hook already installed".to_string())?;

    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("keyboard-hook".to_string())
        .spawn(move || hook_thread(ready_tx))
        .map_err(|e| format!("cannot start keyboard hook thread: {e}"))?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(result) => result,
        Err(_) => Err("keyboard hook thread did not start".to_string()),
    }
}

fn hook_thread(ready_tx: mpsc::Sender<Result<(), String>>) {
    // SAFETY: a null module name asks for the handle of this executable.
    let hmodule = unsafe { GetModuleHandleW(ptr::null()) };
    // SAFETY: the hook procedure has the right signature and stays valid for
    // the process lifetime; WH_KEYBOARD_LL runs in this thread's message loop.
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmodule, 0) };
    if hook.is_null() {
        let error = std::io::Error::last_os_error();
        let _ = ready_tx.send(Err(format!("keyboard hook install failed: {error}")));
        return;
    }
    let _ = ready_tx.send(Ok(()));
    // SAFETY: MSG is plain data and zero-initialized is valid.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: msg is a valid out pointer; null hwnd receives thread messages.
        let result = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if result <= 0 {
            break;
        }
        // SAFETY: msg was filled by GetMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // SAFETY: hook was returned by SetWindowsHookExW on this thread.
    unsafe {
        UnhookWindowsHookEx(hook);
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        // SAFETY: required pass-through for negative hook codes.
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    let Some(shared) = SHARED.get() else {
        // SAFETY: required pass-through when the shared state is not ready.
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    };
    // SAFETY: for code >= 0 with WH_KEYBOARD_LL, lparam is a valid KBDLLHOOKSTRUCT.
    let keyboard = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
    if keyboard.flags & LLKHF_INJECTED != 0 {
        // Synthetic events (our own Ctrl+V, automation tools) are never ours.
        // SAFETY: pass-through for injected input.
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    let message = wparam as u32;
    let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
    let up = message == WM_KEYUP || message == WM_SYSKEYUP;
    if !down && !up {
        // SAFETY: pass-through for unrelated messages.
        return unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) };
    }
    let now_ms = shared.start.elapsed().as_millis() as u64;
    let outcome = {
        let mut machine = shared.machine.lock().expect("key machine lock poisoned");
        machine.on_key(keyboard.vkCode, down, now_ms)
    };
    if let Some(event) = outcome.event {
        (shared.emit)(event);
    }
    if outcome.suppress {
        1
    } else {
        // SAFETY: pass-through for keys that are not ours.
        unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
    }
}

/// Updates the hotkey used for future presses (safe from any thread).
pub fn set_hotkey(hotkey_vk: i32) {
    if let Some(shared) = SHARED.get() {
        shared
            .machine
            .lock()
            .expect("key machine lock poisoned")
            .set_hotkey(hotkey_vk);
    }
}

/// The worker reported idle; the machine may accept the next press.
pub fn worker_idle() {
    if let Some(shared) = SHARED.get() {
        shared
            .machine
            .lock()
            .expect("key machine lock poisoned")
            .on_worker_idle();
    }
}

/// Unconditional reset after an error, cancel or killed worker.
pub fn force_idle() {
    if let Some(shared) = SHARED.get() {
        shared
            .machine
            .lock()
            .expect("key machine lock poisoned")
            .force_idle();
    }
}

/// Applies the maximum-recording timeout to the state machine.
pub fn on_max_recording_timeout() -> TimeoutAction {
    match SHARED.get() {
        Some(shared) => shared
            .machine
            .lock()
            .expect("key machine lock poisoned")
            .on_max_recording_timeout(),
        None => TimeoutAction::None,
    }
}

/// Applies the stop-response timeout to the state machine.
pub fn on_stop_timeout() -> TimeoutAction {
    match SHARED.get() {
        Some(shared) => shared
            .machine
            .lock()
            .expect("key machine lock poisoned")
            .on_stop_timeout(),
        None => TimeoutAction::None,
    }
}
