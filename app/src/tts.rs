//! Own code: speech sidecar session (CosyVoice2 or Kokoro; stdio JSON lines, started lazily on first speak).
//!
//! Requests are forwarded to `asr/tts_worker.py`; streamed audio chunks come back through
//! `UiEvent::TtsChunk` and are fed to the playback thread. A newer request or `Cancel`
//! aborts the in-flight utterance inside the sidecar after its current chunk.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use base64::Engine as _;

use crate::bus::{UiEvent, WorkerState};

#[derive(Clone, Debug)]
pub struct TtsConfig {
    pub python: PathBuf,
    pub script: PathBuf,
    pub engine: String,
    pub model_dir: PathBuf,
    pub cosyvoice_root: Option<PathBuf>,
    pub log_path: Option<PathBuf>,
    pub prompt_wav: Option<PathBuf>,
    pub prompt_text: String,
}

#[derive(Debug)]
pub enum TtsMsg {
    Speak { id: u64, text: String, speed: f32, style: String, voice: String, ref_wav: String, ref_text: String },
    Pause,
    Resume,
    Cancel,
    Shutdown,
}

pub fn spawn_tts_thread(gen: u64, cfg: TtsConfig, rx: Receiver<TtsMsg>, ui_tx: Sender<UiEvent>) {
    thread::Builder::new()
        .name(format!("tts-session-{gen}"))
        .spawn(move || run_session(gen, cfg, rx, ui_tx))
        .expect("spawn tts thread");
}

fn run_session(gen: u64, cfg: TtsConfig, rx: Receiver<TtsMsg>, ui_tx: Sender<UiEvent>) {
    let _ = ui_tx.send(UiEvent::TtsWorker { gen, state: WorkerState::Loading });

    let mut cmd = Command::new(&cfg.python);
    cmd.arg(&cfg.script).arg("--engine").arg(&cfg.engine).arg("--model").arg(&cfg.model_dir);
    if cfg.engine == "cosyvoice2" {
        if let Some(root) = &cfg.cosyvoice_root {
            cmd.arg("--cosyvoice-root").arg(root);
        }
        if let Some(pw) = &cfg.prompt_wav {
            cmd.arg("--prompt-wav").arg(pw);
        }
        if !cfg.prompt_text.is_empty() {
            cmd.arg("--prompt-text").arg(&cfg.prompt_text);
        }
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.env("PYTHONUTF8", "1").env("PYTHONIOENCODING", "utf-8");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child: Child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = ui_tx.send(UiEvent::TtsWorker {
                gen,
                state: WorkerState::Failed(format!("无法启动语音边车（{}）：{e}", cfg.python.display())),
            });
            return;
        }
    };
    let mut writer = child.stdin.take().expect("tts stdin piped");
    let stdout = child.stdout.take().expect("tts stdout piped");
    let stderr = child.stderr.take().expect("tts stderr piped");

    // stderr -> log file
    let log_path = cfg.log_path.clone();
    let _ = thread::Builder::new().name("tts-log".into()).spawn(move || {
        if let Some(parent) = log_path.as_ref().and_then(|p| p.parent()) {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut sink: Option<File> = log_path.as_ref().and_then(|p| File::create(p).ok());
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            if let Some(f) = sink.as_mut() {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
        }
    });

    // stdout reader
    let ui_reader = ui_tx.clone();
    let reader = thread::Builder::new()
        .name("tts-reader".into())
        .spawn(move || -> bool {
            let mut saw_fatal = false;
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let v: serde_json::Value = match serde_json::from_str(line) {
                    Ok(v) => v,
                    Err(e) => {
                        let _ = ui_reader.send(UiEvent::TtsError {
                            id: None,
                            error: format!("无法解析语音边车消息：{e}"),
                        });
                        continue;
                    }
                };
                match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                    "ready" => {
                        let model = v.get("model").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let device = v.get("device").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let load_s = v.get("load_s").and_then(|x| x.as_f64()).unwrap_or(0.0);
                        let _ = ui_reader.send(UiEvent::TtsWorker {
                            gen,
                            state: WorkerState::Ready { model, device, load_s },
                        });
                    }
                    "audio" => {
                        let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                        let sr = v.get("sample_rate").and_then(|x| x.as_u64()).unwrap_or(24000) as u32;
                        let b64 = v.get("pcm_f32_b64").and_then(|x| x.as_str()).unwrap_or("");
                        let samples: Vec<f32> = match base64::engine::general_purpose::STANDARD.decode(b64) {
                            Ok(bytes) => bytes
                                .chunks_exact(4)
                                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                                .collect(),
                            Err(_) => Vec::new(),
                        };
                        let _ = ui_reader.send(UiEvent::TtsChunk { id, sample_rate: sr, samples });
                    }
                    "done" => {
                        let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                        let elapsed_ms = v.get("elapsed_ms").and_then(|x| x.as_f64()).unwrap_or(0.0);
                        let audio_s = v.get("audio_s").and_then(|x| x.as_f64()).unwrap_or(0.0);
                        let first_ms = v.get("first_ms").and_then(|x| x.as_u64()).unwrap_or(0);
                        let _ = ui_reader.send(UiEvent::TtsDone { id, elapsed_ms, audio_s, first_ms });
                    }
                    "error" => {
                        let id = v.get("id").and_then(|x| x.as_u64());
                        let error = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误").to_string();
                        let _ = ui_reader.send(UiEvent::TtsError { id, error });
                    }
                    "fatal" => {
                        saw_fatal = true;
                        let error = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误").to_string();
                        let _ = ui_reader.send(UiEvent::TtsWorker { gen, state: WorkerState::Failed(error) });
                    }
                    _ => {}
                }
            }
            saw_fatal
        })
        .expect("spawn tts reader thread");

    // writer loop
    loop {
        match rx.recv() {
            Ok(TtsMsg::Speak { id, text, speed, style, voice, ref_wav, ref_text }) => {
                let line = serde_json::json!({
                    "type": "tts", "id": id, "text": text, "speed": speed,
                    "style": style, "voice": voice, "ref_wav": ref_wav, "ref_text": ref_text
                })
                .to_string();
                if writeln!(writer, "{line}").and_then(|_| writer.flush()).is_err() {
                    let _ = ui_tx.send(UiEvent::TtsWorker {
                        gen,
                        state: WorkerState::Exited("语音边车写入失败".into()),
                    });
                    break;
                }
            }
            Ok(TtsMsg::Pause) => {
                let _ = writer.write_all(b"{\"type\":\"pause\"}\n").and_then(|_| writer.flush());
            }
            Ok(TtsMsg::Resume) => {
                let _ = writer.write_all(b"{\"type\":\"resume\"}\n").and_then(|_| writer.flush());
            }
            Ok(TtsMsg::Cancel) => {
                let _ = writer.write_all(b"{\"type\":\"cancel\"}\n").and_then(|_| writer.flush());
            }
            Ok(TtsMsg::Shutdown) | Err(_) => {
                let _ = writer.write_all(b"{\"type\":\"quit\"}\n").and_then(|_| writer.flush());
                break;
            }
        }
    }

    let saw_fatal = reader.join().unwrap_or(false);
    match child.wait() {
        Ok(status) => {
            if !saw_fatal {
                let _ = ui_tx.send(UiEvent::TtsWorker {
                    gen,
                    state: WorkerState::Exited(format!("语音边车已退出（{status}）")),
                });
            }
        }
        Err(e) => {
            let _ = ui_tx.send(UiEvent::TtsWorker {
                gen,
                state: WorkerState::Exited(format!("等待语音边车失败：{e}")),
            });
        }
    }
}
