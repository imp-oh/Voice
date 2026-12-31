//! Own code: the call-style floating pill bar UI (expanded panels + dictation injection).

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align, Color32, FontId, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use crate::asr::{self, WorkerConfig};
use crate::audio;
use crate::bus::*;
use crate::pipeline;
use crate::playback;
use crate::tts::{self, TtsConfig, TtsMsg};
use crate::win;

pub const COLLAPSED_W: f32 = 540.0;
pub const COLLAPSED_H: f32 = 84.0;
const PILL_W: f32 = 540.0;
const PILL_H: f32 = 84.0;
const CARD_RADIUS: f32 = 42.0;
const CARD_TOP_GAP: f32 = 10.0;
const HISTORY_LIST_H: f32 = 236.0;
const HISTORY_FOOTER_H: f32 = 22.0;
const HISTORY_TOTAL_H: f32 = 376.0; // 84 pill + 10 gap + 246 list + 4 + 22 footer + 10 bottom
const SETTINGS_BODY_H: f32 = 462.0;
const SETTINGS_TOTAL_H: f32 = 566.0; // 84 pill + 10 gap + 462 body + 10 bottom
const SPEAK_BODY_H: f32 = 130.0;
const SPEAK_TOTAL_H: f32 = 234.0; // 84 pill + 10 gap + 130 body + 10 bottom
const MASCOT_ANIM_SIZE: usize = 144;
const MASCOT_ANIM_FRAMES: usize = 16;
const MASCOT_ANIM_MOODS: usize = 16;
static MASCOT_ANIMS_BLOB: &[u8] = include_bytes!("../mascot_anims_144.bin");

const WINDOW_BG: Color32 = Color32::from_rgb(11, 12, 16);
const PILL_BG: Color32 = Color32::from_rgb(23, 25, 31);
const PANEL_BG: Color32 = Color32::from_rgb(23, 25, 31);
const MUTED: Color32 = Color32::from_rgb(150, 160, 176);
const FAINT: Color32 = Color32::from_rgb(104, 114, 130);
const ORANGE: Color32 = Color32::from_rgb(255, 159, 10);
const YELLOW: Color32 = Color32::from_rgb(255, 214, 10);
const AMBER: Color32 = Color32::from_rgb(245, 179, 66);
const RED: Color32 = Color32::from_rgb(229, 72, 77);
const RED_HOVER: Color32 = Color32::from_rgb(242, 89, 94);
// Apple HIG dark-mode semantic palette (System Settings look)
const SF_LABEL: Color32 = Color32::from_rgb(245, 245, 247);
const SF_SECONDARY: Color32 = Color32::from_rgb(160, 168, 182);
const SF_TERTIARY: Color32 = Color32::from_rgb(104, 112, 126);
const SF_GROUP: Color32 = Color32::from_rgb(30, 33, 42); // grouped cards tuned to the pill slate
const SF_CELL: Color32 = Color32::from_rgb(42, 46, 57); // controls (popup / push buttons)
const SF_CELL_HOVER: Color32 = Color32::from_rgb(54, 59, 72);
const SF_SWITCH_OFF: Color32 = Color32::from_rgb(58, 62, 75);
const SF_SWITCH_ON: Color32 = Color32::from_rgb(52, 199, 89); // #34C759 systemGreen
const SF_RED: Color32 = Color32::from_rgb(255, 69, 58); // #FF453A systemRed
const BTN_R: f32 = 23.0; // one diameter for every circular pill button
const BTN_BG: Color32 = Color32::from_rgb(38, 41, 50);
const BTN_BG_HOVER: Color32 = Color32::from_rgb(56, 61, 74);
const BTN_BG_ACTIVE: Color32 = Color32::from_rgb(58, 45, 22);
const BTN_ICON: Color32 = Color32::from_rgb(210, 215, 224);
const MSG_AMBER: Color32 = Color32::from_rgb(242, 112, 20);
const MSG_INK: Color32 = Color32::from_rgb(255, 255, 255);

/// Speaker presets for read-aloud; instruction is sent as CosyVoice2 instruct2 style.
const VOICE_PRESETS: &[(&str, &str)] = &[
    ("默认", ""),
    ("温柔女声", "用温柔、亲切的年轻女声说这句话。"),
    ("沉稳男声", "用低沉、沉稳的男声说这句话。"),
    ("活泼少女", "用活泼、轻快的少女声音说这句话。"),
    ("新闻播报", "用清晰、标准的新闻播音腔说这句话。"),
    ("自定义", ""),
];
const VOICE_CUSTOM_IDX: usize = VOICE_PRESETS.len() - 1;

/// Speaker ids for the lightweight Kokoro-82M-v1.1-zh model (4 female + 4 male).
const KOKORO_VOICES: &[(&str, &str)] = &[
    ("zf_001", "女1"),
    ("zf_002", "女2"),
    ("zf_003", "女3"),
    ("zf_004", "女4"),
    ("zm_009", "男1"),
    ("zm_010", "男2"),
    ("zm_011", "男3"),
    ("zm_012", "男4"),
];

/// Downloadable ASR presets: (preset id, title, size note, target folder under models/).
const ASR_PRESETS: &[(&str, &str, &str, &str)] = &[
    ("qwen3-asr-1.7b", "Qwen3-ASR-1.7B", "4.4 GB · 推荐", "Qwen3-ASR-1.7B"),
    ("qwen3-asr-0.6b", "Qwen3-ASR-0.6B", "1.9 GB · 更轻快", "Qwen3-ASR-0.6B"),
];

/// Downloadable TTS presets: (preset id, title, size note, engine key, target folder under models/).
const TTS_PRESETS: &[(&str, &str, &str, &str, &str)] = &[
    ("cosyvoice2-0.5b", "CosyVoice2-0.5B", "3.8 GB · 风格指令", "cosyvoice2", "CosyVoice2-0.5B"),
    ("kokoro-82m-zh", "Kokoro-82M", "327 MB · 超轻快", "kokoro", "Kokoro-82M-v1.1-zh"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TtsEngine {
    CosyVoice2,
    Kokoro,
}

impl TtsEngine {
    fn as_str(self) -> &'static str {
        match self {
            TtsEngine::CosyVoice2 => "cosyvoice2",
            TtsEngine::Kokoro => "kokoro",
        }
    }
    fn from_str(s: &str) -> Self {
        if s == "kokoro" {
            TtsEngine::Kokoro
        } else {
            TtsEngine::CosyVoice2
        }
    }
    fn short_label(self) -> &'static str {
        match self {
            TtsEngine::CosyVoice2 => "CosyVoice2 0.5B",
            TtsEngine::Kokoro => "Kokoro 82M",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DownloadSource {
    ModelScope,
    HuggingFace,
}

impl DownloadSource {
    fn as_str(self) -> &'static str {
        match self {
            DownloadSource::ModelScope => "modelscope",
            DownloadSource::HuggingFace => "huggingface",
        }
    }
    fn from_str(s: &str) -> Self {
        if s == "huggingface" {
            DownloadSource::HuggingFace
        } else {
            DownloadSource::ModelScope
        }
    }
}

/// ASR model is usable once config.json and a finalized weights file exist at the top level.
pub fn asr_model_ready(dir: &std::path::Path) -> bool {
    if !dir.join("config.json").is_file() {
        return false;
    }
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok).any(|e| {
                let p = e.path();
                p.is_file() && p.extension().and_then(|x| x.to_str()) == Some("safetensors")
            })
        })
        .unwrap_or(false)
}

fn tts_model_ready(engine: TtsEngine, dir: &std::path::Path) -> bool {
    match engine {
        TtsEngine::CosyVoice2 => dir.join("cosyvoice2.yaml").is_file() && dir.join("llm.pt").is_file(),
        TtsEngine::Kokoro => {
            dir.join("config.json").is_file()
                && dir.join("kokoro-v1_1-zh.pth").is_file()
                && dir.join("voices").is_dir()
        }
    }
}

