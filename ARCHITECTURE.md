# TinyDictate — سند معماری و ساختار (برای بازبینی و پیشنهاد بهبود)

> این سند وضعیت فعلی پروژه را توصیف می‌کند تا یک بازبین/مشاور (مثلاً Gemini) بتواند تحلیل کند و پیشنهاد بهبود بدهد.
> تاریخ: ۲۰۲۷-۰۱-۰۱ · نسخه: 0.1.0 · زبان پیاده‌سازی: Rust 1.100.1 (target: x86_64-pc-windows-msvc)

## ۱. هدف و محدودیت‌های طراحی

یک اپ دیکتهٔ صوتی فوق‌سبک برای ویندوز با پشتیبانی از **فارسی و انگلیسی**:

- نگه‌داشتن یک کلید سراسری (**F9** برای این کاربر؛ پیش‌فرض کد: Right Ctrl) → صحبت → رها کردن → متن در برنامهٔ فعال پیست می‌شود.
- زبان از منوی سینی انتخاب می‌شود: **فارسی** یا **English** (در `config.txt` ذخیره می‌شود؛ تغییر فوری برای دیکتهٔ بعدی).
- **مصرف منابع در حالت بیکاری تقریباً صفر** و مدل فقط وقتی کلید فشرده شده در حافظه بارگذاری می‌شود.
- کاملاً آفلاین/محلی (هیچ کد شبکه‌ای در اپ نیست)؛ صدا روی دیسک ذخیره نمی‌شود.
- همه‌چیز در یک پوشهٔ اختصاصی: `D:\TinyDictate` (برنامه، مدل‌ها، تنظیمات، سورس، وابستگی‌ها، مستندات).
- بدون وابستگی به Hex یا پلاگین OpenCode.

## ۲. محل‌ها (همه در `D:\TinyDictate`)

- exe: `D:\TinyDictate\tinydictate.exe` (۱٬۴۲۶٬۹۴۴ بایت) — exe نهایی کپی‌شده از `target\release\tinydictate.exe`
- مدل‌ها: `D:\TinyDictate\models\en-fa.tzf` (۳۴٬۶۱۹٬۱۲۷ ب؛ مشترک فارسی+انگلیسی)، `silero_vad.onnx` (۲٬۲۰۴٬۱۰۳ ب)، `tinypar.tpar` (۸۰۹٬۰۳۶ ب)
- تنظیمات: `D:\TinyDictate\config.txt` (کنار exe، قابل حمل) → `hotkey=F9` و `language=fa` (`fa` یا `en`)
- سورس/پروژه: `D:\TinyDictate\src`، `vendor`، `assets`، `tools`، `Cargo.toml`، `Cargo.lock`، `.cargo`، `target`
- مستندات/مجوزها: `README.md`، `ARCHITECTURE.md`، `THIRD_PARTY_NOTICES.txt`، `licenses\tinyasr-LICENSE` (کپی در `D:\TinyDictate\licenses` لازم است — در صورت نبود، از `vendor\tinyasr\LICENSE` قابل کپی است)
- میانبر: `%APPDATA%\Microsoft\Windows\Start Menu\Programs\TinyDictate.lnk` → `D:\TinyDictate\tinydictate.exe`
- اجرای خودکار: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` مقدار `TinyDictate` = `"D:\TinyDictate\tinydictate.exe"`
- اندازهٔ پوشه: ~۲۸۵MB بدون `target` (که ~۲۴۶MB آن `vendor\crates` است)؛ `target` بیلد ~۶۴۸MB

## ۳. نمای کلی معماری (دو-فرآیندی)

```
┌──────────────────────────────────────────────┐
│ فرآیند سینی (همیشه روشن، ~۲.۵MB حافظهٔ خصوصی) │
│ main → tray::run()                            │
│  ├─ پنجرهٔ مخفی Win32 + آیکن Shell_NotifyIcon  │
│  │   └─ منوی راست‌کلیک:                        │
│  │       زبان (فارسی / English)                │
│  │       کلید میانبر (RightCtrl/RightAlt/F8-10/Pause) │
│  │       اجرای خودکار با ویندوز · خروج          │
│  ├─ Mutex تک‌نمونه‌ای Local\TinyDictate_...    │
│  └─ ترد hotkey: پایش GetAsyncKeyState هر ۶ms   │
│       │ (rising edge و !BUSY)                  │
│       ▼                                        │
│  Command::new(self) --worker <models> <fa|en>  │
│  stdin/stdout/stderr = pipe, CREATE_NO_WINDOW  │
└──────────────┬─────────────────────────────────┘
               │ stdin: "stop\n" (یا EOF هنگام خروج والد)
               │ stdout: فقط متن نهایی (UTF-8)
               │ stderr: پیام خطا (انگلیسی)
               ▼
┌──────────────────────────────────────────────┐
│ فرآیند worker (کوتاه‌عمر، فقط در حین دیکته)    │
│ dictate::run_worker(models_dir, lang)         │
│  ├─ اعتبارسنجی lang ∈ {fa, en}                │
│  ├─ ترد stdin watcher → AtomicBool STOP       │
│  ├─ cpal stream میکروفون پیش‌فرض → Resampler   │
│  │   → mpsc<Vec<f32>> (16kHz mono f32)        │
│  ├─ تا ۴۰۰۰ سمپل (~۲۵۰ms) صبر؛ اگر قبلش رها   │
│  │   شد و <۳۲۰۰ سمپل بود: بدون لود مدل خارج    │
│  ├─ انتخاب مدل: fa → fa.tzf اگر بود، وگرنه en-fa.tzf │
│  │             en → en-fa.tzf (یا en-ru-uk.tzf) │
│  ├─ Models::load_file(asr, silero_vad.onnx)   │
│  ├─ set_para_file(tinypar.tpar) + set_threads │
│  ├─ Session::new(&models, lang, default)      │
│  ├─ push کردن بافر+چانک‌ها، جمع‌کردن Eventها   │
│  ├─ در STOP: drop(capture), drain rx, finish  │
│  ├─ Transcript: Commit append / Replace reset │
│  ├─ drop(session), drop(models)               │
│  └─ چاپ متن در stdout و exit(0)               │
└──────────────────────────────────────────────┘
               │
               ▼
