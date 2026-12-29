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

From the latest [release](https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases/latest), without compilers or administrator rights. It is an early version, used from the terminal: the text of a dictation comes out there, not in the application you are writing in.

### macOS

Apple Silicon, macOS 14.2 or later. The program is not notarised by Apple, so download it with these commands and not with the browser, or macOS blocks it. In Terminal:

```sh
cd "$(mktemp -d)"
curl -fLO https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases/latest/download/local-dict-ai-macos-aarch64.zip
unzip -q local-dict-ai-macos-aarch64.zip
./bundle.sh install
cli=~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai
$cli doctor
```

`doctor` has macOS ask for the microphone: accept. It then says that the model is missing. Download it (740 MB) and dictate, ending with "end dictation" and a pause:

```sh
$cli models pull parakeet-tdt-0.6b-v3
$cli models default parakeet-tdt-0.6b-v3
$cli listen --stop-keyword "end dictation"
```

The daemon starts at login; `$cli service uninstall` stops it and prevents that. To remove everything but configuration and models, `./bundle.sh purge` from the same package.

### Windows

x64, a GPU with a Vulkan driver, and the [Microsoft Visual C++ Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe), which is often already there. The programs are not signed: if Windows blocks them, see [the guide](docs/windows.md). In PowerShell:

```powershell
$programs = "$env:LOCALAPPDATA\Programs\local-dict-ai"
curl.exe -fLo "$env:TEMP\local-dict-ai.zip" https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases/latest/download/local-dict-ai-windows-x86_64.zip
Expand-Archive "$env:TEMP\local-dict-ai.zip" $programs
$cli = "$programs\local-dict-ai.exe"
```

Download the model (740 MB) and dictate, ending with "end dictation" and a pause:

```powershell
& $cli models pull parakeet-tdt-0.6b-v3
& $cli models default parakeet-tdt-0.6b-v3
& $cli listen --stop-keyword "end dictation"
```

The first dictation can take 10-20 seconds more. The daemon does not start at login, unless you run `& $cli service install`; the commands that need it start it. To remove the programs, `& $cli service uninstall` and delete the folder in `$programs`.

### After installing

`cli` holds only in that window: `local-dict-ai` is not added to the `PATH`. `local-dict-ai doctor` says what prevents dictation and how to fix it, and `local-dict-ai update` installs the next release.

The guides for [macOS](docs/macos.md) and [Windows](docs/windows.md) have the configuration, the troubleshooting and how to build from source. Problems can be reported in the [issues](https://github.com/BizzottoClaudio/LOCAL-DICT-AI/issues).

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

[MIT](LICENSE). The software included in the programs has its own licenses, in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt). The speech models are downloaded separately and have their own licenses.