pub struct AppSettings {
    pub wav: Option<PathBuf>,
    pub device: Option<String>,
    pub ui_dump: Option<PathBuf>,
    pub app_log: Option<PathBuf>,
    pub config_file: Option<PathBuf>,
    pub no_inject: bool,
    pub tts: TtsConfig,
    pub default_speak_speed: f32,
    pub default_speak_voice_idx: usize,
    pub default_speak_custom: String,
    pub default_speak_ref_wav: Option<String>,
    pub default_speak_ref_text: String,
    pub default_always_on_top: bool,
    pub default_tts_engine: String,
    pub default_kokoro_voice_idx: usize,
    pub default_cosyvoice_dir: PathBuf,
    pub default_kokoro_dir: PathBuf,
    pub default_download_source: String,
    pub default_hotkeys: win::HotkeyConfig,
    pub models_dir: PathBuf,
    pub root_dir: PathBuf,
    pub download_script: PathBuf,
    pub download_python: PathBuf,
    pub download_log: Option<PathBuf>,
    pub bootstrap_script: PathBuf,
    pub bootstrap_log: Option<PathBuf>,
    pub runtime_python: PathBuf,
    pub startup_warnings: Vec<String>,
    pub worker: WorkerConfig,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Panel {
    History,
    Settings,
    Speak,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SettingsTab {
    Dictation,
    Speak,
    Hotkeys,
    Models,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SpeakState {
    Idle,
    Loading,
    Speaking,
    Paused,
    Done,
    Stopped,
}

#[derive(Clone)]
#[allow(dead_code)]
struct HistoryItem {
    text: String,
    language: String,
    at: String,
    duration_s: f32,
    latency_ms: f64,
}

#[derive(Clone)]
enum Status {
    Loading,
    Ready { device: String, load_s: f64 },
    Failed(String),
    Exited(String),
}

pub struct VoiceApp {
    ui_rx: Receiver<UiEvent>,
    ui_tx: Sender<UiEvent>,
    audio_tx: Sender<AudioMsg>,
    slot: SharedSlot,
    settings: AppSettings,
    stream: Option<cpal::Stream>,
    devices: Vec<String>,
    selected: usize,
    default_device: Option<String>,
    follow_default_device: bool,
    capture_device: Option<String>,
    capture_retry_at: Option<Instant>,
    capture_stale: bool,
    wav_stop: Option<Arc<AtomicBool>>,

    worker: Status,
    worker_gen: u64,
    worker_cfg: WorkerConfig,
    model_dir: PathBuf,
    picking_model: bool,
    interim_utt: Option<u64>,
    committed_utts: Vec<u64>,
    call_active: bool,
    call_started: Option<Instant>,
    active_utt: Option<u64>,
    utt_durations: HashMap<u64, f32>,
    interim: String,
    interim_language: String,
    interim_latency_ms: f64,
    history: Vec<HistoryItem>,

    level_target: f32,
    level_smooth: f32,
    levels: Vec<f32>,
    time: f32,
    mascot_anim_tex: Vec<egui::TextureHandle>,
    mascot_cheer_until: Option<Instant>,
    mascot_last_activity: Instant,

    banner: Option<(String, Instant)>,
    copied_tick: Option<Instant>,
    frames: u64,

    // pill bar state
    panel: Option<Panel>,
    window_h: f32,
    region_h: f32,
    region_scale: f32,
    hwnd: Option<isize>,
    window_styled: bool,
    always_on_top: bool,
    pointer_down_prev: bool,
    raised_above_foreground: bool,
    drag_anchor: Option<(i32, i32)>,
    hotkey: win::HotkeyController,
    hotkey_cfg: win::HotkeyConfig,
    hotkey_auto_fallback: bool,
    hotkey_fallback_idx: usize,
    hotkey_ok: bool,
    hotkey_detail: String,
    hotkey_commit_auto_fallback: bool,
    hotkey_commit_fallback_idx: usize,
    hotkey_commit_ok: bool,
    hotkey_commit_detail: String,
    capturing_hotkey: Option<HotkeyKind>,
    capture_hint: Option<String>,
    capture_prev_fg: isize,
    hotkey_speak_auto_fallback: bool,
    hotkey_speak_fallback_idx: usize,
    hotkey_speak_ok: bool,
    hotkey_speak_detail: String,
    // read-aloud (CosyVoice2 sidecar + cpal playback)
    tts_gen: u64,
    tts_started: bool,
    tts_tx: Option<Sender<TtsMsg>>,
    tts_status: Status,
    tts_restart_pending: bool,
    playback: Option<playback::PlaybackHandle>,
    speak_id: u64,
    speak_text: String,
    speak_state: SpeakState,
    speak_buffering: bool,
    settings_tab: SettingsTab,
    speak_speed: f32,
    speak_voice_idx: usize,
    speak_custom: String,
    speak_ref_wav: Option<String>,
    speak_ref_text: String,
    picking_ref_audio: bool,
    tts_engine: TtsEngine,
    kokoro_voice_idx: usize,
    cosyvoice_dir: PathBuf,
    kokoro_dir: PathBuf,
    picking_tts_dir: Option<TtsEngine>,
    // model downloader (Settings -> 模型)
    download_source: DownloadSource,
    download_running: bool,
    download_label: String,
    download_bytes: u64,
    download_files: u64,
    download_total: u64,
    download_stage: String,
    download_started: Option<Instant>,
    download_error: Option<String>,
    download_done: Option<(String, Instant)>,
    env_running: bool,
    env_component: &'static str,
    env_stage: String,
    env_started: Option<Instant>,
    env_error: Option<String>,
    env_done: Option<Instant>,
    custom_url: String,
    // dictation
    dictation_enabled: bool,
    auto_enter: bool,
    append_space: bool,
    app_log: Option<File>,
    started: Instant,
    injected_count: u32,
}

impl VoiceApp {
    pub fn new(cc: &eframe::CreationContext<'_>, mut settings: AppSettings) -> Self {
        setup_style(&cc.egui_ctx);
        install_system_fonts(&cc.egui_ctx);
        let mascot_anim_tex = load_mascot_anim_textures(&cc.egui_ctx);
        let startup_warnings = std::mem::take(&mut settings.startup_warnings);

        let (ui_tx, ui_rx) = mpsc::channel();
        let (audio_tx, audio_rx) = mpsc::channel();
        let slot = new_slot();
        pipeline::spawn_pipeline(audio_rx, ui_tx.clone(), slot.clone());
        let worker_cfg = settings.worker.clone();
        let speak_speed = settings.default_speak_speed.clamp(0.5, 1.5);
        let speak_voice_idx = settings.default_speak_voice_idx.min(VOICE_CUSTOM_IDX);
        let speak_custom = settings.default_speak_custom.clone();
        let speak_ref_wav = settings.default_speak_ref_wav.clone();
        let speak_ref_text = settings.default_speak_ref_text.clone();
        let always_on_top = settings.default_always_on_top;
        let tts_engine = TtsEngine::from_str(&settings.default_tts_engine);
        let kokoro_voice_idx = settings.default_kokoro_voice_idx.min(KOKORO_VOICES.len() - 1);
        let cosyvoice_dir = settings.default_cosyvoice_dir.clone();
        let kokoro_dir = settings.default_kokoro_dir.clone();
        let download_source = DownloadSource::from_str(&settings.default_download_source);
        let model_dir = settings.worker.model_dir.clone();
        let hotkey_cfg = settings.default_hotkeys.clone();
        let default_hotkeys = win::initial_hotkey_config();
        // Only untouched built-in defaults may auto-fallback when occupied; a shortcut
        // explicitly saved by the user is always registered verbatim and never overwritten.
        let hotkey_auto_fallback =
            hotkey_cfg.toggle.mods == default_hotkeys.toggle.mods && hotkey_cfg.toggle.vk == default_hotkeys.toggle.vk;
        let hotkey_commit_auto_fallback = hotkey_cfg.commit.mods == default_hotkeys.commit.mods
            && hotkey_cfg.commit.vk == default_hotkeys.commit.vk;
        let hotkey_speak_auto_fallback =
            hotkey_cfg.speak.mods == default_hotkeys.speak.mods && hotkey_cfg.speak.vk == default_hotkeys.speak.vk;
        asr::spawn_asr_thread(1, worker_cfg.clone(), slot.clone(), ui_tx.clone());
        let hotkey = win::spawn_hotkey_controller(ui_tx.clone(), hotkey_cfg.clone());

        let app_log = settings.app_log.as_ref().and_then(|p| {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            File::create(p).ok()
        });

        let snapshot = audio::input_snapshot().ok();
        let devices = snapshot.as_ref().map(|s| s.devices.clone()).unwrap_or_default();
        let default_dev = snapshot.and_then(|s| s.default);
        let explicit_idx = settings
            .device
            .as_ref()
            .filter(|d| !d.trim().is_empty())
            .and_then(|d| devices.iter().position(|n| n == d));
        let default_idx = default_dev.as_ref().and_then(|d| devices.iter().position(|n| n == d));
        let (follow_default_device, selected) = match explicit_idx {
            Some(i) => (false, i),
            None => (true, default_idx.unwrap_or(0)),
        };
        audio::spawn_device_watcher(ui_tx.clone());

        let mut app = Self {
            ui_rx,
            ui_tx,
            audio_tx,
            slot,
            settings,
            stream: None,
            devices,
            selected,
            default_device: default_dev,
            follow_default_device,
            capture_device: None,
            capture_retry_at: None,
            capture_stale: false,
            wav_stop: None,
            worker: Status::Loading,
            worker_gen: 1,
            worker_cfg,
            model_dir,
            picking_model: false,
            interim_utt: None,
            committed_utts: Vec::new(),
            call_active: false,
            call_started: None,
            active_utt: None,
            utt_durations: HashMap::new(),
            interim: String::new(),
            interim_language: String::new(),
            interim_latency_ms: 0.0,
            history: Vec::new(),
            level_target: 0.0,
            level_smooth: 0.0,
            levels: Vec::new(),
            time: 0.0,
            mascot_anim_tex,
            mascot_cheer_until: None,
            mascot_last_activity: Instant::now(),
            banner: None,
            copied_tick: None,
            frames: 0,
            panel: None,
            window_h: COLLAPSED_H,
            region_h: -1.0,
            region_scale: -1.0,
            hwnd: None,
            window_styled: false,
            always_on_top,
            pointer_down_prev: false,
            raised_above_foreground: false,
            drag_anchor: None,
            hotkey,
            hotkey_cfg,
            hotkey_auto_fallback,
            hotkey_fallback_idx: 0,
            hotkey_ok: false,
            hotkey_detail: String::new(),
            hotkey_commit_auto_fallback,
            hotkey_commit_fallback_idx: 0,
            hotkey_commit_ok: false,
            hotkey_commit_detail: String::new(),
            capturing_hotkey: None,
            capture_hint: None,
            capture_prev_fg: 0,
            hotkey_speak_auto_fallback,
            hotkey_speak_fallback_idx: 0,
            hotkey_speak_ok: false,
            hotkey_speak_detail: String::new(),
            tts_gen: 1,
            tts_started: false,
            tts_tx: None,
            tts_status: Status::Loading,
            tts_restart_pending: false,
            playback: None,
            speak_id: 0,
            speak_text: String::new(),
            speak_state: SpeakState::Idle,
            speak_buffering: false,
            settings_tab: SettingsTab::Dictation,
            speak_speed,
            speak_voice_idx,
            speak_custom,
            speak_ref_wav,
            speak_ref_text,
            picking_ref_audio: false,
            tts_engine,
            kokoro_voice_idx,
            cosyvoice_dir,
            kokoro_dir,
            picking_tts_dir: None,
            download_source,
            download_running: false,
            download_label: String::new(),
            download_bytes: 0,
            download_files: 0,
            download_total: 0,
            download_stage: String::new(),
            download_started: None,
            download_error: None,
            download_done: None,
            env_running: false,
            env_component: "download",
            env_stage: String::new(),
            env_started: None,
            env_error: None,
            env_done: None,
            custom_url: String::new(),
            dictation_enabled: true,
            auto_enter: false,
            append_space: false,
            app_log,
            started: Instant::now(),
            injected_count: 0,
        };
        for w in &startup_warnings {
            app.log_app(&format!("bundled asset warning: {w}"));
        }
        if let Some(first) = startup_warnings.first() {
            app.set_banner(format!("内置脚本释放失败：{first}"));
        }
        app
    }

    fn log_app(&mut self, msg: &str) {
        if let Some(f) = self.app_log.as_mut() {
            let secs = self.started.elapsed().as_secs_f32();
            let _ = writeln!(f, "[t={secs:8.2}s] {msg}");
            let _ = f.flush();
        }
    }

    fn set_banner(&mut self, msg: impl Into<String>) {
        self.banner = Some((msg.into(), Instant::now()));
    }

    fn handle_event(&mut self, ev: UiEvent) {
        self.mascot_last_activity = Instant::now();
        match ev {
            UiEvent::Worker { gen, state } => {
                if gen != self.worker_gen {
                    self.log_app(&format!("stale worker event gen={gen} ignored (current={})", self.worker_gen));
                    return;
                }
                match state {
                WorkerState::Loading => {
                    self.worker = Status::Loading;
                    self.log_app("worker loading");
                }
                WorkerState::Ready { device, load_s, .. } => {
                    self.log_app(&format!("worker ready device={device} load_s={load_s:.2}"));
                    self.worker = Status::Ready { device, load_s };
                    self.mascot_cheer_until = Some(Instant::now() + Duration::from_millis(2200));
                }
                WorkerState::Failed(e) => {
                    self.log_app(&format!("worker failed error={e:?}"));
                    self.worker = Status::Failed(e.clone());
                    self.set_banner(format!("模型加载失败：{e}"));
                }
                WorkerState::Exited(e) => {
                    self.log_app(&format!("worker exited detail={e:?}"));
                    self.worker = Status::Exited(e.clone());
                    if self.call_active {
                        self.stop_call();
                    }
                    self.set_banner(e);
                }
                }
            }
            UiEvent::Level(l) => {
                self.level_target = l.clamp(0.0, 1.0);
            }
            UiEvent::SpeechStart { utt } => {
                self.active_utt = Some(utt);
                self.interim_utt = None;
                self.interim.clear();
                self.interim_language.clear();
                self.interim_latency_ms = 0.0;
            }
            UiEvent::SpeechEnd { utt, duration_s, .. } => {
                self.utt_durations.insert(utt, duration_s);
            }
            UiEvent::Discard { utt } => {
                self.utt_durations.remove(&utt);
                self.committed_utts.retain(|u| *u != utt);
                if self.active_utt == Some(utt) {
                    self.active_utt = None;
                    self.interim.clear();
                    self.interim_language.clear();
                }
            }
            UiEvent::Interim { utt, text, language, elapsed_ms } => {
                if self.active_utt == Some(utt) {
                    self.interim = text;
                    self.interim_utt = Some(utt);
                    self.interim_language = language;
                    self.interim_latency_ms = elapsed_ms;
                }
            }
            UiEvent::Final { utt, text, language, elapsed_ms } => {
                let duration_s = self.utt_durations.remove(&utt).unwrap_or(0.0);
                if self.active_utt == Some(utt) {
                    self.active_utt = None;
                    self.interim_utt = None;
                    self.interim.clear();
                    self.interim_language.clear();
                }
                let before_committed = self.committed_utts.len();
                self.committed_utts.retain(|u| *u != utt);
                let already_committed = self.committed_utts.len() != before_committed;
                let text = text.trim().to_string();
                if text.is_empty() {
                    self.log_app(&format!("final utt={utt} empty (ignored)"));
                    return;
                }
                let at = self.call_started.map(|t| t.elapsed()).unwrap_or_default();
                self.history.push(HistoryItem {
                    text: text.clone(),
                    language: language.clone(),
                    at: fmt_mmss(at),
                    duration_s,
                    latency_ms: elapsed_ms,
                });
                self.log_app(&format!(
                    "final utt={utt} text={text:?} lang={language} dur={duration_s:.2}s elapsed_ms={elapsed_ms:.0}"
                ));
                if already_committed {
                    self.log_app(&format!("final utt={utt} already committed via hotkey; skip inject"));
                } else if self.settings.no_inject {
                    self.log_app("inject skipped: --no-inject (demo/screenshot mode)");
                } else if self.dictation_enabled {
                    let outcome = win::inject_text(&text, self.append_space, self.auto_enter);
                    match &outcome {
                        win::InjectOutcome::Injected { chars, target } => {
                            self.injected_count += 1;
                            self.mascot_cheer_until = Some(Instant::now() + Duration::from_millis(1600));
                            self.log_app(&format!(
                                "inject ok chars={chars} append_space={} auto_enter={} target={target:?}",
                                self.append_space, self.auto_enter
                            ));
                        }
                        win::InjectOutcome::OwnWindow => {
                            self.log_app("inject skipped: foreground is this app (own window)");
                        }
                        win::InjectOutcome::NoFocusWindow => {
                            self.log_app("inject skipped: no foreground window");
                        }
                        win::InjectOutcome::Disabled => {
                            self.log_app("inject skipped: unsupported platform");
                        }
                        win::InjectOutcome::Failed(e) => {
                            self.log_app(&format!("inject failed: {e}"));
                            self.set_banner(format!("注入失败：{e}"));
                        }
                    }
                } else {
                    self.log_app("inject off: dictation disabled");
                }
            }
            UiEvent::CaptureFlushed => {}
            UiEvent::DevicesChanged { devices, default } => {
                self.apply_device_snapshot(devices, default, "watcher");
            }
            UiEvent::WavReplayDone => {
                if self.call_active {
                    self.call_active = false;
                    self.call_started = None;
                    self.wav_stop = None;
                }
            }
            UiEvent::Error(e) => {
                self.log_app(&format!("error: {e}"));
                let audio_err = e.contains("音频流错误");
                if audio_err
                    && self.call_active
                    && self.settings.wav.is_none()
                    && !e.contains("underrun or overrun")
                {
                    self.log_app("capture stream lost; scheduling device switch/retry");
                    if self.stream.take().is_some() {
                        let _ = self.audio_tx.send(AudioMsg::Flush);
                    }
                    self.capture_device = None;
                    self.capture_retry_at = Some(Instant::now() + Duration::from_secs(1));
                } else if !audio_err {
                    // transient overruns are logged only, never shown in the UI
                    self.set_banner(e);
                }
            }
            UiEvent::HotkeyToggle => {
                self.log_app("hotkey toggle");
                self.toggle_call();
            }
            UiEvent::HotkeyCommit => {
                self.log_app("hotkey commit");
                self.commit_interim();
            }
            UiEvent::HotkeySpeak => {
                self.log_app("hotkey speak");
                self.capture_selection_for_speak();
            }
            UiEvent::SpeakRefPicked(picked) => {
                self.picking_ref_audio = false;
                match picked {
                    Some(path) => {
                        let ext = PathBuf::from(&path)
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.to_ascii_lowercase())
                            .unwrap_or_default();
                        let p = PathBuf::from(&path);
                        if !p.is_file() {
                            self.set_banner("参考音频文件不存在");
                        } else if !matches!(ext.as_str(), "wav" | "flac" | "ogg" | "mp3") {
                            self.log_app(&format!("ref audio rejected ext={ext} path={path}"));
                            self.set_banner("参考音频请使用 wav / flac / ogg / mp3 格式");
                        } else {
                            self.speak_ref_wav = Some(path.clone());
                            self.speak_voice_idx = VOICE_CUSTOM_IDX;
                            self.save_speak_settings();
                            self.log_app(&format!("ref audio picked path={path}"));
                            self.set_banner("已选择参考音频，朗读时按你的声音克隆（建议填写参考文字）");
                        }
                    }
                    None => self.log_app("ref audio pick cancelled"),
                }
            }
            UiEvent::SpeakText { text, source } => match text.filter(|t| !t.trim().is_empty()) {
                Some(t) => {
                    self.log_app(&format!("speak text captured source={source} chars={}", t.chars().count()));
                    self.begin_speak(t, &source);
                }
                None => {
                    self.log_app(&format!("speak capture empty (source={source})"));
                    self.set_banner("没有选中文字，剪贴板也是空的");
                }
            },
            UiEvent::TtsWorker { gen, state } => {
                if gen != self.tts_gen {
                    self.log_app(&format!("stale tts worker event gen={gen} ignored (current={})", self.tts_gen));
                    return;
                }
                match state {
                    WorkerState::Loading => {
                        self.tts_status = Status::Loading;
                        self.log_app("tts worker loading");
                    }
                    WorkerState::Ready { device, load_s, .. } => {
                        self.log_app(&format!("tts worker ready device={device} load_s={load_s:.2}"));
                        self.tts_status = Status::Ready { device, load_s };
                        if self.speak_state == SpeakState::Loading {
                            self.speak_state = SpeakState::Speaking;
                        }
                    }
                    WorkerState::Failed(e) => {
                        self.log_app(&format!("tts worker failed error={e:?}"));
                        self.tts_status = Status::Failed(e.clone());
                        let hint = if e.contains("No module named") {
                            match self.tts_engine {
                                TtsEngine::Kokoro => "；请到 设置 →「模型」→「运行环境」点「安装朗读」",
                                TtsEngine::CosyVoice2 => "；CosyVoice2 请运行 scripts\\setup-tts.ps1 安装朗读运行时",
                            }
                        } else {
                            ""
                        };
                        self.set_banner(format!("语音播报模型加载失败：{e}{hint}"));
                        if matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused) {
                            self.speak_state = SpeakState::Stopped;
                        }
                        self.speak_buffering = false;
                        if let Some(pb) = &self.playback {
                            pb.stop();
                        }
                    }
                    WorkerState::Exited(e) => {
                        self.log_app(&format!("tts worker exited detail={e:?}"));
                        self.tts_status = Status::Exited(e.clone());
                        if matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused) {
                            self.speak_state = SpeakState::Stopped;
                        }
                        self.speak_buffering = false;
                        self.tts_started = false;
                        self.tts_tx = None;
                    }
                }
            }
            UiEvent::TtsChunk { id, sample_rate, samples } => {
                if id == self.speak_id
                    && matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused)
                {
                    if self.speak_state == SpeakState::Loading {
                        self.speak_state = SpeakState::Speaking;
                    }
                    if let Some(pb) = &self.playback {
                        pb.play(id, sample_rate, samples);
                    }
                }
            }
            UiEvent::TtsDone { id, elapsed_ms, audio_s, first_ms } => {
                if id == self.speak_id {
                    self.log_app(&format!(
                        "tts done id={id} first_ms={first_ms} elapsed_ms={elapsed_ms:.0} audio_s={audio_s:.2}"
                    ));
                    if let Some(pb) = &self.playback {
                        pb.end(id);
                    }
                }
            }
            UiEvent::TtsError { id, error } => {
                self.log_app(&format!("tts error id={id:?} error={error:?}"));
                if id.map(|x| x == self.speak_id).unwrap_or(true) {
                    self.set_banner(format!("语音合成失败：{error}"));
                    self.speak_state = SpeakState::Stopped;
                    self.speak_buffering = false;
                    if let Some(pb) = &self.playback {
                        pb.stop();
                    }
                    self.flush_pending_tts_restart();
                }
            }
            UiEvent::SpeakFinished { id } => {
                if id == self.speak_id && matches!(self.speak_state, SpeakState::Speaking | SpeakState::Paused) {
                    self.speak_state = SpeakState::Done;
                    self.speak_buffering = false;
                    self.log_app(&format!("speech finished id={id}"));
                    self.flush_pending_tts_restart();
                }
            }
            UiEvent::PlaybackBuffering { id, buffering, buffered_ms } => {
                if id == self.speak_id && matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking) {
                    self.speak_buffering = buffering;
                    self.log_app(&format!(
                        "playback buffer id={id} buffering={buffering} buffered_ms={buffered_ms}"
                    ));
                }
            }
            UiEvent::TtsDirPicked { engine, path } => {
                self.picking_tts_dir = None;
                match path {
                    Some(path) => {
                        let eng = TtsEngine::from_str(&engine);
                        let dir = PathBuf::from(&path);
                        let ok = match eng {
                            TtsEngine::CosyVoice2 => dir.join("cosyvoice2.yaml").is_file(),
                            TtsEngine::Kokoro => dir.join("config.json").is_file(),
                        };
                        if ok {
                            self.use_tts_preset(eng, dir);
                        } else {
                            self.log_app(&format!("tts model dir rejected ({engine}): {path}"));
                            self.set_banner(match eng {
                                TtsEngine::CosyVoice2 => "所选目录不是 CosyVoice2 模型（缺少 cosyvoice2.yaml）",
                                TtsEngine::Kokoro => "所选目录不是 Kokoro 模型（缺少 config.json）",
                            });
                        }
                    }
                    None => self.log_app("tts model dir pick cancelled"),
                }
            }
            UiEvent::DownloadProgress { bytes, files, total, stage } => {
                if !self.download_running {
                    return;
                }
                if !stage.is_empty() && stage != self.download_stage {
                    self.log_app(&format!("download status: {stage}"));
                    self.download_stage = stage;
                }
                if bytes > 0 {
                    self.download_bytes = bytes;
                }
                if files > 0 {
                    self.download_files = files;
                }
                if total > 0 {
                    self.download_total = total;
                }
            }
            UiEvent::DownloadDone { target } => {
                self.download_running = false;
                self.download_stage = "下载完成".to_string();
                self.download_error = None;
                self.download_done = Some((target.clone(), Instant::now()));
                self.mascot_cheer_until = Some(Instant::now() + Duration::from_millis(2200));
                self.log_app(&format!(
                    "download done target={target} bytes={} elapsed_s={:.1}",
                    self.download_bytes,
                    self.download_started.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0)
                ));
                self.set_banner(format!("模型下载完成：{target}"));
            }
            UiEvent::DownloadError { error } => {
                self.download_running = false;
                self.download_stage = "下载失败".to_string();
                self.download_error = Some(error.clone());
                self.download_done = None;
                self.log_app(&format!("download error: {error}"));
                self.set_banner(format!("模型下载失败：{error}"));
            }
            UiEvent::EnvStatus { message } => {
                if !self.env_running {
                    return;
                }
                if !message.is_empty() && message != self.env_stage {
                    self.log_app(&format!("env install: {message}"));
                    self.env_stage = message;
                }
            }
            UiEvent::EnvDone { python } => {
                self.env_running = false;
                self.env_error = None;
                self.env_done = Some(Instant::now());
                self.mascot_cheer_until = Some(Instant::now() + Duration::from_millis(2200));
                let p = PathBuf::from(&python);
                if p.is_file() {
                    self.settings.download_python = p.clone();
                    if self.env_component == "asr" {
                        self.settings.worker.python = p.clone();
                        self.worker_cfg.python = p.clone();
                        if matches!(self.worker, Status::Failed(_) | Status::Exited(_))
                            && asr_model_ready(&self.model_dir)
                        {
                            self.log_app("asr runtime installed; respawning worker");
                            self.apply_model_dir(self.model_dir.clone());
                        }
                    }
                    let tts_component = matches!(self.env_component, "tts" | "all");
                    if tts_component || !self.settings.tts.python.is_file() {
                        self.settings.tts.python = p.clone();
                    }
                    if tts_component
                        && (self.tts_started || matches!(self.tts_status, Status::Failed(_) | Status::Exited(_)))
                    {
                        self.request_tts_backend_restart("tts runtime installed");
                    }
                    self.settings.runtime_python = p;
                }
                let secs = self.env_started.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                let done_msg = match self.env_component {
                    "asr" => "听写运行环境已就绪",
                    "tts" => "Kokoro 朗读环境已就绪，再按朗读热键即可试听",
                    "all" => "听写与朗读运行环境已就绪",
                    _ => "运行环境已就绪，现在可以下载模型",
                };
                self.log_app(&format!(
                    "env install done component={} python={} elapsed_s={secs:.1}",
                    self.env_component,
                    self.settings.download_python.display()
                ));
                self.set_banner(done_msg);
            }
            UiEvent::EnvError { error } => {
                self.env_running = false;
                self.env_error = Some(error.clone());
                self.log_app(&format!("env install error: {error}"));
                self.set_banner(format!("运行环境安装失败：{error}"));
            }
            UiEvent::ModelDirPicked(picked) => {
                self.picking_model = false;
                match picked {
                    Some(path) => {
                        let dir = PathBuf::from(&path);
                        if dir.join("config.json").is_file() {
                            self.apply_model_dir(dir);
                        } else {
                            self.log_app(&format!("model dir rejected (no config.json): {path}"));
                            self.set_banner("所选目录不是模型目录（缺少 config.json）");
                        }
                    }
                    None => self.log_app("model dir pick cancelled"),
                }
            }
            UiEvent::HotkeyStatus { kind, ok, label, detail } => {
                self.log_app(&format!("hotkey status kind={kind:?} ok={ok} label={label:?} detail={detail:?}"));
                match kind {
                    HotkeyKind::Toggle => {
                        let quiet = detail == "已关闭";
                        self.hotkey_ok = ok;
                        self.hotkey_detail = detail;
                        if ok {
                            self.hotkey_auto_fallback = false;
                        } else if !quiet
                            && self.capturing_hotkey.is_none()
                            && self.hotkey_cfg.toggle.enabled
                            && self.hotkey_auto_fallback
                            && self.hotkey_fallback_idx + 1 < win::DEFAULT_TOGGLE.len()
                        {
                            self.hotkey_fallback_idx += 1;
                            let (label, mods, vk) = win::DEFAULT_TOGGLE[self.hotkey_fallback_idx];
                            self.hotkey_cfg.toggle.label = label.to_string();
                            self.hotkey_cfg.toggle.mods = mods;
                            self.hotkey_cfg.toggle.vk = vk;
                            self.hotkey.update(self.hotkey_cfg.clone());
                            self.log_app(&format!("hotkey fallback -> {label}"));
                        }
                    }
                    HotkeyKind::Commit => {
                        let quiet = detail == "已关闭";
                        self.hotkey_commit_ok = ok;
                        self.hotkey_commit_detail = detail;
                        if ok {
                            self.hotkey_commit_auto_fallback = false;
                        } else if !quiet
                            && self.capturing_hotkey.is_none()
                            && self.hotkey_cfg.commit.enabled
                            && self.hotkey_commit_auto_fallback
                            && self.hotkey_commit_fallback_idx + 1 < win::DEFAULT_COMMIT.len()
                        {
                            self.hotkey_commit_fallback_idx += 1;
                            let (label, mods, vk) = win::DEFAULT_COMMIT[self.hotkey_commit_fallback_idx];
                            self.hotkey_cfg.commit.label = label.to_string();
                            self.hotkey_cfg.commit.mods = mods;
                            self.hotkey_cfg.commit.vk = vk;
                            self.hotkey.update(self.hotkey_cfg.clone());
                            self.log_app(&format!("commit hotkey fallback -> {label}"));
                        }
                    }
                    HotkeyKind::Speak => {
                        let quiet = detail == "已关闭";
                        self.hotkey_speak_ok = ok;
                        self.hotkey_speak_detail = detail;
                        if ok {
                            self.hotkey_speak_auto_fallback = false;
                        } else if !quiet
                            && self.capturing_hotkey.is_none()
                            && self.hotkey_cfg.speak.enabled
                            && self.hotkey_speak_auto_fallback
                            && self.hotkey_speak_fallback_idx + 1 < win::DEFAULT_SPEAK.len()
                        {
                            self.hotkey_speak_fallback_idx += 1;
                            let (label, mods, vk) = win::DEFAULT_SPEAK[self.hotkey_speak_fallback_idx];
                            self.hotkey_cfg.speak.label = label.to_string();
                            self.hotkey_cfg.speak.mods = mods;
                            self.hotkey_cfg.speak.vk = vk;
                            self.hotkey.update(self.hotkey_cfg.clone());
                            self.log_app(&format!("speak hotkey fallback -> {label}"));
                        }
                    }
                }
            }
        }
    }

    /// Commit hotkey: fill the current interim (pre-final) text into the focused input right now.
    /// The utterance's eventual final is still added to history but no longer injected twice.
    fn commit_interim(&mut self) {
        let text = self.interim.trim().to_string();
        if text.is_empty() {
            self.log_app("commit skipped: no interim text");
            return;
        }
        if !self.dictation_enabled {
            self.log_app("commit skipped: dictation disabled");
            return;
        }
        if self.settings.no_inject {
            self.log_app("commit skipped: --no-inject");
            return;
        }
        let utt = self.interim_utt.or(self.active_utt);
        let outcome = win::inject_text(&text, false, false);
        match &outcome {
            win::InjectOutcome::Injected { chars, target } => {
                self.injected_count += 1;
                if let Some(u) = utt {
                    if !self.committed_utts.contains(&u) {
                        self.committed_utts.push(u);
                    }
                }
                self.log_app(&format!("commit ok chars={chars} utt={utt:?} target={target:?}"));
            }
            win::InjectOutcome::OwnWindow => self.log_app("commit skipped: foreground is this app (own window)"),
            win::InjectOutcome::NoFocusWindow => self.log_app("commit skipped: no foreground window"),
            win::InjectOutcome::Disabled => self.log_app("commit skipped: unsupported platform"),
            win::InjectOutcome::Failed(e) => {
                self.log_app(&format!("commit failed: {e}"));
                self.set_banner(format!("注入失败：{e}"));
            }
        }
    }

    /// Speak hotkey: copy the current selection with a simulated Ctrl+C (restoring the user's
    /// clipboard afterwards); fall back to the existing clipboard text when nothing was selected.
    fn capture_selection_for_speak(&mut self) {
        if let Some(h) = self.hwnd {
            if win::foreground_window() == h {
                self.log_app("speak skipped: foreground is this app (own window)");
                self.set_banner("请先把光标放到要朗读的文字上");
                return;
            }
        }
        let tx = self.ui_tx.clone();
        let _ = std::thread::Builder::new().name("speak-capture".into()).spawn(move || {
            win::wait_hotkey_released();
            let old = win::get_clipboard_text();
            let old_seq = win::clipboard_seq();
            win::send_copy_shortcut();
            std::thread::sleep(Duration::from_millis(170));
            let new_seq = win::clipboard_seq();
            let cur = win::get_clipboard_text();
            let (text, source) = if new_seq != old_seq {
                if let Some(o) = old.as_deref() {
                    let _ = win::set_clipboard_text(o);
                }
                match cur.filter(|s| !s.trim().is_empty()) {
                    Some(t) => (Some(t), "selection"),
                    None => (old.clone().filter(|s| !s.trim().is_empty()), "clipboard"),
                }
            } else {
                (old.clone().filter(|s| !s.trim().is_empty()), "clipboard")
            };
            let _ = tx.send(UiEvent::SpeakText { text, source: source.to_string() });
        });
    }

    fn current_tts_dir(&self) -> PathBuf {
        match self.tts_engine {
            TtsEngine::CosyVoice2 => self.cosyvoice_dir.clone(),
            TtsEngine::Kokoro => self.kokoro_dir.clone(),
        }
    }

    fn ensure_tts_worker(&mut self) -> bool {
        let dir = self.current_tts_dir();
        if !tts_model_ready(self.tts_engine, &dir) {
            let hint = match self.tts_engine {
                TtsEngine::CosyVoice2 => "未找到 CosyVoice2 模型，请到 设置 →「模型」下载或选择目录",
                TtsEngine::Kokoro => "未找到 Kokoro 模型，请到 设置 →「模型」下载",
            };
            self.log_app(&format!(
                "tts model missing engine={} dir={}",
                self.tts_engine.as_str(),
                dir.display()
            ));
            self.set_banner(hint);
            return false;
        }
        if self.tts_restart_pending {
            self.tts_restart_pending = false;
            self.restart_tts_backend();
        }
        if self.tts_started {
            return true;
        }
        self.tts_started = true;
        self.tts_tx = None;
        let (tx, rx) = mpsc::channel();
        self.tts_tx = Some(tx);
        let gen = self.tts_gen;
        self.tts_status = Status::Loading;
        self.settings.tts.engine = self.tts_engine.as_str().to_string();
        self.settings.tts.model_dir = dir.clone();
        tts::spawn_tts_thread(gen, self.settings.tts.clone(), rx, self.ui_tx.clone());
        self.log_app(&format!(
            "tts worker spawn gen={gen} engine={} model={}",
            self.tts_engine.as_str(),
            dir.display()
        ));
        true
    }

    fn begin_speak(&mut self, text: String, source: &str) {
        let mut text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        if text.chars().count() > 2000 {
            text = text.chars().take(2000).collect();
            text.push('…');
        }
        if !self.ensure_tts_worker() {
            return;
        }
        if self.playback.is_none() {
            match playback::spawn_playback(self.ui_tx.clone()) {
                Ok(pb) => self.playback = Some(pb),
                Err(e) => {
                    self.log_app(&format!("playback open failed: {e}"));
                    self.set_banner(e);
                    return;
                }
            }
        }
        self.speak_id += 1;
        let id = self.speak_id;
        self.speak_text = text.clone();
        self.speak_state = SpeakState::Loading;
        self.speak_buffering = false;
        self.panel = Some(Panel::Speak);
        let speed = self.speak_speed.clamp(0.5, 1.5);
        if let Some(pb) = &self.playback {
            pb.set_speed(speed);
            pb.stop();
        }
        let mut use_ref_wav: Option<String> = None;
        let mut use_ref_text = String::new();
        let (style, voice) = match self.tts_engine {
            TtsEngine::CosyVoice2 => {
                let cur = self.speak_voice_idx.min(VOICE_CUSTOM_IDX);
                let ref_path = self
                    .speak_ref_wav
                    .clone()
                    .filter(|p| !p.trim().is_empty() && PathBuf::from(p).is_file());
                if cur == VOICE_CUSTOM_IDX {
                    if let Some(path) = ref_path {
                        use_ref_wav = Some(path);
                        use_ref_text = self.speak_ref_text.trim().to_string();
                        (String::new(), String::new())
                    } else {
                        (self.effective_style(), String::new())
                    }
                } else {
                    (self.effective_style(), String::new())
                }
            }
            TtsEngine::Kokoro => {
                let idx = self.kokoro_voice_idx.min(KOKORO_VOICES.len() - 1);
                (String::new(), KOKORO_VOICES[idx].0.to_string())
            }
        };
        if let Some(tx) = &self.tts_tx {
            // Synthesize at natural 1.0x; speech rate is a live playback-rate multiplier so
            // changing speed never re-synthesizes or restarts the current utterance.
            let _ = tx.send(TtsMsg::Speak {
                id,
                text: text.clone(),
                speed: 1.0,
                style: style.clone(),
                voice: voice.clone(),
                ref_wav: use_ref_wav.clone().unwrap_or_default(),
                ref_text: use_ref_text.clone(),
            });
        }
        let preview: String = text.chars().take(24).collect();
        let voice_label = self.voice_label();
        let ref_note = match &use_ref_wav {
            Some(p) => format!(
                " ref_audio={} ref_text_chars={}",
                short_path(std::path::Path::new(p)),
                use_ref_text.chars().count()
            ),
            None => String::new(),
        };
        self.log_app(&format!(
            "speak start id={id} source={source} engine={} chars={} rate={speed:.2} voice={voice_label} style={style:?}{ref_note} text={:?}",
            self.tts_engine.as_str(),
            text.chars().count(),
            preview
        ));
    }

    fn voice_label(&self) -> String {
        match self.tts_engine {
            TtsEngine::CosyVoice2 => {
                let idx = self.speak_voice_idx.min(VOICE_CUSTOM_IDX);
                if idx == VOICE_CUSTOM_IDX {
                    match &self.speak_ref_wav {
                        Some(p) if !p.trim().is_empty() && PathBuf::from(p).is_file() => {
                            format!("参考音频({})", short_path(std::path::Path::new(p)))
                        }
                        _ if self.speak_custom.trim().is_empty() => "自定义(空→默认)".to_string(),
                        _ => "自定义".to_string(),
                    }
                } else {
                    VOICE_PRESETS[idx].0.to_string()
                }
            }
            TtsEngine::Kokoro => {
                let idx = self.kokoro_voice_idx.min(KOKORO_VOICES.len() - 1);
                format!("{} ({})", KOKORO_VOICES[idx].1, KOKORO_VOICES[idx].0)
            }
        }
    }

    fn effective_style(&self) -> String {
        let idx = self.speak_voice_idx.min(VOICE_CUSTOM_IDX);
        if idx == VOICE_CUSTOM_IDX {
            self.speak_custom.trim().to_string()
        } else {
            VOICE_PRESETS[idx].1.to_string()
        }
    }

    /// Stop the current TTS sidecar so the next speak lazily starts it with new engine/model.
    fn restart_tts_backend(&mut self) {
        self.tts_restart_pending = false;
        if let Some(tx) = &self.tts_tx {
            let _ = tx.send(TtsMsg::Shutdown);
        }
        if let Some(pb) = &self.playback {
            pb.stop();
        }
        self.tts_started = false;
        self.tts_tx = None;
        self.tts_gen += 1;
        self.tts_status = Status::Loading;
        if matches!(
            self.speak_state,
            SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused
        ) {
            self.speak_state = SpeakState::Stopped;
        }
        self.speak_buffering = false;
    }

    /// Engine/model changes while a read-aloud is active or paused are deferred so the
    /// current utterance/queue survives switching tabs or engine chips in Settings; the
    /// new backend is started lazily after the utterance ends or on the next speak.
    fn request_tts_backend_restart(&mut self, why: &str) {
        if matches!(
            self.speak_state,
            SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused
        ) {
            self.tts_restart_pending = true;
            self.log_app(&format!("tts restart deferred while speak active ({why})"));
            return;
        }
        self.restart_tts_backend();
    }

    fn flush_pending_tts_restart(&mut self) {
        if self.tts_restart_pending
            && !matches!(
                self.speak_state,
                SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused
            )
        {
            self.restart_tts_backend();
        }
    }

    fn switch_tts_engine(&mut self, engine: TtsEngine, why: &str) {
        if self.tts_engine == engine {
            return;
        }
        self.log_app(&format!("tts engine switch {} -> {} ({why})", self.tts_engine.as_str(), engine.as_str()));
        self.tts_engine = engine;
        self.persist_config("tts_engine", serde_json::json!(engine.as_str()));
        self.request_tts_backend_restart("engine switch");
    }

    fn apply_tts_model_dir(&mut self, engine: TtsEngine, dir: PathBuf) {
        let key = match engine {
            TtsEngine::CosyVoice2 => "tts_model_dir",
            TtsEngine::Kokoro => "kokoro_model_dir",
        };
        match engine {
            TtsEngine::CosyVoice2 => self.cosyvoice_dir = dir.clone(),
            TtsEngine::Kokoro => self.kokoro_dir = dir.clone(),
        }
        self.persist_config(key, serde_json::json!(dir.to_string_lossy()));
        if self.tts_engine == engine {
            self.request_tts_backend_restart("model dir");
        }
        self.log_app(&format!("tts model dir [{}] -> {}", engine.as_str(), dir.display()));
    }

    fn use_tts_preset(&mut self, engine: TtsEngine, dir: PathBuf) {
        let changed = self.tts_engine != engine;
        if changed {
            self.tts_engine = engine;
            self.persist_config("tts_engine", serde_json::json!(engine.as_str()));
        }
        self.apply_tts_model_dir(engine, dir);
    }

    fn pick_tts_model_dir(&mut self, engine: TtsEngine) {
        if self.picking_tts_dir.is_some() {
            return;
        }
        self.picking_tts_dir = Some(engine);
        let tx = self.ui_tx.clone();
        let start = match engine {
            TtsEngine::CosyVoice2 => self.cosyvoice_dir.clone(),
            TtsEngine::Kokoro => self.kokoro_dir.clone(),
        };
        let title = match engine {
            TtsEngine::CosyVoice2 => "选择 CosyVoice2 模型目录",
            TtsEngine::Kokoro => "选择 Kokoro 模型目录",
        };
        self.log_app(&format!("tts dir picker opened engine={}", engine.as_str()));
        let _ = std::thread::Builder::new().name("pick-tts-dir".into()).spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title(title)
                .set_directory(&start)
                .pick_folder();
            let _ = tx.send(UiEvent::TtsDirPicked {
                engine: engine.as_str().to_string(),
                path: picked.map(|p| p.to_string_lossy().to_string()),
            });
        });
    }

    fn start_preset_download(&mut self, preset: &str, label: &str) {
        self.spawn_download(vec!["--preset".to_string(), preset.to_string()], label);
    }

    fn start_custom_download(&mut self) {
        let url = self.custom_url.trim().to_string();
        if url.is_empty() {
            self.set_banner("请先填写模型地址或仓库名（owner/name）");
            return;
        }
        let label = url.chars().take(40).collect::<String>();
        self.spawn_download(vec!["--url".to_string(), url], &label);
    }

    fn spawn_download(&mut self, extra_args: Vec<String>, label: &str) {
        if self.download_running {
            self.set_banner("已有下载任务在进行中");
            return;
        }
        let Some(log_path) = self.settings.download_log.clone() else { return };
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut cmd = Command::new(&self.settings.download_python);
        cmd.arg(&self.settings.download_script)
            .arg("--models-dir")
            .arg(&self.settings.models_dir)
            .arg("--source")
            .arg(self.download_source.as_str())
            .args(&extra_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        self.download_running = true;
        self.download_label = label.to_string();
        self.download_bytes = 0;
        self.download_files = 0;
        self.download_total = 0;
        self.download_stage = "连接下载源…".to_string();
        self.download_started = Some(Instant::now());
        self.download_error = None;
        self.download_done = None;
        self.log_app(&format!(
            "download start label={label:?} source={} args={extra_args:?} python={}",
            self.download_source.as_str(),
            self.settings.download_python.display()
        ));
        let tx = self.ui_tx.clone();
        let script = self.settings.download_script.clone();
        let python = self.settings.download_python.clone();
        let _ = std::thread::Builder::new().name("model-download".into()).spawn(move || {
            if !script.is_file() {
                let _ = tx.send(UiEvent::DownloadError { error: format!("找不到下载脚本：{}", script.display()) });
                return;
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let hint = if e.kind() == std::io::ErrorKind::NotFound {
                        "；未检测到可用 Python，请先在「模型 → 运行环境」点击「一键安装」"
                    } else {
                        ""
                    };
                    let _ = tx.send(UiEvent::DownloadError {
                        error: format!("无法启动下载器（{}）：{e}{hint}", python.display()),
                    });
                    return;
                }
            };
            let stderr = child.stderr.take();
            let log_path2 = log_path.clone();
            let _ = std::thread::Builder::new().name("model-download-log".into()).spawn(move || {
                let Some(stderr) = stderr else { return };
                let mut sink = File::create(&log_path2).ok();
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if let Some(f) = sink.as_mut() {
                        let _ = writeln!(f, "{line}");
                        let _ = f.flush();
                    }
                }
            });
            let mut saw_end = false;
            if let Some(stdout) = child.stdout.take() {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
                    match v.get("type").and_then(|x| x.as_str()).unwrap_or("") {
                        "start" => {
                            let target = v.get("target").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            let _ = tx.send(UiEvent::DownloadProgress {
                                bytes: 0,
                                files: 0,
                                total: 0,
                                stage: if target.is_empty() { "开始下载…".to_string() } else { format!("准备下载 → {target}") },
                            });
                        }
                        "status" => {
                            let msg = v.get("message").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            if !msg.is_empty() {
                                let _ = tx.send(UiEvent::DownloadProgress {
                                    bytes: 0,
                                    files: 0,
                                    total: 0,
                                    stage: msg,
                                });
                            }
                        }
                        "progress" => {
                            let bytes = v.get("bytes").and_then(|x| x.as_u64()).unwrap_or(0);
                            let files = v.get("files").and_then(|x| x.as_u64()).unwrap_or(0);
                            let total = v.get("total").and_then(|x| x.as_u64()).unwrap_or(0);
                            let _ = tx.send(UiEvent::DownloadProgress {
                                bytes,
                                files,
                                total,
                                stage: String::new(),
                            });
                        }
                        "done" => {
                            saw_end = true;
                            let target = v.get("target").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            let _ = tx.send(UiEvent::DownloadDone { target });
                            break;
                        }
                        "error" => {
                            saw_end = true;
                            let mut error = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误").to_string();
                            if error.contains("No module named") || error.contains("ModuleNotFoundError") {
                                error.push_str("；请先在「模型 → 运行环境」点击「一键安装」安装下载依赖");
                            }
                            let _ = tx.send(UiEvent::DownloadError { error });
                            break;
                        }
                        _ => {}
                    }
                }
            }
            let _ = child.wait();
            if !saw_end {
                let _ = tx.send(UiEvent::DownloadError { error: "下载进程意外结束，请查看 logs/download.log".to_string() });
            }
        });
    }

    fn start_env_install(&mut self, component: &'static str) {
        if self.env_running {
            return;
        }
        #[cfg(not(windows))]
        {
            let root = self.settings.root_dir.clone();
            let script = root.join("scripts").join("setup-linux.sh");
            if !script.is_file() {
                let err = format!("找不到环境安装脚本：{}（请确认安装完整）", script.display());
                self.env_error = Some(err.clone());
                self.log_app(&format!("env install error: {err}"));
                self.set_banner(format!("运行环境安装失败：{err}"));
                return;
            }
            let log_path = self
                .settings
                .bootstrap_log
                .clone()
                .unwrap_or_else(|| root.join("logs").join("env-install.log"));
            if let Some(parent) = log_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            self.env_running = true;
            self.env_component = component;
            self.env_stage = match component {
                "asr" => "准备安装听写环境…",
                "tts" => "准备安装 Kokoro 朗读依赖…",
                "all" => "准备安装听写与朗读环境…",
                _ => "准备安装下载环境…",
            }
            .to_string();
            self.env_started = Some(Instant::now());
            self.env_error = None;
            self.env_done = None;
            self.log_app(&format!(
                "env install start script={} root={} component={component} log={}",
                script.display(),
                root.display(),
                log_path.display()
            ));
            let tx = self.ui_tx.clone();
            let fail_script = script.clone();
            let _ = std::thread::Builder::new().name("env-install".into()).spawn(move || {
                let log_shared = File::create(&log_path)
                    .ok()
                    .map(|f| Arc::new(std::sync::Mutex::new(f)));
                let mut cmd = Command::new("bash");
                cmd.arg(&script)
                    .arg("--root")
                    .arg(&root)
                    .arg("--component")
                    .arg(component)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .env("PYTHONUNBUFFERED", "1");
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(UiEvent::EnvError {
                            error: format!(
                                "无法启动 bash 环境安装器（{}）：{e}",
                                fail_script.display()
                            ),
                        });
                        return;
                    }
                };
                let log_for_stdout = log_shared.clone();
                let stderr_handle = child.stderr.take().map(|stderr| {
                    let log_for_stderr = log_shared.clone();
                    std::thread::Builder::new()
                        .name("env-install-log".into())
                        .spawn(move || -> Vec<String> {
                            let mut tail = std::collections::VecDeque::with_capacity(8);
                            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                                let line = line.trim_end().to_string();
                                if line.trim().is_empty() {
                                    continue;
                                }
                                if let Some(log) = log_for_stderr.as_ref() {
                                    if let Ok(mut f) = log.lock() {
                                        let _ = writeln!(f, "{line}");
                                        let _ = f.flush();
                                    }
                                }
                                if tail.len() >= 8 {
                                    tail.pop_front();
                                }
                                tail.push_back(line);
                            }
                            tail.into_iter().collect()
                        })
                        .ok()
                });
                if let Some(stdout) = child.stdout.take() {
                    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                        let raw = line.trim();
                        if raw.is_empty() {
                            continue;
                        }
                        if let Some(log) = log_for_stdout.as_ref() {
                            if let Ok(mut f) = log.lock() {
                                let _ = writeln!(f, "{raw}");
                                let _ = f.flush();
                            }
                        }
                        if let Some(msg) = raw.strip_prefix("[Voice] ") {
                            let msg = msg.trim();
                            if !msg.is_empty() {
                                let _ = tx.send(UiEvent::EnvStatus { message: msg.to_string() });
                            }
                        }
                    }
                }
                let status = child.wait();
                let stderr_tail = stderr_handle
                    .flatten()
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                let code = status.ok().and_then(|s| s.code());
                if code == Some(0) {
                    let python = root.join(".venv").join("bin").join("python");
                    if python.is_file() {
                        let _ = tx.send(UiEvent::EnvDone {
                            python: python.display().to_string(),
                        });
                    } else {
                        let _ = tx.send(UiEvent::EnvError {
                            error: format!(
                                "环境安装脚本已结束，但未找到 {}（请查看 logs/env-install.log）",
                                python.display()
                            ),
                        });
                    }
                } else {
                    let detail = stderr_tail
                        .iter()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .cloned()
                        .unwrap_or_else(|| {
                            format!(
                                "环境安装失败（退出码 {}）",
                                code.map(|c| c.to_string()).unwrap_or_else(|| "未知".to_string())
                            )
                        });
                    let brief: String = detail.chars().take(240).collect();
                    let _ = tx.send(UiEvent::EnvError {
                        error: format!("{brief}（详见 logs/env-install.log）"),
                    });
                }
            });
            return;
        }
        let Some(log_path) = self.settings.bootstrap_log.clone() else { return };
        let script = self.settings.bootstrap_script.clone();
        if !script.is_file() {
            let err = format!("找不到环境安装脚本：{}（请确认 scripts 目录完整）", script.display());
            self.env_error = Some(err.clone());
            self.log_app(&format!("env install error: {err}"));
            self.set_banner(format!("运行环境安装失败：{err}"));
            return;
        }
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let root = self.settings.root_dir.clone();
        let mut cmd = Command::new("powershell");
        cmd.arg("-NoProfile")
            .arg("-ExecutionPolicy")
            .arg("Bypass")
            .arg("-File")
            .arg(&script)
            .arg("-Root")
            .arg(&root)
            .arg("-Component")
            .arg(component)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        self.env_running = true;
        self.env_component = component;
        self.env_stage = match component {
            "asr" => "准备安装听写环境…",
            "tts" => "准备安装 Kokoro 朗读依赖…",
            "all" => "准备安装听写与朗读环境…",
            _ => "准备安装下载环境…",
        }
        .to_string();
        self.env_started = Some(Instant::now());
        self.env_error = None;
        self.env_done = None;
        self.log_app(&format!(
            "env install start script={} root={} component={component}",
            script.display(),
            root.display()
        ));
        let tx = self.ui_tx.clone();
        let fail_script = script.clone();
        let _ = std::thread::Builder::new().name("env-install".into()).spawn(move || {
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(UiEvent::EnvError {
                        error: format!("无法启动 PowerShell 环境安装器（{}）：{e}", fail_script.display()),
                    });
                    return;
                }
            };
            let stderr = child.stderr.take();
            let log_path2 = log_path.clone();
            let _ = std::thread::Builder::new().name("env-install-log".into()).spawn(move || {
                let Some(stderr) = stderr else { return };
                let mut sink = File::create(&log_path2).ok();
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if let Some(f) = sink.as_mut() {
                        let _ = writeln!(f, "{line}");
                        let _ = f.flush();
                    }
                }
            });
            let mut saw_end = false;
            if let Some(stdout) = child.stdout.take() {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
                    match v.get("type").and_then(|x| x.as_str()).unwrap_or("") {
                        "status" => {
                            let msg = v.get("message").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            if !msg.is_empty() {
                                let _ = tx.send(UiEvent::EnvStatus { message: msg });
                            }
                        }
                        "done" => {
                            saw_end = true;
                            let python = v.get("python").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            let _ = tx.send(UiEvent::EnvDone { python });
                            break;
                        }
                        "error" => {
                            saw_end = true;
                            let error = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误").to_string();
                            let _ = tx.send(UiEvent::EnvError { error });
                            break;
                        }
                        _ => {}
                    }
                }
            }
            let _ = child.wait();
            if !saw_end {
                let _ = tx.send(UiEvent::EnvError {
                    error: "环境安装进程意外结束，请查看 logs/env-install.log".to_string(),
                });
            }
        });
    }

    /// Merge a single key into .voice-studio.json without dropping other saved values.
    fn persist_config(&mut self, key: &str, value: serde_json::Value) {
        let Some(cf) = self.settings.config_file.as_ref() else { return };
        if let Some(parent) = cf.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut map = std::fs::read_to_string(cf)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        map.insert(key.to_string(), value);
        match std::fs::write(cf, serde_json::to_vec_pretty(&serde_json::Value::Object(map)).unwrap_or_default()) {
            Ok(()) => self.log_app(&format!("settings saved {key} -> {}", cf.display())),
            Err(e) => self.log_app(&format!("settings save failed: {e}")),
        }
    }

    fn save_speak_settings(&mut self) {
        self.persist_config("speak_speed", serde_json::json!((self.speak_speed * 100.0).round() / 100.0));
        self.persist_config("speak_voice_idx", serde_json::json!(self.speak_voice_idx));
        self.persist_config("speak_custom", serde_json::json!(self.speak_custom));
        self.persist_config("speak_ref_wav", serde_json::json!(self.speak_ref_wav.clone().unwrap_or_default()));
        self.persist_config("speak_ref_text", serde_json::json!(self.speak_ref_text));
        self.persist_config("kokoro_voice_idx", serde_json::json!(self.kokoro_voice_idx));
    }

    fn save_hotkey_settings(&mut self) {
        let cfg = win::hotkey_config_to_json(&self.hotkey_cfg);
        self.persist_config("hotkeys", cfg);
    }

    fn change_speak_speed(&mut self, speed: f32) {
        let speed = (speed.clamp(0.5, 1.5) * 100.0).round() / 100.0;
        if (self.speak_speed - speed).abs() < 1e-4 {
            return;
        }
        self.speak_speed = speed;
        self.save_speak_settings();
        if let Some(pb) = &self.playback {
            pb.set_speed(speed);
        }
        let live = matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused);
        self.log_app(&format!("speak rate -> {:.2} live={live} (no re-synthesis)", speed));
    }

    fn pick_ref_audio(&mut self) {
        if self.picking_ref_audio {
            return;
        }
        self.picking_ref_audio = true;
        let tx = self.ui_tx.clone();
        let start = self
            .speak_ref_wav
            .as_ref()
            .map(PathBuf::from)
            .and_then(|p| p.parent().map(|x| x.to_path_buf()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        self.log_app("ref audio picker opened");
        let _ = std::thread::Builder::new().name("pick-ref-audio".into()).spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title("选择参考音频（6–20 秒清晰人声，wav / flac / ogg / mp3）")
                .set_directory(start)
                .add_filter("音频 (wav / flac / ogg / mp3)", &["wav", "flac", "ogg", "mp3"])
                .add_filter("所有文件", &["*"])
                .pick_file();
            let _ = tx.send(UiEvent::SpeakRefPicked(picked.map(|p| p.to_string_lossy().to_string())));
        });
    }

    fn pause_speak(&mut self, why: &str) {
        if !matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking) {
            return;
        }
        if let Some(tx) = &self.tts_tx {
            let _ = tx.send(TtsMsg::Pause);
        }
        if let Some(pb) = &self.playback {
            pb.pause();
        }
        self.speak_state = SpeakState::Paused;
        self.speak_buffering = false;
        self.log_app(&format!("speak pause ({why})"));
    }

    fn resume_speak(&mut self, why: &str) {
        if self.speak_state != SpeakState::Paused {
            return;
        }
        if let Some(tx) = &self.tts_tx {
            let _ = tx.send(TtsMsg::Resume);
        }
        if let Some(pb) = &self.playback {
            pb.resume();
        }
        self.speak_state = if matches!(self.tts_status, Status::Ready { .. }) {
            SpeakState::Speaking
        } else {
            SpeakState::Loading
        };
        self.log_app(&format!("speak resume ({why})"));
    }

    fn stop_speak(&mut self, why: &str) {
        if let Some(tx) = &self.tts_tx {
            let _ = tx.send(TtsMsg::Cancel);
        }
        if let Some(pb) = &self.playback {
            pb.stop();
        }
        if self.speak_state != SpeakState::Idle {
            self.speak_state = SpeakState::Stopped;
        }
        self.speak_buffering = false;
        self.log_app(&format!("speak stop ({why})"));
        self.flush_pending_tts_restart();
    }

    fn begin_hotkey_capture(&mut self, kind: HotkeyKind) {
        self.capturing_hotkey = Some(kind);
        self.capture_hint = None;
        if self.capture_prev_fg == 0 {
            self.capture_prev_fg = win::foreground_window();
        }
        // temporarily release all global hotkeys so the pressed combo is recorded, not swallowed
        let mut quiet = self.hotkey_cfg.clone();
        quiet.toggle.enabled = false;
        quiet.commit.enabled = false;
        quiet.speak.enabled = false;
        self.hotkey.update(quiet);
        let focused = self.hwnd.map(win::focus_window).unwrap_or(false);
        self.log_app(&format!("hotkey capture start kind={kind:?} focused={focused}"));
    }

    fn end_hotkey_capture(&mut self, why: &str) {
        if self.capturing_hotkey.take().is_none() {
            return;
        }
        self.capture_hint = None;
        self.log_app(&format!(
            "hotkey capture end ({why}) toggle={} commit={}",
            self.hotkey_cfg.toggle.label, self.hotkey_cfg.commit.label
        ));
        // give focus back to the window the user was working in, then re-arm the hotkeys
        let prev = self.capture_prev_fg;
        self.capture_prev_fg = 0;
        win::restore_foreground(prev);
        if let Some(h) = self.hwnd {
            win::ensure_no_activate(h, self.always_on_top);
        }
        self.hotkey.update(self.hotkey_cfg.clone());
    }

    fn pick_model_dir(&mut self) {
        if self.picking_model {
            return;
        }
        self.picking_model = true;
        self.log_app("model dir picker opened");
        let tx = self.ui_tx.clone();
        let start = self.model_dir.clone();
        let _ = std::thread::Builder::new().name("pick-model-dir".into()).spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title("选择 Qwen3-ASR 模型目录")
                .set_directory(&start)
                .pick_folder();
            let _ = tx.send(UiEvent::ModelDirPicked(picked.map(|p| p.to_string_lossy().to_string())));
        });
    }

    /// Switch to a new model directory: persist it, stop the old sidecar, and respawn the worker.
    fn apply_model_dir(&mut self, dir: PathBuf) {
        if self.call_active {
            self.stop_call();
        }
        let old = self.model_dir.clone();
        if old == dir && matches!(self.worker, Status::Ready { .. }) {
            self.log_app("model dir unchanged");
            return;
        }
        self.log_app(&format!("model dir change: {} -> {}", old.display(), dir.display()));
        self.persist_config("model_dir", serde_json::json!(dir.to_string_lossy()));
        let old_gen = self.worker_gen;
        {
            let (lock, cv) = &*self.slot;
            if let Ok(mut sl) = lock.lock() {
                sl.stop_gen = old_gen;
                sl.finals.clear();
                sl.partial = None;
                cv.notify_all();
            }
        }
        self.worker_gen += 1;
        self.worker = Status::Loading;
        self.banner = None;
        self.model_dir = dir.clone();
        self.worker_cfg.model_dir = dir;
        let gen = self.worker_gen;
        self.log_app(&format!("worker respawn gen={gen} model={}", self.worker_cfg.model_dir.display()));
        asr::spawn_asr_thread(gen, self.worker_cfg.clone(), self.slot.clone(), self.ui_tx.clone());
    }

    fn toggle_call(&mut self) {
        if self.call_active {
            self.stop_call();
        } else {
            self.start_call();
        }
    }

    fn default_device_index(&self) -> Option<usize> {
        self.default_device
            .as_ref()
            .and_then(|d| self.devices.iter().position(|n| n == d))
    }

    /// Apply a fresh input-device inventory/default endpoint snapshot. While following the
    /// system default (the default mode), selection tracks the new default; a manually chosen
    /// device stays selected while present and falls back to follow-default once unplugged.
    fn apply_device_snapshot(&mut self, devices: Vec<String>, default: Option<String>, why: &str) {
        // A live capture stream can make endpoint enumeration transiently report zero devices;
        // keep the active stream/device and mark it for a forced reopen if the same endpoint
        // comes back later.
        if self.call_active
            && self.settings.wav.is_none()
            && self.stream.is_some()
            && devices.is_empty()
        {
            self.capture_stale = true;
            self.log_app(&format!("devices snapshot ignored while capturing ({why}): empty list"));
            return;
        }
        let default = match default {
            Some(d) if devices.iter().any(|n| n == &d) => Some(d),
            _ if devices == self.devices => self.default_device.clone(),
            _ => None,
        };
        if devices == self.devices && default == self.default_device {
            if self.capture_stale && self.call_active && self.settings.wav.is_none() {
                self.capture_stale = false;
                if self.stream.take().is_some() {
                    let _ = self.audio_tx.send(AudioMsg::Flush);
                }
                self.capture_device = None;
                self.retarget_capture("device returned");
            }
            return;
        }
        let old_count = self.devices.len();
        let old_selected = self.devices.get(self.selected).cloned();
        let old_default = self.default_device.clone();
        let old_follow = self.follow_default_device;
        self.devices = devices;
        self.default_device = default;
        let (follow, selected) = resolve_device_selection(
            &self.devices,
            self.default_device.as_deref(),
            old_selected.as_deref(),
            old_follow,
        );
        if !old_follow && follow {
            self.log_app(&format!(
                "selected device {:?} disconnected -> fallback to default {:?}",
                old_selected, self.default_device
            ));
        }
        self.follow_default_device = follow;
        self.selected = selected;
        let new_selected = self.devices.get(self.selected).cloned();
        self.log_app(&format!(
            "devices changed ({why}): count {}->{} default {:?}->{:?} selected {:?}->{:?} follow_default {}->{}",
            old_count,
            self.devices.len(),
            old_default,
            self.default_device,
            old_selected,
            new_selected,
            old_follow,
            self.follow_default_device
        ));
        let stale = self.capture_stale;
        self.capture_stale = false;
        if self.call_active
            && self.settings.wav.is_none()
            && (self.capture_device != new_selected || stale)
        {
            if stale && self.capture_device == new_selected {
                if self.stream.take().is_some() {
                    let _ = self.audio_tx.send(AudioMsg::Flush);
                }
                self.capture_device = None;
            }
            self.retarget_capture(why);
        }
    }

    /// Reopen the capture stream on the currently selected device while a call is active.
    /// Called on OS default changes, hot-plug updates, retry timers and manual selection.
    fn retarget_capture(&mut self, why: &str) {
        if !self.call_active || self.settings.wav.is_some() {
            return;
        }
        let target = self.devices.get(self.selected).cloned();
        let old_capture = self.capture_device.clone();
        let Some(name) = target else {
            let had = self.stream.take().is_some() || old_capture.is_some();
            self.capture_device = None;
            if had {
                let _ = self.audio_tx.send(AudioMsg::Flush);
                self.log_app(&format!("capture waiting: no input device ({why})"));
                self.set_banner("输入设备已断开，等待麦克风重新接入…");
            }
            self.capture_retry_at = Some(Instant::now() + Duration::from_millis(1500));
            return;
        };
        if self.capture_device.as_deref() == Some(name.as_str()) && self.stream.is_some() {
            return;
        }
        let had_stream = self.stream.take().is_some();
        self.capture_device = None;
        if had_stream {
            let _ = self.audio_tx.send(AudioMsg::Flush);
        }
        match audio::start_capture(&name, self.audio_tx.clone()) {
            Ok(stream) => {
                self.stream = Some(stream);
                self.capture_device = Some(name.clone());
                self.capture_retry_at = None;
                self.capture_stale = false;
                self.banner = None;
                self.log_app(&format!("capture switch -> device={name:?} ({why})"));
            }
            Err(e) => {
                self.log_app(&format!("capture switch failed device={name:?} ({why}): {e}"));
                // If the old device is still around (e.g. transient open error on the new
                // default), fall back to it and retry the switch shortly afterwards.
                if let Some(old) = old_capture.filter(|o| {
                    o != &name && self.devices.iter().any(|n| n == o)
                }) {
                    if let Ok(stream) = audio::start_capture(&old, self.audio_tx.clone()) {
                        self.stream = Some(stream);
                        self.capture_device = Some(old.clone());
                        self.capture_stale = false;
                        self.log_app(&format!("capture fallback -> device={old:?}"));
                    }
                }
                self.capture_retry_at = Some(Instant::now() + Duration::from_secs(2));
                if self.stream.is_none() {
                    self.set_banner(format!("麦克风不可用：{e}"));
                }
            }
        }
    }

    fn start_call(&mut self) {
        if matches!(self.worker, Status::Failed(_) | Status::Exited(_)) {
            self.set_banner("模型进程不可用，请重启应用");
            return;
        }
        if let Some(wav) = self.settings.wav.clone() {
            let stop = Arc::new(AtomicBool::new(false));
            pipeline::spawn_wav_feeder(wav, self.audio_tx.clone(), self.ui_tx.clone(), stop.clone());
            self.wav_stop = Some(stop);
            self.capture_device = None;
            self.capture_retry_at = None;
            self.capture_stale = false;
            self.call_active = true;
            self.call_started = Some(Instant::now());
            self.banner = None;
            self.log_app("call start (wav replay)");
            return;
        }
        if let Ok(snap) = audio::input_snapshot() {
            self.apply_device_snapshot(snap.devices, snap.default, "start");
        }
        let Some(name) = self.devices.get(self.selected).cloned() else {
            self.set_banner("未检测到麦克风：请接入输入设备，或用 --wav <文件> 回放测试");
            return;
        };
        match audio::start_capture(&name, self.audio_tx.clone()) {
            Ok(stream) => {
                self.stream = Some(stream);
                self.capture_device = Some(name.clone());
                self.capture_retry_at = None;
                self.capture_stale = false;
                self.call_active = true;
                self.call_started = Some(Instant::now());
                self.banner = None;
                self.log_app(&format!("call start device={name:?}"));
            }
            Err(e) => {
                self.log_app(&format!("call start failed: {e}"));
                self.set_banner(e);
            }
        }
    }

    fn stop_call(&mut self) {
        if let Some(stop) = self.wav_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.stream = None; // dropping the stream stops capture
        self.capture_device = None;
        self.capture_retry_at = None;
        self.capture_stale = false;
        let _ = self.audio_tx.send(AudioMsg::Flush);
        self.call_active = false;
        self.call_started = None;
        self.level_target = 0.0;
        self.log_app("call stop (hangup)");
    }

    fn refresh_devices(&mut self) {
        match audio::input_snapshot() {
            Ok(snap) => {
                self.log_app(&format!(
                    "refresh devices count={} default={:?} list={:?}",
                    snap.devices.len(),
                    snap.default,
                    snap.devices
                ));
                self.apply_device_snapshot(snap.devices, snap.default, "manual refresh");
            }
            Err(e) => self.set_banner(e),
        }
    }

    fn copy_all(&mut self, ctx: &egui::Context) {
        if self.history.is_empty() {
            return;
        }
        let all = self.history.iter().map(|h| h.text.as_str()).collect::<Vec<_>>().join("\n");
        ctx.copy_text(all);
        self.copied_tick = Some(Instant::now());
        self.log_app(&format!("copy_all lines={}", self.history.len()));
    }

    fn target_window_height(&self) -> f32 {
        match self.panel {
            None => COLLAPSED_H,
            Some(Panel::History) => HISTORY_TOTAL_H,
            Some(Panel::Settings) => SETTINGS_TOTAL_H,
            Some(Panel::Speak) => SPEAK_TOTAL_H,
        }
    }

    fn write_ui_dump(&self, path: &std::path::Path) {
        let worker = match &self.worker {
            Status::Loading => "loading".to_string(),
            Status::Ready { device, load_s } => format!("ready device={device} load_s={load_s:.2}"),
            Status::Failed(e) => format!("failed error={e}"),
            Status::Exited(e) => format!("exited detail={e}"),
        };
        let panel = match self.panel {
            None => "none",
            Some(Panel::History) => "history",
            Some(Panel::Settings) => "settings",
            Some(Panel::Speak) => "speak",
        };
        let mut lines = Vec::new();
        lines.push("app=voice-studio".to_string());
        lines.push("window_mode=capsule".to_string());
        lines.push(format!("window_size_requested={}x{}", COLLAPSED_W, self.window_h));
        lines.push(format!("hwnd_styled={}", self.hwnd.map(|h| format!("0x{h:X}")).unwrap_or_default()));
        lines.push(format!("panel={panel}"));
        lines.push(format!("worker={worker}"));
        lines.push(format!(
            "hotkey ok={} enabled={} label={} detail={} commit_ok={} commit_enabled={} commit_label={}",
            self.hotkey_ok,
            self.hotkey_cfg.toggle.enabled,
            self.hotkey_cfg.toggle.label,
            self.hotkey_detail,
            self.hotkey_commit_ok,
            self.hotkey_cfg.commit.enabled,
            self.hotkey_cfg.commit.label
        ));
        lines.push(format!(
            "dictation_enabled={} auto_enter={} append_space={} injected_count={}",
            self.dictation_enabled, self.auto_enter, self.append_space, self.injected_count
        ));
        lines.push(format!("devices={}", self.devices.join(" | ")));
        lines.push(format!("selected_device={}", self.devices.get(self.selected).cloned().unwrap_or_default()));
        lines.push(format!(
            "wav_mode={}",
            self.settings.wav.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
        ));
        lines.push(format!("call_button={}", if self.call_active { "挂断" } else { "呼叫" }));
        lines.push("labels=Voice|消息|历史|复制|清空|输入设备|刷新|退出应用|听写模式（定稿文字输入到光标所在窗口）|自动回车|句末加空格|全局热键|已注册|已关闭|还没有消息".to_string());
        lines.push(format!("history_count={}", self.history.len()));
        for (i, h) in self.history.iter().enumerate() {
            lines.push(format!("history[{i}]={} | {} | {:.1}s | {}", h.text, h.language, h.duration_s, h.at));
        }
        lines.push(format!("interim={}", self.interim));
        lines.push(format!("active_utt={}", self.active_utt.map(|u| u.to_string()).unwrap_or_else(|| "-".to_string())));
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, lines.join("\n") + "\n");
    }

    fn draw_history_panel(&mut self, ui: &mut egui::Ui) {
        ui.set_width(ui.available_width());
        ui.set_height(ui.available_height());
        let live = !self.interim.is_empty() || self.active_utt.is_some();
        egui::ScrollArea::vertical()
            .id_salt("messages")
            .auto_shrink([false, false])
            .max_height(ui.available_height())
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.history.is_empty() && !live {
                    ui.add_space(52.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("还没有消息").size(14.0).color(MUTED));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("点麦克风或按 {}，开始说话", self.hotkey_cfg.toggle.label))
                                .size(12.0)
                                .color(FAINT),
                        );
                    });
                }
                // messages are compact, shrink-wrapped bubbles aligned to the right
                for item in &self.history {
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        egui::Frame::new()
                            .fill(MSG_AMBER)
                            .corner_radius(22.0)
                            .inner_margin(Margin::symmetric(16, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(400.0);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&item.text).size(15.0).color(MSG_INK));
                                });
                            });
                    });
                    ui.add_space(8.0);
                }
                if live {
                    ui.with_layout(Layout::top_down(Align::Max), |ui| {
                        let dots = ".".repeat(1 + ((self.time * 2.5) as usize) % 3);
                        egui::Frame::new()
                            .fill(Color32::from_rgb(60, 43, 16))
                            .corner_radius(22.0)
                            .inner_margin(Margin::symmetric(16, 10))
                            .show(ui, |ui| {
                                ui.set_max_width(400.0);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    if self.interim.is_empty() {
                                        ui.label(
                                            RichText::new(format!("正在识别{dots}"))
                                                .size(15.0)
                                                .color(Color32::from_rgb(255, 226, 178)),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new(&self.interim)
                                                .size(15.0)
                                                .color(Color32::from_rgb(255, 234, 194)),
                                        );
                                    }
                                });
                            });
                    });
                    ui.add_space(8.0);
                }
            });
    }

    fn draw_history_footer(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut do_copy = false;
        let mut do_clear = false;
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(format!("历史 {} 句", self.history.len())).size(11.5).color(FAINT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let copied = self.copied_tick.map(|t| t.elapsed() < Duration::from_millis(1500)).unwrap_or(false);
                let copy_label = if copied { "已复制" } else { "复制" };
                if ui.add_enabled(!self.history.is_empty(), ghost_button(copy_label)).clicked() {
                    do_copy = true;
                }
                if ui.add_enabled(!self.history.is_empty(), ghost_button("清空")).clicked() {
                    do_clear = true;
                }
            });
        });
        if do_copy {
            self.copy_all(&ctx);
        }
        if do_clear {
            self.history.clear();
            self.log_app("history cleared");
        }
    }

    fn draw_speak_panel(&mut self, ui: &mut egui::Ui) {
        let mut do_close = false;
        let mut do_pause = false;
        let mut do_resume = false;
        let mut do_replay = false;
        let mut new_speed: Option<f32> = None;
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);
        let width = ui.available_width();
        let text_h = 84.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, text_h), Sense::hover());
        ui.painter().rect_filled(rect, 12.0, SF_GROUP);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(14.0, 9.0)))
                .layout(Layout::top_down(Align::Min)),
        );
        egui::ScrollArea::vertical()
            .id_salt("speak_text")
            .max_height(text_h - 18.0)
            .auto_shrink([false, false])
            .stick_to_bottom(false)
            .show(&mut child, |ui| {
                if self.speak_text.is_empty() {
                    ui.label(RichText::new("（没有可朗读的文字）").size(13.0).color(SF_TERTIARY));
                } else {
                    ui.label(RichText::new(&self.speak_text).size(13.5).color(SF_LABEL));
                }
            });
        ui.add_space(8.0);
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 26.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(2.0);
                let n = self.speak_text.chars().count();
                let (st, sc) = match self.speak_state {
                    SpeakState::Idle => ("待机".to_string(), SF_SECONDARY),
                    SpeakState::Loading => {
                        if matches!(&self.tts_status, Status::Failed(e) if e.contains("加载")) {
                            ("语音模型加载失败".to_string(), SF_RED)
                        } else if matches!(self.tts_status, Status::Ready { .. }) {
                            (format!("朗读中 · {n} 字"), ORANGE)
                        } else {
                            ("语音模型加载中…".to_string(), SF_SECONDARY)
                        }
                    }
                    SpeakState::Speaking => {
                        if self.speak_buffering {
                            ("缓冲中 · 等待缓存".to_string(), SF_SECONDARY)
                        } else {
                            (format!("朗读中 · {n} 字"), ORANGE)
                        }
                    }
                    SpeakState::Done => (format!("朗读完成 · {n} 字"), SF_SWITCH_ON),
                    SpeakState::Paused => ("已暂停".to_string(), AMBER),
                    SpeakState::Stopped => ("已停止".to_string(), SF_SECONDARY),
                };
                ui.label(RichText::new(st).size(11.5).color(sc));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let busy = matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking);
                    if busy {
                        if ui.add(apple_button("暂停朗读", false)).clicked() {
                            do_pause = true;
                        }
                    } else if self.speak_state == SpeakState::Paused {
                        if ui.add(apple_button("继续朗读", false)).clicked() {
                            do_resume = true;
                        }
                        ui.add_space(6.0);
                        if ui.add(apple_button("从头重读", false)).clicked() {
                            do_replay = true;
                        }
                        ui.add_space(6.0);
                        if ui.add(apple_button("关闭", false)).clicked() {
                            do_close = true;
                        }
                    } else {
                        if ui.add(apple_button("重新朗读", false)).clicked() {
                            do_replay = true;
                        }
                        ui.add_space(6.0);
                        if ui.add(apple_button("关闭", false)).clicked() {
                            do_close = true;
                        }
                    }
                    ui.add_space(8.0);
                    let vc = if (self.speak_speed - 1.0).abs() < 0.005 { SF_SECONDARY } else { ORANGE };
                    let cur = self.speak_speed;
                    let mut picked: Option<f32> = None;
                    egui::ComboBox::from_id_salt("speak_speed_bar")
                        .width(70.0)
                        .selected_text(RichText::new(format!("{cur:.2}×")).size(12.0).color(vc))
                        .show_ui(ui, |ui| {
                            for preset in [0.5f32, 0.75, 1.0, 1.25, 1.5] {
                                let sel = (cur - preset).abs() < 0.005;
                                let color = if sel { ORANGE } else { SF_LABEL };
                                if ui
                                    .selectable_label(sel, RichText::new(format!("{preset:.2}×")).size(12.0).color(color))
                                    .clicked()
                                {
                                    picked = Some(preset);
                                }
                            }
                        });
                    if let Some(preset) = picked {
                        new_speed = Some(preset);
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("语速").size(11.5).color(SF_SECONDARY));
                });
            },
        );
        if do_pause {
            self.pause_speak("button");
        }
        if do_resume {
            self.resume_speak("button");
        }
        if let Some(v) = new_speed {
            self.change_speak_speed(v);
        }
        if do_replay {
            let text = self.speak_text.clone();
            if !text.trim().is_empty() {
                self.begin_speak(text, "restart");
            }
        }
        if do_close {
            if self.speak_state == SpeakState::Paused {
                self.stop_speak("close");
            }
            self.panel = None;
            self.log_app("panel -> None");
        }
    }

    fn draw_settings_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut do_refresh = false;
        let mut do_quit = false;
        let mut toggle_hotkey_to: Option<bool> = None;
        let mut toggle_commit_to: Option<bool> = None;
        let mut toggle_speak_to: Option<bool> = None;
        let mut focus_capture: Option<HotkeyKind> = None;
        let mut do_pick_model = false;
        let mut save_speak = false;
        let mut switch_engine_to: Option<TtsEngine> = None;
        let mut use_tts: Option<(TtsEngine, PathBuf)> = None;
        let mut use_asr: Option<PathBuf> = None;
        let mut start_dl_preset: Option<(String, String)> = None;
        let mut start_dl_custom = false;
        let mut start_env_install: Option<&'static str> = None;
        let mut pick_tts: Option<TtsEngine> = None;
        let mut save_source: Option<DownloadSource> = None;
        let mut pick_ref_audio = false;
        let mut clear_ref_audio = false;
        let mut live_speed: Option<f32> = None;
        let mut device_retarget = false;
        let before_always_on_top = self.always_on_top;
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);

        // keyboard capture: while a hotkey field holds focus, the next combo pressed becomes the hotkey
        if let Some(kind) = self.capturing_hotkey {
            let id = hotkey_field_id(kind);
            if !ui.memory(|m| m.has_focus(id)) {
                self.end_hotkey_capture("focus lost");
            } else {
                let mut captured: Option<(String, u32, u32)> = None;
                let mut cancel = false;
                let mut need_mod = false;
                ui.input(|i| {
                    for ev in &i.events {
                        if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                            if *key == egui::Key::Escape {
                                cancel = true;
                                continue;
                            }
                            if let Some((name, vk)) = win::key_name_vk(*key) {
                                if modifiers.ctrl || modifiers.alt {
                                    let (label, mods) =
                                        win::compose_hotkey(modifiers.ctrl, modifiers.alt, modifiers.shift, name);
                                    captured = Some((label, mods, vk));
                                } else {
                                    need_mod = true;
                                }
                            }
                        }
                    }
                });
                if cancel {
                    self.end_hotkey_capture("Esc");
                } else if let Some((label, mods, vk)) = captured {
                    match kind {
                        HotkeyKind::Toggle => {
                            self.hotkey_cfg.toggle.label = label.clone();
                            self.hotkey_cfg.toggle.mods = mods;
                            self.hotkey_cfg.toggle.vk = vk;
                            self.hotkey_cfg.toggle.enabled = true;
                            self.hotkey_auto_fallback = false;
                            self.hotkey_detail = String::new();
                        }
                        HotkeyKind::Commit => {
                            self.hotkey_cfg.commit.label = label.clone();
                            self.hotkey_cfg.commit.mods = mods;
                            self.hotkey_cfg.commit.vk = vk;
                            self.hotkey_cfg.commit.enabled = true;
                            self.hotkey_commit_auto_fallback = false;
                            self.hotkey_commit_detail = String::new();
                        }
                        HotkeyKind::Speak => {
                            self.hotkey_cfg.speak.label = label.clone();
                            self.hotkey_cfg.speak.mods = mods;
                            self.hotkey_cfg.speak.vk = vk;
                            self.hotkey_cfg.speak.enabled = true;
                            self.hotkey_speak_auto_fallback = false;
                            self.hotkey_speak_detail = String::new();
                        }
                    }
                    ui.memory_mut(|m| m.surrender_focus(id));
                    self.end_hotkey_capture(&format!("captured kind={kind:?} label={label} mods=0x{mods:X} vk=0x{vk:X}"));
                    self.save_hotkey_settings();
                } else if need_mod {
                    self.capture_hint = Some("需同时按住 Ctrl 或 Alt".to_string());
                }
            }
        }

        // Segmented tabs: 听写 / 播报 / 快捷键 / 模型
        let mut tab_idx = match self.settings_tab {
            SettingsTab::Dictation => 0,
            SettingsTab::Speak => 1,
            SettingsTab::Hotkeys => 2,
            SettingsTab::Models => 3,
        };
        if apple_segmented(ui, "settings_tabs", &["听写", "播报", "快捷键", "模型"], &mut tab_idx) {
            self.settings_tab = match tab_idx {
                0 => SettingsTab::Dictation,
                1 => SettingsTab::Speak,
                2 => SettingsTab::Hotkeys,
                _ => SettingsTab::Models,
            };
            self.log_app(&format!("settings tab -> {:?}", self.settings_tab));
        }
        ui.add_space(8.0);

        match self.settings_tab {
            SettingsTab::Dictation => {
                        // Group 1 — input device (System Settings style: grouped rounded cards)
                        settings_header(ui, "输入设备", true);
                        settings_group(ui, 36.0, |ui| {
                            settings_row(ui, 36.0, |ui| {
                                ui.label(RichText::new("输入设备").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if let Some(wav) = &self.settings.wav {
                                        let name = wav
                                            .file_name()
                                            .map(|n| n.to_string_lossy().to_string())
                                            .unwrap_or_else(|| wav.display().to_string());
                                        ui.label(RichText::new(format!("回放 · {name}")).size(12.5).color(SF_SECONDARY));
                                    } else {
                                        if ui.add(apple_button("刷新", false)).clicked() {
                                            do_refresh = true;
                                        }
                                        ui.add_space(4.0);
                                        let selected_text = if self.follow_default_device {
                                            match self.devices.get(self.selected) {
                                                Some(n) => format!("自动 · {n}"),
                                                None => "跟随系统默认（无设备）".to_string(),
                                            }
                                        } else {
                                            self.devices
                                                .get(self.selected)
                                                .cloned()
                                                .unwrap_or_else(|| "（无设备）".to_string())
                                        };
                                        let default_dev = self.default_device.clone();
                                        let mut picked_follow = false;
                                        let mut picked: Option<(usize, String)> = None;
                                        egui::ComboBox::from_id_salt("input_device")
                                            .width(220.0)
                                            .selected_text(RichText::new(selected_text).size(12.5).color(SF_LABEL))
                                            .show_ui(ui, |ui| {
                                                if ui
                                                    .selectable_label(
                                                        self.follow_default_device,
                                                        RichText::new("跟随系统默认（自动）").size(12.5).color(SF_LABEL),
                                                    )
                                                    .clicked()
                                                {
                                                    picked_follow = true;
                                                }
                                                if self.devices.is_empty() {
                                                    ui.label(RichText::new("（无设备）").size(12.5).color(SF_TERTIARY));
                                                }
                                                for (i, name) in self.devices.iter().enumerate() {
                                                    let is_default = default_dev.as_deref() == Some(name.as_str());
                                                    let label = if is_default {
                                                        format!("{name} · 系统默认")
                                                    } else {
                                                        name.clone()
                                                    };
                                                    let sel = !self.follow_default_device && self.selected == i;
                                                    if ui
                                                        .selectable_label(sel, RichText::new(label).size(12.5).color(SF_LABEL))
                                                        .clicked()
                                                    {
                                                        picked = Some((i, name.clone()));
                                                    }
                                                }
                                            });
                                        if picked_follow {
                                            self.follow_default_device = true;
                                            if let Some(i) = self.default_device_index() {
                                                self.selected = i;
                                            }
                                            device_retarget = true;
                                            self.log_app(&format!(
                                                "select device follow_default=true selected={:?} default={:?}",
                                                self.devices.get(self.selected),
                                                self.default_device
                                            ));
                                        }
                                        if let Some((i, name)) = picked {
                                            self.selected = i;
                                            self.follow_default_device = false;
                                            device_retarget = true;
                                            self.log_app(&format!("select device index={i} name={name:?} follow_default=false"));
                                        }
                                    }
                                });
                            });
                        });

                        // Group — model directory (defaults to <project>/models/Qwen3-ASR-1.7B, user-pickable)
                        settings_header(ui, "模型", false);
                        settings_group(ui, 36.0, |ui| {
                            settings_row(ui, 36.0, |ui| {
                                ui.label(RichText::new("模型目录").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let btn_label = if self.picking_model { "选择中…" } else { "选择…" };
                                    if ui.add_enabled(!self.picking_model, apple_button(btn_label, false)).clicked() {
                                        do_pick_model = true;
                                    }
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(RichText::new(short_path(&self.model_dir)).size(12.0).color(SF_SECONDARY))
                                            .truncate(),
                                    );
                                });
                            });
                        });

                        // Group 2 — dictation switches
                        settings_header(ui, "听写", false);
                        settings_group(ui, 110.0, |ui| {
                            toggle_row(ui, "听写模式", &mut self.dictation_enabled, "dictation");
                            settings_separator(ui);
                            toggle_row(ui, "自动回车", &mut self.auto_enter, "enter");
                            settings_separator(ui);
                            toggle_row(ui, "句末加空格", &mut self.append_space, "space");
                        });

                        // Group 3 — window behavior
                        settings_header(ui, "窗口", false);
                        settings_group(ui, 36.0, |ui| {
                            toggle_row(ui, "始终置顶", &mut self.always_on_top, "always_on_top");
                        });
                        ui.add_space(4.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), 16.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add_space(2.0);
                                ui.label(
                                    RichText::new("关闭后按普通窗口层级显示；点胶囊置前，点其他软件自动回落其下。")
                                        .size(11.0)
                                        .color(SF_TERTIARY),
                                );
                            },
                        );

            }
            SettingsTab::Speak => {
                let eng = self.tts_engine;
                settings_header(ui, "语音引擎", true);
                settings_group(ui, 44.0, |ui| {
                    settings_row(ui, 44.0, |ui| {
                        ui.label(RichText::new("引擎").size(13.0).color(SF_LABEL));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let kk_sel = eng == TtsEngine::Kokoro;
                            if apple_chip(ui, "Kokoro 82M · 超轻快", kk_sel).clicked() && !kk_sel {
                                switch_engine_to = Some(TtsEngine::Kokoro);
                            }
                            let cv_sel = eng == TtsEngine::CosyVoice2;
                            if apple_chip(ui, "CosyVoice2 0.5B · 风格丰富", cv_sel).clicked() && !cv_sel {
                                switch_engine_to = Some(TtsEngine::CosyVoice2);
                            }
                        });
                    });
                });
                let cur = self.speak_voice_idx.min(VOICE_CUSTOM_IDX);
                let custom_mode = eng == TtsEngine::CosyVoice2 && cur == VOICE_CUSTOM_IDX;
                settings_header(ui, "朗读参数", false);
                let group_h = if custom_mode {
                    44.0 + 1.0 + 38.0 + 1.0 + 38.0 + 1.0 + 38.0 + 1.0 + 38.0
                } else {
                    44.0 + 1.0 + 38.0
                };
                settings_group(ui, group_h, |ui| {
                    match eng {
                        TtsEngine::CosyVoice2 => {
                            settings_row(ui, 44.0, |ui| {
                                ui.label(RichText::new("音色").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let mut chosen: Option<usize> = None;
                                    for (i, (name, _)) in VOICE_PRESETS.iter().enumerate().rev() {
                                        if apple_chip(ui, name, cur == i).clicked() {
                                            chosen = Some(i);
                                        }
                                    }
                                    if let Some(i) = chosen {
                                        self.speak_voice_idx = i;
                                        save_speak = true;
                                        self.log_app(&format!("speak voice -> {}", VOICE_PRESETS[i].0));
                                    }
                                });
                            });
                        }
                        TtsEngine::Kokoro => {
                            settings_row(ui, 44.0, |ui| {
                                ui.label(RichText::new("发音人").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    let mut chosen: Option<usize> = None;
                                    let kidx = self.kokoro_voice_idx.min(KOKORO_VOICES.len() - 1);
                                    for (i, (_, short)) in KOKORO_VOICES.iter().enumerate().rev() {
                                        if apple_chip(ui, short, kidx == i).clicked() {
                                            chosen = Some(i);
                                        }
                                    }
                                    if let Some(i) = chosen {
                                        self.kokoro_voice_idx = i;
                                        save_speak = true;
                                        self.log_app(&format!("kokoro voice -> {}", KOKORO_VOICES[i].0));
                                    }
                                });
                            });
                        }
                    }
                    settings_separator(ui);
                    settings_row(ui, 38.0, |ui| {
                        ui.label(RichText::new("语速").size(13.0).color(SF_LABEL));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let vc = if (self.speak_speed - 1.0).abs() < 0.005 { SF_SECONDARY } else { ORANGE };
                            ui.label(RichText::new(format!("{:.2}×", self.speak_speed)).size(12.0).color(vc));
                            ui.add_space(8.0);
                            let before = self.speak_speed;
                            let _ = apple_slider(ui, "speak_speed", &mut self.speak_speed, 0.5, 1.5, 0.05);
                            if (self.speak_speed - before).abs() > 1e-4 {
                                save_speak = true;
                                live_speed = Some(self.speak_speed);
                            }
                        });
                    });
                    if custom_mode {
                        settings_separator(ui);
                        settings_row(ui, 38.0, |ui| {
                            ui.label(RichText::new("参考音频").size(13.0).color(SF_LABEL));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let btn_label = if self.picking_ref_audio { "选择中…" } else { "选择音频…" };
                                if ui
                                    .add_enabled(!self.picking_ref_audio, apple_button(btn_label, false))
                                    .clicked()
                                {
                                    pick_ref_audio = true;
                                }
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if let Some(p) = self.speak_ref_wav.clone().filter(|s| !s.trim().is_empty()) {
                                    if ui.add(apple_button("清除", false)).clicked() {
                                        clear_ref_audio = true;
                                    }
                                    let exists = PathBuf::from(&p).is_file();
                                    let (txt, col) = if exists {
                                        (short_path(std::path::Path::new(&p)), SF_LABEL)
                                    } else {
                                        (format!("{}（文件不存在）", short_path(std::path::Path::new(&p))), SF_RED)
                                    };
                                    ui.add(egui::Label::new(RichText::new(txt).size(12.0).color(col)).truncate());
                                } else {
                                    ui.label(RichText::new("未选择（可选）").size(12.0).color(SF_TERTIARY));
                                }
                            });
                        });
                        settings_separator(ui);
                        settings_row(ui, 38.0, |ui| {
                            ui.label(RichText::new("参考文字").size(13.0).color(SF_LABEL));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.speak_ref_text)
                                        .hint_text("参考音频里说的话（可选，填写可提升相似度）")
                                        .desired_width(282.0)
                                        .font(FontId::proportional(12.5))
                                        .text_color(SF_LABEL),
                                );
                                if resp.changed() {
                                    save_speak = true;
                                }
                            });
                        });
                        settings_separator(ui);
                        settings_row(ui, 38.0, |ui| {
                            ui.label(RichText::new("风格描述").size(13.0).color(SF_LABEL));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.speak_custom)
                                        .hint_text("未选参考音频时生效，如：用温柔的女声说这句话")
                                        .desired_width(282.0)
                                        .font(FontId::proportional(12.5))
                                        .text_color(SF_LABEL),
                                );
                                if resp.changed() {
                                    save_speak = true;
                                }
                            });
                        });
                    }
                });
                ui.add_space(6.0);
                let model_dir = self.current_tts_dir();
                let ready = tts_model_ready(eng, &model_dir);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 16.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(2.0);
                        let (st, sc) = if !ready {
                            (
                                format!(
                                    "未找到模型（{}）· 请到「模型」Tab 下载或选择目录",
                                    short_path(&model_dir)
                                ),
                                AMBER,
                            )
                        } else {
                            match (&self.tts_status, self.tts_started) {
                                (_, false) => (
                                    format!("{} · 首次朗读时自动加载（{}）", eng.short_label(), short_path(&model_dir)),
                                    SF_SECONDARY,
                                ),
                                (Status::Loading, _) => ("语音模型加载中…".to_string(), SF_SECONDARY),
                                (Status::Ready { device, .. }, _) => {
                                    (format!("语音模型就绪 · {}", short_device(device)), SF_SECONDARY)
                                }
                                (Status::Failed(e), _) => (format!("语音模型加载失败：{e}"), SF_RED),
                                (Status::Exited(_), _) => ("语音模型已退出".to_string(), SF_RED),
                            }
                        };
                        ui.label(RichText::new(st).size(11.0).color(sc));
                    },
                );
                ui.add_space(3.0);
                let hints: [&str; 2] = match eng {
                    TtsEngine::CosyVoice2 if custom_mode => [
                        "参考音频：6–20 秒清晰人声（wav/flac/ogg/mp3，≥16kHz、≤30 秒），选中后按参考音频克隆。",
                        "未选参考音频时用「风格描述」控制语气；填写参考文字可提升克隆相似度。",
                    ],
                    TtsEngine::CosyVoice2 => [
                        "长文本会自动按句切片，边合成边播放；再次按朗读热键可打断重读。",
                        "",
                    ],
                    TtsEngine::Kokoro => [
                        "Kokoro 首音约 0.2 秒、仅 327 MB；音色克隆与风格指令请用 CosyVoice2。",
                        "",
                    ],
                };
                for hint in hints {
                    if hint.is_empty() {
                        continue;
                    }
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), 16.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add_space(2.0);
                            ui.label(RichText::new(hint).size(11.0).color(SF_TERTIARY));
                        },
                    );
                }
            }
            SettingsTab::Hotkeys => {
                        // Group 3 — global hotkeys: click a field and press your own combo (no dropdowns)
                        settings_header(ui, "全局热键", false);
                        settings_group(ui, 221.0, |ui| {
                            settings_row(ui, 36.0, |ui| {
                                let before = self.hotkey_cfg.toggle.enabled;
                                ui.label(RichText::new("开始/停止热键").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let _ = apple_toggle(ui, "hotkey", &mut self.hotkey_cfg.toggle.enabled);
                                });
                                if before != self.hotkey_cfg.toggle.enabled {
                                    toggle_hotkey_to = Some(self.hotkey_cfg.toggle.enabled);
                                }
                            });
                            settings_separator(ui);
                            settings_row(ui, 36.0, |ui| {
                                ui.label(RichText::new("开始/停止快捷键").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let capturing = self.capturing_hotkey == Some(HotkeyKind::Toggle);
                                    let resp = hotkey_field(
                                        ui,
                                        HotkeyKind::Toggle,
                                        capturing,
                                        &self.hotkey_cfg.toggle.label,
                                        self.hotkey_cfg.toggle.enabled,
                                    );
                                    if resp.clicked() {
                                        focus_capture = Some(HotkeyKind::Toggle);
                                    }
                                    ui.add_space(8.0);
                                    let (st, sc) = hotkey_status(
                                        capturing,
                                        &self.capture_hint,
                                        self.hotkey_cfg.toggle.enabled,
                                        self.hotkey_ok,
                                        &self.hotkey_detail,
                                    );
                                    ui.label(RichText::new(st).size(12.0).color(sc));
                                });
                            });
                            settings_separator(ui);
                            settings_row(ui, 36.0, |ui| {
                                let before = self.hotkey_cfg.commit.enabled;
                                ui.label(RichText::new("预交上屏热键").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let _ = apple_toggle(ui, "hotkey_commit", &mut self.hotkey_cfg.commit.enabled);
                                });
                                if before != self.hotkey_cfg.commit.enabled {
                                    toggle_commit_to = Some(self.hotkey_cfg.commit.enabled);
                                }
                            });
                            settings_separator(ui);
                            settings_row(ui, 36.0, |ui| {
                                ui.label(RichText::new("上屏快捷键").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let capturing = self.capturing_hotkey == Some(HotkeyKind::Commit);
                                    let resp = hotkey_field(
                                        ui,
                                        HotkeyKind::Commit,
                                        capturing,
                                        &self.hotkey_cfg.commit.label,
                                        self.hotkey_cfg.commit.enabled,
                                    );
                                    if resp.clicked() {
                                        focus_capture = Some(HotkeyKind::Commit);
                                    }
                                    ui.add_space(8.0);
                                    let (st, sc) = hotkey_status(
                                        capturing,
                                        &self.capture_hint,
                                        self.hotkey_cfg.commit.enabled,
                                        self.hotkey_commit_ok,
                                        &self.hotkey_commit_detail,
                                    );
                                    ui.label(RichText::new(st).size(12.0).color(sc));
                                });
                            });
                            settings_separator(ui);
                            settings_row(ui, 36.0, |ui| {
                                let before = self.hotkey_cfg.speak.enabled;
                                ui.label(RichText::new("朗读热键").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let _ = apple_toggle(ui, "hotkey_speak", &mut self.hotkey_cfg.speak.enabled);
                                });
                                if before != self.hotkey_cfg.speak.enabled {
                                    toggle_speak_to = Some(self.hotkey_cfg.speak.enabled);
                                }
                            });
                            settings_separator(ui);
                            settings_row(ui, 36.0, |ui| {
                                ui.label(RichText::new("朗读快捷键").size(13.0).color(SF_LABEL));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let capturing = self.capturing_hotkey == Some(HotkeyKind::Speak);
                                    let resp = hotkey_field(
                                        ui,
                                        HotkeyKind::Speak,
                                        capturing,
                                        &self.hotkey_cfg.speak.label,
                                        self.hotkey_cfg.speak.enabled,
                                    );
                                    if resp.clicked() {
                                        focus_capture = Some(HotkeyKind::Speak);
                                    }
                                    ui.add_space(8.0);
                                    let (st, sc) = hotkey_status(
                                        capturing,
                                        &self.capture_hint,
                                        self.hotkey_cfg.speak.enabled,
                                        self.hotkey_speak_ok,
                                        &self.hotkey_speak_detail,
                                    );
                                    ui.label(RichText::new(st).size(12.0).color(sc));
                                });
                            });
                        });

            }
            SettingsTab::Models => {
                let busy = self.download_running || self.env_running;
                // Download source (ModelScope / HuggingFace with automatic mirror fallback) + runtime installer
                settings_header(ui, "下载源与运行环境", true);
                settings_group(ui, 76.0, |ui| {
                    settings_row(ui, 40.0, |ui| {
                        ui.label(RichText::new("模型来源").size(13.0).color(SF_LABEL));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let mut sel = match self.download_source {
                                DownloadSource::ModelScope => 0usize,
                                DownloadSource::HuggingFace => 1usize,
                            };
                            if apple_segmented_w(ui, "dl_source", &["ModelScope", "HuggingFace"], &mut sel, 240.0) {
                                save_source = Some(if sel == 1 {
                                    DownloadSource::HuggingFace
                                } else {
                                    DownloadSource::ModelScope
                                });
                            }
                        });
                    });
                    settings_separator(ui);
                    settings_row(ui, 35.0, |ui| {
                        ui.label(RichText::new("运行环境").size(13.0).color(SF_LABEL));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (btn_label, btn_tip) = if self.env_running && self.env_component == "download" {
                                ("安装中…", "正在下载便携 Python 并安装下载依赖，请稍候")
                            } else if self.env_error.is_some() {
                                ("重试安装", "重新安装模型下载运行环境（便携 Python + 下载依赖）")
                            } else {
                                ("一键安装", "自动安装便携 Python 与模型下载依赖，无需系统预先安装 Python")
                            };
                            if ui
                                .add_enabled(!busy, apple_button(btn_label, false))
                                .on_hover_text(btn_tip)
                                .clicked()
                            {
                                start_env_install = Some("download");
                            }
                            ui.add_space(4.0);
                            let asr_label = if self.env_running && self.env_component == "asr" {
                                "安装中…"
                            } else {
                                "安装听写"
                            };
                            if ui
                                .add_enabled(!busy, apple_button(asr_label, false))
                                .on_hover_text(
                                    "安装便携 Python 与本地听写依赖 qwen-asr（检测到 NVIDIA 显卡时安装 CUDA 版 PyTorch，约 2–3 GB，需几分钟）",
                                )
                                .clicked()
                            {
                                start_env_install = Some("asr");
                            }
                            ui.add_space(4.0);
                            let tts_label = if self.env_running && self.env_component == "tts" {
                                "安装中…"
                            } else {
                                "安装朗读"
                            };
                            if ui
                                .add_enabled(!busy, apple_button(tts_label, false))
                                .on_hover_text(
                                    "安装 Kokoro 朗读依赖（kokoro / misaki / spacy / 中文文本前端等；检测到 NVIDIA 显卡时安装 CUDA 版 PyTorch，未装听写环境时会一并安装）",
                                )
                                .clicked()
                            {
                                start_env_install = Some("tts");
                            }
                            ui.add_space(6.0);
                            let (env_text, env_color, env_tip) = if self.env_running {
                                (
                                    "正在安装…".to_string(),
                                    ORANGE,
                                    format!("安装便携 Python 运行环境：{}（日志 logs/env-install.log）", self.env_stage),
                                )
                            } else if let Some(err) = &self.env_error {
                                ("安装失败".to_string(), SF_RED, err.clone())
                            } else if self.settings.download_python.is_file() {
                                (
                                    "已就绪".to_string(),
                                    SF_SWITCH_ON,
                                    format!(
                                        "当前 Python：{}（模型下载可用；本地听写请点「安装听写」）",
                                        self.settings.download_python.display()
                                    ),
                                )
                            } else {
                                (
                                    "未安装（需 Python）".to_string(),
                                    ORANGE,
                                    "未找到可用的内置运行环境，点右侧「一键安装」自动下载便携 Python 与下载依赖".to_string(),
                                )
                            };
                            ui.label(RichText::new(env_text).size(11.5).color(env_color)).on_hover_text(env_tip);
                        });
                    });
                });

                // ASR models
                settings_header(ui, "语音识别模型 (ASR)", false);
                settings_group(ui, 65.0, |ui| {
                    for (i, (id, title, note, target)) in ASR_PRESETS.iter().enumerate() {
                        if i > 0 {
                            settings_separator(ui);
                        }
                        let dir = self.settings.models_dir.join(target);
                        let installed = asr_model_ready(&dir);
                        let current = self.model_dir == dir && installed;
                        settings_row(ui, 32.0, |ui| {
                            ui.label(RichText::new(format!("{title} · {note}")).size(12.5).color(SF_LABEL));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if installed {
                                    if current {
                                        ui.label(RichText::new("使用中").size(12.0).color(SF_SWITCH_ON));
                                    } else if ui
                                        .add_enabled(!busy, apple_button("使用", false))
                                        .clicked()
                                    {
                                        use_asr = Some(dir.clone());
                                    }
                                } else if ui
                                    .add_enabled(!busy, apple_button("下载", false))
                                    .clicked()
                                {
                                    start_dl_preset = Some((id.to_string(), title.to_string()));
                                }
                            });
                        });
                    }
                });

                // TTS models
                settings_header(ui, "语音播报模型 (TTS)", false);
                settings_group(ui, 98.0, |ui| {
                    for (i, (id, title, note, eng_key, target)) in TTS_PRESETS.iter().enumerate() {
                        if i > 0 {
                            settings_separator(ui);
                        }
                        let engine = TtsEngine::from_str(eng_key);
                        let dir = self.settings.models_dir.join(target);
                        let installed = tts_model_ready(engine, &dir);
                        let current = self.tts_engine == engine && self.current_tts_dir() == dir;
                        settings_row(ui, 32.0, |ui| {
                            ui.label(RichText::new(format!("{title} · {note}")).size(12.5).color(SF_LABEL));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if installed {
                                    if current {
                                        ui.label(RichText::new("使用中").size(12.0).color(SF_SWITCH_ON));
                                    } else if ui
                                        .add_enabled(!busy, apple_button("使用", false))
                                        .clicked()
                                    {
                                        use_tts = Some((engine, dir.clone()));
                                    }
                                } else if ui
                                    .add_enabled(!busy, apple_button("下载", false))
                                    .clicked()
                                {
                                    start_dl_preset = Some((id.to_string(), title.to_string()));
                                }
                            });
                        });
                    }
                    settings_separator(ui);
                    settings_row(ui, 32.0, |ui| {
                        ui.label(
                            RichText::new(format!("当前目录 · {}", short_path(&self.current_tts_dir())))
                                .size(12.0)
                                .color(SF_SECONDARY),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let eng = self.tts_engine;
                            let label = if self.picking_tts_dir.is_some() { "选择中…" } else { "选择…" };
                            if ui
                                .add_enabled(self.picking_tts_dir.is_none(), apple_button(label, false))
                                .clicked()
                            {
                                pick_tts = Some(eng);
                            }
                        });
                    });
                });

                // Custom URL / repo
                settings_header(ui, "自定义地址", false);
                settings_group(ui, 36.0, |ui| {
                    settings_row(ui, 36.0, |ui| {
                        let w = (ui.available_width() - 62.0).max(120.0);
                        let resp = ui.add_enabled(
                            !busy,
                            egui::TextEdit::singleline(&mut self.custom_url)
                                .hint_text("模型页链接、owner/name、zip 或直链")
                                .desired_width(w)
                                .font(FontId::proportional(12.2))
                                .text_color(SF_LABEL),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            start_dl_custom = true;
                        }
                        ui.add_space(6.0);
                        if ui
                            .add_enabled(!busy, apple_button("下载", false))
                            .clicked()
                        {
                            start_dl_custom = true;
                        }
                    });
                });
                ui.add_space(5.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 20.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add_space(2.0);
                        if self.download_running {
                            let mb = self.download_bytes as f64 / 1_048_576.0;
                            let pct = if self.download_total > 0 {
                                format!(" · {:.0}%", self.download_bytes as f64 / self.download_total as f64 * 100.0)
                            } else {
                                String::new()
                            };
                            let secs = self.download_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                            ui.label(
                                RichText::new(format!(
                                    "下载中：{} · {:.1} MB{} · {}s · {}",
                                    self.download_label, mb, pct, secs, self.download_stage
                                ))
                                .size(11.0)
                                .color(ORANGE),
                            );
                        } else if self.env_running {
                            let secs = self.env_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                            let env_name = match self.env_component {
                                "asr" => "听写环境",
                                "tts" => "朗读环境",
                                "all" => "听写与朗读环境",
                                _ => "运行环境",
                            };
                            ui.label(
                                RichText::new(format!("安装{env_name}：{} · {}s", self.env_stage, secs))
                                    .size(11.0)
                                    .color(ORANGE),
                            );
                        } else if let Some(e) = &self.download_error {
                            ui.label(RichText::new(format!("下载失败：{e}")).size(11.0).color(SF_RED));
                        } else if let Some(e) = &self.env_error {
                            ui.label(RichText::new(format!("运行环境安装失败：{e}")).size(11.0).color(SF_RED));
                        } else if let Some((t, _)) = &self.download_done {
                            ui.label(
                                RichText::new(format!("已下载到 {}", short_path(std::path::Path::new(t))))
                                    .size(11.0)
                                    .color(SF_SWITCH_ON),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!(
                                    "下载目录：{} · 每个模型一个文件夹，完成后点「使用」切换。",
                                    short_path(&self.settings.models_dir)
                                ))
                                .size(11.0)
                                .color(SF_TERTIARY),
                            );
                        }
                    },
                );
            }
        }

        // Footer — pinned near the bottom of the body; status line left, destructive quit right
        let rem = ui.available_height() - 24.0 - 6.0;
        ui.add_space(rem.max(6.0));
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(2.0);
                let banner_txt = self
                    .banner
                    .as_ref()
                    .filter(|(_, at)| at.elapsed() < Duration::from_secs(8))
                    .map(|(m, _)| m.clone());
                let (text, color) = if let Some(m) = banner_txt {
                    (m, AMBER)
                } else {
                    match &self.worker {
                        Status::Loading => ("模型加载中…".to_string(), SF_SECONDARY),
                        Status::Ready { device, .. } => (
                            format!("模型就绪 · {} · 已注入 {} 次", short_device(device), self.injected_count),
                            SF_SECONDARY,
                        ),
                        Status::Failed(_) => ("模型加载失败".to_string(), SF_RED),
                        Status::Exited(_) => ("模型已退出".to_string(), SF_RED),
                    }
                };
                ui.label(RichText::new(text).size(11.5).color(color));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(apple_button("退出应用", true)).clicked() {
                        do_quit = true;
                    }
                });
            },
        );

        if do_refresh {
            self.refresh_devices();
        }
        if do_pick_model {
            self.pick_model_dir();
        }
        if let Some(kind) = focus_capture {
            ui.memory_mut(|m| m.request_focus(hotkey_field_id(kind)));
            self.begin_hotkey_capture(kind);
        } else if self.capturing_hotkey.is_some() && ui.input(|i| i.pointer.any_click()) {
            self.end_hotkey_capture("click elsewhere");
        }
        if let Some(on) = toggle_hotkey_to {
            self.hotkey_auto_fallback = false;
            self.hotkey_detail = String::new();
            self.hotkey.update(self.hotkey_cfg.clone());
            self.log_app(&format!("hotkey toggle enabled={on} label={}", self.hotkey_cfg.toggle.label));
            self.save_hotkey_settings();
        }
        if let Some(on) = toggle_commit_to {
            self.hotkey_commit_auto_fallback = false;
            self.hotkey_commit_detail = String::new();
            self.hotkey.update(self.hotkey_cfg.clone());
            self.log_app(&format!("commit hotkey toggle enabled={on} label={}", self.hotkey_cfg.commit.label));
            self.save_hotkey_settings();
        }
        if let Some(on) = toggle_speak_to {
            self.hotkey_speak_auto_fallback = false;
            self.hotkey_speak_detail = String::new();
            self.hotkey.update(self.hotkey_cfg.clone());
            self.log_app(&format!("speak hotkey toggle enabled={on} label={}", self.hotkey_cfg.speak.label));
            self.save_hotkey_settings();
        }
        if do_quit {
            self.log_app("quit requested from settings panel");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(engine) = switch_engine_to {
            self.switch_tts_engine(engine, "settings");
        }
        if let Some((engine, dir)) = use_tts {
            self.use_tts_preset(engine, dir);
        }
        if let Some(dir) = use_asr {
            self.apply_model_dir(dir);
        }
        if let Some((id, label)) = start_dl_preset {
            self.start_preset_download(&id, &label);
        }
        if start_dl_custom {
            self.start_custom_download();
        }
        if let Some(comp) = start_env_install {
            self.start_env_install(comp);
        }
        if let Some(eng) = pick_tts {
            self.pick_tts_model_dir(eng);
        }
        if let Some(src) = save_source {
            self.download_source = src;
            self.persist_config("download_source", serde_json::json!(src.as_str()));
            self.log_app(&format!("download source -> {}", src.as_str()));
        }
        if let Some(sp) = live_speed {
            if let Some(pb) = &self.playback {
                pb.set_speed(sp);
            }
            self.log_app(&format!("speak rate -> {:.2} (settings)", sp));
        }
        if pick_ref_audio {
            self.pick_ref_audio();
        }
        if clear_ref_audio {
            self.speak_ref_wav = None;
            self.save_speak_settings();
            self.log_app("ref audio cleared");
        }
        if device_retarget && self.call_active && self.settings.wav.is_none() {
            self.retarget_capture("settings selection");
        }
        if save_speak {
            self.save_speak_settings();
        }
        if self.always_on_top != before_always_on_top {
            self.persist_config("always_on_top", serde_json::json!(self.always_on_top));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
            if let Some(h) = self.hwnd {
                win::ensure_no_activate(h, self.always_on_top);
            }
            self.log_app(&format!("always_on_top -> {}", self.always_on_top));
        }
    }

    fn draw_all(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut do_toggle = false;
        let mut do_stop = false;
        let mut do_history = false;
        let mut do_settings = false;
        let mut do_open_speak = false;

        let painter = ui.painter().clone();
        // One borderless rounded card fills the window: the pill when collapsed, the pill plus
        // message/settings body when a panel is open. The window is transparent and clipped to
        // the same rounded shape by a Win32 region, so no rectangular backdrop ever shows.
        let card = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(PILL_W, self.window_h.max(PILL_H)));
        let card_radius = if self.panel.is_some() {
            egui::CornerRadius { nw: CARD_RADIUS as u8, ne: CARD_RADIUS as u8, sw: 34, se: 34 }
        } else {
            egui::CornerRadius::same(CARD_RADIUS as u8)
        };
        painter.rect_filled(card, card_radius, PILL_BG);
        let pill_area = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(PILL_W, PILL_H));

        // hit regions (window-local points)
        let toggle_rect = Rect::from_center_size(Pos2::new(48.0, 42.0), Vec2::new(62.0, 64.0));
        // four circular buttons: same diameter (BTN_R), same hit area, 54px pitch
        let gear_rect = Rect::from_center_size(Pos2::new(337.0, 42.0), Vec2::splat(50.0));
        let chat_rect = Rect::from_center_size(Pos2::new(391.0, 42.0), Vec2::splat(50.0));
        let mic_rect = Rect::from_center_size(Pos2::new(445.0, 42.0), Vec2::splat(50.0));
        let hang_rect = Rect::from_center_size(Pos2::new(499.0, 42.0), Vec2::splat(50.0));

        // The whole pill is a drag handle; buttons are registered afterwards and sit on top.
        // No hover text bubbles over the capsule — only cursor feedback.
        let r_drag = ui
            .interact(pill_area, egui::Id::unique("pill_drag"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        let r_toggle = ui
            .interact(toggle_rect, egui::Id::unique("pill_toggle"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let r_gear = ui
            .interact(gear_rect, egui::Id::unique("pill_gear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let r_chat = ui
            .interact(chat_rect, egui::Id::unique("pill_chat"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let r_mic = ui
            .interact(mic_rect, egui::Id::unique("pill_mic"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let r_hang = ui
            .interact(hang_rect, egui::Id::unique("pill_hang"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);

        // ---- manual dragging: Windows moves via Win32 without activation; Linux uses winit StartDrag ----
        #[cfg(windows)]
        {
            if r_drag.drag_started() {
                if let (Some((cx, cy)), Some((wx, wy))) = (win::cursor_pos(), self.hwnd.and_then(win::window_pos)) {
                    self.drag_anchor = Some((wx - cx, wy - cy));
                }
            }
            if r_drag.dragged() {
                if let (Some((ax, ay)), Some((cx, cy)), Some(h)) = (self.drag_anchor, win::cursor_pos(), self.hwnd) {
                    win::move_window(h, cx + ax, cy + ay);
                }
            }
            if r_drag.drag_stopped() {
                self.drag_anchor = None;
            }
        }
        #[cfg(not(windows))]
        {
            if r_drag.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                self.log_app("drag start -> ViewportCommand::StartDrag");
            }
            if r_drag.drag_stopped() {
                self.drag_anchor = None;
            }
        }

        // ---- waveform: independent audio feedback (orange -> yellow while listening, amber while reading) ----
        let hover_any = r_drag.hovered()
            || r_toggle.hovered()
            || r_gear.hovered()
            || r_chat.hovered()
            || r_mic.hovered()
            || r_hang.hovered();
        if hover_any || ctx.input(|i| i.pointer.any_down() || i.pointer.any_click()) {
            self.mascot_last_activity = Instant::now();
        }
        let listening = self.call_active;
        let tts_active = matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused);
        let speaking = !listening && tts_active;
        let now = self.time;
        let dragging = r_drag.dragged() || self.drag_anchor.is_some();
        let speech_seen = self.active_utt.is_some()
            || self.interim_utt.is_some()
            || !self.interim.is_empty()
            || self.level_smooth > 0.06;
        let cheer = self.mascot_cheer_until.map_or(false, |t| Instant::now() < t);
        let happy = self.speak_state == SpeakState::Done
            || self.download_done.as_ref().map_or(false, |(_, t)| t.elapsed() < Duration::from_secs(5))
            || self.env_done.map_or(false, |t| t.elapsed() < Duration::from_secs(5));
        let settings_open = self.panel == Some(Panel::Settings);
        let shy = settings_open
            && self.tts_engine == TtsEngine::CosyVoice2
            && self.settings_tab == SettingsTab::Speak
            && self.speak_voice_idx == VOICE_CUSTOM_IDX;
        let adjusting = self.capturing_hotkey.is_some()
            || self.picking_tts_dir.is_some()
            || self.picking_model
            || self.picking_ref_audio
            || (settings_open && !shy);
        let idle_for = self.mascot_last_activity.elapsed().as_secs_f32();
        let mut anim_time = now;
        let mood = if dragging {
            MascotMood::Surprised
        } else if listening {
            if cheer {
                MascotMood::Cheer
            } else if speech_seen {
                MascotMood::ListeningFocused
            } else {
                MascotMood::Listening
            }
        } else if matches!(self.speak_state, SpeakState::Paused) {
            MascotMood::Paused
        } else if matches!(self.speak_state, SpeakState::Loading) {
            MascotMood::Thinking
        } else if matches!(self.speak_state, SpeakState::Speaking) {
            MascotMood::Speaking
        } else if self.env_running
            || self.download_running
            || matches!(self.worker, Status::Loading)
        {
            MascotMood::Thinking
        } else if matches!(self.worker, Status::Failed(_) | Status::Exited(_))
            || (self.tts_started && matches!(self.tts_status, Status::Failed(_) | Status::Exited(_)))
        {
            MascotMood::Confused
        } else if cheer {
            MascotMood::Cheer
        } else if happy {
            MascotMood::Happy
        } else if shy {
            MascotMood::Shy
        } else if adjusting {
            MascotMood::Adjusting
        } else if r_toggle.hovered() {
            MascotMood::Wink
        } else if idle_for >= 45.0 {
            MascotMood::Dozing
        } else if idle_for >= 20.0 {
            MascotMood::Sleepy
        } else if (now % 6.2) < 1.6 {
            anim_time = now % 6.2;
            MascotMood::Blink
        } else {
            MascotMood::Idle
        };
        let bars = 20usize;
        let bx0 = 94.0f32;
        let bx1 = 282.0f32;
        let gap = (bx1 - bx0) / bars as f32;
        let mut lv = vec![0f32; bars];
        let n = self.levels.len().min(bars);
        if n > 0 {
            for (k, v) in self.levels[self.levels.len() - n..].iter().enumerate() {
                lv[bars - n + k] = *v;
            }
        }
        for (i, v) in lv.iter().enumerate() {
            let i_f = i as f32;
            let t01 = i_f / (bars - 1) as f32;
            let (h, col) = if listening {
                let v = v.clamp(0.0, 1.0);
                let shimmer = 0.5 + 0.5 * (now * 5.6 - i_f * 0.52).sin();
                let h = 5.0 + v.powf(0.60) * 25.0 + shimmer * (3.0 + 5.0 * v);
                (h, mix(ORANGE, YELLOW, t01))
            } else if speaking {
                let shimmer = 0.5 + 0.5 * (now * 5.2 - i_f * 0.55).sin();
                let travel = 0.5 + 0.5 * (now * 4.2 - i_f * 0.62).sin();
                let vp = (0.48 + 0.34 * (now * 5.0 - i_f * 0.60).sin()).clamp(0.0, 1.0);
                let h = 5.0 + vp.powf(0.7) * 12.0 + shimmer * 4.0 + travel * 2.5;
                (h, mix(AMBER, ORANGE, 0.30 + 0.50 * t01))
            } else {
                let x1 = ((now * 0.35) % 1.6) - 0.3;
                let bump = |x: f32| (-((t01 - x) * 5.0).powi(2)).exp();
                let env = bump(x1) * 0.8 + 0.10;
                let h = 4.0 + env.min(1.0) * 11.0;
                let col = mix(Color32::from_rgb(82, 86, 94), Color32::from_rgb(112, 117, 126), t01)
                    .gamma_multiply(0.60 + 0.40 * env.min(1.0));
                (h, col)
            };
            let x = bx0 + gap * (i_f + 0.5);
            let bar = Rect::from_center_size(Pos2::new(x, 42.0), Vec2::new(4.2, h.clamp(4.0, 38.0)));
            painter.rect_filled(bar, 2.1, col);
        }

        // ---- cute anime chibi icon (left): big sparkly eyes, blush, cat-ear headphones ----
        let toggle_hovered = r_toggle.hovered() || r_mic.hovered();
        let toggle_pressed = r_toggle.is_pointer_button_down_on() || r_mic.is_pointer_button_down_on();
        let (th, _, tp) = btn_state(ctx, "status_block", toggle_hovered, false, toggle_pressed);
        let span = 2 * MASCOT_ANIM_FRAMES - 2;
        let raw_frame = (anim_time.max(0.0) * mood.anim_fps()) as usize;
        let anim_frame = if mood.is_one_way() {
            raw_frame % MASCOT_ANIM_FRAMES
        } else {
            let step = raw_frame % span;
            if step < MASCOT_ANIM_FRAMES { step } else { span - step }
        };
        let mascot_tex = &self.mascot_anim_tex[mood.index() * MASCOT_ANIM_FRAMES + anim_frame];
        draw_mascot(
            &painter,
            mascot_tex,
            48.0,
            42.0,
            now,
            mood,
            self.level_smooth,
            th,
            tp > 0.35,
        );

        // ---- circular buttons: one diameter, one icon box, one gentle motion language ----
        let gear_on = self.panel == Some(Panel::Settings);
        let chat_on = self.panel == Some(Panel::History);
        draw_round_button(
            ctx,
            &painter,
            "gear",
            Pos2::new(337.0, 42.0),
            r_gear.hovered(),
            gear_on,
            r_gear.is_pointer_button_down_on(),
            |p, c, s, col| draw_gear(p, c, s, col),
        );
        draw_round_button(
            ctx,
            &painter,
            "chat",
            Pos2::new(391.0, 42.0),
            r_chat.hovered(),
            chat_on,
            r_chat.is_pointer_button_down_on(),
            |p, c, s, col| draw_chat(p, c, s, col),
        );
        draw_round_button(
            ctx,
            &painter,
            "mic",
            Pos2::new(445.0, 42.0),
            r_mic.hovered(),
            listening,
            r_mic.is_pointer_button_down_on(),
            |p, c, s, col| draw_mic(p, c, s, col),
        );
        // end-call red circle with white xmark (as in the prototype); green start-call when idle
        let call_c = Pos2::new(499.0, 42.0);
        let call_pressed = r_hang.is_pointer_button_down_on();
        let (ch, _, cp) = btn_state(ctx, "call", r_hang.hovered(), false, call_pressed);
        let call_r = BTN_R - 1.2 * cp;
        let call_dim = 1.0 - 0.08 * cp;
        if listening {
            painter.circle_filled(call_c, call_r, mix(RED, RED_HOVER, ch).gamma_multiply(call_dim));
            draw_xmark(&painter, call_c, 1.0 - 0.05 * cp, Color32::WHITE);
        } else {
            let green = mix(SF_SWITCH_ON, Color32::from_rgb(74, 217, 112), ch);
            painter.circle_filled(call_c, call_r, green.gamma_multiply(call_dim));
            draw_handset(&painter, call_c, 1.0 - 0.05 * cp, Color32::WHITE, true);
        }

        // ---- clicks ----
        if r_toggle.clicked() {
            if tts_active {
                // While a read-aloud is active, clicking the mascot brings back the speak panel
                // even if it was hidden by switching to Settings/History.
                do_open_speak = true;
            } else {
                do_toggle = true;
            }
        }
        if r_mic.clicked() {
            do_toggle = true;
        }
        if r_gear.clicked() {
            do_settings = true;
        }
        if r_chat.clicked() {
            do_history = true;
        }
        if r_hang.clicked() {
            if listening {
                do_stop = true;
            } else {
                do_toggle = true;
            }
        }

        // ---- expandable body inside the same card ----
        let want_h = self.target_window_height();
        if (self.window_h - want_h).abs() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(COLLAPSED_W, want_h)));
            self.window_h = want_h;
        }
        if let Some(h) = self.hwnd {
            let scale = ctx.pixels_per_point().max(0.5);
            if (self.region_h - want_h).abs() > 0.5 || (self.region_scale - scale).abs() > 0.001 {
                let bottom_r = if self.panel.is_some() { 34.0f32 } else { CARD_RADIUS };
                let w_px = (PILL_W * scale).round().max(1.0) as i32;
                let h_px = (want_h * scale).round().max(1.0) as i32;
                let r_top_px = (CARD_RADIUS * scale).round().max(1.0) as i32;
                let r_bottom_px = (bottom_r * scale).round().max(1.0) as i32;
                // Exclude the top physical pixel row: Windows 11 DWM paints a 1px light
                // border there on borderless windows, visible as a white line on some PCs.
                win::set_pill_region(h, w_px, h_px, r_top_px, r_bottom_px, 1);
                self.region_h = want_h;
                self.region_scale = scale;
                self.log_app(&format!(
                    "window region updated h={want_h} scale={scale:.2} px={w_px}x{h_px}"
                ));
            }
        }
        let body_x = 18.0;
        let body_w = PILL_W - 36.0;
        let body_y = PILL_H + CARD_TOP_GAP;
        match self.panel {
            Some(Panel::History) => {
                let list_rect = Rect::from_min_size(Pos2::new(body_x, body_y), Vec2::new(body_w, HISTORY_LIST_H));
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(list_rect).layout(Layout::top_down(Align::Min)),
                    |ui| self.draw_history_panel(ui),
                );
                let footer_rect = Rect::from_min_size(
                    Pos2::new(body_x, body_y + HISTORY_LIST_H + 4.0),
                    Vec2::new(body_w, HISTORY_FOOTER_H),
                );
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(footer_rect).layout(Layout::left_to_right(Align::Center)),
                    |ui| self.draw_history_footer(ui),
                );
            }
            Some(Panel::Settings) => {
                let body_rect = Rect::from_min_size(Pos2::new(body_x, body_y), Vec2::new(body_w, SETTINGS_BODY_H));
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(body_rect).layout(Layout::top_down(Align::Min)),
                    |ui| self.draw_settings_panel(ui),
                );
            }
            Some(Panel::Speak) => {
                let body_rect = Rect::from_min_size(Pos2::new(body_x, body_y), Vec2::new(body_w, SPEAK_BODY_H));
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(body_rect).layout(Layout::top_down(Align::Min)),
                    |ui| self.draw_speak_panel(ui),
                );
            }
            None => {}
        }

        if do_history {
            self.panel = if self.panel == Some(Panel::History) { None } else { Some(Panel::History) };
            self.log_app(&format!("panel -> {:?}", self.panel));
        }
        if do_settings {
            self.panel = if self.panel == Some(Panel::Settings) { None } else { Some(Panel::Settings) };
            self.log_app(&format!("panel -> {:?}", self.panel));
        }
        if do_open_speak
            && matches!(self.speak_state, SpeakState::Loading | SpeakState::Speaking | SpeakState::Paused)
            && self.panel != Some(Panel::Speak)
        {
            self.panel = Some(Panel::Speak);
            self.log_app("mascot -> Speak");
        }
        if do_toggle {
            self.toggle_call();
        }
        if do_stop {
            self.stop_call();
        }
    }
}

