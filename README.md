<div align="center">

# TinyDictate

</div>

<p align="center">
  <a href="https://github.com/ErfanSH78/TinyDictate/releases/latest"><img src="https://img.shields.io/github/v/release/ErfanSH78/TinyDictate?style=flat-square&label=release" alt="Latest GitHub release"></a>
  <img src="https://img.shields.io/badge/Platform-Windows_10%2F11_x64-0078D6?style=flat-square&logo=windows&logoColor=white" alt="Windows 10/11 x64">
  <img src="https://img.shields.io/badge/Size%2FStack-~2.5_MB_idle_%C2%B7_Rust_%2F_Win32_%C2%B7_100%25_Offline-2b3137?style=flat-square" alt="~2.5 MB idle · Rust / Win32 · 100% Offline">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-yellow?style=flat-square" alt="MIT License"></a>
</p>

<p align="center">
  <strong>TinyDictate</strong> is a lightweight, fully offline push-to-talk dictation app for Windows — Persian, English, and automatic language detection — built in Rust/Win32 on <strong>TinyASR</strong>, with an English/فارسی interface and a ~2.5 MB idle tray footprint.
</p>

<p align="center">
  <a href="https://github.com/ErfanSH78/TinyDictate/releases/latest/download/TinyDictate-Setup-x64.exe">
    <img src="https://img.shields.io/badge/Download_Installer-Recommended-2ea44f?style=for-the-badge&logo=windows&logoColor=white" alt="Download Installer (Recommended)">
  </a>
  <a href="https://github.com/ErfanSH78/TinyDictate/releases/latest/download/TinyDictate-Portable-x64.zip">
    <img src="https://img.shields.io/badge/Download_Portable-.ZIP_~37_MB-0969da?style=for-the-badge&logo=windows&logoColor=white" alt="Download Portable (.ZIP ~37 MB)">
  </a>
</p>

<p align="center">
  <a href="https://github.com/ErfanSH78/TinyDictate/releases/latest"><strong>Windows 10/11 (64-bit) · Microphone required · No admin rights required · English &amp; فارسی UI · All releases &amp; SHA-256 checksums</strong></a>
</p>

<p align="center">Persian version of this document: <a href="README.fa.md">README.fa.md</a></p>

## Download & install notes

