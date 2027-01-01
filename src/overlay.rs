//! Click-through, non-activating live text overlay drawn with GDI.
//!
//! The window lives on the tray UI thread and uses
//! `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED |
//! WS_EX_TRANSPARENT`, so showing it never steals focus from the target
//! application and mouse clicks pass straight through.

use std::mem::size_of;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateRoundRectRgn,
    CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DT_LEFT, DT_NOPREFIX, DT_RIGHT,
    DT_RTLREADING, DT_SINGLELINE, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FF_DONTCARE,
    FW_NORMAL, FW_SEMIBOLD, FillRect, GetMonitorInfoW, HDC, HFONT, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    SelectObject, SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow, GetMessageW,
    HTTRANSPARENT, HWND_TOPMOST, KillTimer, LWA_ALPHA, MA_NOACTIVATE, MSG, RegisterClassExW,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, WM_ERASEBKGND, WM_MOUSEACTIVATE,
    WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::i18n::{self, UiLanguage};

const OVERLAY_WIDTH: i32 = 720;
const OVERLAY_HEIGHT: i32 = 132;
/// Gap between the overlay and the bottom of the monitor work area.
const OVERLAY_BOTTOM_GAP: i32 = 56;
const WINDOW_CLASS: &str = "TinyDictateOverlayWindow";
const LAYER_ALPHA: u8 = 232;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayMode {
    Hidden,
    /// Shown immediately on hotkey-down, before the worker opens the microphone.
    Preparing,
    Listening,
    Processing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayState {
    pub mode: OverlayMode,
    pub text: String,
}

impl OverlayState {
    pub fn hidden() -> Self {
        Self {
            mode: OverlayMode::Hidden,
            text: String::new(),
        }
    }

    pub fn preparing(text: impl Into<String>) -> Self {
        Self {
            mode: OverlayMode::Preparing,
            text: text.into(),
        }
    }

    pub fn listening(text: impl Into<String>) -> Self {
        Self {
            mode: OverlayMode::Listening,
            text: text.into(),
        }
    }

    pub fn processing(text: impl Into<String>) -> Self {
        Self {
            mode: OverlayMode::Processing,
            text: text.into(),
        }
    }
}

static ENABLED: AtomicBool = AtomicBool::new(true);
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);
static PENDING: Mutex<Option<OverlayState>> = Mutex::new(None);
static CURRENT: Mutex<OverlayState> = Mutex::new(OverlayState {
    mode: OverlayMode::Hidden,
    text: String::new(),
});

/// Enables or disables showing the overlay (`overlay=1` in config.txt).
pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Creates the hidden overlay window on the calling (tray UI) thread.
pub fn create(hinstance: HINSTANCE) {
    let class_name = wide(WINDOW_CLASS);
    let title = wide("TinyDictate Overlay");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(overlay_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: ptr::null_mut(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    // SAFETY: wc is fully initialized and the class name lives for the call.
    unsafe {
        RegisterClassExW(&wc);
    }
    let ex_style =
        WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
    // SAFETY: all pointers are valid for the call; WS_POPUP creates no frame.
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            OVERLAY_WIDTH,
            OVERLAY_HEIGHT,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return;
    }
    // SAFETY: hwnd is a layered window created above; whole-window alpha.
    unsafe {
        SetLayeredWindowAttributes(hwnd, 0, LAYER_ALPHA, LWA_ALPHA);
    }
    // Rounded corners: the region is owned by the window after SetWindowRgn succeeds.
    // SAFETY: CreateRoundRectRgn has no pointer arguments.
    let region = unsafe { CreateRoundRectRgn(0, 0, OVERLAY_WIDTH + 1, OVERLAY_HEIGHT + 1, 18, 18) };
    if !region.is_null() {
        // SAFETY: hwnd is valid and region is a fresh region handle.
        let ok = unsafe { SetWindowRgn(hwnd, region, 1) };
        if ok == 0 {
            // SAFETY: SetWindowRgn failed, so the region is still ours to delete.
            unsafe { DeleteObject(region) };
        }
    }
    OVERLAY_HWND.store(hwnd as isize, Ordering::Release);
}

/// Debug helper for `--overlay-demo`: shows a sample overlay for `duration_ms`
/// and pumps its own message loop (used to test rendering without a hotkey).
pub fn run_demo(duration_ms: u32, ui: UiLanguage) {
    // SAFETY: a null module name returns the handle of the current executable.
    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
    i18n::set_current(ui);
    set_enabled(true);
    create(hinstance);
    let sample = match ui {
        UiLanguage::Persian => "این یک متن آزمایشی برای پیش‌نمایش overlay است",
        UiLanguage::English => "This is a sample sentence for the live overlay preview",
    };
    queue(OverlayState::listening(sample));
    apply_pending();
    // SAFETY: a null window and zero id create a thread timer posting WM_TIMER.
    let timer = unsafe { SetTimer(ptr::null_mut(), 0, duration_ms.max(1), None) };
    // SAFETY: MSG is plain data and zero-initialized is valid.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: msg is a valid out pointer; null hwnd receives all thread messages.
        let result = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if result <= 0 || msg.message == WM_TIMER {
            break;
        }
        // SAFETY: msg was filled by GetMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    if timer != 0 {
        // SAFETY: timer was returned by SetTimer on this thread.
        unsafe { KillTimer(ptr::null_mut(), timer) };
    }
}