impl eframe::App for VoiceApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if !self.window_styled {
            self.window_styled = true;
            #[cfg(windows)]
            match win::make_no_activate(win::WINDOW_TITLE, self.always_on_top) {
                Ok(hwnd) => {
                    self.hwnd = Some(hwnd);
                    self.log_app(&format!(
                        "window styled: hwnd=0x{hwnd:X} exstyle=NOACTIVATE|{}",
                        if self.always_on_top { "TOOLWINDOW" } else { "APPWINDOW" }
                    ));
                }
                Err(e) => {
                    self.log_app(&format!("window style failed: {e}"));
                    self.set_banner(format!("无焦点样式失败：{e}"));
                }
            }
            #[cfg(not(windows))]
            self.log_app("window styled: native Linux window");
        }
        // winit may overwrite the extended style with its cached flags; keep our bits applied.
        if let Some(h) = self.hwnd {
            if self.frames < 180 || self.frames % 30 == 0 {
                if win::ensure_no_activate(h, self.always_on_top) {
                    self.log_app(&format!(
                        "re-applied NOACTIVATE|{} exstyle at frame {}",
                        if self.always_on_top { "TOOLWINDOW" } else { "APPWINDOW" },
                        self.frames
                    ));
                }
            }
            // Not pinned: a normal window rises above other apps when clicked, without taking
            // keyboard focus (keep NOACTIVATE so dictation/injection still targets the text app).
            // Poll the global mouse-button edge too: clicking the other app again must put the
            // capsule back behind it, even when that app was already foreground and Windows
            // therefore would not reorder it by itself.
            let down = win::pointer_button_down();
            let pressed_edge = down && !self.pointer_down_prev;
            self.pointer_down_prev = down;
            if self.always_on_top {
                self.raised_above_foreground = false;
            } else if pressed_edge {
                if win::cursor_over_window(h) {
                    if win::raise_without_focus(h) {
                        self.raised_above_foreground = true;
                        self.log_app("raised to front on click (non-topmost)");
                    }
                } else if self.raised_above_foreground && win::lower_below_foreground(h) {
                    self.raised_above_foreground = false;
                    self.log_app("lowered behind foreground after outside click");
                }
            }
        }

        while let Ok(ev) = self.ui_rx.try_recv() {
            self.handle_event(ev);
        }
        if self.call_active && self.stream.is_none() && self.settings.wav.is_none() {
            if self.capture_retry_at.map_or(false, |t| Instant::now() >= t) {
                self.retarget_capture("retry");
            }
            if let Some(t) = self.capture_retry_at {
                ctx.request_repaint_after(t.saturating_duration_since(Instant::now()));
            }
        }
        self.time = ctx.input(|i| i.time) as f32;

        // smooth VU level and keep a rolling window for the waveform
        self.level_smooth += (self.level_target - self.level_smooth) * 0.35;
        if self.level_smooth < 0.001 {
            self.level_smooth = 0.0;
        }
        if self.call_active {
            self.levels.push(self.level_smooth);
            while self.levels.len() > 48 {
                self.levels.remove(0);
            }
        }
        if let Some((_, at)) = &self.banner {
            if at.elapsed() > Duration::from_secs(8) {
                self.banner = None;
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::TRANSPARENT))
            .show(ui, |ui| {
                self.draw_all(ui, &ctx);
            });

        // animations (orange block breathing / flowing waveform) need a steady frame rate
        ctx.request_repaint_after(Duration::from_millis(16));

        self.frames += 1;
        if let Some(path) = self.settings.ui_dump.clone() {
            if self.frames % 60 == 0 {
                self.write_ui_dump(&path);
            }
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        #[cfg(not(windows))]
        {
            // Without a Win32 region mask, Linux relies on real window transparency:
            // a zero-alpha clear keeps the area outside the rounded capsule invisible.
            return [0.0, 0.0, 0.0, 0.0];
        }
        #[cfg(windows)]
        {
            egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(stop) = self.wav_stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.stream = None;
        self.log_app("exit");
        if let Some(tx) = self.tts_tx.take() {
            let _ = tx.send(TtsMsg::Shutdown);
        }
        if let Some(pb) = &self.playback {
            pb.stop();
        }
        let (lock, cv) = &*self.slot;
        if let Ok(mut s) = lock.lock() {
            s.stop_gen = self.worker_gen;
            s.partial = None;
            cv.notify_all();
        }
    }
}