- **Installer (recommended):** [`TinyDictate-Setup-x64.exe`](https://github.com/ErfanSH78/TinyDictate/releases/latest/download/TinyDictate-Setup-x64.exe) — the first dialog asks for **English or فارسی**, which also sets the app's interface language. Per-user install to `%LOCALAPPDATA%\Programs\TinyDictate` with no admin/UAC prompt, optional Start with Windows (checked by default) and desktop shortcut, and safe upgrades that keep your settings.
- **Portable:** [`TinyDictate-Portable-x64.zip`](https://github.com/ErfanSH78/TinyDictate/releases/latest/download/TinyDictate-Portable-x64.zip) — extract anywhere and run `tinydictate.exe`; the bundled `config.txt` defaults to the English interface, `F9`, auto language detection and the live overlay.
- **Windows SmartScreen:** this is an unsigned open-source app. If Windows shows "Windows protected your PC", click **More info** → **Run anyway**. For extra confidence, compare your download's SHA-256 with [SHA256SUMS.txt](https://github.com/ErfanSH78/TinyDictate/releases/latest/download/SHA256SUMS.txt) first: `Get-FileHash -Algorithm SHA256 .\TinyDictate-Setup-x64.exe` (use `TinyDictate-Portable-x64.zip` for the portable build).

## Features

- **Hold to talk:** hold `F9`, speak, release — the transcript is pasted into the focused application.
- **Cancel anytime:** press `Esc` while recording or processing to drop the dictation (both key-down and key-up are swallowed so nothing leaks into the target app).
- **Live overlay:** a click-through, never-focus-stealing overlay appears immediately on key-down, then shows live text while listening and transcribing.
- **Persian + English + stable auto-detect:** `auto` mode streams in the remembered fallback language like a fixed-language dictation (calm live text, no mid-sentence re-decodes or pause resets), then after release runs tinylid `Exact` on the whole capture: a confident verdict re-decodes the full audio once in the right language; an unsure short capture (≤12 s) is decoded in both `fa` and `en` and the more plausible transcript wins. The last sure language is remembered and starts the next dictation.
- **Quiet microphone support:** input AGC boosts quiet speech up to +18 dB (normal-level speech stays at unity gain), and if Silero VAD misses weak speech the final language check falls back to the normalized raw audio.
- **English / فارسی interface:** the installer asks which language to use and the app remembers it; the tray menu can switch it at any time. The overlay, tray menu, tooltips and notifications are all localized.
- **Tiny idle footprint:** the tray process uses about 2.5 MB private memory; models load only in a short-lived warm worker and are unloaded after 45 s idle.
- **Safe pasting:** checks that focus and modifier keys are safe before injecting `Ctrl+V` (or `Ctrl+Shift+V` in terminals), excludes the temp clipboard text from Win+V history, and restores the previous clipboard only when untouched.
- **No admin rights, no network, no telemetry:** everything runs locally from one folder.

## Install

Download the latest release from the [Releases page](https://github.com/ErfanSH78/TinyDictate/releases):

| Asset | Purpose |
| --- | --- |
| `TinyDictate-Setup-x64.exe` | Recommended installer for Windows 10/11 x64 |
| `TinyDictate-Portable-x64.zip` | Portable folder, no installation |
| `SHA256SUMS.txt` | SHA-256 checksums for both downloads |

### Installer

1. Run `TinyDictate-Setup-x64.exe`.
2. The **first dialog asks you to choose a setup language** (English or فارسی). This choice also sets the app's interface language.
3. Install for the current user only (no administrator prompt) into `%LOCALAPPDATA%\Programs\TinyDictate`.
4. Optional tasks:
   - **Start TinyDictate with Windows** — checked by default, adds the per-user `Run` registry entry.
   - **Create a desktop shortcut** — unchecked by default.
5. When setup finishes, TinyDictate starts in the system tray.

Fresh installs get this `config.txt` next to the executable:

```ini
hotkey=F9
language=auto
idle_unload_sec=45
overlay=1
ui_language=en
auto_last_lang=en
```

(In a Persian setup both language keys are written as `fa` instead of `en`.)

Existing settings are preserved on upgrade; `ui_language` is updated to the setup language, and `auto_last_lang` is kept if present (or initialized from the setup language for older configs). The uninstaller removes the app, the per-user startup entry and `config.txt`.

Silent install (useful for scripts):

```powershell
TinyDictate-Setup-x64.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=english
TinyDictate-Setup-x64.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=persian
```

`/DIR="D:\Apps\TinyDictate"` overrides the target folder.

### Portable zip

Extract anywhere and run `tinydictate.exe`. The bundled `config.txt` enables the English interface (`ui_language=en`) and English auto fallback (`auto_last_lang=en`) with `F9`, auto language detection and the overlay; change those keys or use the tray menu to switch to Persian. Auto-start is off until you enable **Start with Windows** in the tray menu.

## Usage

1. TinyDictate sits in the system tray (if you don't see the icon, check the `^` overflow area).
2. **Hold `F9`**, speak, and release. The text is pasted into whichever window was focused when you released the key.
3. Press **`Esc`** while recording or processing to cancel.
4. Right-click the tray icon for:

| English | فارسی | Notes |
| --- | --- | --- |
| Hold to talk: F9 | نگه دارید و صحبت کنید: F9 | Status line |
| Hotkey | کلید میانبر | Right Ctrl, Right Alt, F8, F9, F10, Pause |
| Dictation language | زبان | Auto-detect, Persian, English — the language you speak |
| Interface language | زبان برنامه | فارسی / English — language of the menu, overlay and notifications |
| Start with Windows | اجرای خودکار با ویندوز | Per-user startup entry |
| Exit | خروج | Stops the tray app and its worker |

Overlay status lines:

| Mode | English | فارسی |
| --- | --- | --- |
| Preparing | `… Preparing    Esc: cancel` | `… در حال آماده‌سازی    Esc: لغو` |
| Listening | `● Listening…    Esc: cancel` | `● در حال ضبط…    Esc: لغو` |
| Processing | `… Transcribing    Esc: cancel` | `… در حال تبدیل به متن    Esc: لغو` |

The live-text block picks RTL or LTR alignment from its content, independent of the interface language.

## Configuration

`config.txt` is a flat `key=value` file:

| Key | Values | Default | Meaning |
| --- | --- | --- | --- |
| `hotkey` | `F9`, `F8`, `F10`, `Pause`, `RightCtrl`, `RightAlt` | `RightCtrl` in code, `F9` in shipped configs | Push-to-talk key |
| `language` | `auto`, `fa`, `en` | `auto` | Spoken language for recognition |
| `idle_unload_sec` | integer seconds (`0` = unload immediately) | `45` | How long the warm worker keeps models loaded |
| `overlay` | `1` / `0` | `1` | Show the live overlay |
| `ui_language` | `fa`, `en` | `fa` when missing | Interface language (menu, overlay, tooltips, notifications) |
| `auto_last_lang` | `fa`, `en` | `fa` when missing | Last language `auto` mode was sure about; the next auto dictation starts from it. Updated automatically (and when you pick Persian/English under Dictation language). |

**Where is it stored?**

- If `config.txt` exists next to `tinydictate.exe` → portable mode, that file is read and written (`%LOCALAPPDATA%\Programs\TinyDictate\config.txt` for installer builds).
- Otherwise → `%APPDATA%\TinyDictate\config.txt` (created on first save).
- Writes are atomic (temp file in the same folder + rename).

## Build from source

Requirements: Windows 10/11 x64, Rust stable with the MSVC target, MSVC build tools + Windows SDK, and (only for packaging) [Inno Setup 6](https://jrsoftware.org/isinfo.php). The build is **fully offline**: all crates are vendored in `vendor/crates` and `.cargo/config.toml` points crates.io at them.

```powershell
powershell -ExecutionPolicy Bypass -File tools\build.ps1 build --release --offline
powershell -ExecutionPolicy Bypass -File tools\build.ps1 test --offline
```

Or from an x64 Native Tools / Developer PowerShell with Cargo on `PATH`:

```powershell
cargo fmt --check
cargo clippy --all-targets --offline -- -D warnings
cargo test --offline
cargo build --release --offline
```

`tools\build.ps1` finds MSVC through an existing developer prompt, `TINYDICTATE_MSVC_ROOT` (plus optional `TINYDICTATE_SDK_ROOT`), `vswhere`/`VsDevCmd.bat`, or the local `D:\tools\msvc` toolchain when present.

### Package a release locally

```powershell
powershell -ExecutionPolicy Bypass -File tools\package.ps1 -Iscc "C:\Path\To\Inno Setup 6\ISCC.exe"
```

This produces `dist\TinyDictate-Setup-x64.exe`, `dist\TinyDictate-Portable-x64.zip` and `dist\SHA256SUMS.txt`. The asset names are intentionally version-independent so the README's `/releases/latest/download/...` buttons keep working for every release; the version lives in `Cargo.toml`, the installer metadata and the release tag/title.

### Tests

- Unit tests in `src\` cover config parsing/path policy/localization labels, the auto-detect thresholds/no-flip-flop and route-among scoring, the keyboard state machine (Esc key-up swallowing), protocol escaping, overlay RTL/LTR and status strings, WAV/resampling, clipboard helpers, controller timeouts, and more.
- Integration tests in `tests\worker_ipc.rs` run the real `tinydictate.exe --worker` binary without a physical microphone, using a WAV generated by the test itself:
  1. cold short press emits only `S idle` and exits without loading models;
  2. warm worker serves two consecutive dictations, then exits after a short idle TTL;
  3. closing stdin exits cleanly both when idle and while recording;
  4. flooding stdout and stderr with more than 64 KiB each does not deadlock;
  5. the Windows Job Object kills its assigned child when closed (`--job-selftest`).
- Test seams (environment variables only):
  - `TINYDICTATE_MOCK_AUDIO=<wav>` — deterministic WAV source instead of a microphone;
  - `TINYDICTATE_IDLE_TTL_MS=<ms>` — sub-second warm-worker TTL;
  - `TINYDICTATE_TEST_FLOOD_BYTES=<n>` — pipe flood test.
- Debugging / calibration seams:
  - `TINYDICTATE_AUTO_FALLBACK=<fa|en>` — initial fallback for `--transcribe ... auto` (the live worker gets the fallback from `auto_last_lang` in `config.txt`);
  - `TINYDICTATE_DEBUG=1` — final auto-detection logs (VAD speech time, tinylid probabilities, chosen language) on stderr.

Debug commands:

```powershell
tinydictate.exe --transcribe input.wav out.txt [models_dir] [fa|en|auto]
tinydictate.exe --paste "test text"
tinydictate.exe --overlay-demo 2500 [fa|en]
tinydictate.exe --job-selftest
```

## Repository layout

```
src\                 Rust sources
  i18n.rs            Interface language and runtime strings helpers
  config.rs          Settings, portable/APPDATA policy, atomic save
  tray.rs            Tray icon, localized menu, startup registry entry
  overlay.rs         GDI click-through overlay + RTL/LTR layout
  hotkey.rs          Controller, warm-worker lifecycle, watchdogs, paste
  dictate.rs         Worker process, TinyASR streaming, mock-audio seam
  hook.rs/keylogic.rs  WH_KEYBOARD_LL hook and pure state machine
  audio.rs/output.rs/clipboard.rs/job.rs/protocol.rs/wav.rs
tests\worker_ipc.rs  Integration tests against the real worker binary
installer\           Inno Setup script + Farsi.isl translation
tools\               build.ps1, package.ps1, make_icon.py
models\              en-fa.tzf, tinylid.bin, silero_vad.onnx, tinypar.tpar
vendor\              Vendored tinyasr and offline Cargo crates
assets\              Tray/setup icon
.github\workflows\   CI and tag-triggered release workflows
ARCHITECTURE.md      Detailed design notes (Persian; v0.1 sections + v0.2 addendum)
```

## Known limitations

- Preset hotkeys only (`RightCtrl`, `RightAlt`, `F8`, `F9`, `F10`, `Pause`); no arbitrary key capture yet.
- `Ctrl+V` / `SendInput` cannot paste into elevated (Administrator) windows.
- Clipboard history opt-out formats are respected by Windows, but some third-party clipboard managers may still record the temporary transcript.
- Auto mode is strongest on single-language utterances and on remembering the last language you used. If you mix long Persian and English phrases, pause briefly and dictate them as separate presses, or pick Persian/English manually for the language you are speaking. TinyASR sessions recognize one language at a time.
- **Microphone:** TinyDictate records from the Windows default input device. If accuracy is poor, open **Settings → System → Sound → Input** and make the strongest microphone the default; quiet speech is boosted automatically (AGC up to +18 dB).
- The overlay is a fixed 720×132 px window and is not per-monitor DPI aware.
- The binaries are not code-signed, so Windows SmartScreen may show an "unknown publisher" warning on first run.

## License

- TinyDictate source code: [MIT](LICENSE).
- TinyASR crates and speech models (`en-fa.tzf`, `tinylid.bin`, `silero_vad.onnx`, `tinypar.tpar`): Apache License 2.0 — see [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) and `licenses\`.
- Installer built with Inno Setup 6; Persian setup translation from the Inno Setup project (see `licenses\Inno-Setup-LICENSE.txt`).
