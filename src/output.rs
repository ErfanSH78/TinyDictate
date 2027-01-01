//! Puts the transcript into the focused application by pasting through the
//! clipboard (Ctrl+V, or Ctrl+Shift+V in terminal windows).
//!
//! Safety checks before injecting keys:
//! - the foreground window must still be the one that was active when the
//!   hotkey was released;
//! - physical Shift/Alt/Win/RightCtrl/RightAlt must be up so they cannot
//!   combine with the injected chord.
//!
//! The dictation text is written with the clipboard-history/monitor opt-out
//! formats, and the previous clipboard text is restored only when the
//! clipboard sequence number shows nobody else touched it in the meantime.

use std::fmt;
use std::mem::size_of;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
    MapVirtualKeyW, SendInput, VK_CONTROL, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RWIN,
    VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};

use crate::clipboard;
use crate::i18n::{self, UiLanguage};
use crate::tray;

const VK_V: u16 = 0x56;
/// Maximum time to wait for physically held modifiers to be released.
const MODIFIER_WAIT: Duration = Duration::from_millis(600);
/// Console hosts paste with Ctrl+Shift+V instead of Ctrl+V.
const TERMINAL_CLASSES: [&str; 5] = [
    "ConsoleWindowClass",
    "CASCADIA_HOSTING_WINDOW_CLASS",
    "mintty",
    "org.wezfurlong.wezterm",
    "VirtualConsoleClass",
];
const MODIFIER_KEYS: [u16; 6] = [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_RCONTROL, VK_RMENU];

#[derive(Debug, PartialEq, Eq)]
pub enum OutputError {
    /// The foreground window changed while the transcript was being prepared.
    FocusChanged,
    /// A physical modifier key is still held, so the paste chord is unsafe.
    ModifiersHeld,
    Clipboard(String),
    Input(String),
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ui = i18n::current();
        match self {
            OutputError::FocusChanged => f.write_str(match ui {
                UiLanguage::Persian => "پنجرهٔ فعال تغییر کرد؛ متن پیست نشد",
                UiLanguage::English => "The active window changed; text was not pasted",
            }),
            OutputError::ModifiersHeld => f.write_str(match ui {
                UiLanguage::Persian => {
                    "کلیدهای ترکیبی (Shift/Alt/Win/Ctrl) رها نشده‌اند؛ متن پیست نشد"
                }
                UiLanguage::English => {
                    "Modifier keys (Shift/Alt/Win/Ctrl) are still held; text was not pasted"
                }
            }),
            OutputError::Clipboard(error) => match ui {
                UiLanguage::Persian => write!(f, "خطا در دسترسی به کلیپ‌بورد: {error}"),
                UiLanguage::English => write!(f, "Clipboard error: {error}"),
            },
            OutputError::Input(error) => match ui {
                UiLanguage::Persian => write!(f, "خطا در ارسال کلید: {error}"),
                UiLanguage::English => write!(f, "Failed to send input: {error}"),
            },
        }
    }
}

impl std::error::Error for OutputError {}

/// Pastes `text` at the caret of the foreground window and restores the
/// previous clipboard text when there was any.
///
/// `expected_foreground`: when `Some(hwnd)`, pasting is skipped if the
/// foreground window is not `hwnd` at any check. `None` skips that check
/// (used by the `--paste` debug command).
pub fn insert_text(text: &str, expected_foreground: Option<HWND>) -> Result<(), OutputError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    if !focus_matches(expected_foreground) {
        return Err(OutputError::FocusChanged);
    }
    wait_for_modifiers().map_err(|()| OutputError::ModifiersHeld)?;
    if !focus_matches(expected_foreground) {
        return Err(OutputError::FocusChanged);
    }

    let owner = tray::window_handle();
    let previous = clipboard::get_text(owner);
    clipboard::set_excluded_text(owner, text).map_err(OutputError::Clipboard)?;
    let sequence = clipboard::sequence_number();

    // Give the clipboard a moment to settle.
    std::thread::sleep(Duration::from_millis(70));
    if !focus_matches(expected_foreground) {
        restore_clipboard(owner, &previous, sequence);
        return Err(OutputError::FocusChanged);
    }

    let result = send_paste(is_terminal_foreground()).map_err(OutputError::Input);
    // Let the target app process the paste before restoring the old clipboard.
    std::thread::sleep(Duration::from_millis(450));
    restore_clipboard(owner, &previous, sequence);
    result
}

fn focus_matches(expected: Option<HWND>) -> bool {
    match expected {
        None => true,
        Some(expected) => {
            if expected.is_null() {
                return false;
            }
            // SAFETY: GetForegroundWindow has no preconditions and may be null.
            let foreground = unsafe { GetForegroundWindow() };
            foreground == expected
        }
    }
}

fn restore_clipboard(owner: HWND, previous: &Option<String>, sequence: u32) {
    if clipboard::sequence_number() != sequence {
        // Someone else copied something while we were pasting; keep their data.
        return;
    }
    if let Some(previous) = previous {
        let _ = clipboard::set_text(owner, previous);
    }
}

fn any_modifier_down() -> bool {
    MODIFIER_KEYS.iter().any(|vk| {
        // SAFETY: GetAsyncKeyState accepts any virtual-key code.
        let state = unsafe { GetAsyncKeyState(i32::from(*vk)) };
        (state as u16 & 0x8000) != 0
    })
}

fn wait_for_modifiers() -> Result<(), ()> {
    let deadline = Instant::now() + MODIFIER_WAIT;
    loop {
        if !any_modifier_down() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn foreground_class() -> String {
    // SAFETY: GetForegroundWindow has no preconditions and may return null.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    // SAFETY: buf is valid for 128 u16 elements.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn is_terminal_foreground() -> bool {
    let class = foreground_class();
    TERMINAL_CLASSES
        .iter()
        .any(|terminal| terminal.eq_ignore_ascii_case(&class))
}

fn key_event(vk: u16, release: bool) -> INPUT {
    // SAFETY: MapVirtualKeyW accepts any virtual-key code and returns 0 when
    // there is no mapping; a zero scan code is still valid for SendInput.
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: if release { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_paste(terminal: bool) -> Result<(), String> {
    let mut inputs = Vec::with_capacity(6);
    inputs.push(key_event(VK_CONTROL, false));
    if terminal {
        inputs.push(key_event(VK_SHIFT, false));
    }
    inputs.push(key_event(VK_V, false));
    inputs.push(key_event(VK_V, true));
    if terminal {
        inputs.push(key_event(VK_SHIFT, true));
    }
    inputs.push(key_event(VK_CONTROL, true));

    // SAFETY: inputs points to `inputs.len()` initialized INPUT structs whose
    // size matches cbSize.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent != inputs.len() as u32 {
        return Err(format!(
            "SendInput injected {sent} of {} key events",
            inputs.len()
        ));
    }
    Ok(())
}