// ---------------------------------------------------------------------------
// helpers & icon painters
// ---------------------------------------------------------------------------

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

fn stroke_round(p: &egui::Painter, pts: &[Pos2], width: f32, color: Color32) {
    // SF Symbols-style stroke: constant width with rounded caps/joins
    p.add(egui::Shape::line(pts.to_vec(), Stroke::new(width, color)));
    for pt in pts {
        p.circle_filled(*pt, width * 0.5, color);
    }
}

// All pill glyphs share one 24x24 design box centred on the button, ~18-22px optical size
// and a 2px outline weight, so the four buttons read as one set.

fn draw_gear(p: &egui::Painter, c: Pos2, s: f32, color: Color32) {
    // SF Symbols "gearshape": 8 rounded teeth around a thick ring with a hollow hub
    for i in 0..8 {
        let ang = std::f32::consts::TAU * i as f32 / 8.0;
        let d = Vec2::new(ang.cos(), ang.sin()) * s;
        stroke_round(p, &[c + d * 5.9, c + d * 8.3], 2.4, color);
    }
    p.circle_stroke(c, 5.2 * s, Stroke::new(3.0, color));
}

fn draw_chat(p: &egui::Painter, c: Pos2, s: f32, color: Color32) {
    // SF Symbols "ellipsis.bubble": outline bubble, integrated tail, three dots
    let cy = c + Vec2::new(0.0, -1.6) * s;
    let bubble = Rect::from_center_size(cy, Vec2::new(16.4, 11.6) * s);
    p.rect_stroke(bubble, 5.4 * s, Stroke::new(2.0, color), egui::StrokeKind::Middle);
    let x0 = bubble.left() + 4.0 * s;
    let y0 = bubble.bottom() - 0.2;
    stroke_round(
        p,
        &[
            Pos2::new(x0 + 1.4 * s, y0),
            Pos2::new(x0 - 1.6 * s, y0 + 3.8 * s),
            Pos2::new(x0 + 4.4 * s, y0 + 1.7 * s),
        ],
        2.0,
        color,
    );
    for dx in [-4.0f32, 0.0, 4.0] {
        p.circle_filled(c + Vec2::new(dx * s, -1.6 * s), 1.15 * s, color);
    }
}

