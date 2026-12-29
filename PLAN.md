# LOCAL-DICT-AI: implementation plan

Plan derived from `REQUIREMENTS.md`. It went through a discussion between two agents (two rounds), an adversarial review by a third agent (two rounds) and the user's answers of 2026-12-28. The test design is in `TEST-PLAN.md`. The programs are `local-dict-ai` (CLI) and `local-dict-ai-daemon` (daemon); the displayed name is Local Dict AI.

## Constraints decided by the user

- Use only on their own machines, without a paid Apple Developer account: no notarization, no installer.
- Machines: Apple Silicon Mac (M4 Pro) and PC-HOME, Windows x64 with an AMD CPU and an NVIDIA RTX 5070 GPU. Windows ARM64 is out of scope.
- Linux is neither supported nor tested: compilation stops with an error. A port is possible in the future.
- The keyword stops listening only when it closes the sentence (spoken and followed by a pause).
- Dictation in Italian with English technical terms.
- Use: voice interactions inside applications. A listening session typically lasts 15–20 seconds and at most a few minutes. Longer dictations are not a goal.

Consequence of the last constraint: what matters is the time between `listen` and the start of capture and the stop delay, not the performance on long audio.

## Decisions

| Topic | Choice | Reason |
|---|---|---|
| Language | Rust, one workspace with two executables | On Windows the daemon must be a GUI subsystem program (no console) and the CLI a console subsystem program |
| Inference runtime | `transcribe-cpp` (Rust bindings of transcribe.cpp, MIT), pinned version, behind a compile feature | It is the only one verified with all four models on macOS (Metal) and Windows. The feature keeps test builds fast, since they do not compile ggml |
| Engine abstraction | A single runtime, behind an `Engine` trait | Needed for the scripted engine of the tests and as a way out if transcribe.cpp turns out to be immature |
| Session core | Pure state machine (`event -> state + effects`), without I/O, with a single owner of the model state | Races and edge cases become testable without a microphone, sockets or real waits |
| IPC | Unix socket on macOS, named pipe on Windows; JSON lines; one connection per command | HTTP on localhost would expose the microphone to any process or web page |
| Public contract | The CLI. The protocol on the socket is private, with an integer version | The protocol can change without breaking consumers |
| Start at login | macOS: per-user LaunchAgent that launches `local-dict-ai-daemon` inside a minimal `.app` bundle. Windows: `HKCU\...\Run` key | A Windows Service runs in session 0 and does not see the microphone; on macOS the microphone permission goes to a signed bundle |
| Audio capture | `handy-recorder` behind an `AudioSource` trait; fallback to cpal + rubato | Detects lost device, stall and suspension and reads the permission state; it is young, to be confirmed in spike 2 |
| Segmentation | Silero VAD; a segment is closed by silence; a single length cap at 30 s | Parakeet, Whisper and Qwen3-ASR are not streaming models |
| Stop keyword | Search in the text of a single segment closed by silence | See "Stop rules" |
| Concurrency | One session at a time; the second fails immediately with exit 4 and the caller retries | One microphone, one model in memory |
| Models | Catalog embedded in the binary, explicit download, only one model loaded | No surprise download at the first `listen` |
| Idle unload | Yes, configurable, default 1 hour, 0 disables it | Costs one timer; the wake is the next `listen` |

## Answers to the open questions of the requirements

- **Idle duration:** configurable with `idle_unload_s`, default 1 hour, 0 disables it.
- **Keyword in the text:** removed by default together with the leftover punctuation; `--keep-keyword` keeps it.
- **Streaming or final only:** final text on stdout by default; with `--format jsonl` one event for each closed segment. No partials inside a segment: they are not required.
- **Languages:** Italian with English terms as the main test case. Default language `it` in the configuration for Whisper and Qwen3-ASR; Parakeet v3 detects it by itself and ignores the hint.

## Architecture

```
calling app -> local-dict-ai (CLI) -> local socket -> local-dict-ai-daemon (daemon)
                                                   |- AudioSource: microphone | scripted source
                                                   |- Vad + segmenter
                                                   |- Engine: transcribe-cpp | scripted engine
                                                   |- keyword matcher
                                                   |- model manager (catalog, download, idle unload)
```