/// Queues the latest overlay state (called on any thread before posting).
pub fn queue(state: OverlayState) {
    *PENDING.lock().expect("overlay queue poisoned") = Some(state);
}

/// Applies the newest queued overlay state; must run on the tray UI thread.
pub fn apply_pending() {
    let state = match PENDING.lock().expect("overlay queue poisoned").take() {
        Some(state) => state,
        None => return,
    };
    let hwnd = OVERLAY_HWND.load(Ordering::Acquire) as HWND;
    if hwnd.is_null() {
        return;
    }
    if !ENABLED.load(Ordering::Relaxed) || state.mode == OverlayMode::Hidden {
        *CURRENT.lock().expect("overlay state poisoned") = OverlayState::hidden();
        // SAFETY: hwnd is our overlay window.
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        return;
    }
    *CURRENT.lock().expect("overlay state poisoned") = state;
    position_below_foreground(hwnd);
    // SAFETY: hwnd is our overlay window; SW_SHOWNOACTIVATE keeps focus.
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        InvalidateRect(hwnd, ptr::null(), 0);
    }
}

/// Moves the overlay to the bottom-center of the monitor holding the foreground window.
fn position_below_foreground(hwnd: HWND) {
    // SAFETY: GetForegroundWindow has no preconditions and may return null.
    let foreground = unsafe { GetForegroundWindow() };
    // SAFETY: MonitorFromWindow accepts a null window and returns the nearest monitor.
    let monitor = unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) };
    // SAFETY: MONITORINFO is plain data; zero-initialized is valid after cbSize.
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    let mut x = 0;
    let mut y = 0;
    // SAFETY: info is a valid MONITORINFO buffer with cbSize set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
        let work = info.rcWork;
        x = (work.left + ((work.right - work.left) - OVERLAY_WIDTH) / 2).max(work.left);
        y = (work.bottom - OVERLAY_HEIGHT - OVERLAY_BOTTOM_GAP).max(work.top);
    }
    // SAFETY: hwnd is our overlay window; SWP_NOACTIVATE keeps focus elsewhere.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            OVERLAY_WIDTH,
            OVERLAY_HEIGHT,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            0
        }
        WM_ERASEBKGND => 1,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        _ => {
            // SAFETY: forwards unhandled messages to the default window procedure.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

fn paint(hwnd: HWND) {
    // SAFETY: PAINTSTRUCT is plain data and zero-initialization is valid.
    let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
    // SAFETY: hwnd is our overlay window; BeginPaint validates it.
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    if hdc.is_null() {
        return;
    }
    let state = CURRENT.lock().expect("overlay state poisoned").clone();
    paint_content(hdc, &state);
    // SAFETY: pairs with BeginPaint above.
    unsafe {
        EndPaint(hwnd, &ps);
    }
}

fn paint_content(hdc: HDC, state: &OverlayState) {
    let full = RECT {
        left: 0,
        top: 0,
        right: OVERLAY_WIDTH,
        bottom: OVERLAY_HEIGHT,
    };
    // SAFETY: CreateSolidBrush has no pointer arguments.
    let background = unsafe { CreateSolidBrush(rgb(22, 22, 32)) };
    if !background.is_null() {
        // SAFETY: background is a valid brush and full is a valid RECT.
        unsafe {
            FillRect(hdc, &full, background);
            DeleteObject(background);
        }
    }
    // SAFETY: hdc is valid for the duration of WM_PAINT.
    unsafe {
        SetBkMode(hdc, TRANSPARENT as i32);
    }

    let face = wide("Segoe UI");
    // SAFETY: CreateFontW only reads the NUL-terminated face name during the call.
    let (semibold, regular) = unsafe {
        (
            CreateFontW(
                -17,
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                u32::from(OUT_DEFAULT_PRECIS),
                u32::from(CLIP_DEFAULT_PRECIS),
                u32::from(CLEARTYPE_QUALITY),
                u32::from(DEFAULT_PITCH | FF_DONTCARE),
                face.as_ptr(),
            ),
            CreateFontW(
                -20,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                u32::from(OUT_DEFAULT_PRECIS),
                u32::from(CLIP_DEFAULT_PRECIS),
                u32::from(CLEARTYPE_QUALITY),
                u32::from(DEFAULT_PITCH | FF_DONTCARE),
                face.as_ptr(),
            ),
        )
    };

    let ui = i18n::current();
    let Some((status, status_color)) = status_text(state.mode, ui) else {
        cleanup_font(semibold);
        cleanup_font(regular);
        return;
    };
    let mut status_rect = RECT {
        left: 20,
        top: 14,
        right: OVERLAY_WIDTH - 20,
        bottom: 40,
    };
    draw_text(
        hdc,
        semibold,
        status,
        &mut status_rect,
        status_color,
        single_line_format(status),
    );

    let mut text_rect = RECT {
        left: 20,
        top: 46,
        right: OVERLAY_WIDTH - 20,
        bottom: OVERLAY_HEIGHT - 14,
    };
    let shown = if state.text.trim().is_empty() {
        "…"
    } else {
        state.text.trim()
    };
    draw_text(
        hdc,
        regular,
        shown,
        &mut text_rect,
        rgb(240, 240, 248),
        wrapped_text_format(shown),
    );

    cleanup_font(semibold);
    cleanup_font(regular);
}

/// Status line and its colour for the current overlay mode, localized for
/// the selected interface language. `None` when the overlay is hidden.
fn status_text(mode: OverlayMode, ui: UiLanguage) -> Option<(&'static str, COLORREF)> {
    match mode {
        OverlayMode::Preparing => Some((
            match ui {
                UiLanguage::Persian => "… در حال آماده‌سازی    Esc: لغو",
                UiLanguage::English => "… Preparing    Esc: cancel",
            },
            rgb(200, 180, 255),
        )),
        OverlayMode::Listening => Some((
            match ui {
                UiLanguage::Persian => "● در حال ضبط…    Esc: لغو",
                UiLanguage::English => "● Listening…    Esc: cancel",
            },
            rgb(255, 150, 150),
        )),
        OverlayMode::Processing => Some((
            match ui {
                UiLanguage::Persian => "… در حال تبدیل به متن    Esc: لغو",
                UiLanguage::English => "… Transcribing    Esc: cancel",
            },
            rgb(150, 200, 255),
        )),
        OverlayMode::Hidden => None,
    }
}

/// True when `text` contains Arabic/Persian (or other RTL) code points, in
/// which case the overlay lays the live text out right-to-left.
fn has_rtl(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x0590..=0x05FF
                | 0x0600..=0x06FF
                | 0x0750..=0x077F
                | 0x08A0..=0x08FF
                | 0xFB50..=0xFDFF
                | 0xFE70..=0xFEFF
        )
    })
}

