//! Task orchestration: instant commands, question answering, local-LLM perceive-decide-act loop,
//! cancellation (double-Esc / Stop pill), physical user priority, voice turns and queued jobs.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::Result;
use crossbeam_channel::{unbounded, Receiver, Sender};

use crate::brain::{observe_desktop, Brain, BrainRequest, HeuristicBrain};
#[cfg(feature = "local-brain")]
use crate::brain::qwen::QwenBrain;
use crate::cancel::CancelToken;
use crate::commands::executor::ActionExecutor;
use crate::commands::instant::{looks_like_question, parse_instant};
use crate::commands::Action;
use crate::config::{Config, SpeedPreset};
use crate::desktop::{DesktopBackend, Pacing};
use crate::event::{AgentEvent, EventBus};
use crate::models::downloader::bundle_ready;
use crate::models::catalog::brain_bundle;
use crate::overlay::{OverlayShape, OverlaySink};
use crate::paths::{truncate_utf8, Paths};
use crate::speech::SpeechBridge;
use crate::{lock, read, write};

#[derive(Clone, Debug)]
pub struct TaskOptions {
    pub auto_confirm: bool,
    pub max_steps: Option<u32>,
    pub allow_instant: bool,
    pub speak_result: bool,
    pub force_neural_brain: bool,
}

