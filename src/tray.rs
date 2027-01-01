//! Tray icon, its context menu, and "start with Windows" registration.

use std::collections::VecDeque;
use std::mem::size_of;
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
    WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, HMENU,
    IDC_ARROW, IDI_APPLICATION, LR_DEFAULTSIZE, LoadCursorW, LoadIconW, MB_ICONERROR, MB_OK,
    MENU_ITEM_FLAGS, MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
    MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP,
    WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW,
};

use crate::config::{self, Hotkey, Language};
use crate::hotkey;
use crate::i18n::{self, UiLanguage};
use crate::overlay::{self, OverlayState};

const TRAY_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
/// Cross-thread UI updates are marshalled to the tray UI thread with these.
const WM_UI_TOOLTIP: u32 = WM_APP + 2;
const WM_UI_NOTIFY: u32 = WM_APP + 3;
const WM_UI_OVERLAY: u32 = WM_APP + 4;
const WINDOW_CLASS: &str = "TinyDictateTrayWindow";
const WINDOW_TITLE: &str = "TinyDictate";
const MUTEX_NAME: &str = "Local\\TinyDictate_SingleInstance";

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_NAME: &str = "TinyDictate";

const ID_STARTUP: u32 = 2;
const ID_QUIT: u32 = 3;
const ID_HOTKEY_BASE: u32 = 100;
const ID_LANGUAGE_BASE: u32 = 200;
const ID_UI_LANGUAGE_BASE: u32 = 300;

static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TRAY_ICON: AtomicIsize = AtomicIsize::new(0);
static ICON_BYTES: &[u8] = include_bytes!("../assets/icon.ico");
/// Latest tooltip waiting for the UI thread to call `Shell_NotifyIconW`.
static PENDING_TOOLTIP: Mutex<Option<String>> = Mutex::new(None);
/// Balloon notifications waiting for the UI thread.
static PENDING_NOTICES: Mutex<VecDeque<(String, String, bool)>> = Mutex::new(VecDeque::new());

