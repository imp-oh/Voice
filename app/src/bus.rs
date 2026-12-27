//! Own code: shared message/queue types between the UI thread, the audio/VAD pipeline
//! thread and the ASR sidecar thread.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Partial,
    Final,
}

#[derive(Debug)]
pub struct Job {
    pub utt: u64,
    pub mode: Mode,
    /// 16 kHz mono f32 PCM of the whole current utterance.
    pub audio: Vec<f32>,
}

/// Hand-off between the VAD pipeline (producer) and the sidecar thread (consumer).
/// Only the newest pending partial matters, so a single slot replaces stale partials;
/// final jobs are queued in order.
#[derive(Default)]
pub struct JobSlot {
    pub finals: VecDeque<Job>,
    pub partial: Option<Job>,
    /// Worker generation that should stop (0 = none); lets a restarted worker reuse the slot.
    pub stop_gen: u64,
}

pub type SharedSlot = Arc<(Mutex<JobSlot>, Condvar)>;

pub fn new_slot() -> SharedSlot {
    Arc::new((Mutex::new(JobSlot::default()), Condvar::new()))
}

/// 16 kHz-ready raw audio: mono f32 at the device's native sample rate.
#[derive(Debug)]
pub struct RawChunk {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

#[derive(Debug)]
pub enum AudioMsg {
    Chunk(RawChunk),
    /// The capture session ended: close the active utterance and reset the VAD tail.
    Flush,
    Error(String),
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // some fields are carried for display/diagnostics and not all are read yet
pub enum WorkerState {
    Loading,
    Ready { model: String, device: String, load_s: f64 },
    Failed(String),
    Exited(String),
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum UiEvent {
    Worker { gen: u64, state: WorkerState },
    /// Normalized input level 0..=1 (one per 20 ms VAD frame).
    Level(f32),
    SpeechStart { utt: u64 },
    SpeechEnd { utt: u64, duration_s: f32, forced: bool },
    Discard { utt: u64 },
    Interim { utt: u64, text: String, language: String, elapsed_ms: f64 },
    Final { utt: u64, text: String, language: String, elapsed_ms: f64 },
    /// The pipeline has flushed after a capture stop.
    CaptureFlushed,
    /// A `--wav` replay finished on its own.
    WavReplayDone,
    Error(String),
    /// Input device list and/or OS default input endpoint changed.
    DevicesChanged { devices: Vec<String>, default: Option<String> },
    /// Global hotkey was pressed.
    HotkeyToggle,
    /// Commit hotkey was pressed: fill the current interim text into the focused input now.
    HotkeyCommit,
    /// Speak hotkey was pressed: read the selected text aloud.
    HotkeySpeak,
    /// Text captured for read-aloud (selection copied via Ctrl+C, or clipboard fallback).
    SpeakText { text: Option<String>, source: String },
    /// Reference audio picked for zero-shot voice cloning (None = cancelled).
    SpeakRefPicked(Option<String>),
    /// Result of trying to register a global hotkey.
    HotkeyStatus { kind: HotkeyKind, ok: bool, label: String, detail: String },
    /// Folder picker returned for the model directory (None = cancelled).
    ModelDirPicked(Option<String>),
    /// Folder picker returned for a TTS model directory (engine = "cosyvoice2"/"kokoro").
    TtsDirPicked { engine: String, path: Option<String> },
    // ---- model downloader ----
    DownloadProgress { bytes: u64, files: u64, total: u64, stage: String },
    DownloadDone { target: String },
    DownloadError { error: String },
    // ---- portable runtime installer ----
    EnvStatus { message: String },
    EnvDone { python: String },
    EnvError { error: String },
    // ---- speech (TTS) sidecar + playback ----
    TtsWorker { gen: u64, state: WorkerState },
    TtsChunk { id: u64, sample_rate: u32, samples: Vec<f32> },
    TtsDone { id: u64, elapsed_ms: f64, audio_s: f64, first_ms: u64 },
    TtsError { id: Option<u64>, error: String },
    /// Playback drained the utterance completely.
    SpeakFinished { id: u64 },
    /// Playback entered/left its prebuffer or low-water pause state.
    PlaybackBuffering { id: u64, buffering: bool, buffered_ms: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyKind {
    Toggle,
    Commit,
    Speak,
}