┌──────────────────────────────────────────────┐
│ ترد waiter در فرآیند سینی                      │
│  child.wait_with_output()                     │
│  ├─ exit≠0 → بالن خطا (stderr خلاصه‌شده)      │
│  ├─ متن خالی → هیچ کاری (سکوت/کوتاه)           │
│  └─ متن → output::insert_text                 │
│        ├─ ذخیرهٔ متن قبلی کلیپ‌بورد             │
│        ├─ SetClipboardData(CF_UNICODETEXT)    │
│        ├─ SendInput: Ctrl+V (ترمینال: +Shift) │
│        ├─ خواب ۴۵۰ms                          │
│        └─ بازگرداندن متن قبلی کلیپ‌بورد          │
│  BUSY=false → tooltip بیکاری                   │
│  tooltip: "TinyDictate [<زبان>] — ... : <کلید>" │
└──────────────────────────────────────────────┘
```

## ۴. چرخهٔ عمر یک دیکته (سناریو)

1. کاربر کلید (F9) را نگه می‌دارد. ترد hotkey لبهٔ بالا آمدن را با `GetAsyncKeyState` می‌بیند.
2. اگر `BUSY` نبود، `tinydictate.exe --worker "<models_dir>" "<fa|en>"` را با pipeهای stdin/stdout/stderr و `CREATE_NO_WINDOW` spawn می‌کند؛ `BUSY=true`؛ tooltip «در حال ضبط…».
3. worker فوراً میکروفون را باز می‌کند (cpal/WASAPI)، به ۱۶kHz mono تبدیل و در کانال بافر می‌کند.
4. بعد از ~۲۵۰ms صدا مدل انتخاب‌شدهٔ زبان را بارگذاری می‌کند؛ Session ساخته می‌شود و بافر اولیه push می‌شود؛ سپس هر ۱۰ms چانک‌های تازه push می‌شوند (TinyASR هم‌زمان partial/full-context decode انجام می‌دهد؛ partialها دور ریخته می‌شوند).
5. کاربر کلید را رها می‌کند. ترد hotkey `"stop\n"` را در stdin می‌نویسد و stdin را می‌بندد؛ tooltip «در حال تبدیل به متن…».
6. worker در STOP میکروفون را می‌بندد، باقی کانال را drain می‌کند، `session.finish()` را می‌زند، متن را از رویدادها می‌سازد، session و models را drop می‌کند و متن را در stdout می‌نویسد و خارج می‌شود.
7. ترد waiter خروجی را می‌خواند؛ متن را با کلیپ‌بورد+SendInput در پنجرهٔ foreground پیست می‌کند؛ `BUSY=false`.
8. هیچ فرآیند worker یا مدلی باقی نمی‌ماند؛ حافظه توسط سیستم‌عامل آزاد می‌شود.

فشار کوتاه‌تر از ۲۰۰ms: worker قبل از لود مدل خارج می‌شود (هزینهٔ مدل صفر).
فشار حین `BUSY`: نادیده گرفته می‌شود (هر بار فقط یک دیکته).

## ۵. نقشهٔ فایل‌های سورس

| فایل | خطوط | مسئولیت |
|---|---:|---|
| `src/main.rs` | 72 | `#![windows_subsystem="windows"]`؛ مسیریابی آرگومان‌ها: حالت سینی، `--worker [models] [fa\|en]`، `--transcribe <wav> <out> [models] [fa\|en]`، `--paste <text>` (دیباگ) |
| `src/tray.rs` | 512 | پنجرهٔ مخفی Win32، آیکن سینی (ICO embed شده با `CreateIconFromResourceEx` + fallback)، منوی راست‌کلیک (زیرمنوی زبان، زیرمنوی کلیدها، اجرای خودکار، خروج)، بالن اعلان، tooltip، Mutex تک‌نمونه، رجیستری Run |
| `src/hotkey.rs` | 171 | وضعیت اتمیک ایندکس کلید (`HOTKEY_INDEX`) و زبان (`LANG_INDEX`) و `BUSY`؛ حلقهٔ پایش ۶ms؛ spawn worker با آرگومان زبان؛ نوشتن stop؛ ترد waiter؛ پیست نتیجه؛ بالن خطا |
| `src/dictate.rs` | 281 | منطق worker: watcher stdin، بافر اولیه/آستانه‌ها، انتخاب فایل مدل بر اساس زبان (`asr_model_path`)، لود مدل، Session، پردازش `Event`ها، `join_words`، خروجی stdout؛ `transcribe_wav` برای تست آفلاین؛ `check_language` |
| `src/audio.rs` | 202 | `start_capture` با cpal؛ پشتیبانی F32/I16/U16؛ `Resampler` جریانی (downmix میانگین کانال‌ها، باکس‌فیلتر پنجره‌ای `ceil(rate/16000)` + درون‌یابی خطی، trim بافر) |
| `src/output.rs` | 110 | `insert_text`: کلیپ‌بورد + SendInput (Ctrl+V یا Ctrl+Shift+V در ترمینال‌ها)، تشخیص ترمینال از class پنجرهٔ foreground، بازگرداندن کلیپ‌بورد |
| `src/clipboard.rs` | 110 | `get_text`/`set_text` با retry باز کردن کلیپ‌بورد (۲۵×۸ms)، `GlobalAlloc`/`GlobalLock`/`SetClipboardData` |
| `src/config.rs` | 208 | enum `Hotkey` (RightCtrl, RightAlt, F8, F9, F10, Pause)، enum `Language` (Persian=fa, English=en)، `Settings { hotkey, language }`، خواندن/نوشتن `config.txt` کنار exe، `models_dir()` (کنار exe، fallback به `CARGO_MANIFEST_DIR/models` برای توسعه) |
| `src/wav.rs` | 112 | خوانندهٔ مینیمال RIFF/WAVE (PCM 16/24/32، float32، WAVE_FORMAT_EXTENSIBLE) برای `--transcribe` |
| `vendor/tinyasr/` | ۲۰ فایل src | کتابخانهٔ dkaraush/tinyasr (Apache-2.0، نسخهٔ crate 0.1.0، `version()==10`) |
| `models/` | — | `en-fa.tzf` (۳۴٫۶MB، زبان‌های `en` و `fa`؛ `Models::langs() == ["en","fa"]`)، `silero_vad.onnx` (۲٫۲MB)، `tinypar.tpar` (۰٫۸MB) |
| `assets/icon.ico` | — | آیکن ۳۲×۳۲ RGBA ساخته‌شده با `tools/make_icon.py` |
| `tools/build.ps1` | 18 | ست‌کردن PATH/LIB/INCLUDE برای MSVC در `D:\tools\msvc` + `CARGO_NET_OFFLINE=true` + اجرای cargo |
| `tools/make_icon.py` | 109 | تولید آیکن ICO با supersampling |
| `Cargo.toml` | 37 | deps: `tinyasr` (path)، `cpal =0.17.3`، `windows-sys =0.61.2` (features: Foundation, Graphics_Gdi, System_DataExchange, LibraryLoader, Memory, Registry, Threading, Security, UI_Input_KeyboardAndMouse, UI_Shell, UI_WindowsAndMessaging)؛ پروفایل release: opt-level 3, lto thin, codegen-units 1, panic abort, strip؛ lint: `unsafe_op_in_unsafe_fn=deny` |
| `.cargo/config.toml` | 8 | `rustflags=["-C","target-feature=+crt-static"]` برای msvc؛ جایگزینی crates.io با `vendor/crates` (۹۳ crate، ~۲۴۶MB؛ crateهای غیرویندوزی هم کپی شده‌اند ولی در بیلد ویندوز کامپایل نمی‌شوند) |

## ۶. پروتکل IPC (والد ↔ worker)

- spawn: `tinydictate.exe --worker "<models_dir>" "<fa|en>"`؛ stdin/stdout/stderr همگی pipe؛ `CREATE_NO_WINDOW (0x08000000)`.
- والد → worker: خط `stop\n` سپس بستن stdin. (بستن stdin به‌تنهایی هم در watcher به معنی stop است، پس اگر والد crash کند worker گیر نمی‌کند.)
- worker → والد: فقط متن نهایی UTF-8 در stdout (بدون newline اضافه)؛ خطاها در stderr؛ کد خروج ۰ موفق، ۱ خطا.
- متن خالی = سکوت/چیزی شنیده نشد → والد کاری نمی‌کند.
- هیچ محدودیت زمانی (timeout) برای worker وجود ندارد؛ اگر worker هنگ کند `BUSY` برای همیشه true می‌ماند.
- زبان هنگام spawn از `LANG_INDEX` خوانده و در آرگومان worker ثابت می‌شود؛ تغییر زبان در حین ضبط روی همان دیکته اثر ندارد.

## ۷. مدل هم‌روندی

- **ترد اصلی (UI سینی):** حلقهٔ پیام Win32 (`GetMessageW`/`DispatchMessageW`). منوی popup به‌صورت مودال داخل همان ترد باز می‌شود.
- **ترد hotkey (۱ عدد، همیشگی):** حلقهٔ ۶ms پایش کلید؛ spawn/stop/waiter.
- **ترد waiter (به‌ازای هر دیکته، کوتاه‌عمر):** انتظار خروج worker + پیست + آزادسازی BUSY.
- **worker:** ترد اصلی worker (لود مدل، Session، حلقهٔ مصرف کانال)، ترد watcher stdin، ترد callback صوتی cpal، و استخر تردهای داخلی tinyasr (`set_threads(min(available_parallelism, 8))`).
- همگام‌سازی: `AtomicBool BUSY`، `AtomicU8 HOTKEY_INDEX` و `AtomicU8 LANG_INDEX` (در `hotkey.rs`)، `AtomicIsize TRAY_HWND/TRAY_ICON` (در `tray.rs`). بدون Mutex/async runtime. ارتباط audio→worker با `std::sync::mpsc` نامحدود.
- تغییر کلید یا زبان از منو فوراً روی اتمیک‌ها اثر می‌گذارد و `config.txt` را با `hotkey::save_current_settings()` می‌نویسد. tooltip بیکاری با برچسب زبان به‌روزرسانی می‌شود.
- شناسه‌های منو: `ID_STARTUP=2`, `ID_QUIT=3`, `ID_HOTKEY_BASE=100` (۱۰۰..۱۰۵)، `ID_LANGUAGE_BASE=200` (۲۰۰..۲۰۱). `handle_command` هر بازه را جدا بررسی می‌کند.

## ۸. جزئیات پیاده‌سازی مهم

