# Local Dict AI on macOS

The daemon runs inside `~/Applications/LocalDictAI.app`, started by launchd at login and, if it is not running, by the first command that needs it. Only this way does the microphone permission belong to Local Dict AI and not to the terminal. The bundle is signed with a certificate created on the spot, which stays the same from one build to the next: macOS recognising Local Dict AI after an update depends on it.

You need macOS 14.2 or later, the Command Line Tools, Rust and CMake (`brew install cmake`). No `sudo`.

## First dictation

From the repo root, in Terminal:

1. **Install.** macOS may notify that a background item has been added: leave it enabled.

   ```sh
   scripts/macos/bundle.sh install
   ```

2. **Grant permission.** The macOS request appears in the name of Local Dict AI: accept it within two minutes.

   ```sh
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai doctor
   ```

   Expected, on the `permission` line: `authorized`. The model is still missing, see step 3. If the request names another app, refuse it and stop.

3. **Download the model** (740 MB) and make it the default: it is Parakeet v3, the one the installation suggests. If the download is interrupted, the same command resumes it. No restart is needed.

   ```sh
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai models pull parakeet-tdt-0.6b-v3
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai models default parakeet-tdt-0.6b-v3
   ```

   The other models are in `local-dict-ai models list`. A GGUF downloaded by hand is specified with its absolute path on the `model` line of `~/Library/Application Support/local-dict-ai/config.toml`, followed by `local-dict-ai service restart`.

