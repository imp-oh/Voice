#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod asr;
mod audio;
mod bus;
mod pipeline;
mod playback;
mod protocol;
mod resample;
mod tts;
mod vad;
mod wav;
mod win;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::asr::WorkerConfig;
use crate::bus::AudioMsg;
use crate::tts::TtsConfig;
use crate::resample::Resampler;
use crate::vad::{Vad, VadEvent, SAMPLE_RATE};

#[derive(Default)]
struct Cli {
    list_devices: bool,
    probe_wav: Option<PathBuf>,
    probe_mic: Option<Option<String>>,
    seconds: f32,
    capture_out: Option<PathBuf>,
    log: Option<PathBuf>,
    worker_log: Option<PathBuf>,
    model: Option<PathBuf>,
    device: Option<String>,
    wav: Option<PathBuf>,
    ui_dump: Option<PathBuf>,
    app_log: Option<PathBuf>,
    no_inject: bool,
    tts_model: Option<PathBuf>,
    tts_engine: Option<String>,
}

fn parse_cli(args: Vec<String>) -> Cli {
    let mut cli = Cli { seconds: 6.0, ..Cli::default() };
    let mut i = 0usize;
    let take_value = |args: &Vec<String>, i: &mut usize| -> Option<String> {
        if *i + 1 < args.len() && !args[*i + 1].starts_with("--") {
            *i += 1;
            Some(args[*i].clone())
        } else {
            None
        }
    };
    while i < args.len() {
        match args[i].as_str() {
            "--list-devices" => cli.list_devices = true,
            "--probe-wav" => cli.probe_wav = take_value(&args, &mut i).map(PathBuf::from),
            "--probe-mic" => cli.probe_mic = Some(take_value(&args, &mut i)),
            "--seconds" => {
                if let Some(v) = take_value(&args, &mut i) {
                    if let Ok(s) = v.parse::<f32>() {
                        cli.seconds = s.max(0.5);
                    }
                }
            }
            "--capture-out" => cli.capture_out = take_value(&args, &mut i).map(PathBuf::from),
            "--log" => cli.log = take_value(&args, &mut i).map(PathBuf::from),
            "--worker-log" => cli.worker_log = take_value(&args, &mut i).map(PathBuf::from),
            "--model" => cli.model = take_value(&args, &mut i).map(PathBuf::from),
            "--device" => cli.device = take_value(&args, &mut i),
            "--wav" => cli.wav = take_value(&args, &mut i).map(PathBuf::from),
            "--ui-dump" => cli.ui_dump = take_value(&args, &mut i).map(PathBuf::from),
            "--app-log" => cli.app_log = take_value(&args, &mut i).map(PathBuf::from),
            "--no-inject" => cli.no_inject = true,
            "--tts-model" => cli.tts_model = take_value(&args, &mut i).map(PathBuf::from),
            "--tts-engine" => cli.tts_engine = take_value(&args, &mut i),
            other => eprintln!("[voice-studio] 忽略未知参数：{other}"),
        }
        i += 1;
    }
    cli
}

/// Python sidecars and helper scripts baked into the exe so copying just Voice.exe to
/// another folder (or another PC) still works: they are written next to the exe on startup.
const BUNDLED_ASSETS: &[(&str, &[u8])] = &[
    ("asr/asr_worker.py", include_bytes!("../../asr/asr_worker.py")),
    ("asr/tts_worker.py", include_bytes!("../../asr/tts_worker.py")),
    ("scripts/model_download.py", include_bytes!("../../scripts/model_download.py")),
    ("scripts/bootstrap_env.ps1", include_bytes!("../../scripts/bootstrap_env.ps1")),
    ("scripts/setup-linux.sh", include_bytes!("../../scripts/setup-linux.sh")),
    ("scripts/setup.ps1", include_bytes!("../../scripts/setup.ps1")),
    ("scripts/setup-tts.ps1", include_bytes!("../../scripts/setup-tts.ps1")),
    ("scripts/start.ps1", include_bytes!("../../scripts/start.ps1")),
    ("scripts/start.bat", include_bytes!("../../scripts/start.bat")),
    ("scripts/start.sh", include_bytes!("../../scripts/start.sh")),
];

