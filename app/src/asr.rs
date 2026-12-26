//! Own code: manages the Python ASR sidecar process and speaks the stdio JSON-lines protocol.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine;

use crate::bus::*;
use crate::protocol::{ClientMsg, WorkerMsg};
use crate::vad::SAMPLE_RATE;

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    pub python: PathBuf,
    pub script: PathBuf,
    pub model_dir: PathBuf,
    pub log_path: Option<PathBuf>,
}

fn pcm_to_bytes(audio: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(audio.len() * 4);
    for s in audio {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    bytes
}

/// Spawn the sidecar session thread: starts `python asr_worker.py`, waits for `ready`,
/// then serves jobs from `slot` until shutdown.
pub fn spawn_asr_thread(gen: u64, cfg: WorkerConfig, slot: SharedSlot, ui_tx: Sender<UiEvent>) {
    thread::Builder::new()
        .name(format!("asr-session-{gen}"))
        .spawn(move || run_session(gen, cfg, slot, ui_tx))
        .expect("spawn asr thread");
}

fn run_session(gen: u64, cfg: WorkerConfig, slot: SharedSlot, ui_tx: Sender<UiEvent>) {
    let _ = ui_tx.send(UiEvent::Worker { gen, state: WorkerState::Loading });

    let mut cmd = Command::new(&cfg.python);
    cmd.arg(&cfg.script).arg("--model").arg(&cfg.model_dir);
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
            let _ = ui_tx.send(UiEvent::Worker {
                gen,
                state: WorkerState::Failed(format!("无法启动 Python（{}）：{e}", cfg.python.display())),
            });
            return;
        }
    };
    let mut writer = child.stdin.take().expect("sidecar stdin piped");
    let stdout = child.stdout.take().expect("sidecar stdout piped");
    let stderr = child.stderr.take().expect("sidecar stderr piped");

    // stderr -> log file
    let log_path = cfg.log_path.clone();
    let _ = thread::Builder::new().name("asr-log".into()).spawn(move || {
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
    let pending: Arc<Mutex<HashMap<u64, (u64, Mode)>>> = Arc::new(Mutex::new(HashMap::new()));
    let pending_reader = pending.clone();
    let ui_reader = ui_tx.clone();
    let reader = thread::Builder::new()
        .name("asr-reader".into())
        .spawn(move || -> bool {
            let mut saw_fatal = false;
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let msg: WorkerMsg = match serde_json::from_str(line) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = ui_reader.send(UiEvent::Error(format!("无法解析边车消息：{e}")));
                        continue;
                    }
                };
                match msg {
                    WorkerMsg::Ready { model, device, load_s } => {
                        let _ = ui_reader.send(UiEvent::Worker { gen, state: WorkerState::Ready { model, device, load_s } });
                    }
                    WorkerMsg::Fatal { error } => {
                        saw_fatal = true;
                        let _ = ui_reader.send(UiEvent::Worker { gen, state: WorkerState::Failed(error) });
                    }
                    WorkerMsg::Pong | WorkerMsg::Bye => {}
                    WorkerMsg::Error { id, error } => {
                        if let Some(id) = id {
                            if let Ok(mut p) = pending_reader.lock() {
                                p.remove(&id);
                            }
                        }
                        let _ = ui_reader.send(UiEvent::Error(format!("识别出错：{error}")));
                    }
                    WorkerMsg::Result { id, mode: _, text, language, elapsed_ms } => {
                        let entry = pending_reader.lock().ok().and_then(|mut p| p.remove(&id));
                        let Some((utt, job_mode)) = entry else { continue };
                        let _ = match job_mode {
                            Mode::Partial => ui_reader.send(UiEvent::Interim { utt, text, language, elapsed_ms }),
                            Mode::Final => ui_reader.send(UiEvent::Final { utt, text, language, elapsed_ms }),
                        };
                    }
                }
            }
            saw_fatal
        })
        .expect("spawn asr reader thread");

    // writer / scheduler loop
    let mut request_id: u64 = 0;
    loop {
        let job = {
            let (lock, cv) = &*slot;
            let mut s = lock.lock().unwrap();
            loop {
                if let Some(j) = s.finals.pop_front() {
                    break Some(j);
                }
                if let Some(j) = s.partial.take() {
                    break Some(j);
                }
                if s.stop_gen == gen {
                    break None;
                }
                s = cv.wait(s).unwrap();
            }
        };
        let Some(job) = job else {
            if let Ok(line) = serde_json::to_string(&ClientMsg::Quit) {
                let _ = writeln!(writer, "{line}").and_then(|_| writer.flush());
            }
            break;
        };
        request_id += 1;
        let pcm_b64 = base64::engine::general_purpose::STANDARD.encode(pcm_to_bytes(&job.audio));
        let req = ClientMsg::Transcribe {
            id: request_id,
            mode: match job.mode {
                Mode::Partial => "partial",
                Mode::Final => "final",
            },
            sample_rate: SAMPLE_RATE,
            pcm_f32_b64: pcm_b64,
            language: None,
        };
        let line = match serde_json::to_string(&req) {
            Ok(l) => l,
            Err(e) => {
                let _ = ui_tx.send(UiEvent::Error(format!("序列化请求失败：{e}")));
                continue;
            }
        };
        if let Ok(mut p) = pending.lock() {
            p.insert(request_id, (job.utt, job.mode));
        }
        if writeln!(writer, "{line}").and_then(|_| writer.flush()).is_err() {
            let _ = ui_tx.send(UiEvent::Worker { gen, state: WorkerState::Exited("边车进程写入失败".into()) });
            break;
        }
    }

    let saw_fatal = reader.join().unwrap_or(false);
    match child.wait() {
        Ok(status) => {
            if !saw_fatal {
                let _ = ui_tx.send(UiEvent::Worker { gen, state: WorkerState::Exited(format!("边车进程已退出（{status}）")) });
            }
        }
        Err(e) => {
            let _ = ui_tx.send(UiEvent::Worker { gen, state: WorkerState::Exited(format!("等待边车进程失败：{e}")) });
        }
    }
}