- **زبان/مدل:** زبان‌های مدل `en-fa.tzf` هر دو `en` و `fa` هستند (بررسی‌شده با `Models::langs()`). `asr_model_path`: برای `fa` اول `fa.tzf` (مدل تک‌زبانهٔ فارسی) اگر موجود بود، وگرنه `en-fa.tzf`؛ برای `en` اول `en-fa.tzf` و در نبودش `en-ru-uk.tzf`. در نصب فعلی فقط `en-fa.tzf` وجود دارد، پس هر دو زبان از یک مدل استفاده می‌کنند.
- **Audio:** `default_input_config` (نه تلاش برای ۱۶k مستقیم)؛ اگر نرخ ≠ ۱۶k باشد رسیپل: `ratio = rate/16000`، `window = ceil(ratio)`، `smooth[i]=avg(raw[i..i+window])`، خروجی = درون‌یابی خطی smooth در موقعیت‌های `k*ratio`؛ trim وقتی مصرف > ۴۰۹۶ سمپل. F32/I16/U16 پشتیبانی می‌شوند؛ فرمت‌های دیگر خطا می‌دهند.
- **Transcript:** `Event::Commit(words)` → append؛ `Event::Replace(words)` → جایگزینی کل لیست (نتیجهٔ finish با tinypar)؛ `Partial`/`Eou` نادیده گرفته می‌شوند. `join_words`: بین کلمات فاصله، مگر `word.join == true` (نشانه‌گذاری)؛ trim هر کلمه؛ trim نهایی.
- **Thresholds:** `SAMPLE_RATE=16000`، `MIN_SAMPLES=3200` (۲۰۰ms)، `LOAD_AFTER_SAMPLES=4000` (۲۵۰ms).
- **SendInput:** ساخت `INPUT`های `INPUT_KEYBOARD` با `wVk` (بدون `wScan`)؛ برای ترمینال‌ها `VK_SHIFT` اضافه می‌شود. کلاس‌های ترمینال: `ConsoleWindowClass`, `CASCADIA_HOSTING_WINDOW_CLASS`, `mintty`, `org.wezfurlong.wezterm`, `VirtualConsoleClass`. بررسی تعداد ارسال‌شده با `len`.
- **کلیپ‌بورد:** `CF_UNICODETEXT=13`؛ فقط متن قبلی قابل بازیابی است (اگر قبلاً تصویر بود، متن دیکته باقی می‌ماند). در `insert_text`: sleep 70ms قبل از paste و 450ms قبل از restore.
- **Tray:** کلاس پنجرهٔ مخفی `TinyDictateTrayWindow`؛ `WM_TRAY = WM_APP+1`؛ `NOTIFYICONDATAW` با `cbSize = size_of`؛ منو هر بار به‌صورت داینامیک ساخته می‌شود؛ `TrackPopupMenu` با `TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTBUTTON`؛ آیتم‌های منو فارسی (`خروج`، `اجرای خودکار با ویندوز`، `کلید میانبر`، `زبان`؛ گزینه‌های زبان: `فارسی` / `English`).
- **متن‌های tooltip/پیام‌ها:** فارسی، داخل رشته‌های UTF-16 (`set_wide` با truncate و NUL). idle tooltip شامل برچسب زبان و کلید است؛ پیام‌های ضبط/پردازش؛ بالن خطا.
- **config.txt:** `hotkey=F9\nlanguage=fa\n` کنار exe؛ پارسر خط‌به‌خط `key=value` با مقادیر ناشناخته/نامعتبر → پیش‌فرض. نوشتن با `fs::write` (غیراتمیک). اگر فایل نباشد: `RightCtrl` + `fa`.
- **تک‌نمونه:** `CreateMutexW("Local\\TinyDictate_SingleInstance")` + `GetLastError()==ERROR_ALREADY_EXISTS`.
- **آیکن:** `include_bytes!("../assets/icon.ico")`؛ پارس ICONDIR/ICONDIRENTRY (offset 14=size, 18=offset) و `CreateIconFromResourceEx`؛ fallback `LoadIconW(IDI_APPLICATION)`.
- **رجیستری:** `RegOpenKeyExW(HKCU, "...\\Run", KEY_SET_VALUE|KEY_QUERY_VALUE)`؛ مقدار `TinyDictate` = `"D:\TinyDictate\tinydictate.exe"`؛ بررسی وجود با `RegQueryValueExW` (فقط وجود، نه مقدار).
- **بیلد آفلاین:** `.cargo/config.toml` منبع crates را به `vendor/crates` نگاشت می‌کند. toolchain: Rust 1.100.1 msvc. MSVC: `D:\tools\msvc\VC\Tools\MSVC\14.44.35207` + Windows SDK `10.0.26100.0`؛ `tools/build.ps1` متغیرهای PATH/LIB/INCLUDE را ست می‌کند. (target gnu نصب است ولی raw-dylib crateها به `as.exe`/dlltool نیاز پیدا کردند و بیلد gnu شکست خورد؛ msvc جواب داد.)

## ۹. اعداد اندازه‌گیری‌شده

| سنجه | مقدار |
|---|---|
| حجم exe | ۱٬۴۲۶٬۹۴۴ بایت (~۱٫۳۶ MiB) |
| حجم مدل‌ها | ~۳۷٫۶ مگابایت (`en-fa.tzf` ۳۴٫۶MB + VAD ۲٫۲MB + tinypar ۰٫۸MB) |
| حافظهٔ فرآیند سینی در بیکاری | Private 2.46–2.51 MB · Working Set 10.7–11.1 MB · ۵ ترد · ۱۴۸ handle |
| حافظهٔ worker هنگام دیکته | Working Set ~۶۲–۶۶ MB (۶۲MB در تست F9 نسخهٔ جدید؛ قبلاً ۶۳٫۶–۶۶MB) |
| زمان خروج worker بعد از stop | ۰٫۱۰–۰٫۱۱ ثانیه (روی سکوت) |
| انگلیسی: فایل ۹٫۳۶ ثانیه‌ای | ۲٫۰۸ ثانیه کل → متن کامل و درست |
| فارسی: فایل ۹٫۵ ثانیه‌ای با `fa.tzf` | ۳٫۰۳ ثانیه کل → متن کامل و درست |
| فارسی: همان فایل با `en-fa.tzf` | ۲٫۰۲ ثانیه کل → کلمات یکسان؛ فقط «سلام.» شد «سلام،» |
| سکوت ۰٫۵ ثانیه‌ای | ۱٫۰۹ ثانیه، خروجی خالی |
| threads=4 در برابر threads=8 | زمان یکسان؛ تعداد تردها روی این CPU (Core Ultra 7 265K، ۲۰ هسته) اثر محسوسی نداشت |

CPU: Intel Core Ultra 7 265K؛ GPU: RTX 4080 SUPER (استفاده نشده — TinyASR فقط CPU/SIMD است).

## ۱۰. تست‌ها و کیفیت

- ۸ تست واحد: `hotkey_names_round_trip`, `language_names_round_trip`, `language_validation_accepts_only_bundled_languages`, `passthrough_keeps_sample_count`, `downsample_48k_to_16k_roughly_thirds`, `stereo_is_averaged`, `joins_words_with_spaces_unless_join_is_set`, `replace_overrides_committed_words`.
- `cargo clippy --all-targets -- -D warnings` پاک؛ `cargo fmt --check` پاک. (کتابخانهٔ vendor شدهٔ tinyasr یک هشدار dead_code دارد: فیلد `code0`.)
- تست‌های دستی انجام‌شده: رونویسی WAV فارسی و انگلیسی از exe نصب‌شده در `D:\TinyDictate`؛ کار کردن worker با زبان `en`؛ پیست متن فارسی در TextBox و بازگشت کلیپ‌بورد؛ شبیه‌سازی نگه‌داشتن F9 و مشاهدهٔ spawn/exit شدن worker؛ بررسی تک‌نمونه بودن؛ اجرای خودکار/میانبر.
- تست‌های موجود نیست: تست خودکار end-to-end با میکروفون واقعی/صدای ورودی مجازی؛ تست tray/menu با UI automation؛ تست تعویض زبان از منو (فقط پارس/ذخیره config تست واحد دارد)؛ تست بار/حافظهٔ بلندمدت؛ fuzzing پارسر WAV/CLI.

## ۱۱. محدودیت‌ها و نقاط کاندید بهبود (برای تحلیل و پیشنهاد)