impl Default for TaskOptions {
    fn default() -> Self {
        Self {
            auto_confirm: false,
            max_steps: None,
            allow_instant: true,
            speak_result: false,
            force_neural_brain: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskStatus {
    Done,
    Stopped,
    Failed,
}

#[derive(Clone, Debug)]
pub struct TaskResult {
    pub status: TaskStatus,
    pub summary: String,
    pub steps_taken: usize,
}

impl TaskResult {
    pub fn done(summary: impl Into<String>, steps: usize) -> Self {
        Self { status: TaskStatus::Done, summary: summary.into(), steps_taken: steps }
    }
}

#[derive(Clone, Debug)]
pub enum QueuedJob {
    Text(String),
    Voice { prompt: Option<String> },
}

/// Runs tasks sequentially on an internal worker when `enqueue_text` / `enqueue_voice` is used
/// so a hotkey press never launches two mouse-controlling loops at once.
pub struct Agent {
    pub desktop: Arc<dyn DesktopBackend>,
    pub executor: Arc<ActionExecutor>,
    pub overlay: Arc<dyn OverlaySink>,
    pub speech: Arc<dyn SpeechBridge>,
    pub events: EventBus,
    pub paths: Paths,
    pub config: RwLock<Config>,
    pub brain: RwLock<Arc<dyn Brain>>,
    heuristic_brain: Arc<HeuristicBrain>,
    active_cancel: Mutex<CancelToken>,
    voice_cancel: Mutex<CancelToken>,
    running_task: AtomicBool,
    pub confirming_with_dialogs: AtomicBool,
    job_tx: Mutex<Option<Sender<QueuedJob>>>,
    job_rx: Mutex<Option<Receiver<QueuedJob>>>,
    worker_started: AtomicBool,
    queued_jobs: Arc<Mutex<Vec<String>>>,
}

impl Agent {
    pub fn new(
        desktop: Arc<dyn DesktopBackend>,
        overlay: Arc<dyn OverlaySink>,
        speech: Arc<dyn SpeechBridge>,
        paths: Paths,
        config: Config,
        events: EventBus,
    ) -> Self {
        let sim = desktop.platform_name() == "simulated";
        let executor = ActionExecutor::new(
            desktop.clone(),
            overlay.clone(),
            speech.clone(),
            paths.screenshots_dir.clone(),
            Arc::new(|reason| {
                // Overridden by main/HUD; safe default off GUI is false for safety.
                let _ = reason;
                false
            }),
        );
        executor.configure(
            config.confirm_risky_actions,
            config.overlay_enabled && !sim || config.overlay_enabled,
            config.overlay_duration_ms,
            &config.overlay_color,
            config.speed.user_priority_window_ms(),
        );

        #[cfg(feature = "local-brain")]
        let paths_dir = paths.models_dir.clone();
        #[cfg(feature = "local-brain")]
        let initial_brain: Arc<dyn Brain> = Arc::new(QwenBrain::new(
            paths_dir,
            config.brain_preset(),
            config.llm_temperature,
        ));
        #[cfg(not(feature = "local-brain"))]
        let initial_brain: Arc<dyn Brain> = Arc::new(HeuristicBrain::new());

        if let Some(v) = crate::vision::build_vision_describer(&paths.models_dir) {
            executor.set_vision(v);
        }

        let (job_tx, job_rx) = unbounded::<QueuedJob>();
        Self {
            desktop,
            executor: Arc::new(executor),
            overlay,
            speech,
            events,
            paths,
            config: RwLock::new(config),
            brain: RwLock::new(initial_brain),
            heuristic_brain: Arc::new(HeuristicBrain::new()),
            active_cancel: Mutex::new(CancelToken::new()),
            voice_cancel: Mutex::new(CancelToken::new()),
            running_task: AtomicBool::new(false),
            confirming_with_dialogs: AtomicBool::new(false),
            job_tx: Mutex::new(Some(job_tx)),
            job_rx: Mutex::new(Some(job_rx)),
            worker_started: AtomicBool::new(false),
            queued_jobs: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn reload_config(&self) -> Config {
        let cfg = Config::load_from_paths(&self.paths);
        self.apply_config(&cfg);
        *write(&self.config) = cfg.clone();
        cfg
    }

    pub fn update_config<F>(&self, edit: F) -> Result<Config>
    where
        F: FnOnce(&mut Config),
    {
        let mut next = read(&self.config).clone();
        edit(&mut next);
        next = next.sanitized();
        next.save_to_paths(&self.paths)?;
        self.apply_config(&next);
        *write(&self.config) = next.clone();
        self.events.emit(AgentEvent::ConfigChanged);
        Ok(next)
    }

    pub fn apply_config(&self, cfg: &Config) {
        self.executor.configure(
            cfg.confirm_risky_actions,
            cfg.overlay_enabled,
            cfg.overlay_duration_ms,
            &cfg.overlay_color,
            cfg.speed.user_priority_window_ms(),
        );
        self.speech.invalidate_stt();
        self.speech.apply_speech_preferences(&cfg.voice, cfg.voice_speed, &cfg.stt_language);
        if cfg.vision_enabled || crate::vision::vision_ready(&self.paths.models_dir) {
            if let Some(v) = crate::vision::build_vision_describer(&self.paths.models_dir) {
                self.executor.set_vision(v);
            }
        }
        read(&self.brain).apply_runtime_config(cfg);
    }

    pub fn current_brain_label(&self) -> String {
        let model_ready = self.neural_brain_ready();
        if model_ready {
            read(&self.config).brain_preset().label().to_string()
        } else {
            "Instant built-in (download local brain for full autonomy)".into()
        }
    }

    pub fn neural_brain_ready(&self) -> bool {
        let cfg = read(&self.config);
        let b = brain_bundle(cfg.brain_preset());
        bundle_ready(&self.paths.models_dir, &b)
            || bundle_ready(&self.paths.models_dir, &brain_bundle(crate::models::catalog::BrainPreset::Fast))
    }

    pub fn is_running_task(&self) -> bool {
        self.running_task.load(Ordering::Acquire)
    }

    pub fn queued_jobs_snapshot(&self) -> Vec<String> {
        lock(&self.queued_jobs).clone()
    }

    /// Stop the currently running task and any in-progress listening/speaking — NEVER closes the app or user's windows.
    pub fn stop_current_task(&self) {
        lock(&self.active_cancel).cancel();
        lock(&self.voice_cancel).cancel();
        self.overlay.clear();
        self.events.emit(AgentEvent::TaskStopped);
        self.events.emit(AgentEvent::Status { text: "Task stopped. Freedive is still running.".into() });
    }

    pub fn start_worker(self: &Arc<Self>) {
        if self.worker_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let rx = match self.job_rx.lock().map(|mut g| g.take()) {
            Ok(Some(r)) => r,
            _ => return,
        };
        let me = Arc::clone(self);
        std::thread::Builder::new()
            .name("freedive-agent-worker".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        QueuedJob::Text(goal) => {
                            remove_first_matching(&me, &goal);
                            let cfg = read(&me.config).clone();
                            let opts = TaskOptions {
                                auto_confirm: false,
                                max_steps: None,
                                allow_instant: cfg.prefer_instant_commands,
                                speak_result: cfg.speak_responses,
                                force_neural_brain: false,
                            };
                            let r = me.run_task(&goal, &opts);
                            me.events.emit(AgentEvent::Status { text: r.summary });
                        }
                        QueuedJob::Voice { prompt } => {
                            let _ = me.run_voice_turn(prompt.as_deref(), false);
                        }
                    }
                }
            })
            .expect("spawn agent worker");
    }

    pub fn enqueue_text(&self, goal: impl Into<String>) {
        let g = goal.into();
        if g.trim().is_empty() {
            return;
        }
        lock(&self.queued_jobs).push(g.clone());
        if let Some(tx) = lock(&self.job_tx).as_ref() {
            let _ = tx.send(QueuedJob::Text(g.clone()));
        }
        self.events.emit(AgentEvent::Status { text: format!("Queued: {g}") });
    }

    pub fn enqueue_voice(&self, prompt: Option<String>) {
        if self.is_running_task() {
            // User pressed hotkey while a task is running -> interrupt current speech/task and listen fresh.
            self.stop_current_task();
        }
        let vc = CancelToken::new();
        *lock(&self.voice_cancel) = vc;
        if let Some(tx) = lock(&self.job_tx).as_ref() {
            let _ = tx.send(QueuedJob::Voice { prompt });
        }
    }

    /// Run a voice turn synchronously (listens through SpeechBridge and executes what it hears).
    pub fn run_voice_turn(&self, prompt: Option<&str>, auto_confirm: bool) -> TaskResult {
        let vc = {
            let mut g = lock(&self.voice_cancel);
            if g.is_cancelled() {
                *g = CancelToken::new();
            }
            g.clone()
        };
        let hint = prompt.unwrap_or("Listening — say a command").to_string();
        self.events.emit(AgentEvent::Listening { hint });
        match self.speech.listen(prompt, &vc) {
            Ok(heard) => {
                let heard_clean = heard.trim().to_string();
                if heard_clean.is_empty() || vc.is_cancelled() {
                    return TaskResult { status: TaskStatus::Stopped, summary: "Listening cancelled.".into(), steps_taken: 0 };
                }
                self.events.emit(AgentEvent::Transcript { text: heard_clean.clone() });
                let mut opts = TaskOptions::default();
                opts.auto_confirm = auto_confirm;
                opts.allow_instant = read(&self.config).prefer_instant_commands;
                opts.speak_result = read(&self.config).speak_responses;
                self.run_task(&heard_clean, &opts)
            }
            Err(e) => {
                if vc.is_cancelled() {
                    TaskResult { status: TaskStatus::Stopped, summary: "Voice input stopped.".into(), steps_taken: 0 }
                } else {
                    let msg = e.to_string();
                    self.events.emit(AgentEvent::Error { message: msg.clone() });
                    TaskResult { status: TaskStatus::Failed, summary: msg, steps_taken: 0 }
                }
            }
        }
    }

    pub fn run_task(&self, goal: &str, opts: &TaskOptions) -> TaskResult {
        if self.running_task.swap(true, Ordering::AcqRel) {
            TaskResult {
                status: TaskStatus::Failed,
                summary: "Freedive is already working on a task. Press Esc twice or click Stop to stop it first.".into(),
                steps_taken: 0,
            }
        } else {
            self.run_task_guarded(goal, opts)
        }
    }

    fn run_task_guarded(&self, goal: &str, opts: &TaskOptions) -> TaskResult {
        struct BusyGuard<'a>(&'a AtomicBool);
        impl Drop for BusyGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _busy = BusyGuard(&self.running_task);

        let raw_goal = clean_goal_prefix(goal);
        if raw_goal.is_empty() {
            return TaskResult::done("Tell me what you'd like to do on your computer.", 0);
        }

        // Stop phrases ("stop", "never mind", "cancel") never run on the PC.
        if is_stop_phrase(&raw_goal) {
            self.stop_current_task();
            return TaskResult { status: TaskStatus::Stopped, summary: "Stopped the current task. Freedive is still running.".into(), steps_taken: 0 };
        }

        let task_token = CancelToken::new();
        *lock(&self.active_cancel) = task_token.clone();

        self.events.emit(AgentEvent::TaskStarted { goal: raw_goal.clone() });
        self.events.emit(AgentEvent::Status { text: format!("Working on: {raw_goal}") });
        write_log_line(&self.paths, &format!("TASK START: {raw_goal}"));

        // Remember natural phrases like "remember that I use chrome for work".
        if let Some(note) = extract_memory_request(&raw_goal) {
            let msg = match self.paths.append_instruction(&note) {
                Ok(saved) => format!("Got it — I'll remember: \"{saved}\""),
                Err(e) => format!("Couldn't save that note: {e}"),
            };
            return self.finish_task(&raw_goal, TaskStatus::Done, msg, 0, opts.speak_result, &task_token);
        }

        let cfg = read(&self.config).clone();
        let pacing = Pacing::from_config(&cfg);

        // 1. Fast deterministic parser for clear commands ("open notepad", "press alt+f4", "screenshot", "set volume up").
        if opts.allow_instant && cfg.prefer_instant_commands && !opts.force_neural_brain {
            if let Some(actions) = parse_instant(&raw_goal) {
                let n = actions.len();
                return self.execute_planned_steps(&raw_goal, actions, opts.auto_confirm, pacing, opts.speak_result, &task_token, format!("Did {n} step{} for: {raw_goal}", if n == 1 { "" } else { "s" }));
            }
        }

        // 2. Answer short factual / meta questions without moving the mouse unnecessarily.
        if looks_like_question(&raw_goal) {
            let obs = observe_desktop(self.desktop.as_ref(), &mut None, true);
            let ctx = obs.compact_prompt(&raw_goal, 20, 30);
            let answer = self.brain_or_heuristic(opts.force_neural_brain).answer(&raw_goal, &ctx);
            match answer {
                Ok(ans) => {
                    let cleaned = clean_assistant_reply(&ans);
                    self.events.emit(AgentEvent::AssistantText { text: cleaned.clone() });
                    return self.finish_task(&raw_goal, TaskStatus::Done, cleaned, 0, true, &task_token);
                }
                Err(e) => {
                    let msg = e.to_string();
                    self.events.emit(AgentEvent::Error { message: msg.clone() });
                    return self.finish_task(&raw_goal, TaskStatus::Failed, msg, 0, opts.speak_result, &task_token);
                }
            }
        }

        // 3. Full perceive-decide-act loop.
        let max_steps = opts.max_steps.unwrap_or_else(|| cfg.max_steps()).clamp(1, 60);
        let brain = self.brain_or_heuristic(opts.force_neural_brain);
        let mut history: Vec<String> = Vec::new();
        let mut last_frame: Option<std::sync::Arc<crate::perception::frame::Frame>> = None;
        let mut steps_done = 0usize;
        let mut failures = 0u32;
        let mut recent_signatures: Vec<String> = Vec::new();
        let mut last_summary = String::new();
        let mut used_fallback_brain = false;

        for step in 0..max_steps {
            if task_token.is_cancelled() {
                return self.finish_task(&raw_goal, TaskStatus::Stopped, "Task stopped by you.".into(), steps_done, false, &task_token);
            }

            // Observe (UIA tree + foreground + window titles; OCR on first turn or when UI tree is sparse).
            self.events.emit(AgentEvent::Status { text: format!("Observing screen (step {})", step + 1) });
            let pre_obs = observe_desktop(self.desktop.as_ref(), &mut last_frame, false);
            let need_ocr = step == 0 || pre_obs.elements.len() < 20 || history.iter().last().map(|h| h.contains("Click") || h.contains("click")).unwrap_or(false);
            let obs = if need_ocr {
                let ocr_lines = match &pre_obs.frame {
                    Some(f) => self.desktop.ocr(f).unwrap_or_default().into_iter().take(90).collect(),
                    None => Vec::new(),
                };
                crate::perception::Observation { ocr_lines, ..pre_obs }
            } else {
                pre_obs
            };
            let screen_prompt = obs.compact_prompt(&raw_goal, 45, 32);

            let req = BrainRequest {
                goal: raw_goal.clone(),
                vs: self.desktop.virtual_screen(),
                screen_prompt: screen_prompt.clone(),
                history: history.clone(),
                user_notes: self.paths.load_instructions(),
                remaining_steps: (max_steps - step) as usize,
            };

            self.events.emit(AgentEvent::Thinking { text: format!("Planning next step ({})", brain.name()) });
            let decision = match brain.decide(&req) {
                Ok(d) => d,
                Err(e) => {
                    let msg = e.to_string();
                    if !used_fallback_brain && is_missing_model_error(&msg) {
                        used_fallback_brain = true;
                        self.events.emit(AgentEvent::Status {
                            text: "Local Qwen brain weights aren't installed yet — using instant built-in planner. Run 'freedive models download balanced' (or Download models in HUD) for full multi-step autonomy.".into(),
                        });
                        let d = self.heuristic_brain.decide(&req).unwrap_or_else(|e| crate::brain::BrainDecision::finished(format!("{e}")));
                        d
                    } else {
                        return self.finish_task(&raw_goal, TaskStatus::Failed, format!("Planning error: {msg}"), steps_done, opts.speak_result, &task_token);
                    }
                }
            };

            if task_token.is_cancelled() {
                return self.finish_task(&raw_goal, TaskStatus::Stopped, "Task stopped by you.".into(), steps_done, false, &task_token);
            }

            if !decision.actions.is_empty() {
                for a in &decision.actions {
                    if task_token.is_cancelled() {
                        return self.finish_task(&raw_goal, TaskStatus::Stopped, "Task stopped by you.".into(), steps_done, false, &task_token);
                    }
                    steps_done += 1;
                    let short = a.short_label();
                    self.events.emit(AgentEvent::StepStarted { index: steps_done, description: short.clone() });
                    self.events.emit(AgentEvent::Status { text: short.clone() });
                    match self.executor.execute(a, pacing, &task_token, opts.auto_confirm) {
                        Ok(out) => {
                            failures = 0;
                            recent_signatures.clear();
                            let detail = truncate_utf8(&out.summary, 260).to_string();
                            self.events.emit(AgentEvent::StepFinished { index: steps_done, ok: true, detail: detail.clone() });
                            last_summary = out.summary.clone();
                            history.push(format!("Step {steps_done}: {short} -> OK ({detail})"));
                            // Immediate feedback for Speak / Listen actions:
                            if matches!(a, Action::Speak { .. }) {
                                self.events.emit(AgentEvent::Speaking { text: out.summary.clone() });
                            }
                        }
                        Err(err) => {
                            if task_token.is_cancelled() {
                                self.events.emit(AgentEvent::StepFinished { index: steps_done, ok: false, detail: "Stopped".into() });
                                return self.finish_task(&raw_goal, TaskStatus::Stopped, "Task stopped by you.".into(), steps_done, false, &task_token);
                            }
                            let emsg = truncate_utf8(&err.to_string(), 220).to_string();
                            self.events.emit(AgentEvent::StepFinished { index: steps_done, ok: false, detail: emsg.clone() });
                            history.push(format!("Step {steps_done}: {short} -> FAILED: {emsg}"));
                            failures += 1;
                            write_log_line(&self.paths, &format!("STEP FAIL ({emsg}): {short}"));
                            if failures >= 3 {
                                let summary = format!("I stopped after {} steps because several actions failed in a row. Last issue: {emsg}", steps_done);
                                return self.finish_task(&raw_goal, TaskStatus::Failed, summary, steps_done, opts.speak_result, &task_token);
                            }
                            // Skip rest of this batch on error so LLM re-observes fresh screen.
                            break;
                        }
                    }
                    recent_signatures.push(a.compact_json());
                    if recent_signatures.len() > 4 {
                        recent_signatures.remove(0);
                    }
                    if recent_signatures.len() == 4 && recent_signatures.windows(2).all(|w| w[0] == w[1]) {
                        let summary = if last_summary.is_empty() {
                            "Stopped a repeating loop — the same action repeated 4 times without progress.".to_string()
                        } else {
                            format!("Task finished with last step: {}", truncate_utf8(&last_summary, 200))
                        };
                        return self.finish_task(&raw_goal, TaskStatus::Done, summary, steps_done, opts.speak_result, &task_token);
                    }
                }
                let _ = &recent_signatures;
            }

            if decision.done {
                let summary = decision
                    .summary
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        if last_summary.is_empty() {
                            format!("Completed: {raw_goal}")
                        } else {
                            truncate_utf8(&last_summary, 300).to_string()
                        }
                    });
                return self.finish_task(&raw_goal, TaskStatus::Done, summary, steps_done, opts.speak_result, &task_token);
            }

            if decision.actions.is_empty() {
                if let Some(msg) = decision.summary {
                    self.events.emit(AgentEvent::AssistantText { text: msg.clone() });
                    last_summary = msg;
                } else {
                    history.push(format!("Planner returned no actions at step {} (remaining {} steps).", step + 1, max_steps - step - 1));
                }
            }

            if step + 1 < max_steps {
                let _ = task_token.sleep(Duration::from_millis(250));
            }
        }

