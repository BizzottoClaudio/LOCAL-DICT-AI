# LOCAL-DICT-AI: requirements

Local dictation service: it listens to the microphone and transcribes. It is meant to be used by other applications through a CLI; on its own it is of little use.

## Requirements

### Intended use
- Handle voice interactions inside applications.
- A listening session typically lasts 15–20 seconds and at most a few minutes.
- Much longer dictations are not a goal: if they work, fine, but they are neither to be optimized nor specifically tested.

### Platforms
- macOS ARM (Apple Silicon).
- Windows.

### Speech models
- Transcription happens locally.
- Several downloadable models can be chosen from, similarly to MacWhisper.
- Parakeet v3 is the first reference model. Other examples, taken from MacWhisper: Whisper Small, Whisper Large v3 Turbo, Qwen3-ASR 1.7B.

### Background service
- It can start when the computer is switched on, both on Windows and on macOS.
- It stays active in the background.

### CLI
- All functions are accessible from the CLI, because the consumers are other applications.
- The CLI exposes a function to manage listening, which accepts optional extra parameters.
- Listening is always started programmatically, never by voice.

### Stopping by keyword
- Listening stops by itself when a stop keyword is spoken.
- Keywords are configurable per project: each application can use its own.
- The list of keywords is passed as a parameter to the listening function.

## To be evaluated

### Idle state
- After a certain number of hours without use, the model is removed from RAM.
- The service stays active and reloads the model when a wake event arrives.

## Out of scope
- Listening to or recording calls.
- Telling apart who is speaking (speaker recognition / diarization).

## Open questions
- How long the inactivity before idle should be, and whether it must be configurable.
- Whether the stop keyword should be excluded from the transcribed text.
- Whether the text should be returned as a stream during listening or only at the end.
- Languages to support.