**قابلیت/UX**
1. متن زندهٔ حین صحبت نمایش داده نمی‌شود؛ `Partial`/`Eou` دور ریخته می‌شوند و فقط متن نهایی بعد از رها کردن پیست می‌شود (HUD شبیه Hex وجود ندارد).
2. انتخاب زبان **دستی** از منوی سینی است (فارسی/English)؛ تشخیص خودکار زبان (tinylid) یا کلید میانبر برای تعویض سریع زبان وجود ندارد. مدل `tinylid.bin` (~۴MB) همراه اپ نیست.
3. کلید سراسری «قورت داده نمی‌شود»: چون از polling استفاده می‌شود، F9 هم به برنامهٔ مقصد می‌رسد (در IDEها/بازی‌ها ممکن است کار خودش را بکند). Low-level keyboard hook می‌تواند suppress کند یا hold-through-keys و double-tap اضافه کند.
4. فقط پیست با کلیپ‌بورد (Ctrl+V/Ctrl+Shift+V)؛ اگر برنامهٔ مقصد با دسترسی Administrator باشد، SendInput از فرآیند عادی کار نمی‌کند (UIPI). اگر قبلاً محتوای غیرمتنی در کلیپ‌بورد بوده باشد بازیابی نمی‌شود. تأخیر ۷۰/۴۵۰ms هوریستیک است.
5. فقط یک دیکته هم‌زمان؛ فشار در حین BUSY نادیده گرفته می‌شود؛ کلید Cancel/لغو ندارد؛ سقف طول ضبط ندارد.
6. فقط دو زبان (فارسی/انگلیسی) با یک مدل مشترک؛ زبان‌های دیگر TinyASR (۷۵ زبان) پشتیبانی نمی‌شوند و UI انتخاب مدل ندارد.
7. فقط میکروفون پیش‌فرض سیستم؛ انتخاب دستگاه/سطح/حالت Hold vs Toggle وجود ندارد (فقط Hold).
8. صدای feedback (بوق شروع/پایان) و نشانگر بصری روی صفحه (ضبط فعال) وجود ندارد؛ فقط tooltip و بالن.
9. منوی سینی دوزبانه/فارسی است ولی hardcode؛ گزینه‌های کلید/زبان ثابت‌اند؛ کلیک چپ فقط منو باز می‌کند.
10. پشتیبانی از زبان در worker با آرگومان خط فرمان (`fa|en`) است؛ هر زبان مدل خودش را در صورت وجود انتخاب می‌کند (fa.tzf در برابر en-fa.tzf) ولی در نصب فعلی فقط en-fa.tzf هست.

**کارایی/کیفیت**
11. هر بار F9: spawn فرآیند + لود مدل (~۰٫۵–۱ثانیه)؛ با بافر و صحبت کاربر پنهان می‌شود ولی برای جملات کوتاه (۱–۲ ثانیه) محسوس است. گزینه‌ها: کش worker با unload بعد از مدت، یا warm نگه‌داشتن اختیاری.
12. رسیپلر ساده (box + linear) است؛ برای گفتار کافی به نظر می‌رسد ولی polyphase/rubato کیفیت بهتری در نرخ‌های غیررایج می‌دهد. فقط F32/I16/U16؛ چیدمان کانال‌ها میانگین ساده می‌شود.
13. `Options::default` (beam=4، low_cpu=false)؛ beam/threads قابل تنظیم نیست؛ threads سقف ۸ (روی این CPU ۴ و ۸ تفاوتی نداشت).
14. مدل در هر بار از دیسک لود می‌شود (~۳۵MB)؛ کش OS کمک می‌کند.
15. `vendor/crates` ۲۴۶MB است چون همهٔ crateهای lock (حتی مک/وب/اندروید) کپی شده‌اند؛ قابل هرس به‌صورت فقط crateهای موردنیاز ویندوز. `target` بیلد هم ~۶۴۸MB است.
16. با مدل مشترک `en-fa.tzf`، دقت فارسی کمی با مدل اختصاصی `fa.tzf` تفاوت نشانه‌گذاری داشت (کلمات یکسان)؛ اگر کسی `fa.tzf` را کنار مدل بگذارد، کد فعلی برای فارسی همان را ترجیح می‌دهد.

**استحکام/نگهداری**
17. بدون timeout برای worker: اگر لود مدل/میکروفون هنگ کند `BUSY` برای همیشه true می‌ماند (فقط ری‌استارت اپ). بدون لاگ/تشخیص خطای crash.
18. `tray.rs` ۵۱۲ خط و مونولیتیک (window proc + منو + رجیستری + آیکن + اعلان‌ها)؛ جداسازی به ماژول‌های کوچک‌تر یا crateهای tray-icon/muda پیشنهادشدنی است.
19. ترد‌های waiter و tooltip بدون قفل: اگر چند رویداد هم‌زمان شوند آخرین نویسنده برنده است؛ تغییر کلید/زبان در حین ضبط روی دیکتهٔ جاری اثری ندارد (طبیعی) ولی tooltip ممکن است لحظه‌ای ناهم‌خوان شود.
20. `config.txt` پارسر خیلی ساده (خط `key=value`)، نوشتن غیراتمیک، خطاها سایلنت؛ تنظیمات در کنار exe است (اگر پوشه read-only باشد ذخیره نمی‌شود، بدون بازخورد).
21. خطاهای worker انگلیسی هستند و در بالن با متن فارسی احاطه می‌شوند؛ پیام‌های خطای دقیق‌تر و لاگ فایل اختیاری لازم است.
22. بیلد به مسیرهای `D:\tools\msvc` در `tools/build.ps1` وابسته است؛ target gnu کار نکرد (raw-dylib → as.exe/dlltool)؛ اسکریپت نصب/حذف داخل ریپو نیست (کپی exe، میانبر Start Menu، Run key دستی/بیرونی انجام شد)؛ exe بدون امضا؛ بدون installer/auto-update.
23. tinyasr به‌صورت snapshot بدون git metadata ذخیره شده (commit مشخص نیست)؛ مدل‌ها v10 هستند (`tinyasr::version()==10`).
24. امنیت: بدون کد شبکه؛ صدا ذخیره نمی‌شود؛ متن ۷۰–۵۲۰ms در کلیپ‌بورد است؛ Mutex در session کاربر.
25. آیکن ۳۲px و اپ DPI-aware نشده؛ تست چند-مانیتور/اسکیل انجام نشده.

## ۱۲. پرسش‌های پیشنهادی برای بازبین (Gemini)

1. با هدف «سبکی مطلق + پردازش فقط هنگام فشار کلید»، دو-فرآیندی (tray + worker کوتاه‌عمر) بهتر است یا worker دائمی با unload پس از بی‌کاری / in-process با trimming؟ (تأخیر، حافظه، پیچیدگی)
2. برای متن زنده و suppress کردن کلید، چه ترکیبی از low-level hook + کش worker + استفاده از `Partial`ها پیشنهاد می‌کنید؟
3. برای تشخیص خودکار زبان فارسی/انگلیسی (tinylid) یا تعویض سریع زبان با یک کلید، چه طراحی‌ای با کمترین مصرف بیکاری پیشنهاد می‌کنید؟
4. ۵ بهبود اولویت‌دار (Impact/Effort) چیست؟
5. آیا باگ/نقطهٔ شکست واقعی در هم‌روندی، کلیپ‌بورد، SendInput یا کدهای unsafe می‌بینید؟
6. چه تست‌های خودکاری (بدون میکروفون واقعی) برای جلوگیری از رگرسیون لازم است؟

---

## ۱۳. به‌روزرسانی فاز ۱ تا ۴ (پیاده‌سازی‌شده)

این بخش تغییرات پس از بازبینی را خلاصه می‌کند و بر بخش‌های قبلی (که وضعیت پایه را توصیف می‌کنند) اولویت دارد.

