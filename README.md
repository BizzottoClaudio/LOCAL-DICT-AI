# Local Dict AI

Local dictation service for macOS (Apple Silicon) and Windows: it listens to the microphone and returns the text. Transcription happens on the computer, without sending the audio to anyone.

It is meant to be used by other applications through the command line; it has no graphical interface.

```sh
local-dict-ai listen --stop-keyword "end dictation" --silence-timeout 3
```

The command opens the microphone, waits for the dictation to end, writes the text to stdout and exits. The exit code says how it went.

## What it does

- **End of dictation** with a keyword chosen by the application, after a period of silence, at a maximum duration (5 minutes if not specified) or with `local-dict-ai stop`.
- **Text or events**: only the final text, or one JSON object per line (`--format jsonl`) with each sentence as soon as it is ready.
- **Several models**, to download: Parakeet TDT 0.6b v3 (suggested), Whisper Small, Whisper Large v3 Turbo, Qwen3-ASR 1.7B. The list is in `local-dict-ai models list`.
- **Background daemon**, with optional start at login. The model leaves memory after an hour of inactivity (configurable).
- **Privacy**: the audio stays in memory and is freed at the end of the dictation. The network is used only to download the models and for the updates requested with `local-dict-ai update`.

It is tested mainly on dictation in Italian with English technical terms, for short interactions (15-20 seconds, a few minutes at most). There is only one dictation at a time per user. Linux is not supported.

## Installation

It is built from source. The full guide, with requirements, permissions, model download and troubleshooting, is per system:

- [macOS](docs/macos.md): macOS 14.2 or later.

  ```sh
  scripts/macos/bundle.sh install
  ```

- [Windows](docs/windows.md): x64, GPU with a Vulkan driver.

  ```powershell
  powershell -ExecutionPolicy Bypass -File scripts\windows\build.ps1 install
  ```

After installation a model must be downloaded (about 740 MB for Parakeet):

```sh
local-dict-ai models pull parakeet-tdt-0.6b-v3
local-dict-ai models default parakeet-tdt-0.6b-v3
```

`local-dict-ai` is not added to the `PATH`: the guides give the full path. `local-dict-ai doctor` says what prevents dictation and how to fix it.

## Use from an application

Options, event format, exit codes and examples in Python and Node are in [docs/integration.md](docs/integration.md).

## How it is built

It is written in Rust. `local-dict-ai` (the CLI) talks over a local socket to `local-dict-ai-daemon`, which handles microphone, voice detection (Silero VAD) and transcription ([transcribe.cpp](https://github.com/handy-computer/transcribe.cpp), with Metal on macOS and Vulkan on Windows).

| Document | Content |
|---|---|
| [REQUIREMENTS.md](REQUIREMENTS.md) | Requirements |
| [PLAN.md](PLAN.md) | Architecture, decisions, CLI contract |
| [TEST-PLAN.md](TEST-PLAN.md) | Test strategy |
| [docs/release.md](docs/release.md) | Releases and updates |

## License

[MIT](LICENSE). The embedded Silero VAD model is also MIT ([license](crates/ldict-engine/assets/silero-vad.LICENSE)). The speech models are downloaded separately and have their own licenses.
