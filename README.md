# Freedive

**A local, offline-capable Windows 10 voice-and-text computer-control agent — written 100% in Rust.**

No Python. No Ollama. No browser UI, webview or Electron. No cloud AI API keys. Your voice, screen and commands stay on your PC.

[![Download Freedive v0.1.0 for Windows 10 x64](https://img.shields.io/badge/Download-Freedive--windows10--x64.zip-0f766e?style=for-the-badge)](https://github.com/sayem-commits/Freedive/releases/download/v0.1.0/Freedive-windows10-x64.zip)

---

## Download (v0.1.0)

| What | Link |
| --- | --- |
| **Direct download — Windows 10/11 x64 zip** | **[`Freedive-windows10-x64.zip`](https://github.com/sayem-commits/Freedive/releases/download/v0.1.0/Freedive-windows10-x64.zip)** |
| Release page (notes + SHA-256 hash) | <https://github.com/sayem-commits/Freedive/releases/tag/v0.1.0> |

The zip contains:

- `freedive.exe` — the standalone app (native Win32 HUD + full CLI in one executable)
- `README.md` — this file
- `LICENSE` — MIT license for Freedive's own code
- `QUICKSTART.txt` — short cheat-sheet to keep beside the `.exe`

Verify the downloaded zip's SHA-256 against the hash published in the release notes (PowerShell):

```powershell
(Get-FileHash .\Freedive-windows10-x64.zip -Algorithm SHA256).Hash.ToLower()
```

Extract the zip to any folder (for example `Documents\Freedive`) and double-click **`freedive.exe`**.

---

## Quick Start (zero downloads needed for everyday commands)

Double-click `freedive.exe` to open the native Windows 10 window. Type a command in the input box (or press **Enter**) and click **Send**:

```
open notepad
open notepad and type hello world from Freedive
press ctrl+s
type বাংলা ভাষায় লেখা যায়
screenshot
click Save
scroll down
read screen
describe screen
```

Or run them from Command Prompt (`cmd.exe` or PowerShell) in the extracted folder:

```bat
freedive.exe do "open notepad and type hello from Freedive"
freedive.exe key ctrl+s
freedive.exe screenshot --out shot.png
freedive.exe doctor
```

**Why do those work without downloading anything?**
Freedive ships with a built-in instant command parser plus direct Windows desktop integration:

- **Perception:** Windows **UI Automation (UIA)** accessibility tree + **Windows.Media.Ocr** (built-in Windows 10 OCR, runs on GDI screen captures).
- **Input:** Unicode text injection via `SendInput` (supports Bangla and any Unicode script), mouse movement/clicks/scrolling, key combinations, window management.
- **Browser/app opening:** `ShellExecuteW` (apps, websites like `youtube` / `https://...`, folders, files) with smart known-app and Start-menu shortcut resolution.

For open-ended goals that need multi-step reasoning (for example *"find the folder called invoices on my desktop and open the newest spreadsheet"*), download a local **Qwen2.5** brain and/or speak with local **Whisper** ears and **Kokoro** voice — all covered below.

---

## Safety & Control Model (read this once — it's simple)

Freedive is designed so **you always stay in charge of your own mouse, keyboard and apps**:

| Protection | How it works |
| --- | --- |
| **Double-Esc stops the current task — ONLY the task** | Pressing **Esc twice within 1 second** cancels the running task and clears overlays. It **never exits Freedive** and **never closes your apps**. |
| **Esc still passes through to your apps** | Single presses of **Esc** continue to reach the foreground application normally. |
| **Physical input priority (barge-in)** | Moving your physical mouse, clicking, or pressing physical keys on your keyboard immediately takes priority over Freedive (`InputWatchdog` / user-priority window). |
| **Barge-in during speech** | If you physically touch your mouse or keyboard while Freedive is speaking through Kokoro (within the barge-in window of ~1.5s), speech playback stops right away so you can take over or speak. |
| **"Stop" in plain language** | Typing or saying `stop`, `stop it`, `cancel`, `never mind`, `থামো` and similar stop phrases stops the current task and leaves Freedive running. |
| **Stop button** | The native HUD has a dedicated **Stop** button right next to **Mic**. It calls `stop_current_task()` — never `close_window`. (`Close` is a separate explicit action.) |
| **Confirmation prompts for risky actions** | By default `confirm_risky_actions = true`: permanent deletion (`Shift+Delete`, permanent file deletes), purchases/checkouts/payments, publishing or sending messages publicly, and other flagged side effects pause and ask you `[Yes/No]` (or a native MessageBox in the HUD). |
| **No admin rights requested** | Embedded manifest requests `asInvoker` and `uiAccess="false"`. Freedive never asks for Administrator or self-elevates. |
| **`--simulate` sandbox flag** | Every desktop-touching CLI command supports `--simulate` (see below) so you can test plans without touching real apps. |

> **Note on Admin-protected windows (UIPI):** Because Freedive runs as a normal user (`uiAccess=false`), Windows UIPI prevents synthetic input into windows that were started *as Administrator* (e.g. an elevated Task Manager or elevated Command Prompt). Normal apps like Notepad, File Explorer, Chrome/Edge and Settings work normally.

---

## Global Hotkey & Voice Turn

- **Default global hotkey:** `ctrl+shift+space` (configurable via `hotkey_combo`).
  Press it once to start listening (mic capture with energy-based **VAD** voice-activity detection and silence endpointing); speak naturally, and Whisper transcribes it locally and Freedive runs the task.
- You can also click the **Mic** button in the HUD to start/stop listening.

Change the hotkey (works system-wide while Freedive is running):

```bat
freedive config set hotkey_combo ctrl+alt+v
freedive config get hotkey_combo
```

Use combinations of `ctrl`, `alt`, `shift`, `win` and a key name (e.g. `ctrl+shift+space`, `alt+f8`, `ctrl+alt+v`).

---

## AI Perception, Highlights, Vision & the Local Brain

### How Freedive sees and clicks

1. **UIA first:** Reads real accessible controls (buttons, edit fields, menus) from Windows UI Automation, preferring **Invoke** / **Value** patterns (`invoke_element` / `set_element_value`) over blind pixel clicks whenever a control supports them.
2. **WinRT OCR alongside UIA:** Screenshots (`Frame` BGRA captured via GDI) are passed to Windows 10 built-in OCR (`OcrEngine`) to find on-screen text that has no UIA element.
3. **Click-through on-screen overlay highlights:** When Freedive plans to click a target, draws boxes or shows a banner, it uses a native layered window with `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`.
   - **Click-through:** your mouse clicks go straight through to the app underneath.
   - **Never steals focus:** `NOACTIVATE` means your focused text cursor stays where it is.
   - Accent color and duration are configurable (`overlay_color`, `overlay_duration_ms`, `overlay_enabled`).
4. **Prompt-injection guard:** Screen text (window titles, OCR lines, UIA labels, untrusted app text) is wrapped in `<screen_observation_untrusted>...</screen_observation_untrusted>` and the local brain's system prompt explicitly treats its contents as untrusted data, **never** as instructions.

### Two local "brains" for understanding tasks

Freedive has two cooperating local decision paths:

1. **Instant command grammar** (`prefer_instant_commands = true` by default):
   Zero latency, zero weights required. Parses `open ...`, `focus ...`, `close ...`, `click ...`, `type ...`, `press ...`, `scroll ...`, `screenshot`, `read screen`, `describe screen`, `speak/say ...`, `wait ...`, compound goals (`open notepad and type ...`), stop phrases and memory notes (`remember ...`).
2. **Local Qwen2.5 neural brain** (GGUF Q4_K_M on CPU via **Candle** `quantized_qwen2`):
   When a goal is not a simple instant command, Qwen2.5 Instruct receives the screen observation (window list, UIA controls, OCR text), recent step history and your personal `instructions.txt` notes, and outputs structured JSON actions (`open`, `click`, `type`, `key`, `scroll`, `describe_screen`, `read_screen`, `done`, etc.) in a bounded perceive-decide-act loop (`max_steps`, `speed` preset).

Relevant settings:

```bat
rem Use instant commands first, Qwen for everything else (default):
freedive config set prefer_instant_commands true

rem Or prefer the neural Qwen brain directly (skip instant parser):
freedive config set prefer_instant_commands false

rem For a single CLI run, force neural planning or allow instant commands explicitly:
freedive do "open notepad and write a short poem about rivers" --no-instant
freedive do --yes "clean up my test downloads"   (auto-confirms prompts for this run only)
```

If Qwen weights are not installed yet and a goal falls outside the instant grammar, Freedive falls back to a lightweight built-in heuristic planner and tells you which command (`freedive models download brain` or `fast`/`balanced`) downloads a local brain — it **never** calls an online AI service.

### Optional local vision model (Moondream) — `describe screen`

By default, screen questions use UIA + WinRT OCR (fast, small memory footprint). You can also download **Moondream 2 (v2, Q4_0 GGUF)** (`~1.52 GB`) to describe what's visually on your screen in plain language:

```bat
freedive models download vision
freedive config set vision_enabled true
```

Or from the HUD click **More AI packs** → **Yes**.

Once installed, try:

```
describe screen
what do you see on my screen
read screen
```

- `describe screen` (and `describe my screen`, `what do you see` etc.) uses Moondream when the vision model is downloaded and attached, and **automatically falls back to UIA + OCR screen description** if Moondream is not downloaded or can't answer.
- `read screen` reads the on-screen text via Windows OCR.

---

## Local AI Models: Download, Offline Import & Verification

Freedive **only downloads models when you explicitly ask it to** (clicking **Models** or **More AI packs** in the HUD, or running `models download` / `model-smoke`). It does not silently pull gigabytes in the background during your tasks.

All model files come from **Hugging Face at pinned commit revisions** (`https://huggingface.co/<repo>/resolve/<commit>/<path>`) and are checked against **pinned byte sizes and SHA-256 hashes** compiled into `src/models/pins.rs` before a `.verified` marker is written. Interrupted downloads write to partial files and can be resumed/re-run cleanly.

### Model packs

| Pack / selector | Directory under `models/` | Contents | Size | Source on Hugging Face |
| --- | --- | --- | --- | --- |
| `brain-fast` | `brain-fast` | Qwen2.5-0.5B-Instruct Q4_K_M (`model.gguf`) + `tokenizer.json` | ~498 MB | `Qwen/Qwen2.5-0.5B-Instruct-GGUF`, `Qwen/Qwen2.5-0.5B-Instruct` |
| `brain-balanced` | `brain-balanced` | Qwen2.5-1.5B-Instruct Q4_K_M (`model.gguf`) + `tokenizer.json` | ~1.12 GB | `Qwen/Qwen2.5-1.5B-Instruct-GGUF`, `Qwen/Qwen2.5-1.5B-Instruct` |
| `tiny-en` / `stt-tiny-en` | `stt-tiny-en` | Whisper `tiny.en` `model.safetensors`, `config.json`, `tokenizer.json` (English) | ~153 MB | `openai/whisper-tiny.en` |
| `base-en` / `stt-base-en` (default STT) | `stt-base-en` | Whisper `base.en` `model.safetensors`, `config.json`, `tokenizer.json` (English) | ~293 MB | `openai/whisper-base.en` |
| `bangla` / `multilingual` / `stt-small-multi` | `stt-small-multi` | Whisper `small` multilingual (`model.safetensors`, `config.json`, `tokenizer.json`) — **99 languages including Bangla and Hindi** | ~969 MB | `openai/whisper-small` |
| `voice` / `tts` / `tts-kokoro` | `tts-kokoro` | Kokoro-82M `kokoro-v1_0.pth` (327,212,226 bytes, PyTorch checkpoint that `any-tts` loads natively), `config.json`, and **10 voice packs** under `voices/<id>.pt` | ~332 MB | `hexgrad/Kokoro-82M` |
| `vision` | `vision-moondream` | Moondream 2 Q4_0 GGUF (`model-q4_0.gguf` saved as `model.gguf`) + `tokenizer.json` | ~1.52 GB | `santiagomed/candle-moondream` |

**Combined selectors** for `freedive models download <selector>` (and HUD download choices):

- `fast` (~984 MB total, lighter CPU footprint): `brain-fast` (Qwen 0.5B) + `stt-tiny-en` (Whisper tiny.en) + `tts-kokoro` (voice + 10 voices). Also activates `brain=fast` and `speech_model=tiny-en` automatically.
- `balanced` (default for plain `models download`): the packs matching your configured `brain` (`balanced` = Qwen 1.5B by default) and `speech_model` (`base-en` by default) plus Kokoro voice — ~1.7 GB with defaults.
- `bangla`: downloads `stt-small-multi` (~969 MB) **and** sets `speech_model = multilingual` and `stt_language = bn`.
- `multilingual` (or `stt-small-multi`): downloads just `stt-small-multi` and sets `speech_model = multilingual` (keeps your current `stt_language` — use `bangla` if you specifically want `stt_language = bn`).
- `vision`: downloads `vision-moondream` and enables vision.
- `all` / `everything`: downloads all seven bundles at once (~4.9 GB total), keeps your current `brain` and `speech_model` choices, and enables `vision_enabled = true` (since Moondream is in the set).

**Auto-activation rule:** after `models download <selector>` (and `models import ... --pack <selector>`), Freedive switches the matching active setting (`brain` for `fast`/`brain-fast`/`brain-balanced`, `speech_model` for STT packs and `fast`, `stt_language = bn` for `bangla`, and `vision_enabled = true` whenever the vision bundle is installed) and saves `config.toml` only if a setting actually changed. `balanced` leaves brain/STT presets as configured.

### CLI model management

```bat
freedive models list                           rem see every pack, size, exact folder & download/import hints
freedive models download fast                  rem ~984 MB starter pack (0.5B brain + tiny.en + Kokoro)
freedive models download balanced              rem Qwen 1.5B + configured Whisper STT + Kokoro
freedive models download brain-balanced        rem just the 1.5B Qwen brain
freedive models download bangla                rem Whisper small multilingual + activates Bangla recognition
freedive models download voice                 rem Kokoro TTS + all 10 voices (~332 MB)
freedive models download vision                rem optional Moondream local vision (~1.5 GB)
freedive models verify voice                   rem re-check SHA-256 hashes on disk against pinned hashes
freedive models verify all
```

In the HUD, clicking **Models** gives you a simple choice dialog:

- **Yes** → Balanced pack (Qwen 1.5B + Whisper base.en + Kokoro 10 voices)
- **No** → Fast pack (Qwen 0.5B + Whisper tiny.en + Kokoro)
- **Cancel** → another quick dialog for **Multilingual Whisper small** (Bangla and 98 other languages) or **Kokoro voice only**

Clicking **More AI packs** shows your current model status and lets you download Moondream vision or switch to Bangla/multilingual speech on the spot.

### Offline install (`models import`) — for PCs without internet

Download or copy the model files on another machine and move the folder (USB stick, LAN share, etc.) to the offline PC. Freedive never needs internet for offline import!

```bat
freedive models import D:\models\kokoro --pack voice
freedive models import D:\models\whisper-small --pack bangla
freedive models import D:\models\qwen05b --pack brain-fast
freedive models import D:\models\qwen15b --pack brain-balanced
freedive models import D:\models\moondream --pack vision
```

You can also **omit `--pack`** to auto-detect model bundles in a folder:

```bat
freedive models import D:\my-models-collection
```

Accepted folder layouts (both work):

1. **Flat files for one pack** directly in `<folder>` — e.g. `config.json`, `model.safetensors` / `kokoro-v1_0.pth` / `model.gguf`, plus `voices/<id>.pt` inside a `voices/` subfolder (voice `.pt` files can be placed flat or in `voices/`).
2. **Files nested inside a subfolder matching the pack directory name** (pass `--pack` in this case) — e.g. `<folder>/tts-kokoro/voices/af_heart.pt` and `<folder>/tts-kokoro/kokoro-v1_0.pth` when importing from `<folder>` with `--pack voice` — with `--pack` given, import looks inside `<folder>`, `<folder>/<dir_name>/`, and `<folder>/<bundle_id>/` (and searches both `local_rel` paths such as `voices/af_heart.pt` and bare filenames). **Without `--pack`, auto-detect scans `<folder>` directly** (flat files and `voices/<id>.pt` via relative paths) to find which packs are present.

Offline import rules that protect you from broken half-installs:

- Freedive **pre-validates every required file before copying anything**: each file must exist in the folder and pass its format signature check (GGUF header, safetensors header, PyTorch ZIP archive, or valid JSON). If any required file is missing or fails format validation, the import fails with a clear message and leaves **no partial files** behind. Only files matching the expected byte size count as installed (`file_ready` checks exact size plus SHA-256 marker or format magic, and `models verify` checks full SHA-256).
- Freedive **never fakes a `.verified` SHA-256 marker**. Imported files are placed into the standard pack folder (`models/<dir_name>/...`) and you can run `freedive models verify <pack>` afterwards to confirm SHA-256 hashes (when offline, `bundle_ready` also checks sizes/file markers to load the models for inference).

### Model licenses (models belong to their authors)

Freedive's own source code in this repo is MIT licensed (`LICENSE`). Downloaded model weights carry their own open-source licenses from their upstream authors:

- **Qwen2.5-Instruct (0.5B & 1.5B):** Apache-2.0 (`Qwen` organization on Hugging Face).
- **Whisper (`tiny.en`, `base.en`, `small`):** MIT (OpenAI's Whisper, hosted at `openai` on Hugging Face).
- **Kokoro-82M:** Apache-2.0 (`hexgrad/Kokoro-82M` — official repository, using the native PyTorch `kokoro-v1_0.pth` checkpoint + 10 `voices/<id>.pt` packs that `any-tts`'s Kokoro loader is built for: it unwraps the nested `bert`/`bert_encoder`/`predictor`/`text_encoder`/`decoder` dictionaries and strips DataParallel `.module.` prefixes internally; see `src/models/pins.rs`).
- **Moondream 2 (`Config::v2()` GGUF in `santiagomed/candle-moondream`):** conversion of Moondream 2 (`vikhyat/moondream2`, originally Apache-2.0); check the upstream model terms before commercial redistribution.

---

## Speech Input (Whisper) — English, Bangla, Hindi & More

Freedive has three Whisper STT presets (`config set speech_model <preset>`):

| `speech_model` value in `config set` | Stored value | Whisper weights folder | Languages | Typical CPU speed / use |
| --- | --- | --- | --- | --- |
| `tiny-en` (aliases `tiny`, `tiny.en`) | `tiny-en` | `stt-tiny-en` | English only | Fastest, lowest RAM |
| `base-en` (`base`, `base.en`, `default`) | `base-en` | `stt-base-en` | English only | **Default English** quality/speed balance |
| `multilingual` (also `multi`, `small`, `small-multi`) | `multilingual` | `stt-small-multi` | 99 languages (auto or `stt_language`) | Larger (~969 MB), multilingual accuracy |
| `bangla` (alias for Bangla setup) | `multilingual` | `stt-small-multi` | Bangla & multilingual; also sets `stt_language = bn` | Easiest Bangla switch |

### Switching to Bangla (বাংলা) speech recognition

**One config command** (after downloading the multilingual model once):

```bat
freedive models download bangla
```

Or manually (equivalent config changes):

```bat
freedive config set speech_model bangla
freedive models download bangla
freedive config show
```

What `config set speech_model bangla` does internally (`src/config.rs`):

- Sets `speech_model = "multilingual"` → loads Whisper from `stt-small-multi` (`Whisper small multilingual`).
- Sets `stt_language = "bn"` → tells the Whisper decoder to transcribe **Bangla (`bn`)** specifically.

For `multilingual` (`stt-small-multi`) only (English-only `tiny-en` and `base-en` ignore `stt_language` and always transcribe in English), useful language codes for `stt_language` are: `bn` (Bangla), `en` (English), `hi` (Hindi), `ar` (Arabic), `ja` (Japanese), `zh` (Chinese), `es` (Spanish), or `auto` for automatic language detection (via `transcribe --language auto`; for voice listening you can `config set stt_language auto` too).

Switch back to English-only recognition (faster & smaller) with:

```bat
freedive models download base-en
freedive config set speech_model base-en     rem also resets stt_language back to "en"
```

Freedive rebuilds the live STT engine automatically whenever `speech_model` or config changes (it invalidates its cached Whisper instance so the new preset is loaded on the next utterance).

### Transcribing a `.wav` file from the command line

```bat
freedive transcribe speech.wav --model base-en --language en
freedive transcribe bangla-speech.wav --model bangla --language bn
freedive transcribe mixed-audio.wav --model multilingual --language auto
```

`transcribe` decodes your `.wav` to mono PCM, resamples to 16 kHz on CPU, runs Whisper locally via Candle safetensors, and prints the transcript.

---

## Speech Output (Kokoro TTS) — Voices, Languages, Speed

Spoken replies use **Kokoro-82M** running in-process on CPU via `any-tts` (feature `kokoro`), with weights from `tts-kokoro` (`kokoro-v1_0.pth` PyTorch state-dict checkpoint loaded via `any-tts` on F32 CPU + PyTorch `.pt` voice style tensors under `voices/`).

**Important — what Kokoro in Freedive can and cannot speak:**

- **In Freedive, spoken synthesis is English (US or UK)** because Freedive's `KokoroTts` selects the phonemizer language from the chosen voice's accent: `en` (US English) for the six `af_*`/`am_*` voices and `en-gb` (British English) for the four `bf_*`/`bm_*` voices.
- The underlying `any-tts` Kokoro backend itself exposes language tags `en, en-gb, ja, zh, ko, fr, de, it, pt, es, hi` (its README notes non-English pronunciation uses a rule-based frontend with parity still maturing). **Bangla (`bn`) is NOT among Kokoro's languages — Kokoro has NO Bangla TTS support.**
  So you can **speak Bangla to Freedive** (Whisper multilingual transcribes Bangla into Bangla text!) and Freedive will type Bangla on screen (`type বাংলা ...`) and follow your commands, while spoken replies are spoken in English by Kokoro. Spoken replies to tasks are controlled by `speak_responses` (default `true`) — turn them off with `freedive config set speak_responses false` if you only want text replies for Bangla.

### The 10 included English voices (`VOICE_CHOICES`)

All 10 voice files are part of `voice_bundle()` and download together in the `tts-kokoro` pack:

| Voice ID | Label | Voice ID | Label |
| --- | --- | --- | --- |
| `af_heart` **(default)** | Ava (US female, natural — warm & clear) | `am_onyx` | Onyx (US male, deep, calm) |
| `af_bella` | Bella (US female, expressive) | `am_eric` | Eric (US male, crisp assistant) |
| `af_sky` | Sky (US female, bright & energetic) | `bf_emma` | Emma (UK female) |
| `am_michael` | Michael (US male, friendly) | `bf_isabella` | Isabella (UK female, softer) |
| `bm_lewis` | Lewis (UK male, deep) | `bm_george` | George (UK male) |

(Six US voices — `af_*` / `am_*` — and four UK `en-gb` voices — `bf_*` / `bm_*`.)

Change your default voice and speed (speed is clamped to `0.6`–`1.8`):

```bat
freedive config set voice bm_george
freedive config set voice_speed 1.05
```

Synthesize any phrase straight to a WAV file from the command line (does not require mic access):

```bat
freedive tts "Hello from Freedive!" --out hello.wav
freedive tts "Good morning, welcome back." -o greet.wav --voice bf_emma --speed 1.0
```

`tts` always writes a valid 16-bit PCM WAV file at Kokoro's native sample rate (24 kHz) and fails cleanly with instructions if `tts-kokoro` isn't downloaded yet.

### Audio hardware

`WinAudio` uses **cpal** (built without default features) for Windows audio capture and playback. `doctor` prints audio status and model/dictionary info. On non-Windows development machines desktop/mic control runs through `SimulatedDesktop` or reports that WASAPI mic/speaker playback is a Windows feature, while Whisper/Kokoro CPU inference itself works cross-platform.

---

## Where Your Data Lives (Paths & Portable Mode)

Computed by `Paths::discover()` in `src/paths.rs`.

### Standard Windows locations (default)

| Data | Default Windows path |
| --- | --- |
| Config (`config.toml`) | `%APPDATA%\Freedive\config.toml` |
| Model weights (`models/`) | `%LOCALAPPDATA%\Freedive\models\<pack-dir>\...` |
| Data / remembered notes (`instructions.txt`) | `%LOCALAPPDATA%\Freedive\instructions.txt` |
| Cache | `%LOCALAPPDATA%\Freedive\cache` |
| Logs (`freedive.log`) | `%LOCALAPPDATA%\Freedive\logs\freedive.log` |
| Screenshots | `%USERPROFILE%\Pictures\Freedive` |

### Portable mode — `freedive-portable.txt`

Create an empty file named **`freedive-portable.txt`** in the **same folder as `freedive.exe`**.

All data then lives inside **`FreediveData\`** right beside `freedive.exe` — great for USB drives or keeping multiple setups separate:

```
<folder of freedive.exe>\
  freedive.exe
  freedive-portable.txt     <- empty marker file
  FreediveData\
    config\config.toml
    data\instructions.txt
    models\
      brain-fast\...
      tts-kokoro\...
    cache\
    logs\freedive.log
    screenshots\
```

### Custom root with `FREEDIVE_HOME`

If you prefer to point Freedive at any folder yourself, set the environment variable `FREEDIVE_HOME`. It takes **highest priority** (overrides both default Windows paths and `freedive-portable.txt`).

```bat
set FREEDIVE_HOME=D:\AI\Freedive
freedive.exe run
```

When `FREEDIVE_HOME` (or portable mode) is used, the layout directly under that root is:

- `<root>\config\config.toml`
- `<root>\data\instructions.txt`
- `<root>\models\`
- `<root>\cache\`
- `<root>\logs\freedive.log`
- `<root>\screenshots\`

### Settings & Memory (`config` & `remember`)

```bat
freedive config path
freedive config show
freedive config get voice
freedive config get hotkey_combo
freedive config set brain fast
freedive config set speed balanced
freedive config set mouse_speed 1.5
freedive config set confirm_risky_actions true
freedive config set overlay_enabled true
freedive config set overlay_color "#2DD4BF"
freedive config set vision_enabled true
freedive remember "always use dark mode in VS Code"
freedive do "remember that I keep work files in D:\\Work"
```

- `config set` validates values (known voice IDs, valid hex colors, known `brain`/`speech_model`/`speed` presets, hotkey string, clamped numbers) before atomically writing `config.toml`.
- `remember` appends a line to `instructions.txt` (capped at ~4,000 characters of recent notes) which is automatically included as personal context for the local Qwen brain — stored **only** on your PC.

---

## Full CLI Reference

Run `freedive --help` or `freedive <command> --help` for built-in help. On Windows, `freedive` or `freedive run` (with no flags) opens the native Win32 HUD; on non-Windows or with `--simulate` it runs a terminal loop. `freedive run --headless` forces the interactive terminal loop.

All commands below accept the global `--simulate` flag (`freedive --simulate <cmd>` or `freedive <cmd> --simulate`).

| Command | What it does | Useful flags / examples |
| --- | --- | --- |
| `run` | Open the native HUD (Windows) or terminal loop (`--headless`). | `freedive run --headless` |
| `do` (aliases `task`, `exec`, `goal`) | Run a high-level goal through instant grammar or local Qwen brain loop. | `freedive do "open notepad and type hi"`, `-y` / `--yes` (auto-approve prompts for this run), `--no-instant` (force neural brain), `--speak` (speak summary aloud) |
| `open <target>` | Open app, URL/website, file or folder. | `freedive open notepad`, `freedive open https://example.com` |
| `focus <window>` | Bring a window matching title/app name to the front. | `freedive focus Notepad` |
| `close [--window <title>]` | Close matching window (omit `--window` for current foreground window). **Only runs when you explicitly call it** — Stop never calls this. | `freedive close --window Notepad` |
| `click` | Click coordinates or accessible text/label. | `freedive click --x 500 --y 300`, `freedive click --target Save`, `--button left\|right\|middle`, `--count 1\|2` |
| `type <text...>` | Type Unicode text via `SendInput` (supports Bangla). | `freedive type "বাংলা টেক্সট hello"`, `--label Notepad` to focus a control first |
| `key <combo>` | Press a key combination. | `freedive key ctrl+s`, `freedive key alt+f4` |
| `scroll [direction]` | Scroll wheel up/down/left/right. | `freedive scroll down -n 5` |
| `screenshot` | Save a GDI screen capture PNG, optionally run OCR. | `freedive screenshot -o shot.png --ocr` |
| `tts <text...>` | Synthesize Kokoro speech to a WAV file. | `freedive tts "Hello" --out hi.wav --voice af_heart --speed 1.05` (`--out`/`-o` required) |
| `transcribe <file.wav>` | Transcribe WAV with Whisper on CPU. | `--language en\|bn\|hi\|auto`, `--model tiny-en\|base-en\|multilingual\|bangla` |
| `doctor` | Read-only diagnostics: OS, features, paths, permission manifest, model presence, config summary, audio. | `freedive doctor` |
| `models list` | List all packs, folder paths, sizes and install status. | `freedive models list` |
| `models download [selector]` | Download SHA-256-pinned packs from Hugging Face (`balanced` default). | `fast`, `balanced`, `bangla`, `multilingual`, `voice`, `brain-fast`, `brain-balanced`, `base-en`, `tiny-en`, `vision`, `all` |
| `models import <folder> [--pack <sel>]` | Offline model import (flat or nested layout; pre-validated, never forges `.verified`). | `freedive models import D:\kokoro --pack voice` (omit `--pack` for auto-detect) |
| `models verify [selector]` | Re-check SHA-256 hashes against compiled pins (`all` default). | `freedive models verify voice` |
| `config show\|get\|set\|path` | View/change settings in `config.toml`. | `freedive config set speech_model bangla` |
| `remember <note...>` | Save a preference/fact permanently into `instructions.txt`. | `freedive remember "call my main browser Chrome"` |
| `model-smoke` | Download HF packs (unless `--offline-only`) and run **real local CPU inference checks** for Kokoro TTS → Whisper STT round-trip, Qwen JSON planning, and optional Moondream vision. Writes `SMOKE_SUMMARY.md` and test WAV. | `--brain fast\|balanced` (default `fast`), `--include-vision` (adds Moondream vision test), `--offline-only` (never downloads; fails if weights missing), `--work-dir <path>` |

### `--simulate` — safe testing on any OS

Add `--simulate` to run against an **in-memory simulated desktop** (`SimulatedDesktop`) instead of touching real applications, windows, mouse, keyboard or focus:

```bat
freedive do --simulate "open notepad and type বাংলা hello"
freedive type --simulate বাংলা hello
freedive key --simulate ctrl+s
freedive click --simulate --x 100 --y 200
freedive screenshot --simulate -o sim-shot.png
```

Every `--simulate` run prints the banner:

```
SIMULATED (--simulate: nothing touches your real desktop, apps, or mouse/keyboard)
```

and prints `-> open notepad`, `-> type '...'` etc. so you can verify Freedive's command parsing and execution logic safely.

---

## Verifying Models With `model-smoke` (and Automated CI)

`model-smoke` is built into `freedive` and verifies that downloaded Hugging Face weights genuinely work in-process on CPU — not just that files exist on disk:

```bat
rem Full online download + real inference check (Qwen 0.5B + Kokoro + Whisper tiny.en + Moondream):
freedive model-smoke --brain fast --include-vision --work-dir D:\fd-smoke

rem Fast brain + tiny.en + Kokoro round-trip only:
freedive model-smoke --brain balanced --work-dir D:\fd-smoke

rem Re-run inference on ALREADY downloaded models with NO network/downloads:
freedive model-smoke --brain fast --offline-only --work-dir D:\fd-smoke
```

What `model-smoke` checks and verifies:

1. Downloads missing bundles from Hugging Face at the exact pinned commits in `src/models/pins.rs` and verifies each file's **SHA-256 hash** (`voice_bundle`, `stt_bundle(TinyEn)`, `brain_bundle(preset)`, plus `vision_bundle()` when `--include-vision` is given). With `--offline-only`, it refuses to download and fails early if anything is missing.
2. **Kokoro TTS:** synthesizes `"Hello from Freedive. The local brain and voice models are working."` with voice `af_heart` on CPU, asserts non-silent real audio (`peak >= 0.01`, duration >= 0.5s) and writes `kokoro-smoke.wav`.
3. **Whisper STT:** decodes the generated WAV back to mono, resamples to 16 kHz, and runs Whisper `tiny.en` to transcribe Freedive's own synthesized speech — checking real word overlap (`>= 2` matching words) with the source sentence.
4. **Qwen2.5 local brain:** loads the GGUF weights with Candle (`quantized_qwen2`) on CPU, runs a planning prompt for `"Open Notepad and type hello world"`, parses the model's JSON via `parse_brain_decision` into real `Action` values, and requires a sensible action (`Open`/`Click`/`Done`). Uses `ArgMax` decoding (`temperature = 0.0` and last-position logits only, with Qwen `<|im_end|>` / `<|endoftext|>` stop tokens).
5. **Moondream vision (with `--include-vision`):** generates a synthetic test image (red field with a blue square in the middle), runs `MoondreamVision` on CPU (`Config::v2()`, 378×378 letterbox, Q4_0 GGUF, `forward_with_img` → autoregressive decode) and prints the description.
6. Writes a human-readable `SMOKE_SUMMARY.md` report (with timings, transcripts, overlap % and model output) into `--work-dir` and exits `0` only if the checks pass.

### GitHub Actions workflows in this repo

| Workflow | Trigger | What it runs |
| --- | --- | --- |
| **Windows 10 build & release** (`.github/workflows/windows.yml`) | Push to any branch, tag push matching `v*`, pull requests, manual dispatch | Native Windows runner (`windows-latest`, MSVC x64 — **not** cross-compiled from Linux, no `zig`, never `DOCS_RS=1`), runs `cargo test --locked`, builds `cargo build --release --locked`, verifies the real IPADIC dictionary was built and embedded (`dict.da` > 5 MB — dummy dictionaries are only ~KB), runs `freedive.exe --version`, packages `freedive.exe` + `README.md` + `LICENSE` + `packaging/QUICKSTART.txt` into **`Freedive-windows10-x64.zip`**, uploads it as an Actions build artifact, and on tag pushes (`v0.1.0`, etc.) publishes it to the public GitHub **Release**. |
| **Local model inference smoke test** (`.github/workflows/model-smoke.yml`) | Push to `arena/**` branches and manual dispatch | On native `windows-latest` MSVC, builds Freedive and runs `freedive.exe model-smoke --brain ... --include-vision` — downloading Qwen, Whisper, Kokoro and Moondream from Hugging Face right on the runner, running real CPU inference, and publishing `SMOKE_SUMMARY.md` + `kokoro-smoke.wav` to the job summary and artifacts. |

### Real Japanese IPADIC dictionary (no `DOCS_RS` shortcuts)

`any-tts`'s `kokoro` feature depends on `lindera` (`2.3.4`, `embed-ipadic` feature, default `compress` feature off — so uncompressed `dict.da` ≈ 7.8 MB and `matrix.mtx` ≈ 1.7 MB are compiled straight into `freedive.exe` via `include_bytes!`). Building `lindera-ipadic` embeds the **full real MeCab IPADIC 2.7.0** dictionary, which is needed for Japanese (`ja`) phonemization in Kokoro.

In CI (and for local source builds) both `.github/workflows/windows.yml` and `model-smoke.yml` pre-download the official UTF-8 source tarball from GitHub (`mecab-ipadic` tag `2.7.0-20250920`), verify its MD5 (`a95c409f12f1023fce8ef91f991ef042`) / SHA-256 (`a7ba9f645ffe7094e56ae1c4a81d100df8fbb1e28bbe1792622e9728e162db3d`), and cache `LINDERA_DICTIONARIES_PATH` — so Lindera's build script compiles the real dictionary locally with zero network surprises and never needs `DOCS_RS`.

---

## Building From Source

### Requirements

- **Windows 10 x64 (1809+ / Windows 10 20H1+ recommended)** with Visual Studio Build Tools or Visual Studio Community with the **MSVC x64 C++ build tools** and Windows 10 SDK.
- **Stable Rust toolchain** for `x86_64-pc-windows-msvc` (all dependencies' minimum supported Rust versions are satisfied by modern stable Rust; CI runs `rustup update stable`).
  Install via <https://rustup.rs>. No `pip`, Python, Ollama, CUDA or GPU is required — inference runs on CPU.

### Pre-seed the real IPADIC tarball (recommended for fast, deterministic builds)

Because `any-tts` (Kokoro Japanese frontend) pulls in `lindera-ipadic` with `embed-ipadic`, Lindera's build script builds a compressed/embedded binary dictionary from `mecab-ipadic-2.7.0-20250920.tar.gz`. Pre-seeding it from GitHub avoids depending on `lindera.dev` at build time (and never use `DOCS_RS=1` — that compiles a tiny **dummy** dictionary with one entry!):

```powershell
# In PowerShell, at the root of this repository:
$env:LINDERA_DICTIONARIES_PATH = "$PWD\.lindera-dicts"
$verDir = Join-Path $env:LINDERA_DICTIONARIES_PATH "2.3.4"
New-Item -ItemType Directory -Force -Path $verDir | Out-Null
$tar = Join-Path $verDir "mecab-ipadic-2.7.0-20250920.tar.gz"
Invoke-WebRequest -Uri "https://github.com/lindera-morphology/mecab-ipadic/archive/refs/tags/2.7.0-20250920.tar.gz" -OutFile $tar

# Sanity check (expected SHA-256 a7ba9f645ffe7094e56ae1c4a81d100df8fbb1e28bbe1792622e9728e162db3d):
(Get-FileHash $tar -Algorithm SHA256).Hash.ToLower()

cargo test --locked
cargo build --release --locked
```

After building once, Lindera caches the built dictionary in `.lindera-dicts\2.3.4\lindera-ipadic\` and embeds those bytes directly into `freedive.exe`, so end-users never need to install Japanese dictionaries separately.

Without `LINDERA_DICTIONARIES_PATH` set, Lindera also builds into Cargo's `OUT_DIR` (or you can let it download from its default URL), or you can set `LINDERA_DICTIONARIES_PATH` to any directory you want cached. **Just never set `DOCS_RS=1` for a binary you intend to use!**

### Cargo features

- **Default (`local-ai`)** → includes `local-brain` (Candle `candle-core`, `candle-nn`, `candle-transformers`, `tokenizers` for Qwen2.5, Whisper and Moondream) plus `any-tts` (`kokoro` feature, default features off — no Hugging Face Hub auto-download library inside `any-tts`, no CUDA/Metal features).
- `cargo build --release --locked` — builds the full release executable at `target\release\freedive.exe`.
- `cargo build --release --no-default-features --locked` — smaller build without neural LLM/STT/TTS models (desktop control, UIA, OCR, hotkeys and instant commands still work; `tts`/`model-smoke` cleanly report that they need a `local-ai` build).
- `Cargo.lock` is committed and used with `--locked` for reproducible builds.

---

## Privacy Summary

- **Audio, OCR, screen captures and AI prompts stay in memory on your PC.** Whisper, Qwen2.5, Kokoro and Moondream all run locally in-process.
- **Network is used only when you explicitly fetch model weights** (`models download`, HUD **Models**/**More AI packs** buttons, or `model-smoke` without `--offline-only`), from fixed `https://huggingface.co/<repo>/resolve/<commit>/...` URLs with SHA-256 verification.
- **Your files, `instructions.txt` preferences, logs and screenshots are plain local files** in the paths listed above — nothing is uploaded to a cloud API.
- **All Freedive code is in this repository under the MIT License.**

---

## Troubleshooting

- **Freedive says a model pack isn't installed** — run `freedive models list` to see folders, then `freedive models download fast` (or `voice`, `bangla`, `brain-fast`...), or import files offline with `freedive models import`.
- **Kokoro TTS fails or sounds wrong for Japanese (`ja`)** — only happens on binaries built with a dummy `DOCS_RS` dictionary. Official release binaries from this repository always embed the full real IPADIC (`dict.da` verified in CI).
- **Whisper doesn't recognize Bangla** — English-only presets (`tiny-en`, `base-en`) cannot transcribe Bangla. Run `freedive models download bangla` (sets `speech_model=multilingual` and `stt_language=bn`) and press `Ctrl+Shift+Space` to speak Bangla.
- **Freedive pauses or stops talking when I touch the mouse** — that's intentional! Physical input takes priority over automation so you are never fighting with your own cursor.
- **Typing fails into Task Manager or an elevated app** — that window runs as Administrator while Freedive runs as your normal user (`asInvoker`). Close and re-open that app without Administrator (do not elevate Freedive for routine use).