### فاز ۱ — استحکام و ایمنی Win32
- **Job Object:** Workerها داخل یک Job با `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` قرار می‌گیرند (`Win32_System_JobObjects` در windows-sys فعال شد؛ crate جدیدی اضافه نشد).
- **بدون deadlock پایپ:** stdout و stderr روی دو ترد جداگانه تا EOF تخلیه می‌شوند؛ کنترلر فقط `try_wait` غیرمسدودکننده می‌زند.
- **Watchdog:** سقف ضبط ۱۸۰ ثانیه و سقف پاسخ به stop/cancel ۱۵ ثانیه؛ در انقضا Worker terminate و KeyMachine به Idle برمی‌گردد و اعلان فارسی نشان داده می‌شود. اگر Worker گرم دقیقاً هم‌زمان با فشار کلید بر اثر TTL خارج شده باشد، یک بار به‌صورت شفاف respawn و `start` دوباره فرستاده می‌شود.
- **UI فقط روی ترد اصلی:** `set_tooltip` / `notify` / `update_overlay` صف می‌کنند و با `PostMessageW` (`WM_APP+2..4`) به wndproc پنجرهٔ سینی می‌فرستند؛ هیچ فراخوانی `Shell_NotifyIconW` از تردهای دیگر انجام نمی‌شود.
- **clipboard.rs:** `ClipboardGuard` / `GlobalMem` / `GlobalLockGuard` با Drop؛ `OpenClipboard` هندل پنجرهٔ سینی را می‌گیرد؛ HGLOBAL فقط در شکست `SetClipboardData` آزاد می‌شود. فرمت‌های `ExcludeClipboardContentFromMonitorProcessing` و `CanIncludeInClipboardHistory` با DWORD=0 برای متن دیکته ست می‌شوند. `GetClipboardSequenceNumber` بعد از ست ذخیره و بازگردانی متن قبلی فقط در صورت عدم تغییر سکانس انجام می‌شود.
- **output.rs:** بررسی فوکوس در سه نقطه (قبل از انتظار مودیفایر، بعد از آن، قبل از SendInput)؛ انتظار حداکثر ۶۰۰ms برای رها شدن Shift/Alt/Win/RCtrl/RAlt؛ `wScan` از `MapVirtualKeyW`؛ `OutputError` با پیام فارسی و تفکیک FocusChanged / ModifiersHeld / Clipboard / Input.
- **audio.rs:** تست‌های پیوستگی فاز برای ۴۴٫۱k/۴۸k/۹۶k با چانک‌های نامنظم و ورودی بلند (مسیر trim) اضافه شد؛ خروجی chunked با one-shot یکسان و بدون NaN/clipping/پرش است. `start_capture` اکنون callback می‌گیرد.
- **config.rs:** نوشتن اتمیک (فایل موقت + rename با یک retry)؛ فیلدهای جدید `idle_unload_sec` (پیش‌فرض ۴۵) و `overlay` (پیش‌فرض true)؛ پارسر خالص `parse_settings` و تست‌ها.

### فاز ۲ — هوک + Warm Worker
- **hook.rs:** `WH_KEYBOARD_LL` روی ترد اختصاصی با Message Loop مستقل؛ رویدادهای `LLKHF_INJECTED` عبور می‌کنند؛ callback فقط قفل کوتاه روی KeyMachine + ارسال کانال + return 1/next؛ صفر I/O.
- **keylogic.rs:** ماشین حالت خالص `KeyMachine`: Idle/Recording/Processing، Start/Stop{short}/Cancel، suppress کلیدهای خودمان، snapshot کلید فعال (تغییر hotkey حین ضبط)، Esc در ضبط و پردازش (down و up هر دو suppress)، timeoutها، پاس‌شدن Esc در Idle. ۱۲ تست واحد.
- **پروتکل خطی (protocol.rs):** دستورهای stdin: `start|stop|cancel|quit`. پیام‌های stdout: `S\tlistening|processing|idle`، `P\t<live>`، `F\t<final>`، `E\t<error>` با escape `\\`/`\t`/`\n`/`\r`.
- **Warm Worker (dictate.rs):** Worker با آرگومان‌های `--worker <models> <lang> <idle_unload_sec>`؛ مدل‌ها و tinylid بین دیکته‌ها cache می‌شوند؛ پس از stop/cancel میکروفون فوراً بسته و Session drop می‌شود و Models تا TTL می‌ماند؛ exit تمیز بعد از TTL یا `quit` یا EOF. فشار کوتاه <۲۰۰ms در حالت سرد بدون لود مدل خارج می‌شود و در حالت گرم فقط `S\tidle` می‌فرستد. متن زنده = Commitهای قطعی + Partial فعلی با throttle ۹۰ms. متن نهایی هرگز Partialها را شامل نمی‌شود.
- **Transcript** اکنون `live_text` دارد؛ تست‌های Commit/Replace/Partial اضافه شد.

### فاز ۳ — Overlay
- **overlay.rs:** پنجرهٔ `WS_POPUP` با `WS_EX_NOACTIVATE|WS_EX_TOPMOST|WS_EX_TOOLWINDOW|WS_EX_LAYERED|WS_EX_TRANSPARENT`، آلفای ۲۳۲، گوشه‌های گرد با `SetWindowRgn`، پس‌زمینهٔ تیره و `DrawTextW` با `DT_RTLREADING|DT_RIGHT` و فونت Segoe UI. موقعیت: پایین-وسط `rcWork` مانیتور پنجرهٔ فعال (`MonitorFromWindow` + `GetMonitorInfoW`). نمایش/مخفی با `SW_SHOWNOACTIVATE`/`SW_HIDE`. `--overlay-demo` برای تست بدون کلید. با `overlay=0` غیرفعال می‌شود.

### فاز ۴ — تست‌ها و اعداد جدید
- **۳۲ تست واحد** (همه بدون میکروفون واقعی): keylogic (۱۲)، audio (۶، شامل پیوستگی ۴۴٫۱/۴۸/۹۶k و trim)، dictate (۵، شامل live_text)، protocol (۴)، config (۵)، clipboard (۱)، hotkey truncate (۱) — همگی پاس؛ clippy `-D warnings` و `fmt --check` پاک.
- **اندازه‌گیری‌ها:** فرآیند سینی بیکاری Private ~۲٫۵MB / WS ~۱۰٫۹MB / ۶ ترد. Worker سرد: `start` تا `S listening` ~۰٫۴۳s؛ `stop` تا `F`+`S idle` روی سکوت ~۰٫۰۴s؛ Worker گرم: `start` تا `S listening` ~۰٫۲۸s؛ TTL=۱s خروج ~۱٫۰۷s بعد از stop با کد ۰؛ cold short press فقط `S idle` و خروج کد ۰؛ injected F9 توسط هوک نادیده گرفته می‌شود (Worker spawn نمی‌شود). Overlay با `PrintWindow` تست شد: پس‌زمینهٔ تیره، متن فارسی/RTL و راهنمای Esc رندر می‌شوند. `--paste` متن فارسی را در TextBox پیست و کلیپ‌بورد قبلی را بازگردانی کرد.
- **فرمان‌های دیباگ:** `--worker <models> <lang> <ttl>`، `--transcribe <wav> <out> [models] [lang]`، `--paste <text>`، `--overlay-demo [ms]`.

### محدودیت‌های باقی‌مانده
- ارسال متن همچنان با کلیپ‌بورد+SendInput است؛ پنجره‌های Administrator مانع UIPI هستند.
- Overlay عمداً DPI-aware نیست و اندازهٔ ثابت ۷۲۰×۱۳۲ دارد؛ با مقیاس‌بندی غیر ۱۰۰٪ ویندوز ممکن است کمی متفاوت دیده شود.
- تشخیص خودکار زبان بر اساس صدای غالب جمله است؛ اصطلاحات انگلیسی داخل جملهٔ فارسی با حروف فارسی (آوانویسی) نوشته می‌شوند چون مدل تک‌زبان در هر دیکته انتخاب می‌شود.
- قفل‌های `Mutex` در KeyMachine/صف overlay ساده‌اند و در صورت poison شدن panic می‌کنند (سیاست عمدی طبق راهنما).
- تست خودکار برای هوک واقعی/میکروفون واقعی وجود ندارد (رویدادهای تزریقی عمداً نادیده گرفته می‌شوند).

---

## ۱۴. اصلاحات نهایی (۵ مورد)

### ۱) سیاست واحد مسیر config.txt
- config.rs تابع خالص `choose_config_file(portable, portable_exists, appdata)` دارد: اگر `config.txt` کنار exe موجود باشد، همان مسیر portable برای خواندن و نوشتن استفاده می‌شود؛ در غیر این صورت `%APPDATA%\TinyDictate\config.txt` (با ساخت خودکار پوشه هنگام ذخیره). نوشتن همچنان اتمیک است (فایل موقت در همان پوشه + rename). تست واحد `config_path_prefers_portable_when_file_exists` هر چهار حالت را پوشش می‌دهد.