fn draw_mic(p: &egui::Painter, c: Pos2, s: f32, color: Color32) {
    // SF Symbols "mic": capsule ring, cradle arc, stem and base
    let cap = Rect::from_center_size(c + Vec2::new(0.0, -3.6) * s, Vec2::new(8.0, 12.4) * s);
    p.rect_stroke(cap, 4.0 * s, Stroke::new(2.0, color), egui::StrokeKind::Middle);
    let arc: Vec<Pos2> = (0..=18)
        .map(|i| {
            let a = std::f32::consts::PI * (i as f32 / 18.0);
            Pos2::new(c.x + 7.0 * s * a.cos(), c.y + (0.6 + 7.0 * a.sin()) * s)
        })
        .collect();
    stroke_round(p, &arc, 2.0, color);
    stroke_round(p, &[c + Vec2::new(0.0, 7.6) * s, c + Vec2::new(0.0, 10.0) * s], 2.0, color);
    stroke_round(p, &[c + Vec2::new(-4.8, 10.0) * s, c + Vec2::new(4.8, 10.0) * s], 2.0, color);
}

fn draw_xmark(p: &egui::Painter, c: Pos2, s: f32, color: Color32) {
    // SF Symbols "xmark": two round-capped diagonals, used for end call
    let d = 6.2 * s;
    stroke_round(p, &[c + Vec2::new(-d, -d), c + Vec2::new(d, d)], 3.2, color);
    stroke_round(p, &[c + Vec2::new(d, -d), c + Vec2::new(-d, d)], 3.2, color);
}