4. **Dictate**, closing with the keyword and a pause.

   ```sh
   ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai listen --stop-keyword "end dictation"
   ```

   The text comes out on stdout. With `--format jsonl` the `ready` event says from when the microphone is listening and which device it uses: it is the system default input device, unless you [choose another one](windows.md#choosing-the-microphone).

Microphone, language, vocabulary and GPU are configured as in [windows.md](windows.md#configuration), in the `config.toml` of step 3.

To type just `local-dict-ai`: `ln -s ~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai` into a directory in the `PATH`.

## Usage

`listen`, `devices list` and `models` start the daemon if it is not running, unless `--no-start`; `status`, `stop` and `cancel` do not.

| Command | What it does |
|---|---|
| `local-dict-ai service install` | Registers the daemon of the bundle that contains `local-dict-ai` to start at login, and starts it. It can be repeated, for example after moving the bundle |
| `local-dict-ai service uninstall` | Removes the start at login and stops the daemon. Bundle, configuration, models and logs remain |
| `local-dict-ai service start`, `stop`, `restart` | Starts, stops, restarts. `restart` is needed after a change to `config.toml` |

`local-dict-ai doctor` says what prevents dictation and how to fix it: versions, daemon, start at login, configuration, permission, microphone, model, GPU and file paths. It changes nothing, except asking for the microphone permission if macOS has not done so yet; with `--format json`, or without a terminal, it does not even ask for that. It gives exit 0 if dictation is possible, otherwise the code that `listen` would give.

- `stop` closes a dictation in progress, returning the text up to that point. If the daemon does not react within 5 seconds it is terminated.
- A stopped daemon starts again at the first command that needs it, or at login: to prevent this, `uninstall`.
- With `LOCAL_DICT_AI_HOME` set, these commands refuse and no other one starts the daemon: the installed one would use another directory.

### Updating

Without sources or compiler, from the latest [release](release.md):

```sh
local-dict-ai update --check   # only says whether there is a newer one
local-dict-ai update
```

The microphone permission remains. If the new version does not start, the previous one comes back by itself. During a dictation it refuses, with exit 4.

The first installation can also start from a release, without Rust or CMake. It must be downloaded with `curl`: macOS blocks non-notarised programs downloaded from the browser. Then continue from step 2 of the first dictation.

```sh
cd "$(mktemp -d)"
curl -fLO https://github.com/BizzottoClaudio/LOCAL-DICT-AI/releases/latest/download/local-dict-ai-macos-aarch64.zip
unzip -q local-dict-ai-macos-aarch64.zip
./bundle.sh install
```

### Script

The rest is done by the repo's script, or by the one in a release package:

| `scripts/macos/bundle.sh` command | What it does |
|---|---|
| `update` | Rebuilds, replaces the bundle and restarts the daemon; if it does not answer, puts the previous bundle back. Interrupts any dictation in progress |
| `restart` | Like `local-dict-ai service restart` |
| `authorize` | Like `local-dict-ai doctor`: asks for the permission, if macOS has not done so yet |
| `permission` | Like `local-dict-ai doctor`, without asking for the permission |
| `uninstall` | Removes everything except configuration, models and certificate |
| `purge` | Removes the certificate too: the next build will be a different app for macOS and will have to request the permission |

To also erase the microphone decision, `tccutil reset Microphone local.local-dict-ai.daemon` **before** `uninstall`.

## If something goes wrong

First of all `local-dict-ai doctor`.

| Symptom | Remedy |
|---|---|
| `update`: `there is no release` | No release has been published yet |
| `update`: `the new version does not start` | The reason is in the same message. If it is `config.toml`, fix it and repeat; the previous version is already back in place |
| Exit 3, `the daemon is not running` | `status`, `stop`, `cancel` and `--no-start` do not start the daemon: `local-dict-ai service start` |
| Exit 3, `the daemon is not installed` | Run the command given in the message |
| Exit 3, `the daemon ended at once` | The message says the reason, for example an error in `config.toml`, and where the log is. Without a reason, also look at `launchd.log` in the same folder |
| Exit 3, `OS_REASON_CODESIGNING` | The program was replaced without reloading the job: `local-dict-ai service install` |
| Exit 3, `launchd does not start the daemon` | The program was missing or could not be executed and launchd is waiting to retry: `local-dict-ai service install` |
| Exit 3, `the peer speaks protocol version` | The daemon of another version is running: `local-dict-ai service restart` |
| `service install`: `launchd refuses …` | Check that Local Dict AI is enabled in System Settings, General, Login Items & Extensions |
| Exit 5, access not yet authorised | `local-dict-ai doctor` in a terminal, and accept the request |
| Exit 5 even though the permission has already been granted | The daemon started before the consent: `local-dict-ai service restart` |
| Exit 5, access denied | System Settings, Privacy & Security, Microphone, Local Dict AI |
| Exit 5, non-existent microphone or ambiguous name | The message lists the connected ones, like `local-dict-ai devices list`: fix `--device`, or `device` in `config.toml` |
| Exit 6 | `local-dict-ai models list`: the default model, marked with `*`, must be downloaded. If it is a path, check it in `config.toml`. The message may also say that the model does not support the language, or that the GPU in `config.toml` does not exist |
| Exit 8 | Microphone unplugged, reconfigured or Mac put to sleep during dictation. Start again with a new `listen` |
| `listen` hears nothing | Check in `ready` which microphone is in use, the input device and the level in the Sound settings |

## Service tests

To be done on the real installation; `local-dict-ai` is `~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai`.

1. **Update** of an existing installation: `scripts/macos/bundle.sh update`. Expected: `updated`. Then `local-dict-ai doctor`: `permission` is `authorized`, with no new requests. A dictation must work. Repeat it as the first update after a login: only then does launchd check the signature.
2. **Login.** Log out and back in without running any `local-dict-ai` command. After a minute `local-dict-ai status` must give exit 0 and `local-dict-ai listen --no-start --stop-keyword "end dictation"` must work, microphone included. Repeat after a restart of the Mac.
3. **Killed daemon.** `pkill -9 -f '/Contents/MacOS/local-dict-ai-daemon$'`, then `local-dict-ai status`: exit 3. Then `local-dict-ai listen --stop-keyword "end dictation"`: it restarts by itself, with the Local Dict AI permission and no request in the name of the terminal. Repeat from another application.
4. **Shutdown.** `local-dict-ai service stop` during a dictation: `listen` prints the dictated text and exits with 70.
5. **Uninstallation.** `local-dict-ai service uninstall`, log out and back in: `local-dict-ai status` gives exit 3 and `local-dict-ai listen` says how to install. `local-dict-ai service install` puts everything back as it was.
6. **Update from a release.** `local-dict-ai update`, also as the first command after a login. Expected: `updated to local-dict-ai …`, no warning about the certificate, and a dictation that works without new requests.
7. **Diagnosis.** `local-dict-ai doctor`: exit 0 and no `PROBLEM`, with the expected microphone and GPU. Repeat with the daemon stopped (`local-dict-ai service stop`): `daemon` is `warning` and the daemon stays stopped.

## Development

- `cargo run -p local-dict-ai-daemon --features microphone` works, but the microphone is attributed to the terminal: the log points it out. With a different `LOCAL_DICT_AI_HOME` it does not interfere with the installed daemon.
- The service tests load `local.local-dict-ai.test.…` jobs into launchd, with a temporary bundle and `HOME` in `/private/tmp`, and remove them even if they fail; the name comes from the `LOCAL_DICT_AI_LAUNCHD_LABEL` variable, which serves only this purpose. They do not touch the installed daemon. They are excluded by default and run only in CI, never on a Mac in use.
- Tests on a fake microphone: `cargo test -p ldict-engine --features fake-microphone`.
- Test on the real microphone, which does not keep the audio and declares itself `SKIPPED` if the device or permission is missing: `cargo test -p ldict-engine --features microphone --test microphone -- --ignored`. It uses the terminal's permission. With `lists_the_devices` at the end it only asks for the list of devices, without opening any.
