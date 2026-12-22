//! Freedive CLI entry point — `freedive.exe` on Windows 10 (pure Rust, no Python, no Ollama, no cloud AI).

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Result};
#[cfg(feature = "local-brain")]
use anyhow::Context;
use clap::{Parser, Subcommand};

use freedive::agent::{Agent, TaskOptions};
#[cfg(feature = "local-brain")]
use freedive::brain::{Brain, BrainRequest};
#[cfg(feature = "local-brain")]
use freedive::brain::parse_brain_decision;
use freedive::cancel::CancelToken;
use freedive::commands::executor::ActionExecutor;
use freedive::commands::Action;
use freedive::desktop::{DesktopBackend, MouseButton, ScrollDirection, SimulatedDesktop};
use freedive::event::{AgentEvent, EventBus};
use freedive::models::catalog::{
    brain_bundle, human_bytes, stt_bundle, vision_bundle, voice_bundle, BrainPreset, ModelBundle,
    SttPreset,
};
use freedive::models::downloader::{
    bundle_ready, download_bundles, import_local_files, sha256_file_cancellable,
};
use freedive::models::resolve_bundle_selector;
use freedive::overlay::{OverlaySink, NullOverlay};
use freedive::paths::Paths;
use freedive::speech::{SpeechBridge, SpeechManager};
use freedive::Config;

#[derive(Parser, Debug)]
#[command(
    name = "freedive",
    version,
    about = "Freedive — local, offline-capable voice & command computer control for Windows 10 (pure Rust, Candle, Whisper, Kokoro, Moondream)",
    long_about = "Freedive is a standalone Windows 10 desktop agent written 100% in Rust.\n\
                  All AI models (Qwen2.5 Instruct, Whisper, Kokoro-82M, Moondream) run locally inside freedive.exe on your CPU.\n\
                  No Python, no Ollama, no ChatGPT app, no cloud API keys.\n\n\
                  On Windows 10, running `freedive` with no arguments opens the native desktop HUD.\n\
                  Instant commands (open apps, click, type, press keys, screenshots, volume, etc.) work immediately without downloading models."
)]
struct Cli {
    /// Run against an in-memory simulated desktop and print SIMULATED (never touches real mouse/keyboard on any OS).
    #[arg(long, global = true)]
    simulate: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Open the Freedive HUD (Windows 10) or an interactive terminal loop (`--headless`).
    Run {
        /// Use terminal interactive loop instead of native Win32 HUD.
        #[arg(long)]
        headless: bool,
    },
    /// Run a high-level goal (e.g. `freedive do "open notepad and type hello"`).
    #[command(alias = "task", alias = "exec", alias = "goal")]
    Do {
        /// What you want Freedive to do.
        #[arg(required = true, num_args = 1..)]
        goal: Vec<String>,
        /// Automatically confirm risky actions for this run (off by default).
        #[arg(long, short = 'y')]
        yes: bool,
        /// Force using the local Qwen neural brain instead of the instant command parser.
        #[arg(long)]
        no_instant: bool,
        /// Speak the final summary aloud with Kokoro.
        #[arg(long)]
        speak: bool,
    },
    /// Open an application, file, folder, website, or URL by name.
    Open { target: String },
    /// Focus a window by title or app name.
    Focus { window: String },
    /// Close a specific window by title (only if YOU explicitly run this — Stop NEVER calls this).
    Close {
        /// Window title/name; omit to close only the current foreground window (never used by Stop).
        #[arg(long)]
        window: Option<String>,
    },
    /// Click coordinates, a named UI control, or text on screen.
    Click {
        /// X pixel coordinate (requires --y).
        #[arg(long)]
        x: Option<i32>,
        /// Y pixel coordinate (requires --x).
        #[arg(long)]
        y: Option<i32>,
        /// Accessible button/control label to click (UIA / OCR).
        #[arg(long)]
        target: Option<String>,
        /// Button: left, right, middle.
        #[arg(long, default_value = "left")]
        button: String,
        /// Click count (1 or 2).
        #[arg(long, default_value_t = 1)]
        count: u32,
    },
    /// Type text via SendInput (supports Unicode, including Bangla).
    Type {
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
        /// Focus this label first if given.
        #[arg(long)]
        label: Option<String>,
    },
    /// Press a key combination, e.g. `freedive key ctrl+s` or `freedive key alt+f4`.
    Key { combo: String },
    /// Scroll the mouse wheel up, down, left, or right.
    Scroll {
        #[arg(default_value = "down")]
        direction: String,
        #[arg(long, short = 'n', default_value_t = 3)]
        amount: i32,
    },
    /// Capture a screenshot (GDI on Windows) and optionally run WinRT OCR on it.
    Screenshot {
        /// Output PNG file path.
        #[arg(long, short = 'o')]
        out: Option<PathBuf>,
        /// Also run OCR on the screenshot (Windows 10).
        #[arg(long)]
        ocr: bool,
    },
    /// Synthesize speech locally with Kokoro-82M to a WAV file.
    Tts {
        /// Text to speak.
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
        /// Output WAV file path.
        #[arg(long, short = 'o')]
        out: PathBuf,
        /// Voice id (af_heart, bf_emma, am_michael, etc.).
        #[arg(long)]
        voice: Option<String>,
        /// Speed multiplier (0.5 to 2.0).
        #[arg(long, default_value_t = 1.05)]
        speed: f32,
    },
    /// Transcribe a WAV file locally with Whisper (Bangla and English on the default multilingual model).
    Transcribe {
        /// Path to a `.wav` file.
        file: PathBuf,
        /// Language: `bn` (Bangla), `en` (English only), or `auto` (detect only between Bangla and English).
        #[arg(long)]
        language: Option<String>,
        /// Model preset: multilingual (Bangla + English, default), tiny-en (English-only ~44 MB), or legacy base-en.
        #[arg(long)]
        model: Option<String>,
    },
    /// Print system, permission, model, and hardware diagnostics (safe, read-only).
    Doctor,
    /// Manage model packs (download from Hugging Face at pinned commits, list, import offline).
    Models {
        #[command(subcommand)]
        sub: ModelsSub,
    },
    /// Read or write Freedive settings in `config.toml`.
    Config {
        #[command(subcommand)]
        sub: ConfigSub,
    },
    /// Remember a fact or preference permanently (`instructions.txt` added to AI context).
    Remember {
        #[arg(required = true, num_args = 1..)]
        note: Vec<String>,
    },
    /// Download neural model bundles from Hugging Face and run real offline inference checks.
    ModelSmoke {
        /// Brain preset to test: `fast` (0.5B, default) or `balanced` (1.5B).
        #[arg(long, default_value = "fast")]
        brain: String,
        /// Also download models if missing (default true for this command; use `--offline-only` to forbid).
        #[arg(long)]
        offline_only: bool,
        /// Directory to write test artifacts (Kokoro WAV, transcripts) into.
        #[arg(long)]
        work_dir: Option<PathBuf>,
        /// Also download and run the optional Moondream vision model on a test image.
        #[arg(long)]
        include_vision: bool,
        /// STT preset to verify: `bilingual` (Whisper small Q8 ~261 MB, tests English + real Bangla) or `tiny-en-only` (~44 MB English-only).
        #[arg(long, default_value = "bilingual")]
        stt_mode: String,
    },
}

#[derive(Subcommand, Debug)]
enum ModelsSub {
    /// List available model packs, sizes, and installation status.
    List,
    /// Download models from Hugging Face once (`default` Bangla+English ~1.09 GB, `english` ~875 MB, `ears`, `voice`, `vision`).
    Download {
        #[arg(default_value = "default")]
        selector: String,
    },
    /// Import model files from a local folder without internet access.
    Import {
        /// Folder containing the model files (flat or inside subfolders like `voices/`).
        folder: PathBuf,
        /// Pack selector (e.g. `default`, `voice`, `brain-fast`, `brain-balanced`, `multilingual`/`bangla`, `tiny-en`, `vision`, or a bundle dir name).
        #[arg(long)]
        pack: Option<String>,
    },
    /// Verify SHA-256 hashes of installed files against pinned Hugging Face hashes (can take ~10s per GB).
    Verify {
        #[arg(default_value = "default")]
        selector: String,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigSub {
    /// Show all settings as TOML.
    Show,
    /// Print one setting value.
    Get { key: String },
    /// Set and save a setting (`brain`, `speed`, `voice`, `speech_model`, `stt_language`, `hotkey_combo`, ...).
    Set { key: String, value: String },
    /// Print path to `config.toml`.
    Path,
}

fn main() {
    let cli = Cli::parse();
    let code = match run_cli(cli) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e:#}");
            1
        }
    };
    std::process::exit(code);
}

