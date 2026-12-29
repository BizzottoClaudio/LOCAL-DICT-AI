# Local Dict AI on Windows

Windows x64 with a GPU that has a Vulkan driver. The daemon is an ordinary user process: it is started by the first command that needs it and, if you install it, by login. No step asks for administrator rights, except installing missing requirements.

## Requirements

- Rust (`rustup`), Visual Studio Build Tools 2022 with "Desktop development with C++", which includes CMake.
- Vulkan SDK **1.4.350.0**, not a later version: it might not compile the transcribe.cpp shaders. This way only the files are copied, without touching the system:

  ```powershell
  winget install --id KhronosGroup.VulkanSDK -e -v 1.4.350.0 --override "--root C:\VulkanSDK\1.4.350.0 --accept-licenses --default-answer --confirm-command install copy_only=1"
  ```

## First dictation

In PowerShell, from the repo root:

1. **Build and install** (5-10 minutes the first time). The script puts the programs in `%LOCALAPPDATA%\Programs\local-dict-ai`, outside the repo, and starts the daemon. It opens no windows.

   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\windows\build.ps1 install
   $cli = "$env:LOCALAPPDATA\Programs\local-dict-ai\local-dict-ai.exe"
   & $cli status
   ```

   `$cli` is valid for this window; elsewhere write the full path.

2. **Start the daemon at every login.** This step is optional: `listen`, `devices list` and `models` start the daemon anyway if it is not running, unless `--no-start`.

   ```powershell
   & $cli service install
   ```

3. **Download the model** (740 MB) and make it the default: it is Parakeet v3, the one the installation suggests. If the download is interrupted, the same command resumes it. The other models are in `local-dict-ai models list`.

   ```powershell
   & $cli models pull parakeet-tdt-0.6b-v3
   & $cli models default parakeet-tdt-0.6b-v3
   ```

4. **Dictate**, closing with the keyword and a pause.

   ```powershell
   & $cli listen --stop-keyword "end dictation"
   ```

   The text comes out on stdout. The microphone is the system default input device, unless you [choose another one](#choosing-the-microphone). The very first dictation with each model, and the first one after a driver update, may make you wait 10-20 seconds for the text: the driver is compiling the shaders.

To use it from an application: [integration.md](integration.md).

## Updating and removing

Without sources or compiler, from the latest [release](release.md):

```powershell
& $cli update --check   # only says whether there is a newer one
& $cli update
```

If the new version does not start, the previous one comes back by itself. During a dictation it refuses, with exit 4.

The first installation can also start from a release, without the requirements above; the Microsoft Visual C++ Redistributable 2015-2022 x64 is needed, which is often already there. Then continue from step 2 of the first dictation.

```powershell
$programs = "$env:LOCALAPPDATA\Programs\local-dict-ai"
curl.exe -fLo "$env:TEMP\local-dict-ai.zip" https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases/latest/download/local-dict-ai-windows-x86_64.zip
Expand-Archive "$env:TEMP\local-dict-ai.zip" $programs
Remove-Item "$env:TEMP\local-dict-ai.zip", "$programs\version.txt"
$cli = "$programs\local-dict-ai.exe"
```

From sources: `powershell -ExecutionPolicy Bypass -File scripts\windows\build.ps1`, followed by:

| Command | Effect |
|---|---|
| `install`, `update` | Builds, stops the daemon, replaces the programs and restarts it. They can be repeated, even with the daemon running: a dictation in progress ends with the text dictated up to that point. `update` requires the programs to be there already |
| `rollback` | If the new copy does not answer the script says so, and the previous one stays next to it with the `.old` suffix: this command puts it back in place. When the new one answers, `.old` disappears |
| `uninstall` | Stops the daemon, removes the start at login, if it is that of this copy, and the programs. Configuration, models and logs remain |
| `build` | Only builds, and puts the two programs, with the licenses and with version and commit in `version.txt`, into a zip under `target\windows` |

The start at login is registered only by `local-dict-ai service install`: an update does not change it.

## Service

| Command | Effect |
|---|---|
| `local-dict-ai service install` | Registers `local-dict-ai-daemon.exe`, the one next to `local-dict-ai.exe`, to start at login, and starts it. It can be repeated |
| `local-dict-ai service uninstall` | Removes the start at login and stops the daemon. Configuration, models and logs remain |
| `local-dict-ai service start`, `stop`, `restart` | Starts, stops, restarts |

- It is not a Windows service, which would not see the microphone, but the `local-dict-ai` value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. If the daemon is disabled in Task Manager, Startup apps, `install` does not re-enable it: it must be re-enabled there.
- `stop` closes a session in progress, returning the text dictated up to that point. If the daemon does not react within 5 seconds it is terminated.
- After moving the programs: `service install` from the new location, then `service restart`.

### Testing the start at login

1. `local-dict-ai service install`, then `local-dict-ai status`: exit 0.
2. Log out and back in, without running any `local-dict-ai` command.
3. After a minute, `Get-Process local-dict-ai-daemon | Select-Object Id, Path, StartTime`: a single process, with the right path, started after the login. No window must have appeared.
4. `local-dict-ai listen --no-start --stop-keyword "end dictation"`: it must work, microphone included.
5. Repeat steps 2-4 after a restart of the PC.
6. `local-dict-ai service uninstall`, log out and back in: `local-dict-ai status` must give exit 3.

## Configuration

`%APPDATA%\local-dict-ai\config.toml`, everything optional. After a change: `local-dict-ai service restart`.

```toml
device = "Microphone (USB Audio)"             # name or id; without it, the system default
language = "it"                               # the default (Italian); Whisper and Qwen3-ASR; Parakeet detects it by itself
vocabulary = ["pull request", "Kubernetes"]   # terms to prefer, the most important first
gpu = "NVIDIA GeForce RTX 5070"               # "off" for the CPU; without it, the choice is automatic
idle_unload_s = 3600                          # seconds without dictations after which the model leaves memory; 0 = never
```

`--device`, `--language` and `--vocabulary` apply to a single dictation. The vocabulary helps Whisper and Qwen3-ASR, Parakeet little or not at all. `local-dict-ai status` says on which device the model is loaded, or that it is not loaded (`not loaded`): the next dictation reloads it, and meanwhile the audio is already being recorded.

## Ending a dictation

Besides the keyword and `local-dict-ai stop`:

| `listen` option | Effect |
|---|---|
| `--silence-timeout 3` | Closes, with the text, after 3 seconds of silence following speech |
| `--no-speech-timeout 10` | Closes if nobody speaks within 10 seconds |
| `--timeout 60` | Maximum duration, exit 7 if reached; without it, 5 minutes |
| `--cancel-on-stdin-eof` | Cancels, exit 130, when stdin is closed |

- With `--format jsonl` the reason is `stop_reason` in the `end` event: `silence`, `no_speech`, `timeout`.
- `--cancel-on-stdin-eof` is for applications that start `local-dict-ai`: they give it a pipe as stdin and keep it open, so if they crash the microphone closes. [How to do it](integration.md#if-the-application-crashes). With an empty stdin (`NUL`) the cancellation is immediate; in a console it is triggered by Ctrl+Z followed by Enter.

## Choosing the microphone

```powershell
& $cli devices list                      # name and id; * is the system default
& $cli listen --device "Microphone (USB Audio)" --stop-keyword "end dictation"
```

- The name must be written in full, case does not matter. If two microphones have the same name the id is needed.
- `--device` applies to a single dictation and requires that microphone: if it is missing, exit 5 with the list of the connected ones.
- `device` in `config.toml` is a preference: if the microphone is not connected the system default is used, with a warning on stderr. As soon as it is plugged back in it is used again, without restarting the daemon.
- With `--format jsonl` the `ready` event says which microphone is in use.

## If something goes wrong

First of all `local-dict-ai doctor`: it says what prevents dictation and how to fix it, without changing anything. It gives exit 0 if dictation is possible.

The logs are in `%LOCALAPPDATA%\local-dict-ai\logs`.

| Symptom | Remedy |
|---|---|
| Script: `there is no Vulkan SDK` | Install it as in the requirements, or set `VULKAN_SDK` if it is elsewhere |
| Script: `the C++ tools of Visual Studio are missing`, or CMake | Add "Desktop development with C++" with Visual Studio Installer |
| Script: `the daemon is running from the build directory` | A copy built in the repo is running: the message says how to stop it |
| Script: `the new copy … does not answer` | The reason is in the line above. If it is `config.toml`, fix it and repeat the command; otherwise `rollback` |
| `update`: `there is no release` | No release has been published yet |
| `update`: `the new version does not start` | The reason is in the same line. If it is `config.toml`, fix it and repeat; the previous version is already back in place |
| Exit 3, `the daemon is not running` | `status`, `stop`, `cancel` and `--no-start` do not start the daemon: `local-dict-ai service start` |
| Exit 3, `the daemon ended at once` | The message says the reason, for example an error in `config.toml`, and where the log is |
| Exit 3, `cannot start …` with `os error 225` | Microsoft Defender has blocked `local-dict-ai-daemon.exe`: the details are in Windows Security, Protection history. It happened during the service tests, with `Behavior:Win32/Persistence.A!ml`: the programs are not signed and they register to start at login. Whether to allow it is for whoever uses the PC to decide |
| Exit 3, `the peer speaks protocol version` | The daemon of another version is running: `local-dict-ai service restart` |
| `service stop`: `is not the daemon of this user` | Another program answers in place of the daemon and is not touched: the message says which one |
| Exit 5 | `local-dict-ai doctor` says which of these cases it is. Settings, Privacy & security, Microphone: allow access to desktop apps. Check that there is an input device. If the chosen microphone does not exist or its name is ambiguous, the message lists the connected ones |
| Exit 6 | The message says whether the model is not downloaded, whether it does not support the language or whether the GPU in `config.toml` does not exist, with the list of the available ones |
| Decodes taking seconds, `status` says `CPU` | The GPU is not usable or has no free memory: close whatever is occupying it, then `local-dict-ai service restart` |
| After many model changes the video memory is not freed | Up to about 1.2 GB stays with the process: `local-dict-ai service restart` |

## Development

- Building without the script: `cargo build --release --locked --features local-dict-ai-daemon/vulkan,local-dict-ai-daemon/microphone`, with `VULKAN_SDK` set and `cmake` in the `PATH`.
- Test installation, which does not touch the one in use: `$env:LOCAL_DICT_AI_HOME = "C:\test\data"` in the same window, then `build.ps1 install -Destination C:\test\programs`. Both are needed: without `LOCAL_DICT_AI_HOME` the script stops the daemon in use. `service install` and `service uninstall` must not be used, because there is only one value in the registry.
- List of microphones from the real system, without opening any: `cargo test -p ldict-engine --features microphone --test microphone -- --ignored lists_the_devices --nocapture`.
- The service tests write a `local-dict-ai-test-…` value in `HKCU\...\Run` and remove it; the name comes from the `LOCAL_DICT_AI_RUN_VALUE` variable, which serves only this purpose. They do not touch the installed service. They are excluded by default and run in CI; to run them: `cargo test -p local-dict-ai-daemon --features local-dict-ai-daemon/scripted --test blackbox service:: -- --ignored`. On your own PC they may trigger Defender, which then blocks `target\debug\local-dict-ai-daemon.exe` and makes the other tests fail too with `os error 225`.
- Without Vulkan: `--features local-dict-ai-daemon/transcribe-cpp`, CPU only. Without an engine, for the tests: `--features local-dict-ai-daemon/scripted`.
- Real models, with your own recording in Italian, a 16 kHz mono WAV, and next to it a `.txt` with the same name and the transcription. The last two words act as the keyword:

  ```powershell
  $env:LOCAL_DICT_AI_REAL_MODELS = "C:\models"; $env:LOCAL_DICT_AI_REAL_WAV = "C:\recordings\test.wav"
  cargo test -p local-dict-ai-daemon --features local-dict-ai-daemon/scripted,local-dict-ai-daemon/vulkan --test blackbox real_models -- --nocapture
  ```