### Listening session

- Capture starts immediately and the audio is buffered while the model loads. The microphone is open only during the session.
- Microphone: by default the system's default input device, read at the start of each session. Alternatively one chosen among those detected by the system:
  - `devices list` lists the id and name of each device and marks the default one, without opening the microphone or asking for permission, even with a session open; if the audio system does not answer within 10 seconds it gives exit 5, and meanwhile the other commands work;
  - `--device` and the `device` key in the configuration accept the id or, if none matches, the name, case-insensitively; `--device` wins;
  - an explicit `--device` that does not exist, or that disappears before the opening, gives exit 5 with the list of the available ones; a preferred device in the configuration that is not connected makes it fall back to the system default, with a warning on stderr. If it is connected but does not open, for example because another application holds it exclusively, it is an error also for the one in the configuration;
  - a name shared by several devices always gives exit 5 with the ids to choose from;
  - the list is read at every session that chooses a device: one connected after the daemon started is used without a restart;
  - the `ready` event reports the device actually used.
- Each session has an id, chosen by the caller with `--session-id` or generated. `stop` and `cancel` can specify it, so that a late `stop` does not close another application's session.
- The daemon sends each segment to the CLI as soon as it is ready, in `text` mode too. The CLI accumulates: if the daemon dies or the audio fails, the caller still receives the text dictated up to that point, with an error exit code.
- A fault with a session open (lost device, stall, suspension, engine error) closes the session. No recovery on another device is attempted.
- Session timeouts are counted in audio samples, not with the system clock: they behave the same way on both systems and in tests.
- Default duration cap of 5 minutes, configurable, active from M1.
- Only a segment with text is speech; the rest is noise. As long as there is none, `--no-speech-timeout` counts, from the start of capture; from then on `--silence-timeout` counts, from the end of the last speech, and noise does not restart it. The two are never active together.
- Several causes together:
  - a limit that expires with a segment open or still to be transcribed waits for that text: it may be the keyword, which wins over everything, or more speech, from which the silence starts again;
  - between the duration cap and one of the other two, the one that expires first counts; on a tie, the other one;
  - `stop` and an audio fault that arrive during the wait are the reported cause; `cancel` and the end of stdin discard the text at any moment.
- The unused model is unloaded after `idle_unload_s`, counted from the end of the last session, or of the load if it ends later, with a clock that includes suspensions. On wake the unload can be up to 10 seconds late.
- If the caller does not read the output, the daemon cancels the session after a write timeout instead of blocking the capture.

### Segments

- Closing by silence: threshold set by spike 3 (estimate 500–700 ms), with a minimum of 400 ms in the configuration and 300 ms of pre-roll.
- Cap at 30 s: cut at the point of minimum VAD probability within the last 5 s (on a tie, the most recent), without overlap.
- Each segment is decoded on its own. No context prepended: it would duplicate the text, and Whisper and Qwen3-ASR have no token timestamps to trim it.
- Segments are joined with a space; the punctuation stays the model's.

### Stop rules

- The keyword counts only if it is entirely at the tail of a single segment closed by silence. A cut at 30 s never stops listening.
- The matcher keeps no state from one segment to the next. The keyword is removed before the segment is emitted, so the concatenated segments are always equal to the final text.
- Normalization: NFKC, lowercase, diacritics removed, punctuation and apostrophes replaced by a space, spaces compacted. Exact match on word boundaries.
- A keyword that is empty after normalization is a usage error.
- Known limits, to be documented:
  - a hesitation inside the keyword longer than the silence threshold ("fine", pause, "dettatura") does not stop, and the two words remain in the text;
  - a keyword straddling the 30 s cut does not stop;
  - the vocabulary can change how the model hears the keyword: with `--vocabulary documentazione` Qwen3-ASR writes "fine dittatura" and does not stop (synthetic voice, Metal). To be measured in spike 3.
