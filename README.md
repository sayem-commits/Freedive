# Freedive

**A local, offline-capable Windows 10 voice-and-text computer-control agent — written 100% in Rust.**

No Python. No Ollama. No browser UI, webview or Electron. No cloud AI API keys. Your voice, screen and commands stay on your PC.

[![Download Freedive v0.1.1 for Windows 10 x64](https://img.shields.io/badge/Download-Freedive--windows10--x64.zip-0f766e?style=for-the-badge)](https://github.com/sayem-commits/Freedive/releases/download/v0.1.1/Freedive-windows10-x64.zip)

---

## Download (v0.1.1)

| What | Link |
| --- | --- |
| **Direct download — Windows 10/11 x64 zip (v0.1.1)** | **[`Freedive-windows10-x64.zip`](https://github.com/sayem-commits/Freedive/releases/download/v0.1.1/Freedive-windows10-x64.zip)** |
| Release page (notes + SHA-256 hash) | <https://github.com/sayem-commits/Freedive/releases/tag/v0.1.1> |
| Previous `v0.1.0` release (unchanged) | <https://github.com/sayem-commits/Freedive/releases/tag/v0.1.0> |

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
নোটপ্যাড খোলো
স্ক্রিনশট নাও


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

### Language scope at a glance (Bangla & English — not 99 languages)

- **Listening (`stt_language`):** Freedive only supports **`bn` (Bangla)**, **`en` (English)**, and **`auto`** (auto-detect between Bangla and English — never the other 97 languages!). Any `hi`/`ja`/`es` etc. in an old `config.toml` is sanitized to `auto` (or `en` on an English-only model), and `config set stt_language hi` is refused with a clear message.
- **One-time default pack for Bangla + English (`freedive models download` or `default`, ~1.09 GB):** `Qwen2.5-0.5B` fast brain (~498 MB) + **ONE** `whisper-small` **Q8_0 GGUF** ears model (~261 MB) that handles **both Bangla and English** + Kokoro voice (~332 MB). Switching between Bangla-only (`bn`), English-only (`en`) and bilingual auto (`auto`) on that model costs **0 MB extra download**!
- **Separate lighter English-only option (`freedive models download english`, ~875 MB):** `Qwen2.5-0.5B` fast brain (~498 MB) + tiny English-only **Whisper `tiny.en` Q8 GGUF (~44 MB total)** ears + Kokoro voice (~332 MB). Only ~44 MB of ears for English-only users — **cannot** hear Bangla, and Freedive says so honestly.
- **Spoken replies (`Kokoro` TTS):** Kokoro's bundled voices speak **English** (US/UK) — **Kokoro has no Bangla voice**. Freedive can *hear* Bangla, follow Bangla instant commands (`নোটপ্যাড খোলো`, `ক্যালকুলেটর খোলো`, `স্ক্রিনশট নাও`, `নিচে স্ক্রল করো`, `ভলিউম বাড়াও`), and *type* Bangla (`type বাংলা ভাষায় লেখা যায়`), while speaking replies in English (turn spoken replies off with `freedive config set speak_responses false`).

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

Freedive **only downloads models when you explicitly ask it to** (clicking **Models** or **More AI packs** in the HUD, or running `models download` / `model-smoke`). It never silently pulls gigabytes in the background during your tasks.

All model files come from **Hugging Face at pinned commit revisions** (`https://huggingface.co/<repo>/resolve/<commit>/<path>`) and are checked against **pinned byte sizes and SHA-256 hashes** compiled into `src/models/pins.rs` before a `.verified` marker is written. Partial downloads resume cleanly, and **re-running `models download` skips every file that is already verified** — download once, run offline forever.

### Model packs (exact sizes, language scope and provenance)

| Pack selector | Directory under `models/` | Contents | Total size | Languages heard | Hugging Face source(s) |
| --- | --- | --- | --- | --- | --- |
| `brain-fast` (**default brain**) | `brain-fast` | Qwen2.5-0.5B-Instruct Q4_K_M (`model.gguf` + `tokenizer.json`) | **~498 MB** (`498,431,677` B) | Planning brain (reads text instructions) | `Qwen/Qwen2.5-0.5B-Instruct-GGUF`, `Qwen/Qwen2.5-0.5B-Instruct` |
| `brain-balanced` (opt-in only) | `brain-balanced` | Qwen2.5-1.5B-Instruct Q4_K_M (`model.gguf` + `tokenizer.json`) | ~1.12 GB (`1,124,352,381` B) | Larger optional brain | `Qwen/Qwen2.5-1.5B-Instruct-GGUF`, `Qwen/Qwen2.5-1.5B-Instruct` |
| `multilingual` / `bangla` / `stt-small-multi` (**default Bangla+English ears**) | `stt-small-multi` | Whisper `small` **Q8_0 GGUF** (`model.gguf` saved from `whisper-small-q8_0.gguf` + `config.json` & `tokenizer.json` from `openai/whisper-small`) | **~261 MB** (`261,264,033` B) | **Bangla (`bn`) AND English (`en`)** (`bn`, `en`, or `auto` between them) | `oxide-lab/whisper-small-GGUF` (GGUF weights) + `openai/whisper-small` (config & tokenizer) |
| `tiny-en` / `stt-tiny-en` (**English-only light option**) | `stt-tiny-en` | Whisper `tiny.en` **Q8_0 GGUF** (`model.gguf` saved from `model-tiny-en-q80.gguf` + `config.json` & `tokenizer.json` from `openai/whisper-tiny.en`) | **~44 MB** (`44,248,832` B — only ~42 MB GGUF!) | **English only** (cannot hear Bangla) | `lmz/candle-whisper` (Candle `model.` Q8_0 GGUF) + `openai/whisper-tiny.en` (config & tokenizer) |
| `base-en` / `stt-base-en` (**legacy only, never default**) | `stt-base-en` | Whisper `base.en` FP32 `model.safetensors` + `config.json` + `tokenizer.json` | ~293 MB | English only | `openai/whisper-base.en` |
| `voice` / `tts` / `tts-kokoro` | `tts-kokoro` | Kokoro-82M `kokoro-v1_0.pth` (327 MB PyTorch checkpoint) + `config.json` + **10 English voice packs** (`voices/<id>.pt`) | ~332 MB (`332,448,768` B) | **English spoken voices only** (`en` US / `en-gb` UK) | `hexgrad/Kokoro-82M` |
| `vision` (**opt-in only**) | `vision-moondream` | Moondream 2 Q4_0 GGUF (`model.gguf` + `tokenizer.json`) | ~1.52 GB (`1,515,855,084` B) | Image descriptions (`describe screen`) | `santiagomed/candle-moondream` |

> **Why `whisper-small` Q8_0 instead of `tiny` or `base` for Bangla?** Multilingual `tiny` has Bangla error rates around ~74% WER, `base` around ~46%, while `small` is around **~18%** (OpenAI benchmark figures cited by Bangla speech benchmarks) — so we keep `small` for Bangla accuracy, shrink its download **3.7×** from **969.5 MB FP32 down to 261.3 MB Q8_0 GGUF**, and keep `tiny.en` (~44 MB) only for the optional **English-only** pack!

### Combined selectors (non-overlapping by construction)

`freedive models download <selector>` (and offline `models import` with `--pack <selector>`) accepts:

- **`default`** (also plain `freedive models download` with no selector, plus aliases `bangla+english` / `bilingual` / `recommended`): **Bangla + English one-time pack, ~1.09 GB (`1,092,144,478` bytes)** = `tts-kokoro` + `stt-small-multi` (`~261 MB` Whisper small Q8) + `brain-fast` (`~498 MB` Qwen 0.5B). Activates `brain=fast`, `speech_model=multilingual`, `stt_language=auto`.
- **`english`** (aliases `english-only`, `en`, `fast`, `lite`): **English-only one-time pack, ~875 MB (`875,129,277` bytes)** = `tts-kokoro` + `stt-tiny-en` (`~44 MB` tiny English Q8) + `brain-fast`. Activates `brain=fast`, `speech_model=tiny-en`, `stt_language=en`.
- **`multilingual`** (aliases `multi`, `small-multi`): **just the ~261 MB Bangla+English Whisper ears** (`stt-small-multi`) and sets `speech_model=multilingual`, `stt_language=auto` — perfect to upgrade after trying `english`! Your 0.5B brain and Kokoro voice are **not** re-downloaded.
- **`bangla`** (aliases `bn`, `bengali`, `bangladeshi`): downloads just `stt-small-multi` (~261 MB) and sets `speech_model=multilingual` with `stt_language=bn` (Bangla-only). Use `config set stt_language auto` or `/auto` to hear both.
- **`all` / `everything` / `balanced`**: **also map to the lean default ~1.09 GB Bangla+English 3-pack** — deliberately NOT ~5 GB of overlapping Whisper models, two brains and vision!
- **`vision`**: downloads only Moondream (`~1.52 GB`, opt-in) and enables `vision_enabled = true`.
- **`brain-fast`**, **`brain-balanced`**, **`voice`**, **`tiny-en`**, **`base-en`**, **`brain`/`llm`** (configured brain size), **`ears`/`stt`** (configured STT pack): install only that one pack.

**Never deleted:** Switching presets or downloading the default packs **never deletes** models already on disk (e.g. if you downloaded `brain-balanced` 1.5B earlier it stays in `%LOCALAPPDATA%\Freedive\models\brain-balanced\`; it simply isn't used until `brain=balanced` is selected — set with `freedive config set brain balanced`).

**Auto-activation & sanitization:** After `models download <selector>` (or offline `import` with `--pack`), Freedive activates the matching presets and saves `config.toml` (`Config::sanitized()` guarantees `speech_model` is one of `multilingual` / `tiny-en` / legacy `base-en` and that `stt_language` is consistent — on `tiny-en`/`base-en` it is always `en` because those models only have English weights; on `multilingual` it is `bn`, `en`, or `auto`).

### In the HUD (Windows window)

- Click **Models**:
  - **Yes** → Bangla + English one-time pack (~**1.09 GB**, `brain-fast` + `stt-small-multi` + `tts-kokoro`).
  - **No** → English-only one-time pack (~**875 MB**, `brain-fast` + `tiny-en` ~44 MB ears + `tts-kokoro`).
  - **Cancel** → close dialog.
- Click **More AI packs** (optional extras — not needed for normal Bangla+English use):
  - **Yes** → optional Moondream vision (~**1.52 GB**) for `"describe screen"`.
  - **No** → Bangla+English Whisper ears (~**261 MB**) only — one `whisper-small` Q8 model for both languages, upgrading cleanly from the tiny English-only ears without touching brain or voice.
  - **Cancel** → close.
- While the HUD is open, type these short slash commands into the chat input and press Enter/Send:
  - `/bn` — Bangla-only listening on the bilingual model (**0 MB extra** if bilingual ears are installed; otherwise tells you the one ~261 MB command to get them).
  - `/en` — English-only listening (`stt_language=en`) on **whatever Whisper model you already have installed** — **0 MB download in every case** (works on `tiny-en` AND on `multilingual`).
  - `/auto` — auto-detect between Bangla and English on the bilingual model (`0 MB` extra when bilingual ears are installed).

### CLI model management

```bat
freedive models list                            rem see every pack, size, exact folder & install status
freedive models download                        rem ONE-TIME default Bangla+English pack (~1.09 GB, 0.5B brain + small Q8 ears + voice)
freedive models download english                rem ONE-TIME English-only pack (~875 MB, tiny.en Q8 ears are only ~44 MB!)
freedive models download multilingual           rem Just the 261 MB Bangla+English ears (useful to upgrade from English-only later)
freedive models download bangla                 rem 261 MB ears + force Bangla mode (stt_language=bn)
freedive models download brain-fast             rem Just the 0.5B Qwen brain (~498 MB)
freedive models download brain-balanced         rem Optional bigger 1.5B Qwen brain (~1.12 GB, opt-in only)
freedive models download vision                 rem Optional Moondream local vision (~1.52 GB, opt-in only)
freedive models verify voice                    rem re-check SHA-256 hashes on disk against compiled pins
freedive models verify default
freedive doctor                                 rem read-only status of models, config & language settings
```

### Offline install (`models import`) — for PCs without internet

Download or copy the model files on another machine and move the folder (USB stick, LAN share, etc.) to the offline PC. Freedive never needs internet for offline import!

```bat
freedive models import D:\models\kokoro --pack voice
freedive models import D:\models\whisper-small-hf --pack multilingual
freedive models import D:\models	iny-en-hf --pack tiny-en
freedive models import D:\models\qwen05b --pack brain-fast
freedive models import D:\models\qwen15b --pack brain-balanced
freedive models import D:\models\moondream --pack vision
```

You can also **omit `--pack`** to auto-detect model bundles in a folder:

```bat
freedive models import D:\my-models-collection
```

**Original Hugging Face filenames are understood automatically.** Because our Whisper GGUF bundles save the remote weight file as local `model.gguf`, `import_local_files` explicitly searches for **both** `spec.remote` (`whisper-small-q8_0.gguf` or `model-tiny-en-q80.gguf`) **and** `spec.local_rel` (`model.gguf`), prefers candidates with the exact expected byte size, verifies file magic (e.g. `GGUF` header, `{` safetensors header), and then copies them into `<pack-dir>/model.gguf`:

So a folder containing files downloaded directly from Hugging Face works without renaming:

- `whisper-small-hf\whisper-small-q8_0.gguf` (from `oxide-lab/whisper-small-GGUF`, root file — not `whisper.cpp/`) + `config.json` + `tokenizer.json` (from `openai/whisper-small`) → imported to `stt-small-multi\model.gguf` + JSON files via `freedive models import whisper-small-hf --pack multilingual`.
- `tiny-en-hf\model-tiny-en-q80.gguf` (from `lmz/candle-whisper`) + `config.json` + `tokenizer.json` (from `openai/whisper-tiny.en`) → imported to `stt-tiny-en\model.gguf` + JSON files via `freedive models import tiny-en-hf --pack tiny-en`.

Accepted folder layouts (both work):

1. **Flat files for one pack** directly in `<folder>` (plus `voices/<id>.pt` flat or inside `voices/` for voice).
2. **Files nested inside a subfolder matching the pack directory name** (pass `--pack`) — e.g. `<folder>/stt-small-multi/model.gguf` when importing from `<folder>` with `--pack multilingual` (looks inside `<folder>`, `<folder>/<dir_name>/`, and `<folder>/<bundle_id>/`). Without `--pack`, auto-detect scans `<folder>` directly.

Offline import rules that protect you from broken half-installs:

- Freedive **pre-validates every required file before copying anything** (presence + format signature check). If any file is missing or fails format validation, import fails with a clear message and leaves **no partial files** behind.
- Freedive **never fakes a `.verified` SHA-256 marker**. Imported files are placed into `models/<dir_name>/...`. Offline loading uses exact byte-size + magic check (`file_ready`), so imported models run offline right away. Whenever you want full SHA-256 confirmation (or are online), run `freedive models verify <pack>` or `freedive models verify all` against compiled pins.

### Model licenses (models belong to their authors)

Freedive's own source code in this repo is MIT licensed (`LICENSE`). Downloaded model weights and bundled test assets carry their own open-source licenses from their upstream authors:

- **Qwen2.5-Instruct (0.5B & 1.5B):** Apache-2.0 (`Qwen` organization on Hugging Face).
- **Whisper (`tiny.en`, `small` — including legacy `base.en`):** MIT (`openai` on Hugging Face — OpenAI's Whisper, MIT license).
  - The Q8_0 GGUF conversions of those weights (`oxide-lab/whisper-small-GGUF` `whisper-small-q8_0.gguf`, and `lmz/candle-whisper` `model-tiny-en-q80.gguf`, which use Candle's `model.` tensor naming and are loaded via `candle_transformers::models::whisper::quantized_model`) are MIT-derived quantizations of `openai/whisper-small` and `openai/whisper-tiny.en`. Config and tokenizer files come directly from `openai/whisper-small` and `openai/whisper-tiny.en` at pinned commits (`src/models/pins.rs`) so special tokens and mel bins always match.
  - Only **2 language tags** (`<|bn|>` and `<|en|>`) are ever used or detected from multilingual Whisper in Freedive, and all other language-tag tokens are masked from output so speech recognition stays strictly in Bangla/English scope.
- **Kokoro-82M:** Apache-2.0 (`hexgrad/Kokoro-82M` — official PyTorch `kokoro-v1_0.pth` checkpoint + 10 English `.pt` voices loaded natively by `any-tts`).
- **Moondream 2 (`santiagomed/candle-moondream` Q4_0 GGUF, optional):** conversion of Moondream 2 (`vikhyat/moondream2`, Apache-2.0); check upstream terms before commercial redistribution.
- **Bundled Bangla smoke-test recording (`assets/bangla_smoke.wav`, 92,878 bytes, Apache-2.0):** `test/test.wav` from [`shhossain/BanglaSpeech2Text`](https://github.com/shhossain/BanglaSpeech2Text/tree/f27767e6232f4cacb649df8599b844d2b03e3d77) (commit `f27767e6232f4cacb649df8599b844d2b03e3d77`, upstream license Apache-2.0; reference transcript from upstream `test/test.py` `TEST_WAV_TEXT`: `চলে যেতে বাধ্য আমি`). Embedded into the binary via `include_bytes!` only so `model-smoke` can verify real Bangla transcription offline. See `assets/NOTICE.txt`.

---

## Speech Input (Whisper) — Bangla & English, with an English-only mode

Freedive's speech recognition is built and configured specifically around **Bangla and English**:

| `speech_model` value in `config set speech_model` | Canonical stored value | Local folder (`models/...`) | File size (whole bundle) | Supported `stt_language` |
| --- | --- | --- | --- | --- |
| `multilingual` (aliases `multi`, `small`, `small-multi`, `bangla`, `bn` — `bangla` also forces `bn` mode) | `multilingual` | `stt-small-multi` | **~261 MB** (`whisper-small` **Q8_0 GGUF** `model.gguf` + config + tokenizer) | `bn`, `en`, `auto` (**all three work on the same weights**) |
| `tiny-en` (aliases `tiny`, `tiny.en`, or convenience `english-only` / `english` / `en-only`) | `tiny-en` | `stt-tiny-en` | **~44 MB** (`tiny.en` **Q8_0 GGUF** `model.gguf` + config + tokenizer) | `en` only (English-only mode preset) |
| `base-en` (legacy FP32 — kept only so old installs don't break; never default) | `base-en` | `stt-base-en` | ~293 MB (`model.safetensors`) | `en` only |

New installs default to: **`brain = "fast"` (Qwen 0.5B), `speech_model = "multilingual"` (Whisper small Q8), `stt_language = "auto"`, `vision_enabled = false`.** (If weights aren't downloaded yet, non-instant tasks tell you the single command to fetch them — nothing downloads in secret.)

### Why `multilingual` (`whisper-small` Q8_0) is accurate on Bangla and stays light

- OpenAI's `whisper-small` is a real **multilingual** model (`vocab_size = 51865`, `num_mel_bins = 80`, which includes `<|bn|>` at its language slot). Contrast that with **`tiny.en` (`vocab_size = 51864`)** which is English-only and literally has no `<|bn|>` token.
- Our `model.gguf` for `stt-small-multi` is **Q8_0 quantized** (`258,781,600` bytes) instead of FP32 `model.safetensors` (`~969 MB`) — **261.3 MB total** including config and tokenizer, down from ~969 MB (~73% smaller download!), with Q8_0 quantization preserving near-FP32 accuracy (unlike aggressive tiny/tiny-multilingual quantization which damages Bangla).
- Candle's `quantized_model::Whisper` runs the network on CPU via GGUF weights loaded by `candle_transformers::quantized_var_builder`.

### Speed on standard Windows builds (no special `+avx2` RUSTFLAGS needed)

Candle's quantized `QMatMul` kernels can be slow on CPUs when the binary is compiled for generic `x86-64` (without `-C target-feature=+avx2` for `vec_dot` unrolled kernels). Instead of forcing rare CPU-specific compiler flags, Freedive loads the compact Q8_0 GGUF file **once at model-load time on a dedicated temporary loader thread** with `CANDLE_DEQUANTIZE_ALL=1` (Candle's `QMatMul` reads that `thread_local` on first use in that thread and keeps Q8→F32 dequantized `Tensor` linear weights). Result:

- **Download size stays small:** ~261 MB on disk / downloaded from Hugging Face.
- **Inference runs through fast BLAS `gemm` on F32 weights** (Candle's `gemm` crate does runtime CPU feature detection — AVX2/FMA or SSE2 — on standard Windows builds, without requiring `RUSTFLAGS`).
- **RAM stays reasonable and clean for Qwen too:** Whisper small dequantized is ~960 MB in RAM while active (normal for FP32 `small`), and doing it on an isolated loader thread leaves `thread_local!` on the agent thread untouched so Qwen's own GGUF stays quantized in RAM (~0.5B = ~0.6 GB RAM)!

### Three language modes — all on ONE downloaded model

Once the ~261 MB `stt-small-multi` pack is installed (part of `models download` default), you switch modes for **0 bytes**:

```bat
rem Bangla + English auto-detect (default) — scores ONLY <|bn|> vs <|en|>:
freedive config set stt_language auto

rem Force Bangla only (pushes <|bn|> directly):
freedive config set stt_language bn

rem English-only mode on the bilingual model (pushes <|en|> directly — 0 MB extra download!):
freedive config set stt_language en
```

Or inside the HUD window type `/bn`, `/en` or `/auto` in the message box. `/en` also works with zero downloads when `tiny-en` is installed.

How it enforces Bangla/English scope:
1. If you choose `bn`, the decoder prompt is `<|startoftranscript|> <|bn|> <|transcribe|> <|notimestamps|>`. For `en` it is `<|en|>` in the language slot.
2. For `auto`, `detect_language_token` runs one fast prefill on `[<|startoftranscript|>]` and compares logits **only** of `<|en|>` and `<|bn|>` — it never picks Hindi (`<|hi|>`), Arabic, Chinese, etc., even if background noise confuses the model!
3. During greedy decoding (`temperature = 0.0`, mild repeat penalty `1.1` against loops, `max_tokens` bounded), `suppress_mask` suppresses Whisper's non-language config tokens, `NO_SPEECH_TOKENS`, `sot`/`transcribe` prompt tokens, **and every language-tag token** — so the model cannot suddenly switch scripts mid-utterance.

### English-only mode (`tiny-en` ~44 MB) — honest limits

For users who only speak English and want the lightest, fastest ears (~44 MB download instead of ~261 MB, tiny RAM):

```bat
rem Downloads brain-fast (0.5B) + tiny-en (~44 MB) + voice (~332 MB) = ~875 MB total and activates it:
freedive models download english

rem Or if the 44 MB ears are already on disk (e.g. imported offline):
freedive config set speech_model tiny-en
```

When `speech_model` is `tiny-en`:
- `stt_language` is always `"en"` (`Config::sanitized()` enforces this, and `set_key` explains why if you try `bn` while on `tiny-en`).
- `freedive transcribe file.wav --model tiny-en --language bn` fails cleanly with a message telling you to use `--model multilingual` (and `models download multilingual` gets you the 261 MB ears).
- Switching later from `tiny-en` to Bangla support only downloads the ~261 MB `stt-small-multi` pack (`freedive models download multilingual`) — it never re-downloads your ~498 MB brain or ~332 MB Kokoro voice! Conversely, switching from `multilingual` to `tiny-en` keeps `stt-small-multi` on disk so switching back later needs 0 MB.

### Transcribing a `.wav` file from the command line

```bat
freedive transcribe english-speech.wav --model tiny-en --language en
freedive transcribe bangla-speech.wav --model multilingual --language bn
freedive transcribe mixed-audio.wav --model multilingual --language auto
```

`transcribe` decodes your `.wav` to mono PCM, resamples to 16 kHz on CPU, runs Whisper locally via Candle (30-second chunks for long files), and prints the transcript. Only `--language bn|en|auto` are accepted.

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
| `transcribe <file.wav>` | Transcribe WAV with Whisper on CPU (Bangla + English models). | `--language bn\|en\|auto`, `--model multilingual\|tiny-en\|base-en` |
| `doctor` | Read-only diagnostics: OS, features, paths, permission manifest, model presence, config summary, audio. | `freedive doctor` |
| `models list` | List all packs, folder paths, sizes and install status. | `freedive models list` |
| `models download [selector]` | Download SHA-256-pinned packs once from Hugging Face (`default` Bangla+English ~1.09 GB default). | `english` (~875 MB with ~44 MB tiny.en ears), `multilingual` (~261 MB ears), `bangla`, `voice`, `brain-fast`, `brain-balanced` (opt-in), `base-en` (legacy), `vision` (opt-in ~1.52 GB); `all`/`balanced` also give the lean 3-pack |
| `models import <folder> [--pack <sel>]` | Offline model import (flat or nested layout; pre-validated, never forges `.verified`). | `freedive models import D:\kokoro --pack voice` (omit `--pack` for auto-detect) |
| `models verify [selector]` | Re-check SHA-256 hashes against compiled pins (`all` default). | `freedive models verify voice` |
| `config show\|get\|set\|path` | View/change settings in `config.toml`. | `freedive config set speech_model bangla` |
| `remember <note...>` | Save a preference/fact permanently into `instructions.txt`. | `freedive remember "call my main browser Chrome"` |
| `model-smoke` | Download HF packs once (unless `--offline-only`) and run **real local CPU inference checks** for Kokoro TTS → Whisper Q8 (English + real Bangla on default bilingual model; or English on `tiny-en` with `--stt-mode tiny-en-only`) and Qwen JSON planning; Moondream only with `--include-vision`. Writes `SMOKE_SUMMARY.md` and test WAV. | `--brain fast\|balanced` (default `fast`), `--stt-mode bilingual\|tiny-en-only` (default `bilingual`), `--include-vision` (opt-in Moondream), `--offline-only` (forbids all downloads), `--work-dir <path>` |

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
rem Default: download missing files of ONE non-overlapping Bangla+English pack
rem (Whisper small Q8 ~261 MB + Qwen 0.5B ~498 MB + Kokoro ~332 MB ≈ 1.09 GB) and run real inference:
freedive model-smoke --work-dir D:\fd-smoke

rem English-only tiny.en Q8 (~44 MB ears) + Qwen 0.5B + Kokoro — proves the English-only mode path:
freedive model-smoke --stt-mode tiny-en-only --work-dir D:\fd-smoke-en

rem Re-run inference on ALREADY downloaded models with ZERO network/downloads allowed:
freedive model-smoke --offline-only --work-dir D:\fd-smoke-again

rem Opt-in Moondream vision too (~1.52 GB extra — NEVER downloaded unless you pass --include-vision):
freedive model-smoke --include-vision --work-dir D:\fd-smoke-vis
```

What `model-smoke` checks and verifies:

1. **Exact, non-overlapping bundles:** Downloads missing bundles from Hugging Face at pinned commits in `src/models/pins.rs` and verifies SHA-256 hashes. Default `--stt-mode bilingual` uses **only** `stt_bundle(SmallMulti)` (`model.gguf` Q8 + `config.json` + `tokenizer.json`), `brain_bundle(BrainPreset::Fast)` (when `--brain fast`, default), and `voice_bundle()` — it **never** downloads `tiny-en` alongside `small`, never pulls `base-en` or `1.5B` by default, and **only** adds `vision_bundle()` when `--include-vision` is explicitly passed. With `--offline-only` it refuses any download and succeeds only if everything is already installed locally.
2. **Kokoro TTS:** synthesizes `"Hello from Freedive. The local brain and voice models are working."` with English voice `af_heart` on CPU, asserts non-silent audio (`peak >= 0.01`, duration >= 0.5s), and writes `kokoro-smoke.wav`.
3. **Whisper Q8 English on Kokoro's WAV:** decodes the WAV back to mono, resamples to 16 kHz, and transcribes it with the selected Q8 GGUF Whisper on CPU — checking with forced `stt_language=en` (requires >= 60% of reference words matched) AND with `auto` (`>= 50%` words matched and zero Bengali-script characters hallucinated on English speech).
4. **Whisper Q8 real Bangla speech (default `bilingual` mode only):** loads the bundled real Bengali voice recording `assets/bangla_smoke.wav` (2.90s @ 16 kHz mono, Apache-2.0 `shhossain/BanglaSpeech2Text`, reference `চলে যেতে বাধ্য আমি`), and transcribes it twice: forced `bn` and `auto` — requiring Bengali Unicode characters (`U+0980..U+09FF`) in BOTH outputs and reference-word overlap on forced `bn` (`bn` must produce >= 6 Bangla characters and >= 1 matched reference word; `auto` must produce >= 6 Bangla characters proving it chose Bangla between English and Bangla!). In `--stt-mode tiny-en-only`, Bangla is intentionally **not** tested because `tiny.en` is English-only by design.
5. **Qwen2.5 local brain:** loads the GGUF weights with Candle (`quantized_qwen2`) on CPU (`QwenBrain` in `src/brain/qwen.rs`), runs a planning prompt for `"Open Notepad and type hello world"`, parses the model's JSON into real `Action` values, and requires a sensible action (`Open`/`Click`/`Done`).
6. **Moondream vision (only with `--include-vision`):** generates a synthetic red image with a blue square in the center and runs `MoondreamVision` on CPU, printing its description.
7. Writes `SMOKE_SUMMARY.md` (timings, transcripts, overlap counts, Qwen JSON) into `--work-dir` and exits `0` only if all selected checks pass.

### GitHub Actions workflows in this repo

| Workflow | Trigger | What it runs |
| --- | --- | --- |
| **Windows 10 build & release** (`.github/workflows/windows.yml`) | Push to any branch, tag push matching `v*`, pull requests, manual dispatch | Native Windows runner (`windows-latest`, MSVC x64 — **not** cross-compiled from Linux, no `zig`, never `DOCS_RS=1`), runs `cargo test --locked`, builds `cargo build --release --locked`, verifies the real IPADIC dictionary was built and embedded (`dict.da` > 5 MB — dummy dictionaries are only ~KB), runs `freedive.exe --version`, packages `freedive.exe` + `README.md` + `LICENSE` + `packaging/QUICKSTART.txt` into **`Freedive-windows10-x64.zip`**, uploads it as an Actions build artifact, and on tag pushes (`v0.1.0`, etc.) publishes it to the public GitHub **Release**. |
| **Local model inference smoke test** (`.github/workflows/model-smoke.yml`) | Push to `arena/**` branches and manual dispatch (`brain`, `include_vision` default **false** opt-in, `stt_mode` default `bilingual`) | On native `windows-latest` MSVC, builds Freedive (`--release --locked`) and runs a matrix of two jobs in parallel with separate `FREEDIVE_HOME` folders: `bilingual` (`whisper-small` Q8 ~261 MB, Qwen 0.5B, Kokoro — tests English + real Bangla speech) and `tiny-en-only` (`tiny.en` Q8 ~44 MB ears, Qwen 0.5B, Kokoro — tests English-only mode). Each job then runs a **second process with `--offline-only`** to prove **re-running after the first download needs ZERO network downloads**, and uploads `SMOKE_SUMMARY.md` reports and test WAVs. Moondream (~1.52 GB) is only downloaded if manually dispatched with `include_vision = true`. |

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

- **Freedive says a model pack isn't installed** — run `freedive models list` to see folders and sizes, then `freedive models download` (one-time Bangla+English ~1.09 GB) or `freedive models download english` (~875 MB with ~44 MB ears) or just `freedive models download multilingual` (261 MB ears only) or `voice` / `brain-fast` — or import files offline with `freedive models import`.
- **Kokoro TTS fails or sounds wrong for Japanese (`ja`)** — only happens on binaries built with a dummy `DOCS_RS` dictionary. Official release binaries from this repository always embed the full real IPADIC (`dict.da` verified in CI).
- **Whisper doesn't recognize Bangla** — English-only models (`tiny-en` ~44 MB, or legacy `base-en`) physically cannot transcribe Bangla. Run `freedive models download multilingual` (downloads only the ~261 MB `whisper-small` Q8 Bangla+English ears without touching brain/voice) and make sure `freedive config set speech_model multilingual` and `freedive config set stt_language bn` (Bangla only) or `stt_language auto` (Bangla or English) are set, then press `Ctrl+Shift+Space` and speak Bangla.
- **Freedive pauses or stops talking when I touch the mouse** — that's intentional! Physical input takes priority over automation so you are never fighting with your own cursor.
- **Typing fails into Task Manager or an elevated app** — that window runs as Administrator while Freedive runs as your normal user (`asInvoker`). Close and re-open that app without Administrator (do not elevate Freedive for routine use).
