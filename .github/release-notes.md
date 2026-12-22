## Freedive v0.1.1 — Bangla + English Speech, One-Time Lean Downloads, Lighter Defaults

Download **`Freedive-windows10-x64.zip`**, extract it to a folder you like (e.g. `Documents\Freedive`), and double-click **`freedive.exe`** to open the native Win32 window. *(Builds on `v0.1.0`; `v0.1.0` itself is untouched.)*

### What's new in v0.1.1

- **Speech languages are now explicitly Bangla (`bn`) and English (`en`) — not 99 languages.**
  - On the Bangla+English Whisper model (`speech_model=multilingual`, Whisper small **Q8_0 GGUF**), `stt_language` accepts only:
    - `auto` (default): detects **only Bangla or English** — never jumps into Hindi, Urdu, Chinese, etc.
    - `bn` — Bangla only.
    - `en` — English-only mode on the **exact same bilingual model** (zero extra download).
  - Type **`/bn`**, **`/en`**, or **`/auto`** in the HUD chat box to switch instantly (`/en` is 0 MB on *any* installed Whisper; `/bn` and `/auto` use the bilingual model).
- **No overlapping or surprise gigabyte downloads — pick one of two clear one-time packs:**
  - **Bangla + English pack (`freedive models download` or `default`, ~1.09 GB):**
    - Qwen2.5-**0.5B** fast brain Q4_K_M (~498 MB) — lighter default brain, replacing 1.5B by default.
    - **ONE** `whisper-small` **Q8_0 GGUF** model (`model.gguf` 258.8 MB + config/tokenizer = **261.3 MB total**) for **both Bangla and English** — replaces FP32 Whisper small (969 MB) or weaker `base.en`.
    - Kokoro voice (~332 MB).
  - **English-only pack (`freedive models download english`, ~875 MB):**
    - Qwen2.5-0.5B fast brain (~498 MB).
    - **tiny.en Q8_0 GGUF** ears (**only ~44.2 MB total** including config & tokenizer!) — the smallest/fastest option if you never speak Bangla.
    - Kokoro voice (~332 MB).
  - `all` / `everything` / `balanced` now also resolve to the lean **3-pack** (`voice` + `stt-small-multi` + `brain-fast`) instead of downloading ~5 GB of three Whisper sizes, two brains, and vision!
  - **Opt-in extras only (never pulled by default packs):** Moondream vision (`vision`, ~1.52 GB) and larger Qwen 1.5B brain (`brain-balanced`, ~1.12 GB). Existing installed models (like an already-downloaded 1.5B or `base.en`) are **never deleted**.
- **One-time download, instant reuse:** Verified files have `.verified` markers and are skipped on re-download; `model-smoke` verifies in CI that a second `--offline-only` run downloads **0 bytes**. Re-running `models download` after adding Bangla ears doesn't re-fetch Kokoro or Qwen.
- **Fast on standard Windows builds without special `+avx2` RUSTFLAGS:** Q8 weights load through Candle's GGUF loader with weights dequantized once on an isolated loader thread (`CANDLE_DEQUANTIZE_ALL=1`) into F32 tensors, so inference uses fast BLAS `gemm` SIMD instead of slow scalar quantized dot-product loops, while keeping Qwen's own loader thread-local unaffected.
- **Offline `models import` understands original HF filenames:** A folder containing `whisper-small-q8_0.gguf` (or `model-tiny-en-q80.gguf`) plus matching `config.json` and `tokenizer.json` imports cleanly to `model.gguf` via `freedive models import <folder> --pack multilingual` (or `--pack tiny-en`). Also add `bangla`/`multilingual` alias (`~261 MB`) for just the Bangla+English ears.
- **Strict model-activation hygiene:** Choosing `english` activates `brain=fast`, `speech_model=tiny-en`, `stt_language=en`. Choosing `default` / `multilingual` activates `brain=fast`, `speech_model=multilingual`, `stt_language=auto` (`bangla` sets `stt_language=bn`). `Config::sanitized()` keeps `speech_model` and `stt_language` consistent (`tiny-en` always forces `stt_language=en` so English-only weights never pretend to hear Bangla).

### Honest language & voice limits

- **Hearing (Whisper input):** Bangla and English both work on `multilingual` (Whisper `small` Q8, ~261 MB). `tiny-en` (Whisper `tiny.en` Q8, ~44 MB) and legacy `base-en` are **English-only** — they cannot hear Bangla, and Freedive says so clearly instead of guessing.
- **Speaking (Kokoro output):** Kokoro's included voices speak **English** (US/UK). Kokoro does **not** have a Bangla voice. So Freedive can hear your Bangla commands, run Bangla instant commands (`নোটপ্যাড খোলো`, `ক্যালকুলেটর খোলো`, `স্ক্রিনশট নাও`, `নিচে স্ক্রল করো`, `ভলিউম বাড়াও`), and type Bangla (`type বাংলা ...`), while spoken replies are spoken in English (disable spoken replies anytime with `freedive config set speak_responses false`).

### Safety, privacy and offline design (unchanged, still built in)

- **100% Rust, in-process neural models** — Qwen2.5 Instruct (GGUF), Whisper (GGUF), Kokoro-82M and optional Moondream run locally on your CPU via Candle and `any-tts`. **No Python, no Ollama, no browser UI, no cloud AI APIs.**
- **Runs as a normal user** — manifest is `asInvoker` with `uiAccess=false`. Never prompts for Administrator.
- **Works immediately with zero downloads** — instant commands (English and Bangla desktop commands, Unicode `type বাংলা ভাষায় লেখা যায়`, UIA clicks, WinRT OCR `read screen`, volume, windows, websites) work right after extracting the zip.
- **Safety you can trust** — pressing **Esc twice quickly (<1 second)**, clicking **Stop**, or typing/saying **"stop" / "থামো"** stops **only the current task**. Esc still passes through to apps; your apps and Freedive itself stay open. Physical mouse movement or typing immediately pauses Freedive. Risky actions ask for confirmation.
- **Real IPADIC dictionary embedded** (verified in CI — never dummy `DOCS_RS` data).

### Quick commands

```bat
freedive.exe models download                 rem Bangla + English one-time (~1.09 GB)
freedive.exe models download english         rem English-only one-time (~875 MB, 44 MB ears)
freedive.exe models download multilingual    rem Just the 261 MB Bangla+English Whisper small Q8 ears
freedive.exe config set stt_language bn      rem bn | en | auto (bn/auto need the multilingual model)
freedive.exe do "open notepad and type hello from Freedive"
freedive.exe transcribe speech.wav --language bn --model multilingual
freedive.exe doctor
```

**SHA-256 of `Freedive-windows10-x64.zip`:** `__SHA256_PLACEHOLDER__`

Full setup instructions, offline model import guide, speech configuration and CLI reference are in `README.md` (inside the zip and in the repository).