- Passing the keywords to the model as preferred vocabulary (`RunOptions::vocabulary`) is off by default: it can make the model "hear" the keyword where it is not there. It is enabled per model family only if spike 3 justifies it.

### Startup, single instance and security

- macOS: socket directory 0700, checked at every startup (owner, not a symlink), `bind` with umask 077. If the socket file exists, the daemon tries to connect and removes it only if nobody answers.
- Windows: pipe created with `FILE_FLAG_FIRST_PIPE_INSTANCE` and `PIPE_REJECT_REMOTE_CLIENTS`, DACL for the user only, always one instance listening.
- Startup from the CLI: on macOS only through `launchctl kickstart`, never by fork, otherwise the microphone permission ends up attributed to the terminal. On Windows a detached process, without inherited handles, outside the caller's job when possible; the CLI retries the connection with increasing waits, for at most 20 seconds.
  - `listen`, `devices list` and `models` start it, unless `--no-start`; `status`, `stop` and `cancel` never do.
  - On macOS they start only the installed job: without installation exit 3 with the command to run. With `LOCAL_DICT_AI_HOME` set exit 3, because the installed daemon would use another directory.
  - If the daemon closes immediately, exit 3 with the reason, read from the log, and the path of the log.
  - If several CLIs start it at once only one remains, and they all use it.
- Microphone permission: if the state is "not determined yet", `listen` exits with 5 and refers to `doctor`. The prompt is triggered by `doctor`, never in the name of the terminal: it makes launchd start the program of the installed bundle, as a job of its own, which asks and nothing else. The process that asks may not see the answer, and neither may the daemon: `doctor` reads it from new processes, started the same way, and if it is a yes restarts the daemon.
- Update: the build script stops the daemon, replaces the files by rename and restarts it. On macOS it removes the job from launchd and reloads it: after a login launchd remembers the program's signature and rejects the new one. `service restart` goes through launchctl or the PID, not through the protocol, so that it also works against an old daemon.
- Shutdown on macOS: the CLI asks launchd to send SIGTERM, waits 5 seconds for the process to end, then SIGKILL. The job stays loaded.
- Shutdown on Windows: the CLI writes on the pipe a fixed line, outside the protocol and the same in every version, and waits 5 seconds for the process to end; then it terminates it. The PID is given by the system, which knows who created the pipe, not by a file; before asking or terminating, it checks that it is a `local-dict-ai-daemon.exe` of this user.

### Privacy and paths

- Audio lives only in memory and is freed at the end of the session. No temporary files, no history. Logs do not contain the transcribed text, unless debug level is enabled by hand, nor ever the vocabulary terms.
- Models, `config.toml` and logs under `~/Library/Application Support/local-dict-ai/` and `~/Library/Logs/local-dict-ai/` on macOS, `%LOCALAPPDATA%\local-dict-ai\` and `%APPDATA%\local-dict-ai\` on Windows. The root can be moved with `LOCAL_DICT_AI_HOME`.

## CLI contract

```
local-dict-ai listen [--stop-keyword <text>]...   repeatable
                     [--session-id <id>]
                     [--model <id|path.gguf>] [--language <code>]
                     [--vocabulary <term>]...   repeatable
                     [--timeout <s>] [--no-speech-timeout <s>] [--silence-timeout <s>]
                     [--format text|jsonl] [--keep-keyword] [--device <id|name>]
                     [--cancel-on-stdin-eof] [--no-start]