/// Runs the tray application until the user quits from the menu.
pub fn run() {
    let models = config::models_dir();
    let settings = config::load_settings();
    i18n::set_current(settings.ui_language);
    let has_asr = models.join("en-fa.tzf").is_file() || models.join("fa.tzf").is_file();
    if !has_asr || !models.join("silero_vad.onnx").is_file() {
        fatal(&models_missing_message(settings.ui_language, &models));
        return;
    }
    if settings.language == Language::Auto && !models.join("tinylid.bin").is_file() {
        fatal(&language_detector_missing_message(
            settings.ui_language,
            &models,
        ));
        return;
    }

    // Only one tray instance may listen for the hotkey.
    let mutex_name = wide(MUTEX_NAME);
    // SAFETY: creating a named mutex with a null security descriptor is valid.
    let _mutex = unsafe { CreateMutexW(ptr::null(), 0, mutex_name.as_ptr()) };
    // SAFETY: GetLastError reads the calling thread's last-error value.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }

    hotkey::set_current(settings.hotkey);
    hotkey::set_current_language(settings.language);

    // SAFETY: null requests the handle of the current executable.
    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
    if hinstance.is_null() {
        fatal("GetModuleHandleW failed");
        return;
    }
    let icon = load_tray_icon();
    let hwnd = create_hidden_window(hinstance, icon);
    if hwnd.is_null() {
        fatal(match settings.ui_language {
            UiLanguage::Persian => "ساخت پنجرهٔ برنامه ناموفق بود.",
            UiLanguage::English => "Failed to create the TinyDictate window.",
        });
        return;
    }
    if !add_tray_icon(hwnd, icon) {
        fatal(match settings.ui_language {
            UiLanguage::Persian => "افزودن آیکن به سینی سیستم ناموفق بود.",
            UiLanguage::English => "Failed to add the TinyDictate tray icon.",
        });
        return;
    }
    overlay::set_enabled(settings.overlay);
    overlay::create(hinstance);
    hotkey::spawn(models, settings.idle_unload_sec);

    // SAFETY: MSG is plain data and zero-initialization is valid.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: msg is a valid buffer; a null hwnd receives all thread messages.
        let result = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if result <= 0 {
            break;
        }
        // SAFETY: msg was filled in by GetMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Tooltip shown while idle, naming the current language and hotkey.
pub fn idle_tooltip() -> String {
    let ui = i18n::current();
    let language = hotkey::current_language().label(ui);
    let key = hotkey::current().label();
    match ui {
        UiLanguage::Persian => {
            format!("TinyDictate [{language}] — برای صحبت نگه دارید: {key}")
        }
        UiLanguage::English => format!("TinyDictate [{language}] — Hold to talk: {key}"),
    }
}

fn models_missing_message(ui: UiLanguage, models: &std::path::Path) -> String {
    match ui {
        UiLanguage::Persian => format!(
            "فایل‌های مدل در «{}» پیدا نشدند.\nبرنامه را دوباره نصب کنید.",
            models.display()
        ),
        UiLanguage::English => format!(
            "Model files were not found in \"{}\".\nPlease reinstall TinyDictate.",
            models.display()
        ),
    }
}

fn language_detector_missing_message(ui: UiLanguage, models: &std::path::Path) -> String {
    match ui {
        UiLanguage::Persian => format!(
            "فایل تشخیص زبان (tinylid.bin) در «{}» پیدا نشد.\nبرای حالت تشخیص خودکار این فایل لازم است.",
            models.display()
        ),
        UiLanguage::English => format!(
            "The language detector (tinylid.bin) was not found in \"{}\".\nIt is required for automatic language detection.",
            models.display()
        ),
    }
}

/// The hidden tray window handle (also used as the clipboard owner).
pub fn window_handle() -> HWND {
    TRAY_HWND.load(Ordering::Acquire) as HWND
}

/// Requests a tray tooltip update from any thread; the UI thread applies it.
pub fn set_tooltip(text: &str) {
    let hwnd = window_handle();
    if hwnd.is_null() {
        return;
    }
    *PENDING_TOOLTIP.lock().expect("tooltip queue poisoned") = Some(text.to_string());
    // SAFETY: hwnd is our hidden tray window; PostMessageW never blocks.
    unsafe { PostMessageW(hwnd, WM_UI_TOOLTIP, 0, 0) };
}

/// Requests a tray balloon notification from any thread; the UI thread shows it.
pub fn notify(title: &str, body: &str, warning: bool) {
    let hwnd = window_handle();
    if hwnd.is_null() {
        return;
    }
    PENDING_NOTICES
        .lock()
        .expect("notice queue poisoned")
        .push_back((title.to_string(), body.to_string(), warning));
    // SAFETY: hwnd is our hidden tray window; PostMessageW never blocks.
    unsafe { PostMessageW(hwnd, WM_UI_NOTIFY, 0, 0) };
}

/// Requests an overlay update from any thread; the UI thread applies it.
pub fn update_overlay(state: OverlayState) {
    let hwnd = window_handle();
    if hwnd.is_null() {
        return;
    }
    overlay::queue(state);
    // SAFETY: hwnd is our hidden tray window; PostMessageW never blocks.
    unsafe { PostMessageW(hwnd, WM_UI_OVERLAY, 0, 0) };
}

/// Applies the latest tooltip request; must run on the tray UI thread.
fn apply_tooltip(text: &str) {
    let hwnd = window_handle();
    if hwnd.is_null() {
        return;
    }
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_TIP;
    set_wide(&mut nid.szTip, text);
    // SAFETY: nid describes the tray icon added by this process and this is
    // the UI thread that owns the hidden window.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

/// Shows one balloon notification; must run on the tray UI thread.
fn apply_notify(title: &str, body: &str, warning: bool) {
    let hwnd = window_handle();
    if hwnd.is_null() {
        return;
    }
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
    nid.Anonymous.uTimeout = 5_000;
    set_wide(&mut nid.szInfoTitle, title);
    set_wide(&mut nid.szInfo, body);
    // SAFETY: nid describes the tray icon added by this process and this is
    // the UI thread that owns the hidden window.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..NOTIFYICONDATAW::default()
    }
}

fn add_tray_icon(hwnd: HWND, icon: HINSTANCE) -> bool {
    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = icon;
    set_wide(&mut nid.szTip, &idle_tooltip());
    // SAFETY: nid is fully initialized and hwnd is our hidden window.
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
    if added {
        TRAY_HWND.store(hwnd as isize, Ordering::Release);
        TRAY_ICON.store(icon as isize, Ordering::Release);
    }
    added
}

fn remove_tray_icon() {
    let hwnd = TRAY_HWND.swap(0, Ordering::AcqRel) as HWND;
    if !hwnd.is_null() {
        let nid = base_nid(hwnd);
        // SAFETY: removes the icon previously added for this hwnd.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    }
    let icon = TRAY_ICON.swap(0, Ordering::AcqRel) as HINSTANCE;
    if !icon.is_null() {
        // SAFETY: the handle was created by load_tray_icon and is no longer in use.
        unsafe { DestroyIcon(icon) };
    }
}

fn create_hidden_window(hinstance: HINSTANCE, icon: HINSTANCE) -> HWND {
    let class_name = wide(WINDOW_CLASS);
    let window_title = wide(WINDOW_TITLE);
    // SAFETY: IDC_ARROW is a valid system cursor identifier.
    let cursor = unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: icon,
        hCursor: cursor,
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: icon,
    };
    // SAFETY: wc is fully initialized.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        return ptr::null_mut();
    }
    // SAFETY: class_name and window_title are NUL-terminated and live for the call;
    // no style creates an invisible message-only top-level window.
    unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    }
}