fn draw_handset(p: &egui::Painter, c: Pos2, s: f32, color: Color32, up: bool) {
    // SF Symbols "phone.fill": curved receiver with flared cups at both ends.
    // Drawn cup-down by default; `up` mirrors it vertically for the start-call state.
    let r = 8.0f32;
    let m = |pt: Pos2| if up { Pos2::new(pt.x, 2.0 * c.y - pt.y) } else { pt };
    let base = Pos2::new(c.x, c.y + 2.6 * s);
    let arc: Vec<Pos2> = (0..=24)
        .map(|i| {
            let a = (204.0 + 132.0 * (i as f32 / 24.0)).to_radians();
            m(Pos2::new(base.x + r * s * a.cos(), base.y + r * s * a.sin()))
        })
        .collect();
    stroke_round(p, &arc, 4.6, color);
    let flip = |d: Vec2| if up { Vec2::new(d.x, -d.y) } else { d };
    let p0 = arc[0];
    let p1 = *arc.last().unwrap();
    stroke_round(p, &[p0, p0 + flip(Vec2::new(-0.40, 0.92)) * (2.2 * s)], 5.8, color);
    stroke_round(p, &[p1, p1 + flip(Vec2::new(0.40, 0.92)) * (2.2 * s)], 5.8, color);
}