fn ensure_bundled_assets(root: &Path) -> Vec<String> {
    let mut warnings = Vec::new();
    // In a source checkout keep the working-tree scripts untouched; only fill in missing files.
    let dev_checkout = root.join("app").join("Cargo.toml").is_file();
    for (rel, bytes) in BUNDLED_ASSETS {
        let path = root.join(rel);
        if dev_checkout && path.is_file() {
            continue;
        }
        if let Ok(existing) = std::fs::read(&path) {
            if existing == *bytes {
                continue;
            }
        }
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                warnings.push(format!("创建目录失败 {}：{e}", parent.display()));
                continue;
            }
        }
        if let Err(e) = std::fs::write(&path, bytes) {
            warnings.push(format!("释放内置脚本失败 {}：{e}", path.display()));
        }
    }
    // Always keep the model folder next to the exe so users can manage downloaded models there.
    let models_dir = root.join("models");
    if !models_dir.is_dir() {
        if let Err(e) = std::fs::create_dir_all(&models_dir) {
            warnings.push(format!("创建模型目录失败 {}：{e}", models_dir.display()));
        }
    }
    warnings
}

fn find_project_root() -> Option<PathBuf> {
    if let Ok(env_root) = std::env::var("VOICE_STUDIO_ROOT") {
        if !env_root.trim().is_empty() {
            return Some(PathBuf::from(env_root));
        }
    }
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_ref().and_then(|e| e.parent().map(Path::to_path_buf));
    // `cargo run` binaries live under <crate>/target/{debug,release}; those keep resolving the
    // repo root. A packaged / copied exe always uses its own folder, regardless of the cwd.
    let cargo_build = exe_dir.as_ref().is_some_and(|dir| {
        matches!(dir.file_name().and_then(|n| n.to_str()), Some("debug") | Some("release"))
            && dir
                .parent()
                .is_some_and(|target| target.file_name().and_then(|n| n.to_str()) == Some("target")
                    && target.parent().is_some_and(|krate| krate.join("Cargo.toml").is_file()))
    });
    if !cargo_build {
        if let Some(dir) = exe_dir {
            return Some(dir);
        }
    }
    let cwd = std::env::current_dir().ok();
    let mut candidates: Vec<PathBuf> = Vec::new();
    // dev build: exe location wins over cwd so it uses the repo root as sibling of models/
    if let Some(exe) = exe.as_ref() {
        candidates.extend(exe.ancestors().map(Path::to_path_buf));
    }
    if let Some(cwd) = &cwd {
        candidates.extend(cwd.ancestors().map(Path::to_path_buf));
    }
    for c in &candidates {
        if c.join("asr").join("asr_worker.py").is_file() || c.join("scripts").join("model_download.py").is_file() {
            return Some(c.clone());
        }
    }
    exe_dir.or(cwd)
}

#[cfg(not(windows))]
fn find_python_in_path() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in ["python3", "python"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(windows)]
fn default_python() -> PathBuf {
    PathBuf::from("python")
}

#[cfg(not(windows))]
fn default_python() -> PathBuf {
    find_python_in_path().unwrap_or_else(|| PathBuf::from("python3"))
}

fn resolve_python(root: &Path) -> PathBuf {
    if let Ok(p) = std::env::var("VOICE_STUDIO_PYTHON") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let win = root.join(".venv").join("Scripts").join("python.exe");
    if win.is_file() {
        return win;
    }
    let unix = root.join(".venv").join("bin").join("python");
    if unix.is_file() {
        return unix;
    }
    let runtime = root.join("runtime").join("python").join("python.exe");
    if runtime.is_file() {
        return runtime;
    }
    default_python()
}

/// Python interpreter for the CosyVoice2 sidecar: dedicated `.venv-tts`, env override, then `.venv`.
fn resolve_tts_python(root: &Path) -> PathBuf {
    if let Ok(p) = std::env::var("VOICE_STUDIO_TTS_PYTHON") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let win = root.join(".venv-tts").join("Scripts").join("python.exe");
    if win.is_file() {
        return win;
    }
    let unix = root.join(".venv-tts").join("bin").join("python");
    if unix.is_file() {
        return unix;
    }
    resolve_python(root)
}

fn resolve_runtime_python(root: &Path) -> PathBuf {
    root.join("runtime").join("python").join("python.exe")
}