        let summary = if last_summary.is_empty() {
            format!("Reached the {max_steps}-step limit for this task (last steps: {}). Ask me to continue or raise max_task_steps in config.", format_last_steps(&history))
        } else {
            format!("Reached step limit ({max_steps}). Latest status: {}", truncate_utf8(&last_summary, 200))
        };
        self.finish_task(&raw_goal, TaskStatus::Done, summary, steps_done, opts.speak_result, &task_token)
    }

    fn brain_or_heuristic(&self, force_neural: bool) -> Arc<dyn Brain> {
        if force_neural {
            return read(&self.brain).clone();
        }
        let active_brain_installed = {
            let cfg = read(&self.config);
            bundle_ready(&self.paths.models_dir, &brain_bundle(cfg.brain_preset()))
        };
        if active_brain_installed {
            return read(&self.brain).clone();
        }
        Arc::new(InstantAwareBrain { inner: self.heuristic_brain.clone() })
    }

    fn execute_planned_steps(
        &self,
        goal: &str,
        actions: Vec<Action>,
        auto_confirm: bool,
        pacing: Pacing,
        speak_result: bool,
        cancel: &CancelToken,
        default_summary: String,
    ) -> TaskResult {
        let mut done_count = 0usize;
        let mut last_detail = String::new();
        for a in &actions {
            if cancel.is_cancelled() {
                return self.finish_task(goal, TaskStatus::Stopped, "Task stopped by you.".into(), done_count, false, cancel);
            }
            done_count += 1;
            let desc = a.short_label();
            self.events.emit(AgentEvent::StepStarted { index: done_count, description: desc.clone() });
            self.events.emit(AgentEvent::Status { text: desc });
            match self.executor.execute(a, pacing, cancel, auto_confirm) {
                Ok(out) => {
                    if matches!(a, Action::Done { summary } if !summary.is_empty()) {
                        last_detail = out.summary.clone();
                    } else {
                        last_detail = out.summary.clone();
                    }
                    let detail = truncate_utf8(&out.summary, 260).to_string();
                    self.events.emit(AgentEvent::StepFinished { index: done_count, ok: true, detail });
                }
                Err(e) => {
                    if cancel.is_cancelled() {
                        return self.finish_task(goal, TaskStatus::Stopped, "Task stopped by you.".into(), done_count, false, cancel);
                    }
                    let msg = truncate_utf8(&e.to_string(), 300).to_string();
                    self.events.emit(AgentEvent::StepFinished { index: done_count, ok: false, detail: msg.clone() });
                    return self.finish_task(goal, TaskStatus::Failed, msg, done_count, speak_result, cancel);
                }
            }
        }
        let summary = if last_detail.is_empty() || last_detail.starts_with("Saved screenshot") {
            // Keep helpful specifics when meaningful (like OCR readback), otherwise simple completion.
            if last_detail.starts_with("Saved screenshot") {
                last_detail
            } else {
                default_summary
            }
        } else if actions.len() == 1 && matches!(actions[0], Action::ReadScreen | Action::DescribeScreen { .. } | Action::Screenshot { .. } | Action::Speak { .. } | Action::Done { .. }) {
            last_detail
        } else {
            default_summary
        };
        self.finish_task(goal, TaskStatus::Done, summary, done_count, speak_result, cancel)
    }

    fn finish_task(
        &self,
        goal: &str,
        status: TaskStatus,
        summary: String,
        steps: usize,
        speak_result: bool,
        _token: &CancelToken,
    ) -> TaskResult {
        self.overlay.clear();
        write_log_line(&self.paths, &format!("TASK END ({status:?}) goal={goal}: {summary}"));
        match status {
            TaskStatus::Stopped => {
                self.events.emit(AgentEvent::TaskStopped);
            }
            TaskStatus::Failed => {
                self.events.emit(AgentEvent::AssistantText { text: summary.clone() });
                self.events.emit(AgentEvent::Error { message: summary.clone() });
                self.events.emit(AgentEvent::TaskFinished { summary: summary.clone() });
            }
            TaskStatus::Done => {
                self.events.emit(AgentEvent::AssistantText { text: summary.clone() });
                self.events.emit(AgentEvent::TaskFinished { summary: summary.clone() });
            }
        }
        if speak_result && status == TaskStatus::Done {
            let to_speak = brief_spoken_summary(&summary);
            if !to_speak.is_empty() {
                self.events.emit(AgentEvent::Speaking { text: to_speak.clone() });
                let tts_cancel = CancelToken::new();
                if self.speech.is_enabled() {
                    let _ = self.speech.speak(&to_speak, &tts_cancel);
                }
            }
        }
        TaskResult { status, summary, steps_taken: steps }
    }

    /// Highlight a region briefly for HUD "preview/where is X" requests.
    pub fn flash_target(&self, rect: crate::perception::geometry::Rect) {
        self.overlay.show(
            vec![OverlayShape::Highlight { rect, color: crate::overlay::Color::TEAL, label: Some("Target".into()) }],
            1500,
        );
    }
}

