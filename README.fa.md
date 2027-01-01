# TinyDictate

**دیکتهٔ صوتی فوق‌سبک و کاملاً آفلاین برای ویندوز** — فارسی، انگلیسی یا تشخیص خودکار زبان — ساخته‌شده با Rust و [TinyASR](https://github.com/dkaraush/tinyasr).

نسخهٔ انگلیسی مستندات: [README.md](README.md)

## ویژگی‌ها

- **نگه دار و صحبت کن:** کلید `F9` را نگه دارید، صحبت کنید و رها کنید؛ متن در برنامهٔ فعال پیست می‌شود.
- **لغو فوری:** در حین ضبط یا پردازش `Esc` را بزنید تا دیکته لغو شود (هم `WM_KEYDOWN` و هم `WM_KEYUP` مربوط به Esc بلعیده می‌شوند تا به برنامهٔ مقصد نشت نکند).
- **Overlay زنده:** پنجرهٔ کلیک‌گذر و بدون سرقت فوکوس بلافاصله با فشردن کلید ظاهر می‌شود و متن زنده را در حین شنیدن و تبدیل نشان می‌دهد.
- **فارسی + انگلیسی + تشخیص خودکار:** مدل مشترک `en-fa.tzf`؛ در حالت `auto` زبان هر جمله با `tinylid` تشخیص داده می‌شود.
- **رابط دوزبانه (English / فارسی):** نصب‌کننده در اولین مرحله زبان کاربر را می‌پرسد و برنامه همان زبان را ذخیره می‌کند؛ منوی سینی هم گزینهٔ **زبان برنامه / Interface language** را برای تغییر در هر زمان دارد. Overlay، منوی سینی، Tooltip و اعلان‌ها همگی به زبان انتخابی نمایش داده می‌شوند.
- **مصرف حافظهٔ ناچیز:** فرآیند سینی در حالت بیکاری حدود ۲٫۵ مگابایت حافظهٔ خصوصی مصرف می‌کند؛ مدل‌ها فقط در Worker گرم بارگذاری می‌شوند و پس از ۴۵ ثانیه بیکاری آزاد می‌شوند.
- **پیست ایمن:** بررسی فوکوس و رها بودن کلیدهای ترکیبی، کنار گذاشتن متن موقت از تاریخچهٔ Win+V و بازگردانی کلیپ‌بورد قبلی فقط در صورت دست‌نخورده ماندن آن.
- **بدون نیاز به دسترسی Administrator، بدون شبکه، بدون تلمتری.**

## نصب

آخرین نسخه را از [صفحهٔ Releases](https://github.com/ErfanSH78/TinyDictate/releases) دانلود کنید:

| فایل | کاربرد |
| --- | --- |
| `TinyDictate-Setup-<version>.exe` | نصب‌کنندهٔ پیشنهادی برای ویندوز ۱۰/۱۱ ۶۴بیتی |
| `TinyDictate-Portable-<version>.zip` | نسخهٔ قابل حمل بدون نصب |
| `SHA256SUMS.txt` | چک‌سام SHA-256 هر دو فایل |

### نصب‌کننده (Installer)

1. فایل `TinyDictate-Setup-<version>.exe` را اجرا کنید.
2. **اولین پنجره از شما زبان نصب را می‌پرسد** (English یا فارسی). همین انتخاب، زبان رابط برنامه هم می‌شود.
3. نصب فقط برای کاربر جاری انجام می‌شود (بدون درخواست UAC) در مسیر `%LOCALAPPDATA%\Programs\TinyDictate`.
4. کارهای اختیاری:
   - **اجرای خودکار TinyDictate با ویندوز** — به‌صورت پیش‌فرض تیک دارد و مقدار `TinyDictate` را در `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` ثبت می‌کند.
   - **ساخت میان‌بر روی دسکتاپ** — پیش‌فرض خاموش.
5. در پایان نصب، برنامه در سینی سیستم اجرا می‌شود.

فایل `config.txt` ساخته‌شده کنار exe برای نصب تازه:

```ini
hotkey=F9
language=auto
idle_unload_sec=45
overlay=1
ui_language=en
```

(اگر نصب با زبان فارسی انجام شود، به‌جای آن `ui_language=fa` نوشته می‌شود.)

در به‌روزرسانی (نصب روی نسخهٔ قبلی)، تنظیمات قبلی حفظ می‌شود و فقط `ui_language` با زبان انتخاب‌شدهٔ نصب هماهنگ می‌شود. حذف برنامه (Uninstall) علاوه بر فایل‌ها، ورودی اجرای خودکار و `config.txt` را هم پاک می‌کند.

نصب خودکار (Silent) برای اسکریپت‌ها:

```powershell
TinyDictate-Setup-0.2.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=english
TinyDictate-Setup-0.2.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LANG=persian
```

با `/DIR="D:\Apps\TinyDictate"` می‌توان مقصد را عوض کرد.

### نسخهٔ Portable

فایل ZIP را در هر مسیری استخراج کنید و `tinydictate.exe` را اجرا کنید. `config.txt` همراه آن رابط انگلیسی (`ui_language=en`)، کلید `F9`، تشخیص خودکار زبان و Overlay را فعال دارد؛ برای فارسی کافی است `ui_language=fa` کنید یا از منوی سینی **Interface language → فارسی** را بزنید. اجرای خودکار با ویندوز در این نسخه خاموش است تا از منوی سینی فعالش کنید.

## استفاده

1. برنامه در **سینی سیستم** است (اگر آیکن را ندیدید زیر فلش `^` کنار ساعت است).
2. **F9** را نگه دارید، صحبت کنید و رها کنید؛ متن در پنجره‌ای که هنگام رها کردن کلید فعال بوده پیست می‌شود.
3. برای لغو، در حین ضبط یا پردازش **Esc** را بزنید.
4. راست‌کلیک روی آیکن سینی:

| فارسی | English | کار |
| --- | --- | --- |
| نگه دارید و صحبت کنید: F9 | Hold to talk: F9 | خط وضعیت |
| کلید میانبر | Hotkey | Right Ctrl، Right Alt، F8، F9، F10، Pause |
| زبان | Dictation language | تشخیص خودکار / فارسی / English — زبانِ گفتار |
| زبان برنامه | Interface language | فارسی / English — زبان منو، Overlay و اعلان‌ها |
| اجرای خودکار با ویندوز | Start with Windows | ورودی Startup برای کاربر جاری |
| خروج | Exit | خروج از برنامه و بستن Worker |

خطوط وضعیت Overlay:

| حالت | فارسی | English |
| --- | --- | --- |
| آماده‌سازی | `… در حال آماده‌سازی    Esc: لغو` | `… Preparing    Esc: cancel` |
| شنیدن | `● در حال ضبط…    Esc: لغو` | `● Listening…    Esc: cancel` |
| پردازش | `… در حال تبدیل به متن    Esc: لغو` | `… Transcribing    Esc: cancel` |

جهت متن زنده (RTL/LTR) بر اساس محتوای خود متن تعیین می‌شود، نه زبان رابط.

## تنظیمات

`config.txt` یک فایل سادهٔ `key=value` است:

| کلید | مقادیر | پیش‌فرض | توضیح |
| --- | --- | --- | --- |
| `hotkey` | `F9`، `F8`، `F10`، `Pause`، `RightCtrl`، `RightAlt` | در کد `RightCtrl`، در فایل‌های توزیعی `F9` | کلید نگه‌داشتن برای ضبط |
| `language` | `auto`، `fa`، `en` | `auto` | زبان گفتار برای تشخیص |
| `idle_unload_sec` | ثانیه (`0` = خروج فوری) | `45` | مدت گرم ماندن Worker بعد از هر دیکته |
| `overlay` | `1` / `0` | `1` | نمایش Overlay زنده |
| `ui_language` | `fa`، `en` | در نبود کلید: `fa` | زبان رابط (منو، Overlay، Tooltip، اعلان‌ها) |

**محل ذخیره:**

- اگر `config.txt` کنار `tinydictate.exe` وجود داشته باشد → حالت portable؛ همان فایل خوانده و نوشته می‌شود (برای نصب‌کننده: `%LOCALAPPDATA%\Programs\TinyDictate\config.txt`).
- در غیر این صورت → `%APPDATA%\TinyDictate\config.txt` (هنگام اولین ذخیره ساخته می‌شود).
- نوشتن اتمیک است (فایل موقت در همان پوشه + rename).

## ساخت از سورس

پیش‌نیازها: ویندوز ۱۰/۱۱ ۶۴بیتی، Rust stable با target مخصوص MSVC، ابزارهای Build Tools مایکروسافت و Windows SDK، و برای بسته‌بندی [Inno Setup 6](https://jrsoftware.org/isinfo.php). ساخت **کاملاً آفلاین** است: همهٔ crateها در `vendor/crates` هستند و `.cargo/config.toml` منبع crates.io را به آن‌ها نگاشت می‌کند.

```powershell
powershell -ExecutionPolicy Bypass -File tools\build.ps1 build --release --offline
powershell -ExecutionPolicy Bypass -File tools\build.ps1 test --offline
```

یا از Developer PowerShell با Cargo روی PATH:

```powershell
cargo fmt --check
cargo clippy --all-targets --offline -- -D warnings
cargo test --offline
cargo build --release --offline
```

اسکریپت `tools\build.ps1` محیط MSVC را از Developer Prompt فعلی، متغیر `TINYDICTATE_MSVC_ROOT` (و در صورت نیاز `TINYDICTATE_SDK_ROOT`)، `vswhere`/`VsDevCmd.bat`، یا ابزار محلی `D:\tools\msvc` (در صورت وجود) پیدا می‌کند.

### ساخت بستهٔ انتشار به‌صورت محلی

```powershell
powershell -ExecutionPolicy Bypass -File tools\package.ps1 -Iscc "C:\Path\To\Inno Setup 6\ISCC.exe"
```

خروجی‌ها در `dist\`: `TinyDictate-Setup-<version>.exe`، `TinyDictate-Portable-<version>.zip` و `SHA256SUMS.txt`.

### تست‌ها

- تست‌های واحد در `src\`: تنظیمات و سیاست مسیر config، برچسب‌های دوزبانه، ماشین حالت کلید (بلعیدن key-up مربوط به Esc)، پروتکل و escape، جهت RTL/LTR و متن وضعیت Overlay، WAV/Resample، کلیپ‌بورد، timeoutهای کنترلر و غیره.
- تست‌های یکپارچه در `tests\worker_ipc.rs` روی باینری واقعی `tinydictate.exe --worker` و بدون میکروفون فیزیکی (WAV در خود تست ساخته می‌شود):
  1. فشار کوتاه سرد (<۲۰۰ms): فقط `S idle` و خروج بدون لود مدل؛
  2. دو چرخهٔ متوالی روی Worker گرم و خروج خودکار پس از TTL کوتاه (۵۰۰ms)؛
  3. بستن stdin (EOF) در حالت idle و حین ضبط → خروج تمیز؛
  4. سیل دادهٔ بیش از ۶۴KB روی stdout و stderr به‌طور هم‌زمان → بدون deadlock؛
  5. بسته شدن Job Object → کشته شدن فرزند تخصیص‌یافته (`--job-selftest`).
- قلاب‌های تست (فقط متغیر محیطی):
  - `TINYDICTATE_MOCK_AUDIO=<wav>` — منبع صدای قطعی به‌جای میکروفون؛
  - `TINYDICTATE_IDLE_TTL_MS=<ms>` — TTL زیرثانیه‌ای Worker؛
  - `TINYDICTATE_TEST_FLOOD_BYTES=<n>` — سیل پایپ‌ها.

فرمان‌های دیباگ:

```powershell
tinydictate.exe --transcribe input.wav out.txt [models_dir] [fa|en|auto]
tinydictate.exe --paste "متن آزمایشی"
tinydictate.exe --overlay-demo 2500 [fa|en]
tinydictate.exe --job-selftest
```

## ساختار پروژه

```
src\                 سورس Rust
  i18n.rs            زبان رابط (fa/en) و وضعیت جاری
  config.rs          تنظیمات، سیاست portable/APPDATA، ذخیرهٔ اتمیک
  tray.rs            آیکن سینی، منوی دوزبانه، اجرای خودکار با ویندوز
  overlay.rs         Overlay شیشه‌ای GDI + جهت‌دهی RTL/LTR + وضعیت دوزبانه
  hotkey.rs          کنترلر، مدیریت Worker گرم، watchdogها، پیست
  dictate.rs         Worker، TinyASR، متن زنده، mock audio
  hook.rs/keylogic.rs  هوک WH_KEYBOARD_LL و ماشین حالت خالص
  audio.rs/output.rs/clipboard.rs/job.rs/protocol.rs/wav.rs
tests\worker_ipc.rs  تست‌های یکپارچه روی باینری واقعی Worker
installer\           اسکریپت Inno Setup + ترجمهٔ فارسی Farsi.isl
tools\               build.ps1، package.ps1، make_icon.py
models\              en-fa.tzf، tinylid.bin، silero_vad.onnx، tinypar.tpar
vendor\              TinyASR و crateهای آفلاین Cargo
assets\              آیکن
.github\workflows\   CI و Release (با تریگر tag)
ARCHITECTURE.md      یادداشت‌های معماری (بخش‌های ۱ تا ۱۴ مربوط به v0.1 و بخش ۱۵ مربوط به v0.2)
```

## محدودیت‌های شناخته‌شده

- کلیدهای میانبر فقط از میان پیش‌فرض‌ها (`RightCtrl`، `RightAlt`، `F8`، `F9`، `F10`، `Pause`) قابل انتخاب‌اند.
- `Ctrl+V` / `SendInput` نمی‌تواند در پنجره‌های Administrator (بالاElevated) پیست کند.
- فرمت‌های ضد تاریخچهٔ کلیپ‌بورد رعایت می‌شوند، اما برخی مدیران کلیپ‌بورد شخص ثالث ممکن است متن موقت را ذخیره کنند.
- تشخیص خودکار زبان بر اساس زبان غالب جمله است؛ واژه‌های انگلیسی داخل جملهٔ فارسی معمولاً به خط فارسی آوانویسی می‌شوند.
- Overlay اندازهٔ ثابت ۷۲۰×۱۳۲ پیکسل دارد و DPI-aware نیست.
- باینری‌ها امضای دیجیتال ندارند؛ ممکن است SmartScreen ویندوز در اولین اجرا هشدار «ناشر ناشناس» نشان دهد.

## مجوزها

- سورس TinyDictate: مجوز [MIT](LICENSE).
- crateهای TinyASR و مدل‌های گفتار (`en-fa.tzf`، `tinylid.bin`، `silero_vad.onnx`، `tinypar.tpar`): مجوز Apache 2.0 — جزئیات در [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt) و پوشهٔ `licenses\`.
- نصب‌کننده با Inno Setup 6 ساخته می‌شود؛ ترجمهٔ فارسی نصب از پروژهٔ Inno Setup است (مجوز در `licenses\Inno-Setup-LICENSE.txt`).