### ۲) نمایش فوری Overlay در Key-Down
- `OverlayMode::Preparing` اضافه شد (متن «… در حال آماده‌سازی    Esc: لغو»). کنترلر در ابتدای `Controller::on_start` پیش از هر کار spawn/pipe، `OverlayState::preparing("")` را post می‌کند؛ پس از `S listening`/`P` به Listening و در `stop` به Processing می‌رود.
- برای فشار کوتاه (<۲۰۰ms) در `on_stop(short=true)` به‌جای Processing بلافاصله `OverlayState::hidden()` فرستاده می‌شود تا فلاش اضافه رخ ندهد؛ در `cancel` هم بلافاصله مخفی می‌شود. `OverlayState::hidden()` روی Idle/خطا هم فرستاده می‌شود.

### ۳) جهت‌دهی هوشمند Overlay
- `has_rtl(text)` وجود کدپوینت‌های RTL (`U+0590..=05FF`، `U+0600..=06FF`، `U+0750..=077F`، `U+08A0..=08FF`، `U+FB50..=FDFF`، `U+FE70..=FEFF`) را بررسی می‌کند.
- `wrapped_text_format` برای متن RTL: `DT_RTLREADING | DT_RIGHT | DT_WORDBREAK | DT_NOPREFIX`؛ برای متن صرفاً لاتین: `DT_LEFT | DT_WORDBREAK | DT_NOPREFIX` بدون `DT_RTLREADING`. خط وضعیت هم با `single_line_format` به همین شکل انتخاب می‌شود. تست‌های `rtl_detection_covers_persian_and_latin` و `live_text_uses_rtl_flags_only_for_rtl_text` اضافه شدند.

### ۴) عدم نشت `WM_KEYUP` مربوط به Esc
- فیلد `KeyMachine` به `swallow_esc_up` تغییر نام یافت و در `on_worker_idle` و `force_idle` **پاک نمی‌شود**؛ فقط با رسیدن key-up مربوطه (که suppress می‌شود) پاک می‌شود. بنابراین اگر Worker بلافاصله بعد از Cancel `S idle` بدهد یا مسیر خطا/تایم‌اوت state را Idle کند، `WM_KEYUP` همان Esc هم بلعیده می‌شود. testهای `escape_key_up_stays_swallowed_after_worker_goes_idle` و `escape_key_up_stays_swallowed_after_force_idle` اضافه شدند.

### ۵) تست‌های یکپارچه در `tests/worker_ipc.rs`
- قلاب‌های تست در Worker: `TINYDICTATE_MOCK_AUDIO=<wav>` (منبع WAV با pacing ۲۰ms به‌جای میکروفون)، `TINYDICTATE_IDLE_TTL_MS=<ms>` (TTL زیرثانیه‌ای)، `TINYDICTATE_TEST_FLOOD_BYTES=<n>` (سیل هم‌زمان stdout/stderr برای آزمون پایپ). WAV لازم در خود تست تولید می‌شود و هیچ میکروفون یا فایل بیرونی لازم نیست.
- پنج تست: `cold_short_press_emits_only_idle_and_exits_without_loading_models`، `warm_worker_serves_two_cycles_then_exits_after_short_ttl`، `closing_stdin_exits_cleanly_idle_and_during_recording`، `pipe_flood_over_64kb_on_both_streams_does_not_deadlock`، `job_object_kills_assigned_child_when_closed`.
- `JobObject` به `src/job.rs` منتقل شد و `--job-selftest` (کودک `--sleep` را در Job می‌گذارد و با بستن Job بررسی می‌کند کشته می‌شود) اضافه شد.
- جمع تست‌ها: ۳۷ unit + ۵ integration = ۴۲ تست، همه پاس؛ `cargo fmt --check`، `cargo clippy --all-targets --offline -- -D warnings` و `tools/build.ps1 build --release --offline` پاک. خروجی نهایی در `D:\TinyDictate\tinydictate.exe` به‌روزرسانی شد.


---

## ۱۵. نسخهٔ ۰٫۲٫۰ — رابط دوزبانه، نصب‌کننده و انتشار GitHub

> بخش‌های ۱ تا ۱۴ تاریخچهٔ نسخهٔ ۰٫۱٫۰ هستند (نصب دستی در D:\TinyDictate، رابط فقط فارسی، بدون installer). از این بخش به بعد ساختار فعلی توضیح داده می‌شود.

### زبان رابط (i18n)
- ماژول جدید `src/i18n.rs`: نوع `UiLanguage { Persian, English }` با کدهای `fa`/`en`، متغیر سراسری `current()/set_current()` و نام بومی برای منو (`فارسی`/`English`).
- `Settings` در `config.rs` فیلد `ui_language: UiLanguage` گرفت؛ کلید `ui_language` در `config.txt` ذخیره و پارس می‌شود. در نبود این کلید (فایل‌های قدیمی) پیش‌فرض `fa` است تا رفتار نصب‌های فارسی قبلی حفظ شود. `render_settings` هر پنج کلید را می‌نویسد و تست round-trip دارد.
- **جدا بودن دو مفهوم:** `language` زبانِ گفتار برای تشخیص گفتار است (`auto|fa|en`) و `ui_language` زبان رابط برنامه (منو، Overlay، Tooltip، اعلان‌ها). برچسب‌های منوی زبان گفتار با `Language::label(ui)` ساخته می‌شوند.
- منوی سینی در `tray.rs` کاملاً دوزبانه شد و زیرمنوی **زبان برنامه / Interface language** اضافه شد که در زمان اجرا `i18n::current` را عوض کرده و در `config.txt` ذخیره می‌کند (بدون نیاز به نصب مجدد). Tooltip بیکاری، پیام‌های خطای fatal، اعلان‌ها و خطاهای `OutputError` در `output.rs` هم بر اساس زبان رابط انتخاب می‌شوند.
- وضعیت‌های Overlay در `overlay::status_text(mode, ui)`: انگلیسی `… Preparing` / `● Listening…` / `… Transcribing` همراه `Esc: cancel`؛ فارسی همان متن‌های قبلی. جهت متن هر خط هنوز از محتوای خودش (`has_rtl`) تعیین می‌شود. `--overlay-demo [ms] [fa|en]` برای پیش‌نمایش هر دو زبان است.

### نصب‌کنندهٔ Inno Setup 6
- فایل `installer/TinyDictate.iss` با دو زبان `english` (Default.isl) و `persian` (`installer/languages/Farsi.isl` از مخزن jrsoftware/issrc). Inno Setup در اولین مرحله پنجرهٔ **Select Setup Language / انتخاب زبان نصب** را نشان می‌دهد.
- زبان انتخاب‌شدهٔ نصب = زبان رابط برنامه: در `CurStepChanged(ssPostInstall)` تابع `WriteOrUpdateConfig` فایل `{app}\config.txt` را می‌سازد (نصب تازه: `hotkey=F9`، `language=auto`، `idle_unload_sec=45`، `overlay=1`) یا در به‌روزرسانی فقط خط `ui_language=` را با `fa` (برای فارسی) یا `en` (برای انگلیسی) جایگزین/اضافه می‌کند و بقیهٔ تنظیمات کاربر را نگه می‌دارد.
- نصب per-user و بدون UAC: `PrivilegesRequired=lowest`، مقصد پیش‌فرض `{localappdata}\Programs\TinyDictate`، معماری `x64compatible`.
- کارها: `startup` (پیش‌فرض تیک‌دار، `checkedonce`) مقداری در `HKCU\...\Run` با نام `TinyDictate` می‌نویسد (`uninsdeletevalue`)؛ `desktopicon` پیش‌فرض خاموش. میان‌برهای Start Menu ساخته می‌شوند و Uninstaller پاک می‌کند. `[UninstallDelete]` فایل `config.txt` را هم حذف می‌کند. نصب silent با `/LANG=english|persian` پشتیبانی می‌شود.