fn print_devices() {
    match audio::list_input_devices() {
        Ok(list) => {
            let default = audio::default_input_device_name();
            println!("输入设备（共 {} 个）：", list.len());
            if list.is_empty() {
                println!("  （未检测到可用输入设备）");
            }
            for (i, name) in list.iter().enumerate() {
                let mark = if default.as_deref() == Some(name.as_str()) { "  [默认]" } else { "" };
                println!("  [{i}] {name}{mark}");
            }
        }
        Err(e) => {
            eprintln!("枚举失败：{e}");
            std::process::exit(1);
        }
    }
}

// ---------------------------------------------------------------------------
// Capture probes: run the real resample + VAD code over a wav file or a live mic,
// logging VAD events and dumping the VAD-segmented utterance audio (16 kHz PCM16).
// ---------------------------------------------------------------------------

struct Probe {
    resampler: Option<(u32, Resampler)>,
    vad: Vad,
    resampled: Vec<f32>,
    events: Vec<VadEvent>,
    captured: Vec<f32>,
    log: String,
    fed_16k: u64,
}

impl Probe {
    fn new(first_line: &str) -> Self {
        Self {
            resampler: None,
            vad: Vad::new(),
            resampled: Vec::new(),
            events: Vec::new(),
            captured: Vec::new(),
            log: format!("{first_line}\n"),
            fed_16k: 0,
        }
    }

    fn feed(&mut self, samples: &[f32], sr: u32) {
        let need_new = match &self.resampler {
            Some((prev, _)) => *prev != sr,
            None => true,
        };
        if need_new {
            self.resampler = Some((sr, Resampler::new(sr, SAMPLE_RATE)));
        }
        self.resampled.clear();
        if let Some((_, r)) = self.resampler.as_mut() {
            r.process(samples, &mut self.resampled);
        }
        self.fed_16k += self.resampled.len() as u64;
        self.events.clear();
        self.vad.feed(&self.resampled, &mut self.events);
        self.apply_events();
    }

    fn finish(&mut self) {
        self.events.clear();
        self.vad.flush(&mut self.events);
        self.apply_events();
    }

    fn apply_events(&mut self) {
        let events = std::mem::take(&mut self.events);
        for ev in events {
            match ev {
                VadEvent::Started { id } => {
                    self.log.push_str(&format!("t={:07.2}s START utt={id}\n", self.fed_16k as f32 / SAMPLE_RATE as f32));
                }
                VadEvent::Ended { id, audio, duration_s, forced } => {
                    self.log.push_str(&format!(
                        "t={:07.2}s END   utt={id} dur={duration_s:.2}s forced={forced}\n",
                        self.fed_16k as f32 / SAMPLE_RATE as f32
                    ));
                    self.captured.extend_from_slice(&audio);
                }
                VadEvent::Discarded { id } => {
                    self.log.push_str(&format!("t={:07.2}s DROP  utt={id}\n", self.fed_16k as f32 / SAMPLE_RATE as f32));
                }
                VadEvent::Level(_) | VadEvent::Progress { .. } => {}
            }
        }
    }

    fn finish_log(&mut self) {
        let cap_s = self.captured.len() as f32 / SAMPLE_RATE as f32;
        self.log.push_str(&format!(
            "fed_16k_samples={} fed_s={:.2} captured_samples={} captured_s={:.2}\n",
            self.fed_16k,
            self.fed_16k as f32 / SAMPLE_RATE as f32,
            self.captured.len(),
            cap_s
        ));
    }
}

fn write_probe_outputs(probe: &mut Probe, capture_out: &Option<PathBuf>, log_path: &Option<PathBuf>) -> Result<(), String> {
    probe.finish_log();
    if let Some(p) = log_path {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(p, &probe.log).map_err(|e| format!("写日志失败：{e}"))?;
    }
    if let Some(p) = capture_out {
        wav::write_wav_pcm16(p, &probe.captured, SAMPLE_RATE)?;
    }
    Ok(())
}

fn run_probe_wav(path: &Path, capture_out: &Option<PathBuf>, log_path: &Option<PathBuf>) -> Result<String, String> {
    let w = wav::load_wav(path)?;
    let mut probe = Probe::new(&format!(
        "input: wav={} sr={} dur={:.2}s",
        path.display(),
        w.sample_rate,
        w.samples.len() as f32 / w.sample_rate.max(1) as f32
    ));
    let chunk = ((w.sample_rate as usize) / 100).max(80);
    for c in w.samples.chunks(chunk) {
        probe.feed(c, w.sample_rate);
    }
    probe.finish();
    write_probe_outputs(&mut probe, capture_out, log_path)?;
    Ok(probe.log.clone())
}