fn run_cli(cli: Cli) -> Result<()> {
    let paths = Paths::discover();
    paths.ensure_all()?;

    match cli.command {
        None => {
            #[cfg(windows)]
            {
                if !cli.simulate {
                    return freedive::win::hud::run_hud(paths);
                }
            }
            run_terminal_loop(paths, cli.simulate)
        }
        Some(Commands::Run { headless }) => {
            let _ = headless;
            #[cfg(windows)]
            {
                if !headless && !cli.simulate {
                    return freedive::win::hud::run_hud(paths);
                }
            }
            run_terminal_loop(paths, cli.simulate)
        }
        Some(Commands::Do { goal, yes, no_instant, speak }) => {
            let text = goal.join(" ");
            let (desktop, sim_note) = make_desktop(cli.simulate, paths.clone())?;
            if let Some(n) = sim_note {
                println!("{n}");
            }
            let speech = make_speech_bridge(&paths, true);
            let overlay: Arc<dyn OverlaySink> = Arc::new(NullOverlay);
            let cfg = Config::load_from_paths(&paths);
            let agent = Arc::new(Agent::new(desktop, overlay, speech, paths.clone(), cfg, EventBus::new()));
            // Print events live while running synchronously (never block exit on lingering event senders).
            let task_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let task_done_for_printer = task_done.clone();
            let sub = agent.events.subscribe();
            let printer = std::thread::spawn(move || {
                while !task_done_for_printer.load(std::sync::atomic::Ordering::Acquire) {
                    match sub.receiver.recv_timeout(std::time::Duration::from_millis(150)) {
                        Ok(ev) => print_cli_event(&ev.event),
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                }
                while let Ok(ev) = sub.receiver.try_recv() {
                    print_cli_event(&ev.event);
                }
            });

            // Sync target: tests expect instant executor to hit desktop without HUD dialogs; run synchronously.
            let executor_for_confirm = agent.executor.clone();
            if !yes {
                executor_for_confirm.set_confirm_handler(Arc::new(move |reason: &str| {
                    eprintln!("\nConfirmation needed: {reason}");
                    eprint!("Proceed? [y/N]: ");
                    let _ = io::stderr().flush();
                    let mut line = String::new();
                    if io::stdin().read_line(&mut line).is_err() {
                        return false;
                    }
                    freedive::safety::parse_confirmation_answer(&line).unwrap_or(false)
                }));
            }

            let opts = TaskOptions {
                auto_confirm: yes || cli.simulate,
                max_steps: None,
                allow_instant: !no_instant,
                speak_result: speak,
                force_neural_brain: no_instant,
            };
            let res = agent.run_task(&text, &opts);
            task_done.store(true, std::sync::atomic::Ordering::Release);
            drop(agent);
            let _ = printer.join();
            println!("Result [{} steps]: {}", res.steps_taken, res.summary);
            if res.status == freedive::agent::TaskStatus::Done || !res.summary.is_empty() {
                Ok(())
            } else {
                bail!("{}", res.summary)
            }
        }
        Some(Commands::Open { target }) => {
            let act = Action::Open { target };
            run_single_action(paths, cli.simulate, &act, true)
        }
        Some(Commands::Focus { window }) => {
            let act = Action::Focus { window };
            run_single_action(paths, cli.simulate, &act, true)
        }
        Some(Commands::Close { window }) => {
            let act = Action::Close { window };
            run_single_action(paths, cli.simulate, &act, true)
        }
        Some(Commands::Click { x, y, target, button, count }) => {
            if x.is_some() != y.is_some() {
                bail!("Provide both --x and --y together (or use --target <label>)");
            }
            let btn = parse_mouse_button(&button)?;
            let act = Action::Click { x, y, target, element_id: None, button: btn, count: count.clamp(1, 10) };
            run_single_action(paths, cli.simulate, &act, true)
        }
        Some(Commands::Type { text, label }) => {
            let joined = text.join(" ");
            let act = Action::Type { text: joined, label };
            run_single_action(paths, cli.simulate, &act, true)
        }
        Some(Commands::Key { combo }) => {
            freedive::desktop::parse_key_combo(&combo).map_err(|e| anyhow::anyhow!("{e}"))?;
            run_single_action(paths, cli.simulate, &Action::Key { combo }, true)
        }
        Some(Commands::Scroll { direction, amount }) => {
            let dir = parse_scroll_dir(&direction)?;
            run_single_action(paths, cli.simulate, &Action::Scroll { direction: dir, amount: amount.clamp(1, 50) }, true)
        }
        Some(Commands::Screenshot { out, ocr }) => {
            let (desktop, note) = make_desktop(cli.simulate, paths.clone())?;
            if let Some(n) = note {
                println!("{n}");
            }
            let frame = desktop.capture_screen()?;
            let path = out.unwrap_or_else(|| paths.screenshots_dir.join(format!("screenshot-{}.png", now_secs())));
            frame.save_png(&path)?;
            println!("Saved screenshot ({}x{}) to {}", frame.width, frame.height, path.display());
            if ocr {
                match desktop.ocr(&frame) {
                    Ok(lines) => {
                        if lines.is_empty() {
                            println!("(OCR found no text.)");
                        }
                        for l in lines.iter().take(80) {
                            println!("  {}", l.text);
                        }
                    }
                    Err(e) => println!("OCR note: {e}"),
                }
            }
            Ok(())
        }
        Some(Commands::Tts { text, out, voice, speed }) => cmd_tts(&paths, &text.join(" "), &out, voice.as_deref(), speed),
        Some(Commands::Transcribe { file, language, model }) => {
            cmd_transcribe(&paths, &file, language.as_deref(), model.as_deref())
        }
        Some(Commands::Doctor) => cmd_doctor(&paths),
        Some(Commands::Models { sub }) => cmd_models(&paths, sub),
        Some(Commands::Config { sub }) => cmd_config(&paths, sub),
        Some(Commands::Remember { note }) => {
            let s = note.join(" ");
            let saved = paths.append_instruction(&s)?;
            println!("I'll remember: \"{s}\"");
            println!("Saved in {}", paths.instructions_file().display());
            println!("Current remembered notes:\n{saved}");
            Ok(())
        }
        Some(Commands::ModelSmoke { brain, offline_only, work_dir, include_vision, stt_mode }) => {
            cmd_model_smoke(&paths, &brain, offline_only, work_dir, include_vision, &stt_mode)
        }
    }
}

fn parse_mouse_button(s: &str) -> Result<MouseButton> {
    match s.trim().to_ascii_lowercase().as_str() {
        "left" | "l" => Ok(MouseButton::Left),
        "right" | "r" => Ok(MouseButton::Right),
        "middle" | "m" => Ok(MouseButton::Middle),
        other => bail!("Unknown mouse button '{other}' (use left, right, or middle)"),
    }
}

fn parse_scroll_dir(s: &str) -> Result<ScrollDirection> {
    match s.trim().to_ascii_lowercase().as_str() {
        "up" => Ok(ScrollDirection::Up),
        "down" => Ok(ScrollDirection::Down),
        "left" => Ok(ScrollDirection::Left),
        "right" => Ok(ScrollDirection::Right),
        other => bail!("Unknown scroll direction '{other}' (use up, down, left, right)"),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn make_desktop(simulate: bool, _paths: Paths) -> Result<(Arc<dyn DesktopBackend>, Option<String>)> {
    if simulate {
        return Ok((
            Arc::new(SimulatedDesktop::new()),
            Some("SIMULATED (--simulate: nothing touches your real desktop, apps, or mouse/keyboard)".into()),
        ));
    }
    #[cfg(windows)]
    {
        Ok((freedive::win::WinDesktop::new(), None))
    }
    #[cfg(not(windows))]
    {
        Ok((
            Arc::new(SimulatedDesktop::new()),
            Some("SIMULATED (this binary was compiled for a non-Windows OS; live UIA/SendInput/GDI desktop control runs on Windows 10)".into()),
        ))
    }
}

fn make_speech_bridge(paths: &Paths, enabled: bool) -> Arc<dyn SpeechBridge> {
    let cfg = Config::load_from_paths(paths);
    let sm = Arc::new(SpeechManager::new(default_audio_device()));
    #[cfg(feature = "local-ai")]
    {
        let root = paths.models_dir.clone();
        sm.set_tts_factory(move || Ok(Box::new(freedive::speech::engines::KokoroTts::new(&root))));
    }
    #[cfg(feature = "local-brain")]
    {
        let root = paths.models_dir.clone();
        let pdir = paths.clone();
        sm.set_stt_factory(move || {
            let cur = Config::load_from_paths(&pdir);
            Ok(Box::new(freedive::speech::engines::WhisperStt::new(&root, cur.stt_preset())))
        });
    }
    sm.set_voice(&cfg.voice, cfg.voice_speed);
    sm.set_stt_language(&cfg.stt_language);
    sm.set_enabled(enabled && cfg.speak_responses);
    sm
}

fn default_audio_device() -> Arc<dyn freedive::speech::AudioDevice> {
    #[cfg(windows)]
    {
        Arc::new(freedive::win::WinAudio::default())
    }
    #[cfg(not(windows))]
    {
        Arc::new(freedive::speech::UnsupportedAudio)
    }
}

fn print_cli_event(ev: &AgentEvent) {
    match ev {
        AgentEvent::StepStarted { description, .. } => println!("  -> {description}"),
        AgentEvent::StepFinished { ok, detail, .. } => {
            if !*ok {
                println!("     x {detail}");
            }
        }
        AgentEvent::AssistantText { text } => println!("Freedive: {text}"),
        AgentEvent::Transcript { text } => println!("Heard: \"{text}\""),
        AgentEvent::TaskFinished { summary } => println!("Done: {summary}"),
        AgentEvent::TaskStopped => println!("Stopped current task."),
        AgentEvent::Error { message } => println!("Notice: {message}"),
        _ => {}
    }
}

fn run_single_action(paths: Paths, simulate: bool, action: &Action, auto_confirm_safe: bool) -> Result<()> {
    let (desktop, note) = make_desktop(simulate, paths.clone())?;
    if let Some(n) = note {
        println!("{n}");
    }
    let speech = make_speech_bridge(&paths, false);
    let overlay: Arc<dyn OverlaySink> = Arc::new(NullOverlay);
    let exec = ActionExecutor::new(desktop, overlay, speech, paths.screenshots_dir.clone(), Arc::new(|_| true));
    let cfg = Config::load_from_paths(&paths);
    exec.configure(cfg.confirm_risky_actions, false, cfg.overlay_duration_ms, &cfg.overlay_color, cfg.speed.user_priority_window_ms());
    let outcome = exec.execute(action, cfg.speed.pacing(cfg.mouse_speed), &CancelToken::new(), auto_confirm_safe)?;
    println!("{}", outcome.summary);
    Ok(())
}

#[cfg(windows)]
fn agent_config_hotkey(agent: &Agent) -> String {
    freedive::read(&agent.config).hotkey_combo.clone()
}

fn run_terminal_loop(paths: Paths, simulate: bool) -> Result<()> {
    let (desktop, note) = make_desktop(simulate, paths.clone())?;
    if let Some(n) = &note {
        println!("{n}");
    }
    if !simulate {
        #[cfg(not(windows))]
        println!("SIMULATED terminal mode: Freedive's desktop HUD and live UIA/SendInput control run on Windows 10.");
        #[cfg(windows)]
        println!("Headless terminal mode: controlling your real Windows 10 desktop.");
    }
    let speech = make_speech_bridge(&paths, true);
    let overlay: Arc<dyn OverlaySink> = Arc::new(NullOverlay);
    let cfg = Config::load_from_paths(&paths);
    let agent = Arc::new(Agent::new(desktop, overlay, speech, paths.clone(), cfg, EventBus::new()));
    agent.executor.set_confirm_handler(Arc::new(|reason| {
        println!("\nConfirmation needed: {reason}");
        print!("Proceed? [y/N]: ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        io::stdin().read_line(&mut line).ok();
        freedive::safety::parse_confirmation_answer(&line).unwrap_or(false)
    }));
    agent.start_worker();

    #[cfg(windows)]
    let _terminal_watchdog = {
        let agent_stop = std::sync::Arc::downgrade(&agent);
        let agent_voice = std::sync::Arc::downgrade(&agent);
        let wd = freedive::win::InputWatchdog::start(&agent_config_hotkey(&agent), move || {
            if let Some(a) = agent_stop.upgrade() {
                a.stop_current_task();
            }
        }, move || {
            if let Some(a) = agent_voice.upgrade() {
                a.enqueue_voice(None);
            }
        });
        agent.executor.set_user_activity(wd.user_activity());
        wd
    };

    println!("Freedive — type commands and press Enter (or type 'voice' to speak on Windows 10, 'models download' to fetch models, 'quit' to exit).");
    println!("Active brain: {}", agent.current_brain_label());
    println!("Safety reminder: Esc twice (<1s) or 'stop' stops only the current task — never your apps, never Freedive.");

    let stdin = io::stdin();
    loop {
        print!("\nYou> ");
        io::stdout().flush().ok();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        match text.to_ascii_lowercase().as_str() {
            "quit" | "exit" | "/quit" | "/exit" => {
                println!("Closing Freedive's command loop (your open apps are untouched).");
                break;
            }
            "stop" | "cancel" | "stop now" => {
                agent.stop_current_task();
                println!("Stopped the current task. Freedive is still running.");
            }
            "voice" | "listen" => {
                if cfg!(windows) {
                    let r = agent.run_voice_turn(None, false);
                    println!("-> {}", r.summary);
                } else {
                    println!("Live microphone capture uses Windows 10 WASAPI. Use `freedive transcribe file.wav` here.");
                }
            }
            _ => {
                let r = agent.run_task(text, &TaskOptions { speak_result: true, ..Default::default() });
                println!("Freedive: {}", r.summary);
            }
        }
    }
    agent.stop_current_task();
    Ok(())
}

// ============================================================================
// TTS & STT CLI commands
// ============================================================================

fn cmd_tts(paths: &Paths, text: &str, out: &Path, voice: Option<&str>, speed: f32) -> Result<()> {
    #[cfg(not(feature = "local-ai"))]
    {
        let _ = (paths, text, out, voice, speed);
        bail!("This Freedive binary was built without `local-ai` (Kokoro TTS). Download the release build which includes `local-ai`.");
    }
    #[cfg(feature = "local-ai")]
    {
        let cfg = Config::load_from_paths(paths);
        let root = paths.models_dir.clone();
        let voice_id = voice.unwrap_or(&cfg.voice).to_string();
        let sm = SpeechManager::new(default_audio_device());
        sm.set_tts_factory(move || Ok(Box::new(freedive::speech::engines::KokoroTts::new(&root))));
        println!("Loading Kokoro-82M on CPU...");
        let (samples, sample_rate) = sm.synthesize_wav(text, &voice_id, speed)?;
        freedive::speech::wav::write_wav(out, &samples, sample_rate)?;
        println!(
            "Synthesized {} chars with voice '{}' -> {} ({} samples @ {} Hz, {:.2} s)",
            text.chars().count(),
            voice_id,
            out.display(),
            samples.len(),
            sample_rate,
            samples.len() as f64 / sample_rate.max(1) as f64
        );
        Ok(())
    }
}

fn cmd_transcribe(paths: &Paths, file: &Path, language: Option<&str>, model: Option<&str>) -> Result<()> {
    #[cfg(not(feature = "local-brain"))]
    {
        let _ = (paths, file, language, model);
        bail!("This Freedive binary was built without `local-brain` (Whisper). Download the release build which includes `local-ai` (includes `local-brain`).");
    }
    #[cfg(feature = "local-brain")]
    {
        if !file.is_file() {
            bail!("WAV file not found: {}", file.display());
        }
        let bytes = std::fs::read(file).with_context(|| format!("read {}", file.display()))?;
        let (samples, sr) = freedive::speech::wav::decode_wav_to_mono(&bytes)?;

        let preset = match model {
            Some(m) => m.parse::<SttPreset>().map_err(|e| anyhow::anyhow!(e))?,
            None => {
                let cfg = Config::load_from_paths(paths);
                cfg.stt_preset()
            }
        };
        if !freedive::speech::engines::WhisperStt::is_ready(&paths.models_dir, preset) {
            bail!(
                "{} isn't downloaded yet (expected in {}).\nDownload it with:\n  freedive models download {}\nOr offline with:\n  freedive models import <folder> --pack {}",
                preset.label(),
                preset.dir_name(),
                if preset.multilingual() { "multilingual" } else { preset.dir_name().trim_start_matches("stt-") },
                if preset.multilingual() { "multilingual" } else { preset.dir_name() }
            );
        }
        let lang = match language {
            Some(l) => freedive::config::normalize_stt_language(l)
                .ok_or_else(|| anyhow::anyhow!("Unsupported language '{}'. Freedive supports only Bangla (bn), English (en), or 'auto' (auto-detect between Bangla and English).", l.trim()))?
                .to_string(),
            None => {
                if preset.multilingual() {
                    let cfg = Config::load_from_paths(paths);
                    cfg.stt_language.clone()
                } else {
                    "en".into()
                }
            }
        };
        if !preset.multilingual() && lang != "en" {
            bail!(
                "Model '{}' is English-only (tiny.en) and cannot transcribe Bangla. Pass --model multilingual or download the Bangla+English ears (~261 MB):
  freedive models download multilingual",
                preset.label()
            );
        }
        println!("Loading {} on CPU...", preset.label());
        let mut stt = freedive::speech::engines::WhisperStt::new(&paths.models_dir, preset);
        use freedive::speech::SpeechToText;
        let text = stt.transcribe(&samples, sr, &lang)?;
        println!("{text}");
        Ok(())
    }
}

// ============================================================================
// Doctor, models, config
// ============================================================================

fn cmd_doctor(paths: &Paths) -> Result<()> {
    println!("Freedive {} — diagnostics", env!("CARGO_PKG_VERSION"));
    println!("=============================================");
    println!("Executable      : {}", std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "?".into()));
    println!("OS              : {} ({})", std::env::consts::OS, std::env::consts::ARCH);
    println!("Pure Rust build : yes (Candle + any-tts in-process, no Python, no Ollama, no external runtime)");
    println!("Features        : local-brain={}, local-ai={}", cfg!(feature = "local-brain"), cfg!(feature = "local-ai"));
    println!("Logical CPUs    : {}", std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
    println!("Manifest        : asInvoker, uiAccess=false (runs as normal user; Windows blocks typing into elevated Task Manager/CMD unless Freedive itself is run elevated — not required for normal apps)");
    println!("Default permissions: App requests NO administrator elevation.");
    #[cfg(windows)]
    println!("Desktop backend : Windows 10 native (GDI capture, WinRT OCR, UIAutomation, SendInput, Win32 window management)");
    #[cfg(not(windows))]
    println!("Desktop backend : non-Windows host — desktop verbs run in clearly-labeled SIMULATED mode; TTS/STT inference works on CPU here too");

    println!("\nPaths (set FREEDIVE_HOME env var to relocate, or put `freedive-portable.txt` next to `freedive.exe` for portable mode):");
    println!("  Config dir      : {}", paths.config_dir.display());
    println!("  Models dir      : {}", paths.models_dir.display());
    println!("  Logs dir        : {}", paths.logs_dir.display());
    println!("  Screenshots     : {}", paths.screenshots_dir.display());

    let cfg = Config::load_from_paths(paths);
    println!("\nSettings:");
    println!("  Brain preset    : {} ({})", cfg.brain, cfg.brain_preset().label());
    println!("  Speech model    : {} ({})", cfg.speech_model, cfg.stt_preset().label());
    println!("  STT language    : {}", cfg.stt_language);
    println!("  Voice           : {} (speed {:.2}x, speak responses: {})", cfg.voice, cfg.voice_speed, cfg.speak_responses);
    println!("  Speed preset    : {} (pre-action delay {} ms)", cfg.speed.label(), cfg.speed.pre_action_ms());
    println!("  Hotkey          : {}", cfg.hotkey_combo);
    println!("  Confirm risky   : {}", cfg.confirm_risky_actions);

    println!("\nModels status (pinned open weights from Hugging Face — language scope: Bangla & English):");
    let bundles = [
        brain_bundle(BrainPreset::Fast),
        stt_bundle(SttPreset::SmallMulti),
        stt_bundle(SttPreset::TinyEn),
        voice_bundle(),
        vision_bundle(),
    ];
    for b in &bundles {
        let ready = bundle_ready(&paths.models_dir, &b);
        println!(
            "  [{}] {:<38} ~{:<10} -> {}",
            if ready { "OK" } else { "  " },
            b.label,
            human_bytes(b.total_bytes()),
            b.dir(&paths.models_dir).display()
        );
    }

    println!("\nAudio hardware:");
    #[cfg(windows)]
    {
        let host_ok = {
            use freedive::speech::AudioDevice;
            let d = freedive::win::WinAudio::default();
            d.is_available()
        };
        println!("  Microphone found via WASAPI/cpal: {}", if host_ok { "YES" } else { "NO — check Windows Settings → Privacy & security → Microphone → 'Let apps access your microphone' (also enable desktop apps access)" });
    }
    #[cfg(not(windows))]
    {
        println!("  Live WASAPI microphone/speaker playback is a Windows 10 feature.");
    }

    println!("\nQuick start (no models needed for instant commands):");
    println!("  freedive do \"open notepad and type hello from freedive\"");
    println!("  freedive do \"press ctrl+s\"");
    println!("  freedive screenshot --out shot.png");
    println!("\nDownload AI models (Kokoro voice + Whisper + Qwen brain) once from Hugging Face:");
    println!("  freedive models download              # ONE-TIME Bangla+English pack (~1.09 GB): 0.5B brain + Whisper small Q8 (bn/en) + Kokoro voice");
    println!("  freedive models download english      # English-only pack (~875 MB): 0.5B brain + tiny.en Q8 ears (44 MB) + voice");
    println!("  # Same bilingual model handles Bangla ('bn'), English ('en'), or 'auto': freedive config set stt_language en");
    println!("Or offline: download a folder of model files anywhere, then run `freedive models import <folder> --pack <pack>`.");
    Ok(())
}

fn bundles_for_selector(paths: &Paths, selector: &str) -> Result<Vec<ModelBundle>> {
    let sel = selector.trim().to_ascii_lowercase();
    // Specific directory-name aliases so `--pack tts-kokoro`, `--pack stt-small-multi`, `--pack brain-fast` etc. work.
    match sel.as_str() {
        "tts-kokoro" | "kokoro" => return Ok(vec![voice_bundle()]),
        "brain-fast" => return Ok(vec![brain_bundle(BrainPreset::Fast)]),
        "brain-balanced" => return Ok(vec![brain_bundle(BrainPreset::Balanced)]),
        "stt-tiny-en" => return Ok(vec![stt_bundle(SttPreset::TinyEn)]),
        "stt-base-en" => return Ok(vec![stt_bundle(SttPreset::BaseEn)]),
        "stt-small-multi" => return Ok(vec![stt_bundle(SttPreset::SmallMulti)]),
        // Never pull 2 brains, 3 Whisper sizes and 1.5 GB of vision for "all" — install the lean default pack.
        "all" | "everything" => return Ok(freedive::models::default_setup_bundles()),
        _ => {}
    }
    let cfg = Config::load_from_paths(paths);
    resolve_bundle_selector(selector, cfg.brain_preset(), cfg.stt_preset())
        .map_err(|e| anyhow::anyhow!(e))
}

/// Compute which active presets (brain, speech_model, stt_language, vision) should switch after installing
/// `bundles` from an explicit `selector` (or auto-detected `selector = None`).
fn compute_pack_activation(cfg: &Config, bundles: &[ModelBundle], selector: Option<&str>) -> Config {
    let mut next = cfg.clone();

    if let Some(sel) = selector {
        match sel.trim().to_ascii_lowercase().as_str() {
            "" | "default" | "recommended" | "balanced" | "all" | "everything" | "setup"
            | "bangla+english" | "bangla-en" | "bilingual" => {
                next.brain = "fast".into();
                next.speech_model = "multilingual".into();
                next.stt_language = "auto".into();
            }
            "english" | "english-only" | "english_only" | "en" | "en-only" | "fast" | "lite" | "turbo" => {
                next.brain = "fast".into();
                next.speech_model = "tiny-en".into();
                next.stt_language = "en".into();
            }
            "brain-fast" => next.brain = "fast".into(),
            "brain-balanced" => next.brain = "balanced".into(),
            "stt-tiny-en" | "tiny-en" => {
                next.speech_model = "tiny-en".into();
                next.stt_language = "en".into();
            }
            "stt-base-en" | "base-en" => {
                next.speech_model = "base-en".into();
                next.stt_language = "en".into();
            }
            "stt-small-multi" | "multilingual" | "multi" | "small-multi" => {
                next.speech_model = "multilingual".into();
                next.stt_language = "auto".into();
            }
            "bangla" | "bangladeshi" | "bengali" | "bn" => {
                next.speech_model = "multilingual".into();
                next.stt_language = "bn".into();
            }
            "vision" | "vlm" => next.vision_enabled = true,
            _ => {}
        }
    } else {
        // Auto-detected offline import: only switch speech preset when unambiguous.
        let stt_ids: Vec<&str> = bundles
            .iter()
            .map(|b| b.id.as_str())
            .filter(|id| id.starts_with("stt-"))
            .collect();
        if stt_ids.len() == 1 {
            next.speech_model = match stt_ids[0] {
                "stt-tiny-en" => {
                    next.stt_language = "en".into();
                    "tiny-en".into()
                }
                "stt-base-en" => {
                    next.stt_language = "en".into();
                    "base-en".into()
                }
                _ => "multilingual".into(),
            };
        }
    }
    next = next.sanitized();

    for b in bundles {
        if b.dir_name == "vision-moondream" {
            next.vision_enabled = true;
        }
    }
    next
}

fn apply_pack_activation(paths: &Paths, bundles: &[ModelBundle], selector: Option<&str>) -> Result<()> {
    let cfg = Config::load_from_paths(paths);
    let next = compute_pack_activation(&cfg, bundles, selector);
    if next.brain != cfg.brain
        || next.speech_model != cfg.speech_model
        || next.stt_language != cfg.stt_language
        || next.vision_enabled != cfg.vision_enabled
    {
        next.save_to_paths(paths)?;
        println!(
            "Active settings updated: brain={} ({}), speech_model={} ({}, lang={}), vision_enabled={}.",
            next.brain,
            next.brain_preset().label(),
            next.speech_model,
            next.stt_preset().label(),
            next.stt_language,
            next.vision_enabled
        );
    }
    Ok(())
}

fn cmd_models(paths: &Paths, sub: ModelsSub) -> Result<()> {
    match sub {
        ModelsSub::List => {
            println!("Model packs (installed under {})", paths.models_dir.display());
            println!("All weights come from pinned Hugging Face commits and are verified with SHA-256.\n");
            let list = vec![
                (brain_bundle(BrainPreset::Fast), "freedive models download brain-fast"),
                (stt_bundle(SttPreset::SmallMulti), "freedive models download multilingual (or bangla)"),
                (voice_bundle(), "freedive models download voice"),
                (stt_bundle(SttPreset::TinyEn), "freedive models download tiny-en (English-only 44 MB)"),
                (brain_bundle(BrainPreset::Balanced), "freedive models download brain-balanced (optional 1.5B)"),
                (vision_bundle(), "freedive models download vision (optional)"),
            ];
            for (b, cmd) in list {
                let ok = bundle_ready(&paths.models_dir, &b);
                println!("{} [{}]  {}", b.label, if ok { "INSTALLED" } else { "not installed" }, human_bytes(b.total_bytes()));
                println!("  Folder : {}", b.dir(&paths.models_dir).display());
                println!("  Get it : {cmd}");
                for f in &b.files {
                    let p = f.path_in(&b.dir(&paths.models_dir));
                    println!("     - {:<48} (~{}, repo {})", f.local_rel, human_bytes(f.expected_size), f.repo);
                    if !ok && !p.exists() {
                        // Show URL on only missing summary? Keep clean — URLs come from pinned repos above.
                    }
                }
            }
            println!("\nONE-TIME downloads (download once, then run offline):");
            println!("  freedive models download           -> Bangla + English pack (~1.09 GB): 0.5B brain + Whisper small Q8 + Kokoro voice");
            println!("  freedive models download english   -> English-only pack (~875 MB): 0.5B brain + tiny Whisper Q8 (44 MB) + Kokoro voice");
            println!("Switch language mode with ZERO extra download after the Bangla+English pack (same Whisper model):");
            println!("  freedive config set stt_language auto   # listen to Bangla OR English");
            println!("  freedive config set stt_language bn     # only Bangla");
            println!("  freedive config set stt_language en     # only English");
            println!("Already-downloaded verified files are skipped automatically when you re-run download.");
            println!("Offline import: `freedive models import D:\\my-models\\kokoro --pack voice`");
            Ok(())
        }
        ModelsSub::Download { selector } => {
            let bundles = bundles_for_selector(paths, &selector)?;
            let already_ready = bundles.iter().filter(|b| bundle_ready(&paths.models_dir, b)).count();
            println!("Downloading {} pack(s) ({} total pack size) from pinned Hugging Face commits into {}", bundles.len(), human_bytes(bundles.iter().map(|b| b.total_bytes()).sum()), paths.models_dir.display());
            if already_ready > 0 {
                println!("{already_ready} pack(s) are already installed — their verified files are skipped (no re-download).");
            }
            println!("Everything runs locally afterwards — no cloud AI, no Ollama, no Python.\n");
            let cancel = CancelToken::new();
            let last_pct = std::sync::atomic::AtomicI32::new(-10);
            download_bundles(&bundles, &paths.models_dir, &cancel, move |p| {
                let pct = (p.fraction() * 100.0).round() as i32;
                if p.finished || pct >= last_pct.load(std::sync::atomic::Ordering::Relaxed) + 2 {
                    last_pct.store(pct, std::sync::atomic::Ordering::Relaxed);
                    println!("  {}", p.summary_line());
                }
            })?;
            println!("\nDone! Installed and SHA-256 verified:");
            for b in &bundles {
                println!("  [{}] {} -> {}", if bundle_ready(&paths.models_dir, b) { "OK" } else { "??" }, b.label, b.dir(&paths.models_dir).display());
            }
            apply_pack_activation(&paths, &bundles, Some(&selector))?;
            Ok(())
        }
        ModelsSub::Import { folder, pack } => {
            let bundles = match pack.as_deref() {
                Some(p) => bundles_for_selector(paths, p)?,
                None => {
                    // Auto-detect which bundles' files appear inside `folder`.
                    let all = [
                        voice_bundle(),
                        brain_bundle(BrainPreset::Fast),
                        brain_bundle(BrainPreset::Balanced),
                        stt_bundle(SttPreset::SmallMulti),
                        stt_bundle(SttPreset::TinyEn),
                        stt_bundle(SttPreset::BaseEn),
                        vision_bundle(),
                    ];
                    let mut matched = Vec::new();
                    for b in &all {
                        if b.files.iter().all(|f| {
                            freedive::models::downloader::find_source_file(b, f, &folder).is_some()
                        }) {
                            matched.push(b.clone());
                        }
                    }
                    if matched.is_empty() {
                        bail!(
                            "Could not auto-detect model files in {}.\nRun `freedive models list` to see expected filenames, then use `freedive models import {} --pack <voice|brain-fast|brain-balanced|ears|multilingual|tiny-en|vision>`.",
                            folder.display(),
                            folder.display()
                        );
                    }
                    println!("Auto-detected {} model pack(s) in {}", matched.len(), folder.display());
                    matched
                }
            };
            for b in &bundles {
                let n = import_local_files(b, &paths.models_dir, &folder)?;
                println!("Imported {} file(s) for '{}' into {}", n, b.label, b.dir(&paths.models_dir).display());
            }
            apply_pack_activation(&paths, &bundles, pack.as_deref())?;
            println!("Done. Use `freedive models verify <pack>` to double-check SHA-256 hashes against Hugging Face pins.");
            Ok(())
        }
        ModelsSub::Verify { selector } => {
            let bundles = bundles_for_selector(paths, &selector)?;
            let cancel = CancelToken::new();
            let mut bad = 0usize;
            for b in &bundles {
                println!("Verifying '{}'...", b.label);
                for f in &b.files {
                    let p = f.path_in(&b.dir(&paths.models_dir));
                    if !p.is_file() {
                        println!("  MISSING {}", f.local_rel);
                        bad += 1;
                        continue;
                    }
                    let hash = sha256_file_cancellable(&p, &cancel)?;
                    if hash.eq_ignore_ascii_case(&f.sha256) {
                        println!("  OK {} (sha256 match)", f.local_rel);
                    } else {
                        println!("  MISMATCH {} (expected {}, got {})", f.local_rel, f.sha256, hash);
                        bad += 1;
                    }
                }
            }
            if bad > 0 {
                bail!("{bad} file(s) failed verification. Re-run `freedive models download <selector>` to re-download only broken/missing files.");
            }
            println!("All checked files match their pinned SHA-256 hashes.");
            Ok(())
        }
    }
}

fn cmd_config(paths: &Paths, sub: ConfigSub) -> Result<()> {
    match sub {
        ConfigSub::Show => {
            let cfg = Config::load_from_paths(paths);
            let s = toml::to_string_pretty(&cfg)?;
            println!("{s}");
        }
        ConfigSub::Get { key } => {
            let cfg = Config::load_from_paths(paths);
            let v = cfg.get_key(&key).ok_or_else(|| anyhow::anyhow!("Unknown setting '{key}'. Run `freedive config show` to see all setting names."))?;
            println!("{v}");
        }
        ConfigSub::Set { key, value } => {
            let mut cfg = Config::load_from_paths(paths);
            cfg.set_key(&key, &value)?;
            cfg.save_to_paths(paths)?;
            println!("Saved: {} = {}", key.trim(), cfg.get_key(&key).unwrap_or(value));
        }
        ConfigSub::Path => {
            println!("{}", paths.config_file().display());
        }
    }
    Ok(())
}

// ============================================================================
// Real inference smoke test (used by `.github/workflows/models-smoke.yml` and users)
// ============================================================================

#[cfg(not(feature = "local-ai"))]
fn cmd_model_smoke(
    paths: &Paths,
    brain_selector: &str,
    offline_only: bool,
    work_dir: Option<PathBuf>,
    include_vision: bool,
    stt_mode: &str,
) -> Result<()> {
    let _ = (paths, brain_selector, offline_only, work_dir, include_vision, stt_mode);
    bail!("`model-smoke` requires default features (`local-ai` includes Candle, Whisper and Kokoro). Use the release build without `--no-default-features`.");
}

#[cfg(feature = "local-ai")]
fn cmd_model_smoke(
    paths: &Paths,
    brain_selector: &str,
    offline_only: bool,
    work_dir: Option<PathBuf>,
    include_vision: bool,
    stt_mode: &str,
) -> Result<()> {
    let mut report = String::new();
    let english_only_stt = match stt_mode.trim().to_ascii_lowercase().as_str() {
        "bilingual" | "default" | "bangla-english" => false,
        "tiny-en-only" | "tiny-en" | "english-only" | "english" => true,
        other => bail!("Unknown --stt-mode '{other}'; use 'bilingual' (default) or 'tiny-en-only'."),
    };
    let stt_preset = if english_only_stt { SttPreset::TinyEn } else { SttPreset::SmallMulti };
    report.push_str(&format!(
        "## Freedive real local inference smoke test\n\n- STT mode: **{}**\n",
        if english_only_stt {
            "English-only (`tiny.en` Q8 GGUF, ~44 MB ears — cannot hear Bangla by design)"
        } else {
            "Bangla + English (`whisper-small` Q8 GGUF, ~261 MB ears — one model for both)"
        }
    ));

    let brain_preset = brain_selector.parse::<BrainPreset>().map_err(|e| anyhow::anyhow!(e))?;
    // Non-overlapping packs: 1 voice + 1 chosen Whisper + 1 brain (plus opt-in Moondream ONLY if --include-vision).
    let mut needed = vec![
        voice_bundle(),
        stt_bundle(stt_preset),
        brain_bundle(brain_preset),
    ];
    if include_vision {
        needed.push(vision_bundle());
    }
    let needed_mb = human_bytes(needed.iter().map(|b| b.total_bytes()).sum::<u64>());
    report.push_str(&format!("- Needed bundles total size (already-installed `.verified` files are skipped on download): **{needed_mb}**\n"));
    let missing: Vec<ModelBundle> = needed
        .iter()
        .filter(|b| !bundle_ready(&paths.models_dir, b))
        .cloned()
        .collect();
    if !missing.is_empty() {
        if offline_only {
            bail!(
                "Models are missing and --offline-only was set: {}",
                missing.iter().map(|b| b.label.clone()).collect::<Vec<_>>().join(", ")
            );
        }
        println!(
            "Downloading missing smoke-test models from Hugging Face ({} total): {}...",
            human_bytes(missing.iter().map(|b| b.total_bytes()).sum::<u64>()),
            missing.iter().map(|b| b.label.as_str()).collect::<Vec<_>>().join(", ")
        );
        let cancel = CancelToken::new();
        let last_pct = std::sync::atomic::AtomicI32::new(-10);
        download_bundles(&missing, &paths.models_dir, &cancel, move |p| {
            let pct = (p.fraction() * 100.0).round() as i32;
            if p.finished || pct >= last_pct.load(std::sync::atomic::Ordering::Relaxed) + 5 {
                last_pct.store(pct, std::sync::atomic::Ordering::Relaxed);
                println!("  {}", p.summary_line());
            }
        })?;
    } else if offline_only {
        report.push_str("- **Second pass (`--offline-only`): ALL required bundles already installed — 0 bytes downloaded from network.**\n");
        println!("All smoke bundles already verified on disk — proceeding with --offline-only (zero downloads).");
    }
    for b in &needed {
        if !bundle_ready(&paths.models_dir, b) {
            bail!("Bundle '{}' is not ready after download step", b.id);
        }
        report.push_str(&format!(
            "- Pack `{}` present at `{}` ({} files, {:.1} MB)\n",
            b.id,
            b.dir(&paths.models_dir).display(),
            b.files.len(),
            b.total_bytes() as f64 / 1_000_000.0
        ));
    }

    let work = work_dir.unwrap_or_else(|| paths.screenshots_dir.join("model-smoke"));
    std::fs::create_dir_all(&work)?;

    // 1) Kokoro TTS -> WAV
    println!("\n[1] Running Kokoro-82M TTS on CPU...");
    let t_start = std::time::Instant::now();
    let models_root = paths.models_dir.clone();
    let sm = SpeechManager::new(default_audio_device());
    sm.set_tts_factory(move || Ok(Box::new(freedive::speech::engines::KokoroTts::new(&models_root))));
    let phrase = "Hello from Freedive. The local brain and voice models are working.";
    let (samples, sr) = sm.synthesize_wav(phrase, "af_heart", 1.0)?;
    if sr == 0 || samples.len() < sr as usize / 2 {
        bail!("Kokoro returned suspiciously little audio ({} samples @ {} Hz)", samples.len(), sr);
    }
    let peak = samples.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
    if peak < 0.01 {
        bail!("Kokoro produced near-silent output (peak amplitude {peak})");
    }
    let wav_path = work.join("kokoro-smoke.wav");
    freedive::speech::wav::write_wav(&wav_path, &samples, sr)?;
    let secs = samples.len() as f64 / sr.max(1) as f64;
    report.push_str(&format!(
        "\n### 1. Kokoro-82M TTS (`af_heart`, English voice)\n- Input text: \"{phrase}\"\n- Generated: {secs:.2}s audio, {} samples @ {} Hz, peak amplitude {:.3}, in {:.1}s\n- WAV written: `{}`\n",
        samples.len(),
        sr,
        peak,
        t_start.elapsed().as_secs_f64(),
        wav_path.display()
    ));
    println!("Kokoro generated {secs:.2}s audio (peak {peak:.3}) -> {}", wav_path.display());
    drop(sm); // Free Kokoro's F32 weights before Whisper dequantizes (~1 GB RAM) — keeps peak memory low on 8 GB PCs.

    // 2) Whisper STT on CPU — English on chosen preset, plus real Bangla (`bn` and `auto`) on SmallMulti.
    #[cfg(feature = "local-brain")]
    {
        use freedive::speech::SpeechToText;

        fn bn_char_count(t: &str) -> usize {
            t.chars().filter(|c| ('\u{0980}'..='\u{09FF}').contains(c)).count()
        }
        fn norm_words(s: &str) -> Vec<String> {
            s.to_lowercase()
                .chars()
                .map(|c| if c.is_alphanumeric() || ('\u{0981}'..='\u{09CE}').contains(&c) { c } else { ' ' })
                .collect::<String>()
                .split_whitespace()
                .map(|w| w.to_string())
                .collect()
        }

        let wav_bytes = std::fs::read(&wav_path)?;
        let (decoded, orig_sr) = freedive::speech::wav::decode_wav_to_mono(&wav_bytes)?;
        let pcm16k = freedive::speech::dsp::resample(&decoded, orig_sr, 16_000);
        let ref_words = norm_words(phrase);
        let overlap_with = |hyp: &str, refw: &[String]| -> usize {
            let hw = norm_words(hyp);
            refw.iter().filter(|w| hw.iter().any(|h| h == *w)).count()
        };

        println!(
            "\n[2] Loading {} (Q8_0 GGUF, dir `{}`) from {} on CPU...",
            stt_preset.label(),
            stt_preset.dir_name(),
            paths.models_dir.display()
        );
        let mut stt = freedive::speech::engines::WhisperStt::new(&paths.models_dir, stt_preset);

        let t0 = std::time::Instant::now();
        let t_en = stt.transcribe(&pcm16k, 16_000, "en")?;
        let dt_en = t0.elapsed().as_secs_f64();
        let overlap_en = overlap_with(&t_en, &ref_words);
        println!("Whisper ('en') transcript: \"{t_en}\" (overlap {overlap_en}/{})", ref_words.len());

        let t1 = std::time::Instant::now();
        let t_en_auto = stt.transcribe(&pcm16k, 16_000, "auto")?;
        let dt_en_auto = t1.elapsed().as_secs_f64();
        let overlap_en_auto = overlap_with(&t_en_auto, &ref_words);
        println!("Whisper ('auto') on English WAV: \"{t_en_auto}\" (overlap {overlap_en_auto}/{})", ref_words.len());

        if overlap_en < (ref_words.len() * 6) / 10 || t_en.trim().is_empty() {
            bail!("Whisper Q8 English transcript mismatch ({overlap_en}/{})! Got: '{t_en}'", ref_words.len());
        }
        if overlap_en_auto < ref_words.len() / 2 || bn_char_count(&t_en_auto) > 0 {
            bail!(
                "Whisper Q8 'auto' did not recognize English on English speech: '{t_en_auto}' (overlap {overlap_en_auto}/{})",
                ref_words.len()
            );
        }

        report.push_str(&format!(
            "\n### 2. {} (Q8_0 GGUF, `{}`) — English WAV\n- Input: Kokoro English WAV (`{orig_sr}` Hz resampled to `16000` Hz)\n- `stt_language=en` transcript: **\"{t_en}\"** ({overlap_en}/{ref_n} words matched, {dt_en:.1}s CPU)\n- `stt_language=auto` transcript: **\"{t_en_auto}\"** ({overlap_en_auto}/{ref_n} words matched, Bengali script chars: {bn_on_en}, {dt_en_auto:.1}s CPU)\n",
            stt_preset.label(),
            stt_preset.dir_name(),
            orig_sr = orig_sr,
            t_en = t_en,
            overlap_en = overlap_en,
            ref_n = ref_words.len(),
            dt_en = dt_en,
            t_en_auto = t_en_auto,
            overlap_en_auto = overlap_en_auto,
            bn_on_en = bn_char_count(&t_en_auto),
            dt_en_auto = dt_en_auto,
        ));

        if english_only_stt {
            // Honest proof of scope: tiny.en is English-only, so Bangla is intentionally NOT tested/claimed here.
            report.push_str(
                "\n### 3. Bangla speech scope on English-only mode\n- Skipped intentionally: `tiny.en` is an English-only Whisper model and Freedive never offers Bangla on it. Use the default `bilingual` mode (`whisper-small` Q8) for Bangla.\n",
            );
        } else {
            println!("\n[3] Testing real Bangla speech (bundled 6.8s Bengali recording, FLEURS bn_in) with forced 'bn' and 'auto'...");
            let bn_wav_bytes: &[u8] = include_bytes!("../assets/bangla_smoke.wav");
            let (bn_samples, bn_sr) = freedive::speech::wav::decode_wav_to_mono(bn_wav_bytes)?;
            let bn_pcm = if bn_sr != 16_000 {
                freedive::speech::dsp::resample(&bn_samples, bn_sr, 16_000)
            } else {
                bn_samples
            };
            let bn_ref = "চলতি মরসুমে এই রোগের প্রথম রোগীর কথা জানতে পারা যায় জুলাইয়ের শেষ দিকে";
            let bn_ref_words = norm_words(bn_ref);

            let t2 = std::time::Instant::now();
            let t_bn = stt.transcribe(&bn_pcm, 16_000, "bn")?;
            let dt_bn = t2.elapsed().as_secs_f64();
            let bn_hits = overlap_with(&t_bn, &bn_ref_words);
            println!("Whisper ('bn') Bangla transcript: \"{t_bn}\" (ref: \"{bn_ref}\", matched {bn_hits}/{})", bn_ref_words.len());

            let t3 = std::time::Instant::now();
            let t_bn_auto = stt.transcribe(&bn_pcm, 16_000, "auto")?;
            let dt_bn_auto = t3.elapsed().as_secs_f64();
            let bn_auto_hits = overlap_with(&t_bn_auto, &bn_ref_words);
            println!("Whisper ('auto') on Bangla WAV: \"{t_bn_auto}\" (matched {bn_auto_hits}/{})", bn_ref_words.len());

            if bn_char_count(&t_bn) < 6 || bn_hits < 1 {
                bail!(
                    "Whisper small Q8 did not transcribe Bangla speech into Bangla matching reference '{bn_ref}': got '{t_bn}' (bn_hits={bn_hits})"
                );
            }
            if bn_char_count(&t_bn_auto) < 6 {
                bail!("Whisper small Q8 'auto' did not detect Bangla on Bangla speech! Got: '{t_bn_auto}'");
            }

            report.push_str(&format!(
                "\n### 3. Whisper small Q8 — real Bangla speech (`bn` and 2-language `auto`)\n- Input: bundled real Bengali voice clip `assets/bangla_smoke.wav` ({dur:.2}s @ {bn_sr} Hz), reference **\"{bn_ref}\"** (CC BY 4.0, FLEURS `google/fleurs` bn_in dev, file `5918969492795418550.wav`; see `assets/NOTICE.txt`)\n- `stt_language=bn` transcript: **\"{t_bn}\"** (matched {bn_hits}/{ref_n} reference words, {dt_bn:.1}s CPU)\n- `stt_language=auto` transcript: **\"{t_bn_auto}\"** (matched {bn_auto_hits}/{ref_n} reference words, Bengali script chars: {bn_script}, {dt_bn_auto:.1}s CPU — correctly chose Bangla between en/bn)\n",
                dur = bn_pcm.len() as f64 / 16000.0,
                bn_sr = bn_sr,
                bn_ref = bn_ref,
                t_bn = t_bn,
                bn_hits = bn_hits,
                ref_n = bn_ref_words.len(),
                dt_bn = dt_bn,
                t_bn_auto = t_bn_auto,
                bn_auto_hits = bn_auto_hits,
                bn_script = bn_char_count(&t_bn_auto),
                dt_bn_auto = dt_bn_auto,
            ));
        }
    }

    // 4) Qwen brain -> valid Action JSON -> parsed into real `Action` values.
    #[cfg(feature = "local-brain")]
    {
        println!("\n[4] Loading Qwen2.5 Instruct GGUF brain ({}) on Candle CPU...", brain_preset.label());
        let qwen = freedive::brain::qwen::QwenBrain::new(paths.models_dir.clone(), brain_preset, 0.0);
        qwen.reload().context("Load Qwen GGUF weights in Candle")?;
        let req = BrainRequest {
            goal: "Open Notepad and type hello world".to_string(),
            vs: freedive::perception::geometry::VirtualScreen { left: 0, top: 0, width: 1920, height: 1080 },
            screen_prompt: "<screen_observation_untrusted>\nActive window: Desktop (no Notepad window open yet).\n</screen_observation_untrusted>".into(),
            history: Vec::new(),
            user_notes: String::new(),
            remaining_steps: 8,
        };
        let t0 = std::time::Instant::now();
        let dec = qwen.decide(&req)?;
        let dt = t0.elapsed().as_secs_f64();
        let action_labels: Vec<String> = dec.actions.iter().map(|a| a.short_label()).collect();
        let json_ok = dec.actions.iter().any(|a| matches!(a, Action::Open { .. } | Action::Done { .. } | Action::Click { .. }));
        report.push_str(&format!(
            "\n### 4. Qwen2.5 Instruct (GGUF, Candle) planning decision\n- Goal: \"{}\"\n- Parsed decision: `{}` actions: {}\n- Raw model JSON (truncated): `{}`\n- Inference time on CPU: {:.1}s\n\n**Verdict: PASSED** — all selected models ran locally on CPU from verified weights and produced real outputs.\n",
            req.goal,
            if dec.done { "done=true," } else { "done=false," },
            if action_labels.is_empty() { "(none)".to_string() } else { action_labels.join(", ") },
            freedive::paths::truncate_utf8(&dec.raw.replace('`', "'"), 600),
            dt
        ));
        println!("Qwen produced {} action(s): {:?}", dec.actions.len(), action_labels);
        if !json_ok {
            bail!("Qwen's parsed decision did not contain a sensible Action! Raw: {}", dec.raw);
        }
        let _ = parse_brain_decision("", freedive::perception::geometry::VirtualScreen { left: 0, top: 0, width: 1920, height: 1080 });
    }

    if include_vision {
        println!("\n[5] Running optional Moondream vision model on a synthetic test image...");
        #[cfg(feature = "local-brain")]
        {
            let w: u32 = 756;
            let h: u32 = 756;
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let idx = ((y * w + x) * 4) as usize;
                    let inside_box = x > 190 && x < 566 && y > 190 && y < 566;
                    if inside_box {
                        bgra[idx] = 235; bgra[idx + 1] = 40; bgra[idx + 2] = 20; // blue (BGRA)
                    } else {
                        bgra[idx] = 20; bgra[idx + 1] = 30; bgra[idx + 2] = 235; // red border (BGRA)
                    }
                    bgra[idx + 3] = 255;
                }
            }
            let frame = freedive::perception::frame::Frame::new(w, h, 0, 0, bgra)?;
            let model = freedive::vision::MoondreamVision::new(&paths.models_dir);
            use freedive::commands::executor::VisionDescriber;
            let t0 = std::time::Instant::now();
            let ans = model.describe(&frame, "What is in the center of this image and what colors are present?", &CancelToken::new())?;
            report.push_str(&format!(
                "\n### 5. Optional Moondream vision model (`describe_screen`)\n- Input: synthetic 756x756 red image with a blue square in the center\n- Description: **{}**\n- Took {:.1}s on CPU\n",
                ans, t0.elapsed().as_secs_f64()
            ));
            println!("Moondream description: {}", ans);
        }
        #[cfg(not(feature = "local-brain"))]
        bail!("Vision smoke requires local-brain feature");
    }

    let md_path = work.join("SMOKE_SUMMARY.md");
    std::fs::write(&md_path, &report)?;
    println!("\n{}", report);
    println!("Wrote summary to {}", md_path.display());
    Ok(())
}

#[cfg(test)]
mod cli_pack_activation_tests {
    use super::*;
    use freedive::models::catalog::vision_bundle;

    #[test]
    fn pack_activation_maps_selectors_to_active_presets() {
        let cfg = Config::default();

        // Default one-time download: 0.5B brain + bilingual Whisper small Q8, auto-detects only bn/en.
        let one = freedive::models::default_setup_bundles();
        let one_cfg = compute_pack_activation(&cfg, &one, Some("default"));
        assert_eq!(one_cfg.brain_preset(), BrainPreset::Fast);
        assert_eq!(one_cfg.stt_preset(), SttPreset::SmallMulti);
        assert_eq!(one_cfg.stt_language, "auto");

        // Legacy "balanced" selector also downloads only the lean non-overlapping Bangla+English pack.
        let legacy_bal = compute_pack_activation(&cfg, &one, Some("balanced"));
        assert_eq!(legacy_bal.stt_preset(), SttPreset::SmallMulti);
        assert_eq!(legacy_bal.brain_preset(), BrainPreset::Fast);

        // Bangla-only forced mode uses the SAME bilingual model (no extra download).
        let bn = compute_pack_activation(&cfg, &[], Some("bangla"));
        assert_eq!(bn.stt_preset(), SttPreset::SmallMulti);
        assert_eq!(bn.stt_language, "bn");

        // English-only light pack downloads tiny.en Q8 (~44 MB) and forces English.
        let en_bundles = resolve_bundle_selector("english", cfg.brain_preset(), cfg.stt_preset()).unwrap();
        assert!(en_bundles.iter().any(|b| b.id == "stt-tiny-en"));
        let en_cfg = compute_pack_activation(&cfg, &en_bundles, Some("english"));
        assert_eq!(en_cfg.brain_preset(), BrainPreset::Fast);
        assert_eq!(en_cfg.stt_preset(), SttPreset::TinyEn);
        assert_eq!(en_cfg.stt_language, "en");

        // Switching back to auto on the bilingual model works via compute_pack_activation("multilingual").
        let ml = compute_pack_activation(&en_cfg, &[], Some("multilingual"));
        assert_eq!(ml.stt_preset(), SttPreset::SmallMulti);
        assert_eq!(ml.stt_language, "auto");

        let bf = compute_pack_activation(&cfg, &[], Some("brain-fast"));
        assert_eq!(bf.brain_preset(), BrainPreset::Fast);

        let vision = compute_pack_activation(&cfg, &[vision_bundle()], Some("vision"));
        assert!(vision.vision_enabled);
    }
}