fn load_tray_icon() -> HINSTANCE {
    // ICONDIR (6 bytes) + ICONDIRENTRY (16 bytes); the image payload follows.
    if ICON_BYTES.len() >= 22 {
        let size = u32::from_le_bytes([
            ICON_BYTES[14],
            ICON_BYTES[15],
            ICON_BYTES[16],
            ICON_BYTES[17],
        ]) as usize;
        let offset = u32::from_le_bytes([
            ICON_BYTES[18],
            ICON_BYTES[19],
            ICON_BYTES[20],
            ICON_BYTES[21],
        ]) as usize;
        if offset + size <= ICON_BYTES.len() {
            // SAFETY: the slice lies inside ICON_BYTES and holds an RT_ICON image.
            let icon = unsafe {
                CreateIconFromResourceEx(
                    ICON_BYTES.as_ptr().add(offset),
                    size as u32,
                    1,
                    0x0003_0000,
                    0,
                    0,
                    LR_DEFAULTSIZE,
                )
            };
            if !icon.is_null() {
                return icon;
            }
        }
    }
    // SAFETY: IDI_APPLICATION is a built-in system icon identifier.
    unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION) }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = lparam as u32;
            if matches!(event, WM_RBUTTONUP | WM_CONTEXTMENU | WM_LBUTTONUP) {
                show_menu(hwnd);
            }
            0
        }
        WM_UI_TOOLTIP => {
            let text = PENDING_TOOLTIP
                .lock()
                .expect("tooltip queue poisoned")
                .take();
            if let Some(text) = text {
                apply_tooltip(&text);
            }
            0
        }
        WM_UI_NOTIFY => {
            let notices: VecDeque<(String, String, bool)> = {
                let mut queue = PENDING_NOTICES.lock().expect("notice queue poisoned");
                std::mem::take(&mut *queue)
            };
            for (title, body, warning) in notices {
                apply_notify(&title, &body, warning);
            }
            0
        }
        WM_UI_OVERLAY => {
            overlay::apply_pending();
            0
        }
        WM_DESTROY => {
            remove_tray_icon();
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => {
            // SAFETY: forwards unhandled messages to the default window procedure.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

fn append_item(menu: HMENU, flags: MENU_ITEM_FLAGS, id: usize, label: &str) {
    let text = wide(label);
    // SAFETY: menu is a valid menu handle and text is NUL-terminated.
    unsafe { AppendMenuW(menu, flags, id, text.as_ptr()) };
}

fn show_menu(hwnd: HWND) {
    let ui = i18n::current();
    // SAFETY: CreatePopupMenu takes no arguments and returns a new menu or null.
    let menu = unsafe { CreatePopupMenu() };
    // SAFETY: CreatePopupMenu takes no arguments and returns a new menu or null.
    let hotkeys = unsafe { CreatePopupMenu() };
    // SAFETY: CreatePopupMenu takes no arguments and returns a new menu or null.
    let languages = unsafe { CreatePopupMenu() };
    // SAFETY: CreatePopupMenu takes no arguments and returns a new menu or null.
    let ui_languages = unsafe { CreatePopupMenu() };
    if menu.is_null() || hotkeys.is_null() || languages.is_null() || ui_languages.is_null() {
        return;
    }
    let current = hotkey::current();
    let hold_label = match ui {
        UiLanguage::Persian => format!("نگه دارید و صحبت کنید: {}", current.label()),
        UiLanguage::English => format!("Hold to talk: {}", current.label()),
    };
    append_item(menu, MF_STRING | MF_DISABLED | MF_GRAYED, 0, &hold_label);
    append_item(menu, MF_SEPARATOR, 0, "");
    for (index, candidate) in Hotkey::ALL.into_iter().enumerate() {
        let mut flags = MF_STRING;
        if candidate == current {
            flags |= MF_CHECKED;
        }
        append_item(
            hotkeys,
            flags,
            ID_HOTKEY_BASE as usize + index,
            candidate.label(),
        );
    }
    append_item(
        menu,
        MF_POPUP,
        hotkeys as usize,
        match ui {
            UiLanguage::Persian => "کلید میانبر",
            UiLanguage::English => "Hotkey",
        },
    );
    let current_language = hotkey::current_language();
    for (index, candidate) in Language::ALL.into_iter().enumerate() {
        let mut flags = MF_STRING;
        if candidate == current_language {
            flags |= MF_CHECKED;
        }
        append_item(
            languages,
            flags,
            ID_LANGUAGE_BASE as usize + index,
            candidate.label(ui),
        );
    }
    append_item(
        menu,
        MF_POPUP,
        languages as usize,
        match ui {
            UiLanguage::Persian => "زبان",
            UiLanguage::English => "Dictation language",
        },
    );
    for (index, candidate) in UiLanguage::ALL.into_iter().enumerate() {
        let mut flags = MF_STRING;
        if candidate == ui {
            flags |= MF_CHECKED;
        }
        append_item(
            ui_languages,
            flags,
            ID_UI_LANGUAGE_BASE as usize + index,
            candidate.native_label(),
        );
    }
    append_item(
        menu,
        MF_POPUP,
        ui_languages as usize,
        match ui {
            UiLanguage::Persian => "زبان برنامه",
            UiLanguage::English => "Interface language",
        },
    );
    let startup_flags = if startup_enabled() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    append_item(
        menu,
        startup_flags,
        ID_STARTUP as usize,
        match ui {
            UiLanguage::Persian => "اجرای خودکار با ویندوز",
            UiLanguage::English => "Start with Windows",
        },
    );
    append_item(menu, MF_SEPARATOR, 0, "");
    append_item(
        menu,
        MF_STRING,
        ID_QUIT as usize,
        match ui {
            UiLanguage::Persian => "خروج",
            UiLanguage::English => "Exit",
        },
    );

    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: point is a valid POINT buffer; the remaining calls use valid handles.
    let command = unsafe {
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            point.x,
            point.y,
            0,
            hwnd,
            ptr::null(),
        );
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        command
    };
    if command != 0 {
        handle_command(hwnd, command as u32);
    }
}

fn handle_command(hwnd: HWND, command: u32) {
    let hotkey_end = ID_HOTKEY_BASE + Hotkey::ALL.len() as u32;
    if (ID_HOTKEY_BASE..hotkey_end).contains(&command) {
        let index = (command - ID_HOTKEY_BASE) as usize;
        if let Some(&selected) = Hotkey::ALL.get(index) {
            hotkey::set_current(selected);
            hotkey::save_current_settings();
            set_tooltip(&idle_tooltip());
        }
        return;
    }
    let language_end = ID_LANGUAGE_BASE + Language::ALL.len() as u32;
    if (ID_LANGUAGE_BASE..language_end).contains(&command) {
        let index = (command - ID_LANGUAGE_BASE) as usize;
        if let Some(&selected) = Language::ALL.get(index) {
            hotkey::set_current_language(selected);
            hotkey::save_current_settings();
            set_tooltip(&idle_tooltip());
        }
        return;
    }
    let ui_language_end = ID_UI_LANGUAGE_BASE + UiLanguage::ALL.len() as u32;
    if (ID_UI_LANGUAGE_BASE..ui_language_end).contains(&command) {
        let index = (command - ID_UI_LANGUAGE_BASE) as usize;
        if let Some(&selected) = UiLanguage::ALL.get(index) {
            i18n::set_current(selected);
            let mut settings = config::load_settings();
            settings.ui_language = selected;
            settings.hotkey = hotkey::current();
            settings.language = hotkey::current_language();
            config::save_settings(settings);
            set_tooltip(&idle_tooltip());
        }
        return;
    }
    match command {
        ID_STARTUP => set_startup(!startup_enabled()),
        ID_QUIT => {
            // SAFETY: hwnd is our hidden window; WM_DESTROY cleans up the tray icon.
            unsafe { DestroyWindow(hwnd) };
        }
        _ => {}
    }
}

fn startup_enabled() -> bool {
    let subkey = wide(RUN_KEY);
    let name = wide(RUN_NAME);
    let mut key: HKEY = ptr::null_mut();
    // SAFETY: subkey is NUL-terminated and key is a valid out pointer.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return false;
    }
    let mut size: u32 = 0;
    // SAFETY: key is open; a null data pointer asks only for the stored size.
    let queried = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut size,
        )
    };
    // SAFETY: closes the registry handle opened above.
    unsafe { RegCloseKey(key) };
    queried == ERROR_SUCCESS
}