struct InstantAwareBrain {
    inner: Arc<HeuristicBrain>,
}

impl Brain for InstantAwareBrain {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn decide(&self, req: &BrainRequest) -> Result<crate::brain::BrainDecision> {
        self.inner.decide(req)
    }

    fn answer(&self, question: &str, context: &str) -> Result<String> {
        self.inner.answer(question, context)
    }
}

fn remove_first_matching(agent: &Agent, goal: &str) {
    let mut q = lock(&agent.queued_jobs);
    if let Some(pos) = q.iter().position(|x| x == goal) {
        q.remove(pos);
    }
}

fn clean_goal_prefix(goal: &str) -> String {
    let mut s = goal.trim().to_string();
    loop {
        let low = s.to_ascii_lowercase();
        let mut stripped = false;
        for prefix in ["hey freedive,", "hey freedive", "hi freedive,", "hi freedive", "freedive,", "freedive:"] {
            if low.starts_with(prefix) {
                if let Some(rest) = s.get(prefix.len()..) {
                    s = rest.trim().to_string();
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped { break; }
    }
    s
}

pub fn is_stop_phrase(s: &str) -> bool {
    let l = s.trim().trim_end_matches(['.', '!']).to_ascii_lowercase();
    matches!(
        l.as_str(),
        "stop" | "stop it" | "stop now" | "cancel" | "cancel task" | "abort" | "never mind" | "nevermind" | "stop task" | "stop doing that" | "থামো"
    )
}

fn extract_memory_request(goal: &str) -> Option<String> {
    let low = goal.to_ascii_lowercase();
    for prefix in ["remember that ", "remember this: ", "remember: ", "keep in mind that "] {
        if low.starts_with(prefix) {
            let note = goal.get(prefix.len()..).unwrap_or("").trim().trim_end_matches('.').to_string(); let note = note.trim().trim_end_matches('.').to_string();
            if !note.is_empty() {
                return Some(note);
            }
        }
    }
    None
}

fn is_missing_model_error(msg: &str) -> bool {
    let l = msg.to_ascii_lowercase();
    l.contains("weights") && l.contains("not installed") || l.contains("not installed in") || l.contains("no such file") || l.contains("cannot find")
}

fn clean_assistant_reply(raw: &str) -> String {
    let t = raw.trim();
    let mut out = String::new();
    for l in t.lines() {
        let s = l.trim();
        if s.starts_with("```") {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(s);
        if out.len() > 1_000 {
            break;
        }
    }
    truncate_utf8(out.trim(), 1_000).to_string()
}

fn brief_spoken_summary(summary: &str) -> String {
    let s = summary.trim();
    if s.len() <= 240 {
        return s.to_string();
    }
    let head = truncate_utf8(s, 240);
    let end = head.rfind(' ').unwrap_or(head.len());
    format!("{}...", &head[..end])
}

fn format_last_steps(history: &[String]) -> String {
    if history.is_empty() {
        return "no actions completed".into();
    }
    let last: Vec<&str> = history.iter().rev().take(3).map(|s| s.as_str()).collect();
    last.into_iter().rev().map(|s| truncate_utf8(s, 90)).collect::<Vec<_>>().join("; ")
}

pub fn write_log_line(paths: &Paths, line: &str) {
    let _ = paths.ensure_all();
    let p: PathBuf = paths.log_file();
    let ts = crate::event::now_unix_ms();
    let entry = format!("[{ts}] {line}\n");
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(entry.as_bytes());
    }
}

/// User-supplied custom system prompt appended to user_notes when desired.
pub fn build_user_memory_and_notes(paths: &Paths, speed: SpeedPreset) -> String {
    let notes = paths.load_instructions();
    let note_speed = match speed {
        SpeedPreset::Deliberate => "Move deliberately, prefer UIA labels over raw coordinates, explain briefly.",
        SpeedPreset::Balanced => "Use balanced pacing and verify changes on screen.",
        SpeedPreset::Fast => "Keep steps minimal and combine safe consecutive steps.",
    };
    if notes.is_empty() {
        note_speed.to_string()
    } else {
        format!("{note_speed}\n{notes}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::executor::ActionExecutor;
    use crate::overlay::MemoryOverlay;
    use crate::speech::NullSpeechBridge;

    #[allow(dead_code)]
    struct AgreedConfirm;

    fn make_agent(auto_confirm_default: bool) -> (Arc<Agent>, Arc<crate::desktop::SimulatedDesktop>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        paths.ensure_all().unwrap();
        let sim = Arc::new(crate::desktop::SimulatedDesktop::new());
        let ov = Arc::new(MemoryOverlay::default());
        let sp = Arc::new(NullSpeechBridge::default());
        let events = EventBus::new();
        let cfg = Config { confirm_risky_actions: true, speak_responses: false, ..Default::default() };
        let agent = Arc::new(Agent::new(sim.clone(), ov, sp, paths.clone(), cfg, events));
        agent.executor.set_confirm_handler(Arc::new(move |_| auto_confirm_default));
        (agent, sim, dir)
    }

    #[test]
    fn instant_open_and_type_task_succeeds_without_model_weights() {
        let (agent, sim, _dir) = make_agent(true);
        let mut opts = TaskOptions::default();
        opts.auto_confirm = true;
        let r = agent.run_task("open notepad and type hello from Freedive", &opts);
        assert_eq!(r.status, TaskStatus::Done, "got {:?}", r);
        assert_eq!(sim.typed_text_in("Notepad"), "hello from Freedive");
        assert!(!agent.is_running_task(), "busy flag should be cleared");
    }

    #[test]
    fn stop_pill_stops_task_but_leaves_open_windows_and_agent_alive() {
        let (agent, sim, _dir) = make_agent(true);
        sim.open_app("notepad").unwrap();
        let sub = agent.events.subscribe();
        agent.stop_current_task();
        assert!(sim.window_exists("notepad"), "Stop pill must not close Notepad!");
        assert!(!sim.window_exists("nonexistent"));
        // And subsequent tasks still run fine afterwards.
        let r = agent.run_task("open calculator", &TaskOptions::default());
        assert_eq!(r.status, TaskStatus::Done, "got {:?}", r);
        assert!(sim.window_exists("calculator"));
        drop(sub);
    }

    #[test]
    fn pre_cancelled_task_cannot_act_on_desktop() {
        let (agent, sim, _dir) = make_agent(true);
        agent.stop_current_task();
        // Pre-cancelled active_cancel doesn't leak into new run_task (fresh token per task is by design).
        let r = agent.run_task("press esc", &TaskOptions::default());
        assert_eq!(r.status, TaskStatus::Done);
        // Direct cancel token check:
        let tok = CancelToken::new();
        tok.cancel();
        let r2 = agent.executor.execute(
            &Action::Open { target: "chrome".into() },
            Pacing::cli(),
            &tok,
            true,
        );
        assert!(r2.is_err());
        assert!(sim.typed_log().is_empty());
    }

    #[test]
    fn remember_instruction_persists_to_instructions_file() {
        let (agent, _sim, _dir) = make_agent(true);
        let r = agent.run_task("remember that I prefer Dark Mode in all apps", &TaskOptions::default());
        assert_eq!(r.status, TaskStatus::Done);
        assert!(agent.paths.load_instructions().contains("Dark Mode"));
    }

    #[test]
    fn background_queue_runs_jobs_sequentially_and_stops_cleanly() {
        let (agent, sim, _dir) = make_agent(true);
        agent.start_worker();
        agent.enqueue_text("open notepad");
        agent.enqueue_text("open calculator");
        for _ in 0..80 {
            if sim.window_exists("notepad") && sim.window_exists("calculator") && !agent.is_running_task() {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(sim.window_exists("notepad") && sim.window_exists("calculator"));
        assert!(agent.queued_jobs_snapshot().is_empty());
    }

    #[test]
    fn question_about_screen_reads_without_clicking() {
        let (agent, sim, _dir) = make_agent(true);
        let clicks_before = sim.click_log().len();
        let r = agent.run_task("what is on my screen?", &TaskOptions::default());
        assert_eq!(r.status, TaskStatus::Done, "{:?}", r);
        assert_eq!(sim.click_log().len(), clicks_before);
    }

    #[test]
    fn confirmation_denied_blocks_risky_shell_and_keeps_desktop_untouched() {
        let (agent, sim, _dir) = make_agent(false);
        let r = agent.executor.execute(
            &Action::Shell { command: "del C:/important.txt".into() },
            Pacing::cli(),
            &CancelToken::new(),
            false,
        );
        assert!(r.is_err(), "destructive shell must fail when confirmation declined");
        assert!(r.unwrap_err().to_string().contains("declined"));
        assert!(!agent.is_running_task());
        assert_eq!(sim.key_log().len(), 0);
    }

    #[test]
    fn action_executor_is_present() {
        let _ty: Option<Arc<ActionExecutor>> = None;
        let _ev = AgentEvent::TaskFinished { summary: "x".into() };
    }
}