fn run_probe_mic(
    device_name: Option<&str>,
    seconds: f32,
    capture_out: &Option<PathBuf>,
    log_path: &Option<PathBuf>,
) -> Result<String, String> {
    let devices = audio::list_input_devices()?;
    let default = audio::default_input_device_name();
    let chosen = match device_name {
        Some(n) if !n.is_empty() => {
            if !devices.iter().any(|d| d == n) {
                return Err(format!("找不到输入设备：{n}（可用设备：{}）", devices.join("、")));
            }
            n.to_string()
        }
        _ => default
            .clone()
            .ok_or_else(|| format!("未检测到可用输入设备（已枚举 {} 个设备）", devices.len()))?,
    };
    let mut probe = Probe::new(&format!(
        "input: mic={} devices=[{}] default={:?} seconds={seconds}",
        chosen,
        devices.join(" | "),
        default
    ));
    let (tx, rx) = std::sync::mpsc::channel::<AudioMsg>();
    let stream = audio::start_capture(&chosen, tx)?;
    let deadline = Instant::now() + Duration::from_secs_f32(seconds);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match rx.recv_timeout(remaining) {
            Ok(AudioMsg::Chunk(c)) => probe.feed(&c.samples, c.sample_rate),
            Ok(AudioMsg::Error(e)) => return Err(e),
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(stream);
    probe.finish();
    write_probe_outputs(&mut probe, capture_out, log_path)?;
    Ok(probe.log.clone())
}

/// Window icon (256x256 RGBA, generated by scripts/build_icon.py from the mascot character).
const ICON_RGBA: &[u8] = include_bytes!("../icon_256.rgba");

fn run_gui(cli: Cli, root: PathBuf, startup_warnings: Vec<String>) -> eframe::Result {
    // Model directory precedence: --model, then the folder saved from the settings panel,
    // then the bundled default <project>/models/Qwen3-ASR-1.7B.
    let config_file = root.join(".voice-studio.json");
    let cfg_val: serde_json::Value = std::fs::read_to_string(&config_file)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .unwrap_or(serde_json::Value::Null);
    let saved_model = cfg_val
        .get("model_dir")
        .and_then(|m| m.as_str())
        .map(PathBuf::from)
        .filter(|p| app::asr_model_ready(p));
    let model_dir = cli
        .model
        .or(saved_model)
        .unwrap_or_else(|| root.join("models").join("Qwen3-ASR-1.7B"));
    let models_dir = root.join("models");

    // TTS engine + per-engine model directories.
    let default_tts_engine = cli
        .tts_engine
        .clone()
        .or_else(|| cfg_val.get("tts_engine").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .filter(|s| s == "cosyvoice2" || s == "kokoro")
        .unwrap_or_else(|| "cosyvoice2".to_string());
    let saved_tts_model = cfg_val
        .get("tts_model_dir")
        .and_then(|m| m.as_str())
        .map(PathBuf::from)
        .filter(|p| p.join("cosyvoice2.yaml").is_file());
    let saved_kokoro_dir = cfg_val
        .get("kokoro_model_dir")
        .and_then(|m| m.as_str())
        .map(PathBuf::from)
        .filter(|p| p.join("config.json").is_file());
    let mut cosyvoice_dir = saved_tts_model.unwrap_or_else(|| models_dir.join("CosyVoice2-0.5B"));
    let mut kokoro_dir = saved_kokoro_dir.unwrap_or_else(|| models_dir.join("Kokoro-82M-v1.1-zh"));
    if let Some(m) = cli.tts_model.clone() {
        if default_tts_engine == "kokoro" {
            kokoro_dir = m;
        } else {
            cosyvoice_dir = m;
        }
    }
    let tts_model_dir = if default_tts_engine == "kokoro" { kokoro_dir.clone() } else { cosyvoice_dir.clone() };
    let default_speak_speed = cfg_val
        .get("speak_speed")
        .and_then(|v| v.as_f64())
        .map(|v| v as f32)
        .unwrap_or(1.0)
        .clamp(0.5, 1.5);
    let default_speak_voice_idx = cfg_val.get("speak_voice_idx").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let default_speak_custom = cfg_val.get("speak_custom").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let default_speak_ref_wav = cfg_val
        .get("speak_ref_wav")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string());
    let default_speak_ref_text = cfg_val.get("speak_ref_text").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let default_always_on_top = cfg_val.get("always_on_top").and_then(|v| v.as_bool()).unwrap_or(true);
    let default_kokoro_voice_idx = cfg_val.get("kokoro_voice_idx").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let default_download_source = cfg_val
        .get("download_source")
        .and_then(|v| v.as_str())
        .filter(|s| *s == "modelscope" || *s == "huggingface")
        .unwrap_or("modelscope")
        .to_string();
    let default_hotkeys = win::hotkey_config_from_json(cfg_val.get("hotkeys"));
    let cosyvoice_root = root.join("tts").join("CosyVoice");
    let tts_cfg = TtsConfig {
        python: resolve_tts_python(&root),
        script: root.join("asr").join("tts_worker.py"),
        engine: default_tts_engine.clone(),
        model_dir: tts_model_dir,
        cosyvoice_root: Some(cosyvoice_root.clone()),
        log_path: Some(root.join("logs").join("tts-worker.log")),
        prompt_wav: Some(cosyvoice_root.join("asset").join("zero_shot_prompt.wav")),
        prompt_text: "希望你以后能够做的比我还好呦。".to_string(),
    };
    let python = resolve_python(&root);
    let worker_log = cli.worker_log.or_else(|| Some(root.join("logs").join("asr-worker.log")));
    let app_log = cli.app_log.or_else(|| Some(root.join("logs").join("app.log")));
    let settings = app::AppSettings {
        wav: cli.wav,
        device: cli.device,
        ui_dump: cli.ui_dump,
        app_log,
        config_file: Some(config_file),
        no_inject: cli.no_inject,
        tts: tts_cfg,
        default_speak_speed,
        default_speak_voice_idx,
        default_speak_custom,
        default_speak_ref_wav,
        default_speak_ref_text,
        default_always_on_top,
        default_tts_engine,
        default_kokoro_voice_idx,
        default_cosyvoice_dir: cosyvoice_dir,
        default_kokoro_dir: kokoro_dir,
        default_download_source,
        default_hotkeys,
        models_dir,
        root_dir: root.clone(),
        download_script: root.join("scripts").join("model_download.py"),
        download_python: python.clone(),
        download_log: Some(root.join("logs").join("download.log")),
        bootstrap_script: root.join("scripts").join("bootstrap_env.ps1"),
        bootstrap_log: Some(root.join("logs").join("env-install.log")),
        runtime_python: resolve_runtime_python(&root),
        startup_warnings,
        worker: WorkerConfig {
            python,
            script: root.join("asr").join("asr_worker.py"),
            model_dir,
            log_path: worker_log,
        },
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title(win::WINDOW_TITLE)
        .with_inner_size([app::COLLAPSED_W, app::COLLAPSED_H])
        .with_min_inner_size([app::COLLAPSED_W, app::COLLAPSED_H])
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_window_level(if default_always_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        })
        .with_icon(std::sync::Arc::new(egui::IconData {
            rgba: ICON_RGBA.to_vec(),
            width: 256,
            height: 256,
        }))
        .with_active(false);
    let options = eframe::NativeOptions { viewport, centered: true, persist_window: false, ..Default::default() };
    eframe::run_native(
        "voice-studio",
        options,
        Box::new(move |cc| Ok(Box::new(app::VoiceApp::new(cc, settings)))),
    )
}

fn main() {
    let cli = parse_cli(std::env::args().skip(1).collect());
    if cli.list_devices {
        print_devices();
        return;
    }
    if let Some(path) = &cli.probe_wav {
        match run_probe_wav(path, &cli.capture_out, &cli.log) {
            Ok(log) => {
                print!("{log}");
                return;
            }
            Err(e) => {
                eprintln!("probe-wav 失败：{e}");
                std::process::exit(1);
            }
        }
    }
    if let Some(name) = &cli.probe_mic {
        match run_probe_mic(name.as_deref(), cli.seconds, &cli.capture_out, &cli.log) {
            Ok(log) => {
                print!("{log}");
                return;
            }
            Err(e) => {
                eprintln!("probe-mic 失败：{e}");
                std::process::exit(1);
            }
        }
    }
    let root = find_project_root().unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let asset_warnings = ensure_bundled_assets(&root);
    if let Err(e) = run_gui(cli, root, asset_warnings) {
        eprintln!("启动 GUI 失败：{e}");
        std::process::exit(1);
    }
}