fn set_startup(enable: bool) {
    let subkey = wide(RUN_KEY);
    let name = wide(RUN_NAME);
    let mut key: HKEY = ptr::null_mut();
    // SAFETY: subkey is NUL-terminated and key is a valid out pointer.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE | KEY_QUERY_VALUE,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return;
    }
    if enable {
        if let Ok(exe) = std::env::current_exe() {
            let quoted = format!("\"{}\"", exe.display());
            let data = wide(&quoted);
            let bytes = (data.len() * size_of::<u16>()) as u32;
            // SAFETY: key is open and data holds bytes valid UTF-16 including the NUL.
            unsafe {
                RegSetValueExW(
                    key,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast::<u8>(),
                    bytes,
                );
            }
        }
    } else {
        // SAFETY: key is open; deleting a missing value is harmless.
        unsafe { RegDeleteValueW(key, name.as_ptr()) };
    }
    // SAFETY: closes the registry handle opened above.
    unsafe { RegCloseKey(key) };
}

fn fatal(message: &str) {
    let text = wide(message);
    let caption = wide(WINDOW_TITLE);
    // SAFETY: both strings are NUL-terminated and live for the call.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_wide(buffer: &mut [u16], text: &str) {
    buffer.fill(0);
    let max = buffer.len().saturating_sub(1);
    for (slot, unit) in buffer.iter_mut().zip(text.encode_utf16().take(max)) {
        *slot = unit;
    }
}