/// Smoothly animates hover / active / press factors (0..1) for a pill control, ~150ms ease-out.
fn btn_state(ctx: &egui::Context, salt: &str, hovered: bool, active: bool, pressed: bool) -> (f32, f32, f32) {
    let id = egui::Id::unique(("btn_state", salt));
    let target = [if hovered { 1.0f32 } else { 0.0 }, if active { 1.0f32 } else { 0.0 }, if pressed { 1.0f32 } else { 0.0 }];
    let dt = ctx.input(|i| i.stable_dt).min(0.05);
    let k = 1.0 - (-dt / 0.045).exp();
    let mut cur = ctx.data(|d| d.get_temp::<[f32; 3]>(id)).unwrap_or(target);
    let mut animating = false;
    for i in 0..3 {
        if (target[i] - cur[i]).abs() > 0.001 {
            cur[i] += (target[i] - cur[i]) * k;
            animating = true;
        } else {
            cur[i] = target[i];
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, cur));
    if animating {
        ctx.request_repaint();
    }
    (cur[0], cur[1], cur[2])
}

/// Shared drawing for the three neutral circular buttons (gear / chat / mic).
fn draw_round_button(
    ctx: &egui::Context,
    painter: &egui::Painter,
    salt: &str,
    c: Pos2,
    hovered: bool,
    active: bool,
    pressed: bool,
    draw_icon: impl FnOnce(&egui::Painter, Pos2, f32, Color32),
) {
    let (h, a, p) = btn_state(ctx, salt, hovered, active, pressed);
    let bg = mix(mix(BTN_BG, BTN_BG_HOVER, h), BTN_BG_ACTIVE, a).gamma_multiply(1.0 - 0.08 * p);
    let ic = mix(mix(BTN_ICON, Color32::WHITE, h), ORANGE, a);
    painter.circle_filled(c, BTN_R - 1.2 * p, bg);
    draw_icon(painter, c, 1.0 - 0.05 * p, ic);
}

fn ghost_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).size(12.0).color(SF_SECONDARY))
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 16))
        .corner_radius(8.0)
        .min_size(Vec2::new(0.0, 22.0))
}

fn apple_button(text: &str, destructive: bool) -> egui::Button<'static> {
    let color = if destructive { SF_RED } else { SF_LABEL };
    egui::Button::new(RichText::new(text.to_owned()).size(12.5).color(color))
        .fill(SF_CELL)
        .corner_radius(7.0)
        .min_size(Vec2::new(0.0, 24.0))
}

/// macOS-style grouped settings section header.
fn settings_header(ui: &mut egui::Ui, title: &str, first: bool) {
    if !first {
        ui.add_space(6.0);
    }
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 16.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(2.0);
            ui.label(RichText::new(title).size(11.5).color(SF_SECONDARY));
        },
    );
    ui.add_space(2.0);
}

/// macOS-style grouped rounded card (#1C1C1E, radius 12).
fn settings_group<R>(ui: &mut egui::Ui, height: f32, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter().rect_filled(rect, 12.0, SF_GROUP);
    let mut child = ui.new_child(
        egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)),
    );
    child.spacing_mut().item_spacing = Vec2::new(0.0, 0.0);
    add_contents(&mut child)
}

/// One table row inside a group: full-width allocation, 14px horizontal inset.
fn settings_row<R>(ui: &mut egui::Ui, height: f32, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 14.0, rect.top()),
        Pos2::new(rect.right() - 14.0, rect.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)),
    );
    add_contents(&mut child)
}

fn settings_separator(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    let r = Rect::from_min_max(Pos2::new(rect.left() + 14.0, rect.top()), rect.max);
    ui.painter().rect_filled(r, 0.0, Color32::from_white_alpha(18));
}

fn toggle_row(ui: &mut egui::Ui, label: &str, value: &mut bool, id: &str) {
    settings_row(ui, 36.0, |ui| {
        ui.label(RichText::new(label).size(13.0).color(SF_LABEL));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let _ = apple_toggle(ui, id, value);
        });
    });
}

fn hotkey_field_id(kind: HotkeyKind) -> egui::Id {
    egui::Id::unique((
        "hotkey_field",
        match kind {
            HotkeyKind::Toggle => "toggle",
            HotkeyKind::Commit => "commit",
            HotkeyKind::Speak => "speak",
        },
    ))
}