### بسته‌بندی و انتشار
- نسخهٔ Cargo به `0.2.0` رسید. `tools/package.ps1` خروجی‌های `dist\TinyDictate-Setup-<version>.exe`، `dist\TinyDictate-Portable-<version>.zip` (شامل exe، مدل‌ها، config با `ui_language=en`، مستندات و مجوزها) و `dist\SHA256SUMS.txt` را می‌سازد.
- `tools/build.ps1` دیگر به مسیر ثابت وابسته نیست: Developer Prompt موجود، `TINYDICTATE_MSVC_ROOT`/`TINYDICTATE_SDK_ROOT`، `vswhere`/`VsDevCmd.bat` یا ابزار محلی `D:\tools\msvc` را به ترتیب امتحان می‌کند.
- GitHub Actions: `.github/workflows/ci.yml` روی push/PR تست fmt، clippy (`-D warnings`) و `cargo test --offline` را اجرا می‌کند؛ `.github/workflows/release.yml` با تگ `v*` نسخهٔ Cargo را با تگ چک می‌کند، تست/بیلد آفلاین می‌گیرد، Inno Setup 6.7.3 را با SHA-256 ثابت نصب می‌کند، بسته‌ها را می‌سازد و Release را با `gh release create` منتشر می‌کند.
- مستندات عمومی: `README.md` انگلیسی (صفحهٔ اصلی مخزن)، `README.fa.md` فارسی، مجوز MIT در `LICENSE`، و مجوز مدل‌ها/ابزارها در `THIRD_PARTY_NOTICES.txt` و `licenses\`.

---

## ۱۶. نسخهٔ ۰٫۲٫۱ — صفحهٔ اصلی README و نام‌های پایدار دارایی‌ها

- **صفحهٔ اصلی README (الگوی OpenEngine):** عنوان وسط‌چین، ردیف نشان‌های lat-square (نسخهٔ پویا از img.shields.io/github/v/release/...، پلتفرم Windows 10/11 x64، «~2.5 MB idle · Rust / Win32 · 100% Offline»، مجوز MIT)، یک پاراگراف معرفی وسط‌چین، دو دکمهٔ or-the-badge برای دانلود مستقیم نصب‌کننده (سبز، Recommended) و نسخهٔ Portable (آبی، .ZIP ~37 MB)، خط نیازمندی‌ها/چک‌سام‌ها و بخش «Download & install notes» با راهنمای SmartScreen و دستور Get-FileHash. نسخهٔ فارسی (README.fa.md) هم همین ساختار را دارد.
- **نام دارایی‌های پایدار:** خروجی‌های بسته‌بندی از این نسخه ثابت هستند: TinyDictate-Setup-x64.exe، TinyDictate-Portable-x64.zip و SHA256SUMS.txt. شمارهٔ نسخه دیگر داخل نام فایل نیست؛ در Cargo.toml، AppVersion نصب‌کننده، عنوان Release و تگ X.Y.Z نگه داشته می‌شود. به این ترتیب لینک‌های eleases/latest/download/TinyDictate-Setup-x64.exe و .../TinyDictate-Portable-x64.zip در README برای همهٔ نسخه‌های بعدی کار می‌کنند.
- installer/TinyDictate.iss مقدار OutputBaseFilename=TinyDictate-Setup-x64 دارد؛ 	ools/package.ps1 همان دو نام ثابت را می‌سازد و SHA256SUMS.txt را برای آن‌ها تولید می‌کند؛ .github/workflows/release.yml همین سه فایل را آپلود می‌کند و انتشار Release را تا ۳ بار در صورت خطای موقت GitHub API تکرار می‌کند.
- نسخهٔ ۰٫۲٫۱ یک نسخهٔ patch مستندات/بسته‌بندی است؛ کد برنامه تغییری نکرده است. دارایی‌های نسخهٔ ۰٫۲٫۰ (با نام‌های نسخه‌دار) دست‌نخورده باقی مانده‌اند.

---

## ۱۷. نسخهٔ ۰٫۳٫۰ — تشخیص خودکار دوسطحی با الهام از تلگرام و Helium

> بخش‌های ۱ تا ۱۶ تاریخچهٔ نسخه‌های ۰٫۱٫۰ تا ۰٫۲٫۱ هستند. این بخش تغییرات نسخهٔ ۰٫۳٫۰ را توضیح می‌دهد.

### ریشهٔ ضعف نسخهٔ قبل
- هر `Session` در TinyASR vendored فقط یک زبان می‌گیرد؛ نسخهٔ عمومی فعلی چندزبانِ کد تلگرام را ندارد.
- منطق قدیمی auto با fallback ثابت `fa` شروع می‌کرد، چک‌پوینت‌ها را روی طول کل audio (با سکوت) می‌شمرد و با هر تشخیص، کل audio را دوباره decode می‌کرد و متن زنده را می‌لرزاند.
- آستانهٔ نهایی ۰٫۴۰ خیلی ضعیف بود و وقتی tinylid مطمئن نبود هیچ decode چندزبانه‌ای انجام نمی‌شد.
- زبانِ مطمئن قبلی ذخیره نمی‌شد.

### تغییرات پیاده‌سازی‌شده
- **SpeechMeter افزایشی در `vendor/tinyasr/src/lid/mod.rs`:** با همان Silero VAD (chunkهای ۵۱۲ نمونه‌ای) به‌صورت streaming مدت گفتار voiced و طول سکوت انتهایی را می‌شمارد (`Model::speech_meter`). بدون crate جدید.
- **قطعه‌بندی خودکار بر اساس مکث (فقط حالت auto):** هر قطعه در fallback فعلی شروع می‌شود؛ پس از حداقل ۱ ثانیه گفتار و ۰٫۵۵ ثانیه سکوت انتهایی، قطعه نهایی می‌شود و متن آن در `segments` می‌ماند و قطعهٔ بعدی با آخرین زبان مطمئن شروع می‌شود. بنابراین تعویض زبان بین جمله‌ها متن قبلی را بازنویسی نمی‌کند.
- **چک‌پوینت‌های مبتنی بر گفتار واقعی:** در ۱/۲/۵/۱۰/۲۰ ثانیه گفتار voiced با آستانه‌های تلگرام (۰٫۸۵، ۰٫۷۵، ۰٫۶۰، ۰٫۵۰، ۰٫۵۰). اگر زبان قطعه تأیید شده باشد، تغییر به زبان دیگر فقط با احتمال ≥۰٫۸۰ مجاز است (no flip-flop). سوییچ میان قطعه فقط همان قطعه را replay می‌کند، نه کل utterance.
- **حکم نهایی exact:** در پایان قطعه، tinylid با `Mode::Exact` روی گفتار VAD-filtered اجرا می‌شود؛ حداقل ۰٫۵ ثانیه گفتار لازم است و آستانهٔ نهایی ۰٫۶۰ (۰٫۵۰ برای گفتار ≥۱۰ ثانیه) است. اگر زبان قبلاً تأیید شده باشد فقط تغییر با ≥۰٫۸۰ پذیرفته می‌شود.
- **Route-among (decode دوگانه) برای قطعهٔ کوتاه/مبهم:** اگر زبان تأیید نشده و حکم نهایی مطمئن نباشد و قطعه ≤۸ ثانیه باشد، در صورت متفاوت بودن زبان برنده با زبان فعلی (یا وجود هر دو احتمال ≥۰٫۱۰ یا خالی بودن متن فعلی) هر دو زبان fa و en روی همان قطعه decode می‌شوند؛ انتخاب با `choose_route_among` انجام می‌شود: امتیاز تطابق خط/کلمات رایج هر زبان (`transcript_fit`) + ۱٫۵ برابر احتمال tinylid. این تقریب routeAmong تلگرام در موتور تک‌زبانه است.
- **حافظهٔ زبان مطمئن:** کلید جدید `auto_last_lang=fa|en` در `config.txt` اضافه شد (پیش‌فرض در نبود کلید: `fa`). worker در صورت تشخیص مطمئن، خط پروتکل جدید `L\t<fa|en>` را بعد از `F` منتشر می‌کند؛ کنترلر در `hotkey.rs` آن را در config ذخیره می‌کند. انتخاب دستی زبان فارسی/English در منوی سینی هم `auto_last_lang` را به‌روز می‌کند. tray هنگام spawn، این مقدار را به‌عنوان آرگومان چهارم worker می‌فرستد: `--worker <models> <lang> <idle_sec> [auto_fallback]`. نصب‌کننده برای نصب تازه `auto_last_lang` را برابر زبان نصب (fa/en) می‌نویسد و در نسخه‌های قدیمی کانفیگ آن را اضافه می‌کند.
- **تست‌ها:** تست‌های واحد برای آستانه‌ها، no-flip-flop، `transcript_fit`، `choose_route_among`، دروازهٔ route-among، اتصال segmentها، پروتکل `L` و کلید `auto_last_lang` اضافه شد. تست‌های صوتی دستی با WAVهای انگلیسی ساختگی (SAPI) شامل جملات کوتاه و ترکیب چند جمله با مکث تأیید کردند که حالت auto با fallback `fa` همه را درست به انگلیسی تشخیص می‌دهد و مرز قطعه‌ها متن قبلی را خراب نمی‌کند. محدودیت باقی‌مانده: واژهٔ انگلیسی منفرد داخل جملهٔ پیوستهٔ فارسی بدون مکث هنوز در زبان اصلی جمله decode می‌شود (محدودیت ذاتی Session تک‌زبانه).

---

## ۱۸. نسخهٔ ۰٫۳٫۱ — بازگشت به حالت خودکار پایدار + AGC برای میکروفن ضعیف

> بازخورد کاربر پس از ۰٫۳٫۰: «عملکردش خیلی بد شده، وقتی تک‌زبانه بود بهتر بود، شاید میکروفن من ضعیفه.» بخش ۱۷ (قطعه‌بندی زنده، سوییچ میان‌قطعه‌ای و route-among در هر مکث) تاریخچه است و در ۰٫۳٫۱ کنار گذاشته شد.

### تغییرات
- **حذف قطعه‌بندی و سوییچ زنده در حالت auto:** Recognizer دوباره یک Session پیوسته در زبان fallback دارد؛ متن زنده دیگر وسط جمله عوض نمی‌شود، مکث‌ها session را ریست نمی‌کنند و هیچ چک‌پوینت/re-decode میان‌ضبطی اجرا نمی‌شود. رفتار حالت‌های تک‌زبانهٔ a/en هم دست‌نخورده ماند.
- **حکم نهایی فقط در پایان ضبط:** پس از inish نشست فعلی، tinylid در حالت Exact روی کل صدای ضبط‌شده (پس از VAD) اجرا می‌شود:
  - اگر زبان برنده با آستانهٔ نهایی (۰٫۶۰ تا ۱۰ ثانیه، ۰٫۵۰ بعد از آن، حداقل ۰٫۵ ثانیه گفتار) مطمئن باشد و با زبان fallback فرق کند، کل صدا یک بار به‌صورت full-context در زبان درست decode می‌شود و L برای ذخیرهٔ زبان منتشر می‌شود؛
  - اگر مطمئن نباشد و ضبط ≤۱۲ ثانیه باشد، در صورت تفاوت زبان برنده یا وجود هر دو احتمال ≥۰٫۱۰ یا خالی بودن متن فعلی، هر دو زبان decode و با choose_route_among (امتیاز خط/کلمات رایج + احتمال tinylid) انتخاب می‌شوند؛
  - زبان fallback از uto_last_lang می‌آید (بخش ۱۷) و پس از هر تشخیص مطمئن ذخیره می‌شود.
- **AGC ورودی برای میکروفن ضعیف:** کلاس InputAgc روی هر زیرچانک ۲۰ms (قبل از VAD/tinylid/Session) RMS را می‌سنجد؛ زیر آستانهٔ سکوت ( .002) گین ۱ می‌ماند و برای صدای کم‌جان تا سقف ۸ برابر (۱۸+ دسی‌بل) با هدف RMS حدود  .06 تقویت می‌کند. صداهای با سطح عادی دست‌نخورده می‌مانند. همهٔ حالت‌ها (auto/fa/en و --transcribe) از AGC بهره می‌برند.
- **fallback صدا هنگام ضعیف بودن VAD:** اگر VAD کمتر از ۰٫۵ ثانیه گفتار تشخیص دهد ولی صدای خام (پس از AGC) RMS ≥  .003 و طول ≥۰٫۵ ثانیه داشته باشد، tinylid در حالت Exact روی صدای خام نرمال‌شده اجرا می‌شود و route-among هم فعال می‌ماند؛ سکوت دیجیتال/نویز خیلی کم از این مسیر رد می‌شود.
- **پاک‌سازی:** SpeechMeter افزایشی که فقط برای قطعه‌بندی زنده اضافه شده بود از endor/tinyasr/src/lid/mod.rs حذف شد تا vendored source حداقل انحراف را داشته باشد.
- **تست‌ها:** تست‌های آستانهٔ نهایی، AGC (تقویت صدای کم‌جان بدون تغییر صدای بلند)، 	ranscript_fit، choose_route_among، کلید uto_last_lang و پروتکل L پاس می‌شوند. تست‌های دستی با TTS انگلیسی کم‌جان/نویزی (تا ۰٫۰۳ برابر سطح اصلی و نویز تا ۳۵- dBFS) و worker با mock WAV انجام شد: خروجی نهایی انگلیسی درست بود و خط L\ten منتشر شد. در سیستم کاربر دو میکروفن فعال دیده شد (DroidCam Audio و AB13X USB Audio) و توصیه شد میکروفن قوی‌تر در ویندوز پیش‌فرض شود.

---

## ۱۹. نسخهٔ ۰٫۴٫۰ — موتور جدید چندزبانهٔ TinyASR (همان commit تلگرام)

- **منبع موتور:** ساب‌ماژول `TMessagesProj/jni/tinyasr` در مخزن Telegram-Android در commit `e20edf8ddb7e5b29e5565ad5bbf35b15285e59f0` (۱۹ دسامبر ۲۰۲۶) را پین کرده است. همان source از مخزن `dkaraush/tinyasr` گرفته شد و کل `vendor/tinyasr` (src، include، Cargo.toml، README، LICENSE) با آن جایگزین شد. نسخهٔ عمومی `main` امروز هنوز API تک‌زبانهٔ قدیمی را داشت؛ این commit نسخهٔ جدیدتر مورد استفادهٔ تلگرام است.
- **API جدید:**
  - `Session::new(m, langs: &[&str], Options { start_lang, beam, low_cpu, .. })` (بدون Result)؛
  - `Event::Language(String)` هنگام سوییچ زبان در چندزبانه؛
  - در حالت چندزبانه هر full-context pass در همهٔ زبان‌های `langs` اجرا می‌شود و متنی که بالاترین میانگین log-prob توکن را دارد نگه داشته می‌شود؛
  - `Models::set_para_file` همچنان Option می‌گیرد؛ مدل‌های قدیمی TZF (از جمله `en-fa.tzf` فعلی) و `silero_vad.onnx` و `tinypar.tpar` با موتور جدید تست و بارگذاری شدند.
- **حالت auto:** دیگر از tinylid و منطق دستی route-among استفاده نمی‌کند. `Recognizer` در حالت auto یک Session با `langs = ["fa", "en"]` و `start_lang` برابر `auto_last_lang` می‌سازد؛ موتور خودش در هر pass زبان مطمئن‌تر را انتخاب می‌کند و متن زنده/نهایی را می‌دهد. پس از finish، زبان نهایی از `Session::lang()` خوانده و در صورت غیرخالی بودن متن به‌صورت خط `L` به tray اعلام و در `auto_last_lang` ذخیره می‌شود. حالت‌های تک‌زبانهٔ fa/en مثل قبل یک زبان می‌گیرند.
- **AGC:** کلاس `InputAgc` (سقف ۸ برابر / ۱۸+ دسی‌بل، گیت سکوت ۰٫۰۰۲، هدف RMS ۰٫۰۶، پردازش زیرچانک ۲۰ms) برای همهٔ حالت‌ها حفظ شد تا میکروفن ضعیف تقویت شود.
- **حذف Tinylid:** دیگر `tinylid.bin` بارگذاری یا در نصب/ZIP توزیع نمی‌شود؛ فایل از `models` حذف و بررسی وجود آن در tray برداشته شد. `tinyasr::lid` همچنان در vendor هست ولی برنامه از آن استفاده نمی‌کند.
- **مجوز:** commit جدید TinyASR با مجوز **GPL-3.0-or-later** منتشر شده (برخلاف نسخهٔ قبلی Apache-2.0). بنابراین `LICENSE` پروژه، `licenses/tinyasr-LICENSE`، فیلد `license` در `Cargo.toml`، نشان README و `THIRD_PARTY_NOTICES.txt` به GPL-3.0-or-later به‌روزرسانی شدند؛ مدل‌های گفتار همچنان Apache-2.0 هستند. اصلاح کوچک `#[allow(dead_code)]` روی `LangInfo::code0` دوباره در vendor اعمال شد تا هشدار کامپایل نباشد.
- **تست‌ها:** تست‌های واحد به‌روزرسانی شدند (حذف تست‌های آستانه/route-among قدیمی، حفظ AGC و پروتکل/تنظیمات). با WAVهای انگلیسی ساختگی (SAPI) حالت‌های fa/en/auto روی موتور جدید تست شدند: auto با fallback فارسی هر سه جملهٔ کوتاه/متوسط/بلند را درست و سریع (۱ تا ۲ ثانیه شامل لود مدل) به انگلیسی تشخیص داد. تست‌های نصبکننده/آرتیفکت واقعی در پایان انتشار v0.4.0 انجام می‌شود.