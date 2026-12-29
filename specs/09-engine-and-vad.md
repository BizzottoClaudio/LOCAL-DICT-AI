# 09: real engine and VAD

Machine: Mac. Ownership: `crates/ldict-engine/src/transcribe.rs` (or submodules), `crates/ldict-engine/assets/`, features and dependencies of `ldict-engine`, `build.rs` of `ldictd`, choice of engine and VAD in `ldictd`; `docs/spikes/03-macos-runtime.md`. Source: `docs/spikes/02-windows-runtime.md`.

## First: measurements on the Mac

Repeat with Metal the measurements of `spikes/runtime/`: decoding, first decoding in the process and ever, warm and cold load, cancellation, 200 cycles. Same models and clips, in `~/ldict-spike`, outside the repo. The cache flush that requires `sudo` is skipped and noted.

## Then: implementation

- `transcribe-cpp = "=0.6.0"`; features `metal`, `vulkan` and CPU; normal test build unchanged, without ggml.
- `TranscribeEngine`: sequential read-ahead of the file, language ignored by models that detect it themselves, cancellation where the model allows it. Parakeet and Qwen3-ASR run to the end: update the documentation of `Model::transcribe`. Verify that in the daemon `cancel` still responds immediately and that the next session works.
- No transcribed text in errors or in the native library's logs.
- Warm-up: first decoding done where it costs, without slowing down `ready` or `cancel`. If it is not needed on the Mac, leave it to Vulkan only.
- `SileroVad`: GGUF embedded in the binary (about 1 MB, the only model allowed in the repo, with license and hash), extracted on first start atomically and re-verified.
- Real model test, activated by `LDICT_REAL_MODELS=<dir>` and otherwise visibly skipped: real daemon, audio from WAV, real CLI, keyword spoken by an Italian synthetic voice of macOS generated on the spot.

## Done when

Checks of `specs/README.md` green with and without the real features on the Mac; real CPU build tried in on-demand CI on Windows and Metal on macOS, without downloading models; with Parakeet on Metal an Italian WAV closed by the keyword gives the text and exit 0.