/// Clickable shortcut field: shows the registered combo; while focused it records the next key press.
fn hotkey_field(
    ui: &mut egui::Ui,
    kind: HotkeyKind,
    capturing: bool,
    label: &str,
    enabled: bool,
) -> egui::Response {
    let id = hotkey_field_id(kind);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(188.0, 26.0), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    let active = capturing && ui.memory(|m| m.has_focus(id));
    let bg = if active {
        Color32::from_rgb(58, 45, 22)
    } else if resp.hovered() {
        SF_CELL_HOVER
    } else {
        SF_CELL
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 7.0, bg);
    if active {
        painter.rect_stroke(rect, 7.0, Stroke::new(1.5, ORANGE), egui::StrokeKind::Inside);
    }
    let text = if active {
        "请按下新快捷键…"
    } else if !enabled {
        "已关闭"
    } else {
        label
    };
    let color = if active {
        ORANGE
    } else if enabled {
        SF_LABEL
    } else {
        SF_TERTIARY
    };
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text.to_string(),
        FontId::proportional(12.5),
        color,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn hotkey_status(capturing: bool, hint: &Option<String>, enabled: bool, ok: bool, detail: &str) -> (String, Color32) {
    if capturing {
        return (
            hint.clone().unwrap_or_else(|| "按组合键，Esc 取消".to_string()),
            AMBER,
        );
    }
    if !enabled {
        ("已关闭".to_string(), SF_TERTIARY)
    } else if ok {
        ("已注册".to_string(), SF_SWITCH_ON)
    } else if detail.is_empty() {
        ("检测中…".to_string(), SF_SECONDARY)
    } else {
        ("注册失败（被占用）".to_string(), AMBER)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MascotMood {
    Idle,
    Blink,
    Listening,
    ListeningFocused,
    Speaking,
    Paused,
    Thinking,
    Confused,
    Happy,
    Cheer,
    Wink,
    Sleepy,
    Dozing,
    Adjusting,
    Surprised,
    Shy,
}

impl MascotMood {
    fn index(self) -> usize {
        match self {
            MascotMood::Idle => 0,
            MascotMood::Blink => 1,
            MascotMood::Listening => 2,
            MascotMood::ListeningFocused => 3,
            MascotMood::Speaking => 4,
            MascotMood::Paused => 5,
            MascotMood::Thinking => 6,
            MascotMood::Confused => 7,
            MascotMood::Happy => 8,
            MascotMood::Cheer => 9,
            MascotMood::Wink => 10,
            MascotMood::Sleepy => 11,
            MascotMood::Dozing => 12,
            MascotMood::Adjusting => 13,
            MascotMood::Surprised => 14,
            MascotMood::Shy => 15,
        }
    }

    fn anim_fps(self) -> f32 {
        match self {
            MascotMood::Idle => 7.0,
            MascotMood::Blink => 10.0,
            MascotMood::Listening => 10.0,
            MascotMood::ListeningFocused => 8.0,
            MascotMood::Speaking => 9.0,
            MascotMood::Paused => 8.0,
            MascotMood::Thinking => 7.0,
            MascotMood::Confused => 7.5,
            MascotMood::Happy => 8.0,
            MascotMood::Cheer => 10.0,
            MascotMood::Wink => 9.0,
            MascotMood::Sleepy => 6.5,
            MascotMood::Dozing => 5.5,
            MascotMood::Adjusting => 8.0,
            MascotMood::Surprised => 10.0,
            MascotMood::Shy => 7.5,
        }
    }

    fn is_one_way(self) -> bool {
        matches!(self, MascotMood::Blink)
    }

    fn halo(self) -> Option<Color32> {
        match self {
            MascotMood::Idle | MascotMood::Blink | MascotMood::Dozing => None,
            MascotMood::Listening | MascotMood::ListeningFocused => Some(ORANGE),
            MascotMood::Speaking | MascotMood::Paused => Some(AMBER),
            MascotMood::Thinking | MascotMood::Adjusting => Some(Color32::from_rgb(130, 155, 255)),
            MascotMood::Confused => Some(Color32::from_rgb(255, 130, 130)),
            MascotMood::Happy | MascotMood::Cheer => Some(YELLOW),
            MascotMood::Wink | MascotMood::Shy => Some(Color32::from_rgb(255, 150, 190)),
            MascotMood::Sleepy => Some(Color32::from_rgb(150, 160, 220)),
            MascotMood::Surprised => Some(Color32::from_rgb(255, 170, 90)),
        }
    }
}

fn decode_mascot_anims() -> Vec<u8> {
    let blob = MASCOT_ANIMS_BLOB;
    assert!(blob.len() >= 12 && &blob[..4] == b"VMA1", "内置小人动画资源损坏");
    let rgb_len = u32::from_le_bytes(blob[4..8].try_into().unwrap()) as usize;
    let alpha_len = u32::from_le_bytes(blob[8..12].try_into().unwrap()) as usize;
    let rgb_end = 12 + rgb_len;
    assert!(rgb_end + alpha_len <= blob.len(), "内置小人动画资源长度无效");
    let frame_pixels = MASCOT_ANIM_SIZE * MASCOT_ANIM_SIZE;
    let total_frames = MASCOT_ANIM_MOODS * MASCOT_ANIM_FRAMES;
    let mut rgb = vec![0u8; total_frames * frame_pixels * 3];
    flate2::read::ZlibDecoder::new(&blob[12..rgb_end])
        .read_exact(&mut rgb)
        .expect("内置小人动画 RGB 解码失败");
    let mut alpha = vec![0u8; total_frames * frame_pixels];
    flate2::read::ZlibDecoder::new(&blob[rgb_end..rgb_end + alpha_len])
        .read_exact(&mut alpha)
        .expect("内置小人动画 alpha 解码失败");
    let frame_rgb = frame_pixels * 3;
    for mood in 0..MASCOT_ANIM_MOODS {
        for f in 1..MASCOT_ANIM_FRAMES {
            let prev = (mood * MASCOT_ANIM_FRAMES + f - 1) * frame_rgb;
            let cur = (mood * MASCOT_ANIM_FRAMES + f) * frame_rgb;
            for i in 0..frame_rgb {
                rgb[cur + i] = rgb[cur + i].wrapping_add(rgb[prev + i]);
            }
        }
    }
    let mut out = vec![0u8; total_frames * frame_pixels * 4];
    for fr in 0..total_frames {
        let rb = fr * frame_rgb;
        let ab = fr * frame_pixels;
        let ob = fr * frame_pixels * 4;
        for p in 0..frame_pixels {
            out[ob + p * 4] = rgb[rb + p * 3];
            out[ob + p * 4 + 1] = rgb[rb + p * 3 + 1];
            out[ob + p * 4 + 2] = rgb[rb + p * 3 + 2];
            out[ob + p * 4 + 3] = alpha[ab + p];
        }
    }
    out
}

fn load_mascot_anim_textures(ctx: &egui::Context) -> Vec<egui::TextureHandle> {
    let rgba = decode_mascot_anims();
    let bytes_per_frame = MASCOT_ANIM_SIZE * MASCOT_ANIM_SIZE * 4;
    (0..MASCOT_ANIM_MOODS * MASCOT_ANIM_FRAMES)
        .map(|i| {
            let slice = &rgba[i * bytes_per_frame..(i + 1) * bytes_per_frame];
            let img = egui::ColorImage::from_rgba_unmultiplied([MASCOT_ANIM_SIZE, MASCOT_ANIM_SIZE], slice);
            ctx.load_texture(format!("mascot_anim_{i}"), img, egui::TextureOptions::LINEAR)
        })
        .collect()
}

fn draw_star4(painter: &egui::Painter, c: Pos2, r: f32, color: Color32) {
    let w = r * 0.24;
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(c.x - r, c.y),
            Pos2::new(c.x, c.y - w),
            Pos2::new(c.x + r, c.y),
            Pos2::new(c.x, c.y + w),
        ],
        color,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(c.x, c.y - r),
            Pos2::new(c.x + w, c.y),
            Pos2::new(c.x, c.y + r),
            Pos2::new(c.x - w, c.y),
        ],
        color,
        Stroke::NONE,
    ));
}

fn draw_music_note(painter: &egui::Painter, pos: Pos2, s: f32, col: Color32) {
    let head = Pos2::new(pos.x, pos.y + s * 2.2);
    painter.circle_filled(head, s, col);
    let stem_x = head.x + s * 0.85;
    let top = Pos2::new(stem_x, head.y - s * 6.4);
    painter.line_segment([Pos2::new(stem_x, head.y), top], Stroke::new(s * 0.75, col));
    painter.line_segment(
        [top, Pos2::new(stem_x + s * 1.9, top.y + s * 1.25)],
        Stroke::new(s * 0.75, col),
    );
}

fn draw_rotated_image(painter: &egui::Painter, tex: &egui::TextureHandle, center: Pos2, size: Vec2, angle: f32) {
    let mut mesh = egui::epaint::Mesh::with_texture(tex.id());
    let (sa, ca) = angle.sin_cos();
    let hw = size.x * 0.5;
    let hh = size.y * 0.5;
    let corners = [(-hw, -hh, 0.0, 0.0), (hw, -hh, 1.0, 0.0), (hw, hh, 1.0, 1.0), (-hw, hh, 0.0, 1.0)];
    for (x, y, u, v) in corners {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(center.x + x * ca - y * sa, center.y + x * sa + y * ca),
            uv: Pos2::new(u, v),
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

/// Tela-generated chibi anime cat-girl mascot (16 transparent 16-frame loops: idle, blink, listening,
/// focused listening, speaking, paused, thinking, confused, happy, cheer, wink, sleepy, dozing,
/// adjusting, surprised, shy). Frames ping-pong for a smooth loop; code adds hover/press feedback,
/// soft coloured halos, a ground shadow and tiny particles.
#[allow(clippy::too_many_arguments)]
fn draw_mascot(
    painter: &egui::Painter,
    tex: &egui::TextureHandle,
    cx: f32,
    cy: f32,
    now: f32,
    mood: MascotMood,
    level: f32,
    hover: f32,
    pressed: bool,
) {
    let idle = mood == MascotMood::Idle;
    let wave = mood == MascotMood::Listening;
    let speaking = mood == MascotMood::Speaking;

    // Motion lives mostly in the generated frames; these are small secondary touches.
    let hop = match mood {
        MascotMood::Listening => (now * 5.4).sin().abs() * 0.9,
        MascotMood::Speaking => (now * 6.2).sin().abs() * 0.7,
        MascotMood::Cheer => (now * 7.0).sin().abs() * 0.9,
        MascotMood::Surprised => (now * 8.0).sin().abs() * 0.6,
        _ => 0.0,
    };
    let sway = match mood {
        MascotMood::Idle => (now * 1.25).sin() * 0.25,
        MascotMood::Listening => (now * 4.0).sin() * 0.35,
        MascotMood::ListeningFocused => (now * 2.0).sin() * 0.15,
        MascotMood::Speaking => (now * 4.6).sin() * 0.35,
        MascotMood::Sleepy => (now * 1.8).sin() * 0.45,
        MascotMood::Shy => (now * 2.3).sin() * 0.25,
        MascotMood::Cheer => (now * 6.0).sin() * 0.30,
        _ => 0.0,
    };
    let scale = if pressed {
        0.93
    } else if hover > 0.5 {
        1.025
    } else {
        1.0
    };
    let size = 72.0 * scale;
    let center = Pos2::new(cx + sway, cy - hop);

    if let Some(col) = mood.halo() {
        let halo = 0.5 + 0.5 * (now * 3.2).sin();
        painter.circle_filled(Pos2::new(cx, cy - 1.0), 29.0 + halo * 2.0, col.gamma_multiply(0.13));
    }

    // ground shadow (shrinks slightly as she hops)
    painter.rect_filled(
        Rect::from_center_size(Pos2::new(cx, 76.0), Vec2::new((25.0 - hop * 1.5).max(15.0), 4.2)),
        2.1,
        Color32::from_black_alpha(90),
    );

    draw_rotated_image(painter, tex, center, Vec2::splat(size), 0.0);

    if wave {
        // orbiting sparkles around the waving chibi
        for k in 0..3 {
            let phase = ((now * 1.45 + k as f32 * 0.37) % 1.0 + 1.0) % 1.0;
            let ang = now * 1.3 + k as f32 * 2.09;
            let rad = 29.0 + phase * 2.0;
            let pos = Pos2::new(cx + ang.cos() * rad, cy - 5.0 + ang.sin() * rad * 0.50);
            let alpha = (1.0 - phase).clamp(0.0, 1.0);
            let star_size = 1.5 + 1.7 * alpha + 0.35 * level.clamp(0.0, 1.0);
            draw_star4(painter, pos, star_size, mix(ORANGE, YELLOW, 0.5).gamma_multiply(alpha * 0.95));
        }
    } else if speaking {
        // little music notes drifting up beside her while reading aloud
        for k in 0..2 {
            let phase = ((now * 0.85 + k as f32 * 0.5) % 1.0 + 1.0) % 1.0;
            let nx = cx + 27.0 + k as f32 * 3.0 + (now * 2.8 + k as f32 * 1.7).sin() * 1.6;
            let ny = cy - 18.0 - phase * 12.0;
            let alpha = ((1.0 - phase) * 0.85 + 0.05).clamp(0.0, 1.0);
            draw_music_note(painter, Pos2::new(nx, ny), 1.35, mix(AMBER, ORANGE, 0.5).gamma_multiply(alpha));
        }
    } else if idle {
        // occasional soft twinkle near her cat ear
        let tw = ((now * 0.55) % 1.0 + 1.0) % 1.0;
        if tw < 0.26 {
            let alpha = (tw / 0.26).sin().powi(2);
            draw_star4(
                painter,
                Pos2::new(cx + 25.0, cy - 23.0),
                1.3 + 1.5 * alpha,
                Color32::from_rgb(255, 224, 160).gamma_multiply(alpha * 0.85),
            );
        }
    }
}

/// Apple-style segmented control (dark track, rounded active pill).
fn apple_segmented(ui: &mut egui::Ui, salt: &str, options: &[&str], selected: &mut usize) -> bool {
    let width = ui.available_width();
    apple_segmented_w(ui, salt, options, selected, width)
}

fn apple_segmented_w(ui: &mut egui::Ui, salt: &str, options: &[&str], selected: &mut usize, width: f32) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 9.0, Color32::from_rgb(15, 17, 23));
    let n = options.len().max(1) as f32;
    let seg_w = rect.width() / n;
    let mut changed = false;
    for (i, label) in options.iter().enumerate() {
        let seg = Rect::from_min_size(
            Pos2::new(rect.left() + seg_w * i as f32, rect.top()),
            Vec2::new(seg_w, rect.height()),
        );
        let id = egui::Id::unique(("seg", salt, i));
        let resp = ui.interact(seg, id, Sense::click());
        if resp.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
        let active = *selected == i;
        if active {
            painter.rect_filled(seg.shrink(3.0), 7.0, SF_CELL_HOVER);
        } else if resp.hovered() {
            painter.rect_filled(seg.shrink(3.0), 7.0, Color32::from_rgb(30, 33, 42));
        }
        let color = if active { SF_LABEL } else { SF_SECONDARY };
        painter.text(
            seg.center(),
            egui::Align2::CENTER_CENTER,
            (*label).to_string(),
            FontId::proportional(12.5),
            color,
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
    changed
}

/// Rounded preset chip (selected = warm orange tint).
fn apple_chip(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let fill = if selected { Color32::from_rgb(64, 48, 20) } else { SF_CELL };
    let text_color = if selected { ORANGE } else { SF_LABEL };
    let mut btn = egui::Button::new(RichText::new(label.to_owned()).size(12.0).color(text_color))
        .fill(fill)
        .corner_radius(13.0)
        .min_size(Vec2::new(0.0, 25.0));
    if selected {
        btn = btn.stroke(Stroke::new(1.0, Color32::from_rgb(122, 84, 28)));
    }
    ui.add(btn)
}

/// Minimal Apple-style slider: 4px track, orange fill, white knob with soft shadow.
fn apple_slider(ui: &mut egui::Ui, salt: &str, value: &mut f32, min: f32, max: f32, step: f32) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(176.0, 26.0), Sense::hover());
    let resp = ui.interact(rect, egui::Id::unique(("slider", salt)), Sense::click_and_drag());
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let x0 = rect.left() + 9.0;
            let x1 = rect.right() - 9.0;
            let t = ((pos.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            let raw = min + (max - min) * t;
            let q = ((raw / step).round() * step).clamp(min, max);
            let q = (q * 100.0).round() / 100.0;
            if (*value - q).abs() > 1e-4 {
                *value = q;
            }
        }
    }
    let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let painter = ui.painter();
    let cy = rect.center().y;
    let x0 = rect.left() + 9.0;
    let x1 = rect.right() - 9.0;
    let kx = x0 + (x1 - x0) * t;
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(x0, cy - 2.0), Pos2::new(x1, cy + 2.0)),
        2.0,
        SF_CELL_HOVER,
    );
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(x0, cy - 2.0), Pos2::new(kx.max(x0 + 2.0), cy + 2.0)),
        2.0,
        ORANGE,
    );
    painter.circle_filled(Pos2::new(kx, cy + 0.8), 8.5, Color32::from_black_alpha(60));
    painter.circle_filled(Pos2::new(kx, cy), 8.0, Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Apple HIG switch: 40×24 track, white knob, green when on, animated ~200ms.
fn apple_toggle(ui: &mut egui::Ui, id_salt: &str, on: &mut bool) -> egui::Response {
    let size = Vec2::new(40.0, 24.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let id = egui::Id::unique(("apple_toggle", id_salt));
    let target = if *on { 1.0f32 } else { 0.0f32 };
    let dt = ui.input(|i| i.stable_dt).min(0.05);
    let mut t = ui.ctx().data(|d| d.get_temp::<f32>(id)).unwrap_or(target);
    if (target - t).abs() > 0.0005 {
        // exponential ease-out toward target (covers 200ms macOS default duration)
        let k = 1.0 - (-dt / 0.055).exp();
        t += (target - t) * k;
        ui.ctx().request_repaint();
    } else {
        t = target;
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, t));

    let hovered = response.hovered();
    let off = if hovered { Color32::from_rgb(72, 72, 76) } else { SF_SWITCH_OFF };
    let on_c = if hovered { Color32::from_rgb(74, 217, 112) } else { SF_SWITCH_ON };
    let painter = ui.painter();
    painter.rect_filled(rect, 12.0, mix(off, on_c, t));
    let knob_r = 10.0;
    let x = rect.left() + 2.0 + knob_r + (rect.width() - 4.0 - knob_r * 2.0) * t;
    let c = Pos2::new(x, rect.center().y);
    painter.circle_filled(c + Vec2::new(0.0, 0.8), knob_r, Color32::from_black_alpha(46));
    painter.circle_filled(c, knob_r, Color32::WHITE);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn fmt_mmss(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}", s / 60, s % 60)
}

fn short_path(path: &std::path::Path) -> String {
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let n = parts.len();
    if n >= 2 {
        format!("…/{}/{}", parts[n - 2], parts[n - 1])
    } else {
        path.display().to_string()
    }
}

fn short_device(device: &str) -> String {
    let lower = device.to_ascii_lowercase();
    if lower.contains("cuda") {
        "CUDA".to_string()
    } else if lower.contains("cpu") {
        "CPU".to_string()
    } else if lower.contains("mps") {
        "MPS".to_string()
    } else {
        device.to_string()
    }
}

/// Decide the selected input device after an inventory/default snapshot.
/// Follow-default mode tracks the OS default; manual mode keeps its device while it exists
/// and falls back to follow-default once that device disappears.
fn resolve_device_selection(
    devices: &[String],
    default: Option<&str>,
    previous: Option<&str>,
    follow_default: bool,
) -> (bool, usize) {
    if devices.is_empty() {
        return (follow_default, 0);
    }
    let default_idx = default.and_then(|d| devices.iter().position(|n| n == d));
    let previous_idx = previous.and_then(|p| devices.iter().position(|n| n == p));
    if follow_default {
        (true, default_idx.or(previous_idx).unwrap_or(0))
    } else if let Some(i) = previous_idx {
        (false, i)
    } else {
        (true, default_idx.unwrap_or(0))
    }
}

fn setup_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = WINDOW_BG;
    visuals.window_fill = Color32::from_rgb(35, 38, 48);
    visuals.extreme_bg_color = PANEL_BG;
    visuals.faint_bg_color = SF_GROUP;
    visuals.override_text_color = Some(SF_LABEL);
    visuals.hyperlink_color = ORANGE;
    visuals.window_corner_radius = 12.into();
    visuals.menu_corner_radius = 10.into();
    visuals.window_stroke = Stroke::new(1.0, Color32::from_white_alpha(24));
    visuals.widgets.noninteractive.bg_fill = PANEL_BG;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, SF_SECONDARY);
    visuals.widgets.inactive.bg_fill = SF_CELL;
    visuals.widgets.inactive.weak_bg_fill = SF_CELL;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, SF_LABEL);
    visuals.widgets.inactive.corner_radius = 7.into();
    visuals.widgets.hovered.bg_fill = SF_CELL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = SF_CELL_HOVER;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, SF_LABEL);
    visuals.widgets.hovered.corner_radius = 7.into();
    visuals.widgets.active.bg_fill = Color32::from_rgb(68, 74, 92);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(68, 74, 92);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, SF_LABEL);
    visuals.widgets.active.corner_radius = 7.into();
    visuals.selection.bg_fill = ORANGE.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, ORANGE);
    ctx.set_visuals(visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);
        style.text_styles.insert(egui::TextStyle::Heading, FontId::proportional(20.0));
        style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.5));
        style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.0));
        style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(11.5));
    });
}

/// Apple-style font stack: system UI Latin face (SF Pro on macOS, Segoe UI on Windows,
/// Inter/DejaVu on Linux) with a CJK fallback for Chinese labels.
fn install_system_fonts(ctx: &egui::Context) {
    const LATIN: &[&str] = &[
        "C:/Windows/Fonts/SegUIVar.ttf",
        "C:/Windows/Fonts/segoeui.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
        "/System/Library/Fonts/HelveticaNeue.ttc",
        "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    const CJK: &[&str] = &[
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/Deng.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    ];
    let mut fonts = egui::FontDefinitions::default();
    for (key, list, mono) in [("sf-ui-latin", LATIN, false), ("sf-ui-cjk", CJK, true)] {
        for path in list {
            let Ok(bytes) = std::fs::read(path) else { continue };
            let mut data = egui::FontData::from_owned(bytes);
            data.index = 0;
            fonts.font_data.insert(key.to_owned(), Arc::new(data));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push(key.to_owned());
            if mono {
                fonts
                    .families
                    .entry(egui::FontFamily::Monospace)
                    .or_default()
                    .push(key.to_owned());
            }
            break;
        }
    }
    // Prefer the Latin UI face first, then CJK, then egui's emoji fallbacks.
    if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        let mut ordered: Vec<String> = Vec::with_capacity(fam.len());
        for key in ["sf-ui-latin", "sf-ui-cjk"] {
            if fam.iter().any(|n| n == key) {
                ordered.push(key.to_owned());
            }
        }
        for name in fam.drain(..) {
            if !ordered.iter().any(|n| n == &name) {
                ordered.push(name);
            }
        }
        *fam = ordered;
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::{decode_mascot_anims, resolve_device_selection};

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn follow_default_switches_when_bluetooth_headset_disconnects() {
        let before = list(&["耳机 (BT)", "内置麦克风"]);
        let (follow, idx) =
            resolve_device_selection(&before, Some("耳机 (BT)"), Some("耳机 (BT)"), true);
        assert!(follow);
        assert_eq!(idx, 0);

        let after = list(&["内置麦克风"]);
        let (follow, idx) =
            resolve_device_selection(&after, Some("内置麦克风"), Some("耳机 (BT)"), true);
        assert!(follow);
        assert_eq!(idx, 0, "follow default falls back to built-in mic");
    }

    #[test]
    fn follow_default_tracks_new_default_when_headset_connects() {
        let devices = list(&["内置麦克风", "耳机 (BT)"]);
        let (follow, idx) = resolve_device_selection(
            &devices,
            Some("耳机 (BT)"),
            Some("内置麦克风"),
            true,
        );
        assert!(follow);
        assert_eq!(idx, 1);
    }

    #[test]
    fn manual_selection_sticks_while_present_then_falls_back() {
        let devices = list(&["耳机 (BT)", "内置麦克风", "USB Mic"]);
        let (follow, idx) =
            resolve_device_selection(&devices, Some("耳机 (BT)"), Some("USB Mic"), false);
        assert!(!follow);
        assert_eq!(idx, 2, "manual device remains selected while still listed");

        let gone = list(&["内置麦克风"]);
        let (follow, idx) =
            resolve_device_selection(&gone, Some("内置麦克风"), Some("USB Mic"), false);
        assert!(follow, "lost manual device switches to follow-default");
        assert_eq!(idx, 0);
    }

    #[test]
    fn empty_device_list_keeps_index_zero() {
        let (follow, idx) = resolve_device_selection(&[], Some("耳机"), Some("耳机"), true);
        assert!(follow);
        assert_eq!(idx, 0);
    }

    #[test]
    fn mascot_anim_asset_is_lossless() {
        let bytes = decode_mascot_anims();
        assert_eq!(bytes.len(), 16 * 16 * 144 * 144 * 4);
        let mut hash: u64 = 0xcbf29ce484222325;
        for b in bytes {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        assert_eq!(hash, 0xba6929f048c55f94, "compressed mascot frames must match the original RGBA bytes");
    }
}