local-dict-ai stop   [--session <id>]
local-dict-ai cancel [--session <id>]
local-dict-ai status
local-dict-ai devices list [--no-start]
local-dict-ai models list | pull <id> | rm <id> | default <id>  [--no-start]
local-dict-ai service install | uninstall | start | stop | restart
local-dict-ai config path
local-dict-ai logs path
local-dict-ai doctor [--format text|json]
local-dict-ai update [--check] [--format text|json]
```

- `stop` closes the session and makes the text be returned to the caller of `listen`; `cancel` discards it.
- `service`: every command can be repeated; `start` with the daemon running and `stop` with the daemon stopped give exit 0. `install` registers the daemon next to `local-dict-ai` for start at login and starts it if it is not already running; `uninstall` stops it and leaves programs, configuration, models and logs. A failed stop or registration gives 70.
  - If there is no model to dictate with, `install` says on stderr how to download it. To someone who has never chosen one it suggests Parakeet v3, like `doctor` and `listen`; it downloads nothing by itself.
  - Windows: `install` writes the path of `local-dict-ai-daemon.exe` to the registry.
  - macOS: `install` writes the LaunchAgent, and if it changed reloads it, restarting the daemon. Outside an `.app` bundle it exits with 2 and refers to `scripts/macos/bundle.sh install`. `start` and `restart` without installation give 3. With `LOCAL_DICT_AI_HOME` set all commands exit with 2.
- `--timeout` is the maximum duration; `--no-speech-timeout` closes if nobody starts speaking; `--silence-timeout` closes, with the text, after N seconds of silence following the speech, and never before the pause that closes a segment.
- `--cancel-on-stdin-eof` cancels the session (exit 130) at the end of stdin, hence also if the caller goes down: the caller keeps the pipe open as long as it needs the text. The data received is discarded. A stdin already closed, empty or absent cancels immediately. Without the option stdin is not read.
- `--language` wins over `language` in the configuration. A language that the model does not support gives exit 6 without unloading it from memory; Parakeet ignores it. The check can only be done with the model loaded, so `ready` can precede the error.
- `--vocabulary` passes the model the technical terms to prefer; it adds to `vocabulary` in the configuration, with the command-line terms first. At most 100 terms in total, of 50 characters, without `<`, `>`, `[`, `]`, which in the models delimit control tokens: otherwise exit 2. A model that does not support it ignores it and says so on stderr; those in the catalog all support it.
- `gpu` in the configuration: absent, automatic choice with fallback to CPU; `"off"`, CPU; otherwise the name of the GPU, and if it does not exist exit 6 with the list of the available ones.
- `devices list` writes one line per device, with the name, the id and `*` next to the default; with `--format json` an array of `{"id", "name", "default"}` objects, empty if there is no microphone.
- `config path` and `logs path` write the path of the file, even if it does not exist yet, without contacting the daemon.
- Query commands (`status`, `devices list`, `models list`, `doctor`, progress of `pull`) accept `--format json`. That of `pull` is one object per line on stdout; in text format the progress goes to stderr.
- `--model` and `model` in the configuration: a value equal to a catalog id is an id, any other value is a path. A model not downloaded gives exit 6 with the `pull` command to run: no command downloads by itself.
- `models pull` resumes an interrupted download and verifies a model already present. Ctrl+C or closing the connection cancels it; a client that does not read the progress does not.
- `models rm` removes the model from memory, if needed, then from disk. It is busy if the current session uses it or if another command on the same model is in progress; if a load is in progress, it waits for it to end.
- `models default` accepts only a downloaded model, changes only the `model` key of `config.toml` and takes effect from the next session, without a restart.
- `doctor` checks, in this order: versions, daemon, start at login, configuration, microphone permission, microphone, default model, GPU, paths. Each item is `ok`, `warning`, `problem` or `unknown`, with the remedy, and none hides another: what the daemon does not say, because it is stopped, hung or of another version, is said by `local-dict-ai-daemon --examine`, run for the occasion. It does not open the microphone, does not load models, does not start or restart the daemon, except after the microphone consent, and it always ends.
  - Exit code: the one `listen` would give for the first `problem`; without problems, that of the first `unknown` item that could prevent dictating; otherwise 0, even with `warning`. A stopped daemon that `listen` can start is a `warning`.
  - `--format json` writes an object `{"checks": [{"check", "status", "message", "remedy", "error_kind"}], "paths": {"configuration", "models", "log"}}`, with each item only once and in the order stated. `message` and `remedy` are for people and can change. The shape is documented in `crates/ldict-proto/src/doctor.rs`.
  - On macOS the permission is asked only in text format and with stdin, stdout and stderr on a terminal; otherwise `doctor` says how to do it. Neither dictated text nor vocabulary terms ever appear.
- `update` installs the latest release on GitHub, if its version is greater, and restarts the daemon; `--check` only says whether there is one. It is the only command that looks for updates, and only when it is run. `docs/release.md`.
  - It refuses with 4 during a dictation. A release that cannot be reached or used gives 6, without changing anything. If the new daemon does not answer the previous programs come back, and it is 70.
  - macOS: only from the installed bundle, otherwise the errors of `service`. It signs with the local certificate, so the microphone permission stays.
  - `--format json`: progress lines like `pull`, then `{"state", "installed", "latest"}`, with `state` `up_to_date`, `available` or `updated`.
- `status` shows id, client PID and age of the current session, and the device the model is loaded on (`model_device`).
- The output is always UTF-8 without BOM, whatever the console's code page.

Events of `listen --format jsonl`:

| Event | When | Main fields |
|---|---|---|
| `model_ready` | Model loaded | |
| `ready` | First audio block received: from here on speech is captured | `session_id`, `device` |
| `segment` | Segment closed and transcribed | `text`, `close_reason` (`silence`, `forced`), `gap_ms` |
| `end` | End of session | `text` (authoritative), `stop_reason`, `keyword`, `error_kind` |

`stop_reason`: `keyword`, `stop`, `silence`, `no_speech`, `timeout`, `error`.

| Exit code | Meaning | Text on stdout |
|---|---|---|
| 0 | Session or command completed | Yes (empty only if just the keyword was spoken) |
| 1 | No text: final text empty and stop not due to a keyword | No |
| 2 | Wrong usage, unknown model id, vocabulary over the limits, invalid `config.toml` | No |
| 3 | Daemon unreachable or shutting down, or protocol not aligned: nothing was started, one can retry | No |
| 4 | Busy: another session in progress, model in use or another command on the same model | No |
| 5 | Microphone denied, not yet authorized, absent or ambiguous, or list of microphones unavailable | No |
| 6 | Model unavailable (not downloaded or not loadable, unsupported language, nonexistent GPU), or failed download, of a release too | No |
| 7 | Truncated at the maximum duration | Yes, partial |
| 8 | Audio fault with a session open | Yes, partial |
| 9 | `stop` or `cancel` without a matching session | No |
| 70 | Internal error, including the daemon dying or closing with a session open or during a command | Yes, partial |
| 130 | Cancelled | No |

## Models

Sizes and WER come from the transcribe.cpp v0.6.0 model cards, rechecked by the reviewer. GGUF weights on `huggingface.co/handy-computer`.

| Model | Size (Q8_0) | License | Italian WER (FLEURS) |
|---|---|---|---|
| Parakeet TDT 0.6b v3 | 740 MB | CC-BY-4.0 | 3.02% |
| Whisper Small | 270 MB | Apache-2.0 | 7.97% |
| Whisper Large v3 Turbo | 886 MB | MIT | 2.77% |
| Qwen3-ASR 1.7B | 2.19 GB | Apache-2.0 | 2.68% |

- Catalog: id, URL with a fixed commit, size, SHA-256, license, languages, minimum backend. One quantization per model.
- The VAD model (Silero v6.2, 1 MB) is a separate GGUF: it travels inside the binary and is extracted at first startup.
- Download performed by the daemon with progress, resume, `.part` file, atomic rename, hash verification and a single writer per id.
- `models rm` first unloads the model from memory. Relative `--model` paths are made absolute by the CLI.

## Milestones

### M0: three spikes

1. **Microphone permission on macOS.** Minimal daemon in a signed `.app` bundle, launched by LaunchAgent and woken from Terminal and from another app. A long-lived self-signed certificate is tried, then an Apple Development certificate from a free Apple ID.
   - Passed if the permission is attributed to the bundle (`launchctl procinfo`) and survives a reboot and a new build.
   - Plan B if no certificate makes it persist: the permission is granted again with `doctor` after every build.
   - The spike's bundle and LaunchAgent remain the way to run the daemon on macOS from M1 on.
2. **Runtime and capture.**
   - Build with Metal on Mac; on PC-HOME CPU build, Vulkan (Vulkan SDK version pinned; today [#343](https://github.com/handy-computer/transcribe.cpp/issues/343) breaks the clean build) and CUDA, documented only for Linux but [reported working on Windows](https://github.com/handy-computer/transcribe.cpp/issues/241).
   - Measurements on the four models: time between `listen` and `ready` with a warm and a cold model, decoding time, cold load, cancellation latency, memory over 200 load, transcribe, unload cycles, GPU after suspension, GPU choice if integrated graphics is also present.
   - Capture with `handy-recorder`, unplugging the device and suspending the machine with a session open.
   - Produces: GPU backend for Windows and `transcribe-cpp` version to pin.
   - Outcome on Windows: Vulkan (SDK 1.4.350.0) and `transcribe-cpp` 0.6.0. The model file must be read sequentially before loading; the very first decode on Vulkan lasts 9-18 s and must be done when a model is installed or changed; Parakeet and Qwen3-ASR do not stop in the middle of a decode.
3. **Quality and stop in Italian.** Corpus described in `TEST-PLAN.md`: about 20–30 minutes of real dictation in passages of 15–20 seconds, kept as a regression corpus.
   - Produces: default model, silence threshold chosen together with the stop latency, need for a blocklist for Whisper's hallucinations, minimum speech duration, boosting on or off per model family.
   - The criteria are written as "x errors out of n real recordings", not as percentages.

### M1: vertical slice on both systems

- Pure state core with all the test seams.
- `listen` with stop on keyword, session id, `--timeout` and `--no-speech-timeout`, final text and `jsonl` events.
- `stop`, `cancel`, `status`; refusal if busy.
- Faults with a session open with partial text and the related exit codes.
- Single instance, orphan socket, socket permissions, embedded VAD, UTF-8 output.
- macOS: daemon in the bundle with LaunchAgent. Windows: CPU with Parakeet v3.
- Microphone: only the system default.
- Model loaded from a manually downloaded GGUF.

Done when: CI green on both systems; mutation testing criterion met on the pure modules; real-model suite above the spike 3 thresholds with Parakeet on Mac and PC-HOME; items 1, 4 and 5 of the manual checklist.

### M2: models and GPU

Catalog, `models list|pull|rm|default`, file life cycle, the four models, GPU on Windows with the backend chosen in spike 2, GPU device selection in the configuration, `--vocabulary`, default language.

### M3: service

`service install|uninstall|start|stop|restart`, start at login, automatic start from the CLI, `doctor`, microphone choice (`devices list`, `--device`, preferred device in the configuration), `--format json` on the query commands, protocol version, updating the binaries with the daemon running.

### M4: refinements

Idle unload, `--silence-timeout`, `--cancel-on-stdin-eof`.

### M5: delivery on own machines

Build script that produces the signed `.app` bundle and the Windows zip, documentation page for calling applications, manual checklist repeated on the delivered binaries.

## Risks

| Risk | Verification |
|---|---|
| macOS microphone permission not persistent without a stable signing identity | Spike 1. That a self-signed certificate is enough is an unverified assumption |
| transcribe.cpp is eight months old, is 0.x, has de facto a single maintainer and the clean Vulkan build is broken today | Spike 2; pinned version; `Engine` trait; M1 on Windows on CPU |
| False stops when the keyword really does close a dictated sentence; missed stops on short keywords or with hesitation | Spike 3; recommend two-word keywords in the spoken language, for example "fine dettatura" |
| Whisper inventing text on short noises (cough, keyboard) | Spike 3 on noise clips; blocklist and minimum speech duration |
| Quality on Italian with English terms | Spike 3; `--vocabulary` |
| Weights hosted by a single Hugging Face organization | Pinned hashes and commits; archive copy of the four GGUFs |

## Points still open

- Audio capture: `handy-recorder` 0.1.2 adopted with reservations (`docs/spikes/02-windows-runtime.md`); the test with a physical microphone is missing, the fallback remains cpal + rubato.
- Default model: Parakeet v3 as per requirements, unless spike 3 says otherwise.
