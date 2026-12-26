//! Own code: JSON-lines protocol types shared with `asr/asr_worker.py`.

use serde::{Deserialize, Serialize};

/// Messages the worker writes to its stdout.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(dead_code)] // `mode`/`model` echo the protocol fields even when unused
pub enum WorkerMsg {
    Ready { model: String, device: String, load_s: f64 },
    Fatal { error: String },
    Pong,
    Result { id: u64, mode: String, text: String, language: String, elapsed_ms: f64 },
    Error { id: Option<u64>, error: String },
    Bye,
}

/// Requests the client writes to the worker's stdin.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(dead_code)]
pub enum ClientMsg<'a> {
    Ping,
    Transcribe {
        id: u64,
        mode: &'static str,
        sample_rate: u32,
        pcm_f32_b64: String,
        language: Option<&'a str>,
    },
    Quit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ready_and_result() {
        let ready: WorkerMsg = serde_json::from_str(
            r#"{"type":"ready","model":"models/Qwen3-ASR-1.7B","device":"cuda:0","load_s":3.2}"#,
        )
        .unwrap();
        assert!(matches!(ready, WorkerMsg::Ready { .. }));

        let res: WorkerMsg = serde_json::from_str(
            r#"{"type":"result","id":7,"mode":"final","text":"你好","language":"Chinese","elapsed_ms":12.5}"#,
        )
        .unwrap();
        match res {
            WorkerMsg::Result { id, text, mode, .. } => {
                assert_eq!(id, 7);
                assert_eq!(text, "你好");
                assert_eq!(mode, "final");
            }
            other => panic!("unexpected {other:?}"),
        }

        let err: WorkerMsg = serde_json::from_str(r#"{"type":"error","id":null,"error":"x"}"#).unwrap();
        assert!(matches!(err, WorkerMsg::Error { id: None, .. }));
    }

    #[test]
    fn serializes_transcribe_request() {
        let s = serde_json::to_string(&ClientMsg::Transcribe {
            id: 1,
            mode: "partial",
            sample_rate: 16000,
            pcm_f32_b64: "AAAA".into(),
            language: None,
        })
        .unwrap();
        assert!(s.contains(r#""type":"transcribe""#));
        assert!(s.contains(r#""mode":"partial""#));
    }
}
