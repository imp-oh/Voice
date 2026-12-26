#!/usr/bin/env bash
# Start Voice Studio on Linux / macOS. Extra arguments are passed to the app.
# e.g. scripts/start.sh --wav asr/samples/asr_zh.wav
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export VOICE_STUDIO_ROOT="$ROOT"
cd "$ROOT/app"
exec cargo run -q -- "$@"
