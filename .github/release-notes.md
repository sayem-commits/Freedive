## Freedive v0.1.0 — Local, Offline-Capable Windows 10 AI Agent (Pure Rust)

Download **`Freedive-windows10-x64.zip`**, extract it to a folder you like (e.g. `Documents\Freedive`), and double-click **`freedive.exe`** to open the native Win32 window.

- **100% Rust, in-process neural models** — Qwen2.5 Instruct (GGUF), Whisper, Kokoro-82M and optional Moondream run locally on your CPU via Candle and `any-tts`. **No Python, no Ollama, no browser UI, no cloud AI APIs.**
- **Runs as a normal user** — manifest is `asInvoker` with `uiAccess=false`. Never prompts for Administrator and never elevates itself.
- **Works immediately with zero downloads** — instant built-in commands (`open notepad and type hello world`, `press ctrl+s`, `screenshot`, UIA click by label, WinRT OCR `read screen`, volume, windows, websites) work right after extracting the zip. Real IPADIC Japanese dictionary data is compiled into `freedive.exe` (never a dummy dictionary).
- **Optional local AI model packs, SHA-256 verified** — download directly inside the HUD (**Models** or **More AI packs**) or from Command Prompt with `freedive.exe models download <pack>`. Every file is fetched from Hugging Face at a pinned commit revision and verified against pinned SHA-256 hashes. Offline `freedive.exe models import <folder> --pack <name>` is also supported.
- **Bangla speech recognition** — run `freedive.exe models download bangla` (or use HUD → **More AI packs** → **No**) to install Whisper small multilingual and set `speech_model=multilingual`, `stt_language=bn`. *(Note: Bangla speech recognition is supported via Whisper; spoken replies use Kokoro voices, which do not include Bangla.)*
- **Safety you can trust** — pressing **Esc twice quickly (<1 second)**, clicking the **Stop** button, or typing/saying **"stop"** stops **only the current task**. Esc still passes through to apps, your apps are never closed by Stop, and Freedive itself stays running. Physical mouse movement or typing by you immediately pauses Freedive. Risky actions ask for confirmation.

### Quick commands
```
freedive.exe do "open notepad and type hello world"
freedive.exe models download fast
freedive.exe models download bangla
freedive.exe tts "Hello from Freedive" --out hello.wav
freedive.exe doctor
```

**SHA-256 of `Freedive-windows10-x64.zip`:** `__SHA256_PLACEHOLDER__`

Full setup instructions, offline model import guide, speech configuration, CLI reference and model licenses are in `README.md` (inside the zip and in the repository).