/// `DrawTextW` flags for a wrapped live-text block: RTL texts are right-aligned
/// with `DT_RTLREADING`; purely Latin texts are left-aligned without it so
/// trailing punctuation stays at the end of the sentence.
fn wrapped_text_format(text: &str) -> u32 {
    let base = DT_WORDBREAK | DT_NOPREFIX;
    if has_rtl(text) {
        base | DT_RTLREADING | DT_RIGHT
    } else {
        base | DT_LEFT
    }
}

fn single_line_format(text: &str) -> u32 {
    let base = DT_SINGLELINE | DT_NOPREFIX;
    if has_rtl(text) {
        base | DT_RTLREADING | DT_RIGHT
    } else {
        base | DT_LEFT
    }
}

fn draw_text(hdc: HDC, font: HFONT, text: &str, rect: &mut RECT, color: COLORREF, format: u32) {
    if font.is_null() {
        return;
    }
    let mut wide_text = wide(text);
    // SAFETY: font and hdc are valid GDI handles; rect is a valid RECT.
    unsafe {
        let previous = SelectObject(hdc, font);
        SetTextColor(hdc, color);
        DrawTextW(hdc, wide_text.as_mut_ptr(), -1, rect, format);
        SelectObject(hdc, previous);
    }
}

fn cleanup_font(font: HFONT) {
    if !font.is_null() {
        // SAFETY: font was created by CreateFontW and is no longer selected into a DC.
        unsafe {
            DeleteObject(font);
        }
    }
}

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
    (red as u32) | ((green as u32) << 8) | ((blue as u32) << 16)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtl_detection_covers_persian_and_latin() {
        assert!(has_rtl("سلام دنیا"));
        assert!(has_rtl("Hello سلام"));
        assert!(has_rtl("می‌خواهم Python یاد بگیرم"));
        assert!(!has_rtl("Hello world."));
        assert!(!has_rtl("package.json and FastAPI"));
        assert!(!has_rtl(""));
    }

    #[test]
    fn live_text_uses_rtl_flags_only_for_rtl_text() {
        let persian = wrapped_text_format("سلام دنیا");
        assert_ne!(persian & DT_RTLREADING, 0);
        assert_ne!(persian & DT_RIGHT, 0);
        assert_ne!(persian & DT_WORDBREAK, 0);

        let english = wrapped_text_format("Hello world.");
        assert_eq!(english & DT_RTLREADING, 0);
        assert_eq!(english & DT_RIGHT, 0);
        assert_eq!(english, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);

        let mixed = wrapped_text_format("Hello سلام");
        assert_ne!(mixed & DT_RTLREADING, 0);
        assert_ne!(mixed & DT_RIGHT, 0);
    }

    #[test]
    fn overlay_status_has_persian_and_english_versions() {
        let preparing_en = status_text(OverlayMode::Preparing, UiLanguage::English)
            .unwrap()
            .0;
        let listening_en = status_text(OverlayMode::Listening, UiLanguage::English)
            .unwrap()
            .0;
        let processing_en = status_text(OverlayMode::Processing, UiLanguage::English)
            .unwrap()
            .0;
        assert_eq!(preparing_en, "… Preparing    Esc: cancel");
        assert_eq!(listening_en, "● Listening…    Esc: cancel");
        assert_eq!(processing_en, "… Transcribing    Esc: cancel");
        assert!(!has_rtl(preparing_en) && !has_rtl(listening_en) && !has_rtl(processing_en));

        let preparing_fa = status_text(OverlayMode::Preparing, UiLanguage::Persian)
            .unwrap()
            .0;
        let listening_fa = status_text(OverlayMode::Listening, UiLanguage::Persian)
            .unwrap()
            .0;
        let processing_fa = status_text(OverlayMode::Processing, UiLanguage::Persian)
            .unwrap()
            .0;
        assert!(preparing_fa.contains("در حال آماده‌سازی"));
        assert!(listening_fa.contains("در حال ضبط"));
        assert!(processing_fa.contains("در حال تبدیل به متن"));
        assert!(has_rtl(preparing_fa) && has_rtl(listening_fa) && has_rtl(processing_fa));

        assert!(status_text(OverlayMode::Hidden, UiLanguage::English).is_none());
    }
}
