# 20: rename to `local-dict-ai`

Rename integrated in `main` and both installations switched over; dictation works on the Mac, the other user's tests remain. On both systems, Mac and PC-HOME. Depends on 19. Ownership: the whole repo except `spikes/`, `docs/spikes/` and specs 01-19, which are history and stay as they are.

Reviewed by an adversarial agent on 29/12/2026.

## Assumptions

- The user accepted the proposed scope with a generic "ok": **everything that is visible** is renamed (commands, folders, bundle, labels, registry, pipe, socket, environment variables, scripts, documents, messages). The internal names of the library crates remain unchanged: `ldict-core`, `ldict-engine`, `ldict-ipc`, `ldict-models`, `ldict-proto`, and therefore their modules and the `use ldict_…`.
- **No compatibility with the old names.** The only existing installation is the user's, on their two machines. Code and scripts know only the new names: no automatic migration, no old variables recognized, no warnings about old installations. The switchover of the two installations is a manual procedure, done once (see below).
- The private protocol and the exit codes do not change. The daemon's address changes, so a new CLI does not see an old daemon: for this reason the old installation is removed before installing the new one.

## Names

| Thing | Today | After |
|---|---|---|
| CLI | `ldict`, `ldict.exe` | `local-dict-ai`, `local-dict-ai.exe` |
| Daemon | `ldictd`, `ldictd.exe` | `local-dict-ai-daemon`, `local-dict-ai-daemon.exe` |
| Cargo packages of the executables | `crates/ldict`, `crates/ldictd` | `crates/local-dict-ai`, `crates/local-dict-ai-daemon` |
| Displayed name (microphone request, Settings, messages) | LDict | Local Dict AI |
| Data folder (`paths::APP`) | `ldict` | `local-dict-ai` |
| Daemon log | `ldictd.log` | `daemon.log` |
| Socket and lock | `<data>/run/ldictd.sock`, `ldictd.lock` | `<data>/run/daemon.sock`, `daemon.lock` |
| Environment variables | `LDICT_…` | `LOCAL_DICT_AI_…`, all of them, including those used only by tests |

macOS:

| Thing | Today | After |
|---|---|---|
| Bundle | `~/Applications/LDict.app` | `~/Applications/LocalDictAI.app` |
| `CFBundleName`, `CFBundleDisplayName` | `LDict`, absent | `Local Dict AI` |
| launchd label and `CFBundleIdentifier` | `local.ldict.daemon` | `local.local-dict-ai.daemon` |
| Identifier of the signed CLI | `local.ldict.daemon.cli` | `local.local-dict-ai.daemon.cli` |
| Data and `config.toml` | `~/Library/Application Support/ldict` | `~/Library/Application Support/local-dict-ai` |
| Log | `~/Library/Logs/ldict` | `~/Library/Logs/local-dict-ai` |
| Certificate | `…/ldict-signing`, CN `LDict Signing` | `…/local-dict-ai-signing`, CN `Local Dict AI Signing` |
| Test jobs | `local.ldict.test.…` | `local.local-dict-ai.test.…` |

Windows:

| Thing | Today | After |
|---|---|---|
| Programs | `%LOCALAPPDATA%\Programs\ldict` | `%LOCALAPPDATA%\Programs\local-dict-ai` |
| Data, models, log | `%LOCALAPPDATA%\ldict` | `%LOCALAPPDATA%\local-dict-ai` |
| `config.toml` | `%APPDATA%\ldict\config.toml` | `%APPDATA%\local-dict-ai\config.toml` |
| Value in `HKCU\…\Run` | `ldict` | `local-dict-ai` |
| Test values | `ldict-test-…` | `local-dict-ai-test-…` |
| Named pipe | `\\.\pipe\ldictd-<hash>` | `\\.\pipe\local-dict-ai-<hash>` |
| Process verified before stopping it (`windows/stop.rs`) | `ldictd.exe` | `local-dict-ai-daemon.exe` |

## Length limits

Counts in UTF-8 bytes, rechecked by the reviewer.

- **Unix socket on macOS**: `sun_path` is 104 bytes including the final zero; here 103 is taken as the maximum.
  - `/Users/<user>/Library/Application Support/local-dict-ai/run/daemon.sock`: 65 + user, user names up to 38 bytes fit. With `local-dict-ai-daemon.sock` it would be 79 + user, only up to 24: for this reason the socket is called `daemon.sock`.
  - Service test (`service_macos.rs`): with the current prefix lengthened into `local-dict-ai è & ` it would reach 101 bytes, 2 from the limit. The prefix becomes `lda è & ` (91 bytes), which keeps the non-ASCII characters and the space.
  - A test computes the socket for a 38-byte user with `Paths::resolve` and `UnixTransport::new` and checks that it fits within 103.
- **Command in `HKCU\…\Run`**: `LONGEST_COMMAND` is 260 UTF-16 units; the command is 73 + user.
- **Windows paths** (`MAX_PATH`): the longest, the `.part` of Whisper Large, is 82 + user.
- **Named pipe**: 256 characters; the longest, with `-guard`, is 61.
- **Process name on macOS**: the kernel truncates it to 16 characters, `local-dict-ai-daemon` has 20. In `docs/macos.md` the "Killed daemon" test uses `pkill -9 -f '/Contents/MacOS/local-dict-ai-daemon$'` instead of `pkill -x`.
- `CFBundleName`: `Local Dict AI` has 13 characters, below the recommended 15.

## To do, in this order

Each step is a commit, with the checks of `specs/README.md` green.

1. **Names in a single place.** Constants in `ldict-proto`, on which all those that write messages with the name depend (`ldict-engine` included): name of the CLI, of the daemon, displayed name. Label and Run value as a single constant in the service modules. Messages and remedies (`run \`ldict models pull …\``, "allow LDict") take the name from there. No change in behavior.
2. **Rename** of the code, the tests and the expected data (`installed.plist`; the pipe hash in `windows/tests.rs` changes because the data folder changes, not the algorithm), the scripts (`bundle.sh`, `build.ps1`) and `ci.yml`.
   - If the packages are renamed, `-p`, `--features ldictd/…` and `CARGO_BIN_EXE_…` change too. `service.rs` looks for `] process <id>: ` in the log, so it does not depend on the log target.
   - In PowerShell a property with a hyphen goes in quotes: `$run.'local-dict-ai'`, otherwise it is a syntax error (`build.ps1`, `docs/windows.md`).
3. **launchd test guard.** `GUARDIAN` removes only the jobs `gui/[0-9]*/local.ldict.test.?*`. The prefix becomes a `macro_rules!` that returns the literal (`concat!` does not accept constants), used both for the label and in the guard's `case`, so they cannot diverge. A test verifies that the guard rejects `local.local-dict-ai.daemon`. These tests remain `#[ignore]` and run only in CI.
4. **Documents**: `PLAN.md` (remove "provisional names" and the open point "Final names"; CLI contract, paths, variables), `TEST-PLAN.md`, `docs/macos.md`, `docs/windows.md`, `docs/integration.md`, `specs/README.md`. In `docs/macos.md` the note on the service tests says they run only in CI, without explaining how to run them locally.
5. **Switchover of the user's installations**, see below.

## Switchover of the user's installations

Once only, by hand, on the two machines. Steps 1-2 are done **with the scripts of the old version**, before the `git pull` that brings the rename. If the pull is already done, use those of the previous commit from a separate worktree (`git worktree add ../ldict-old <commit>`, then `../ldict-old/scripts/…`). Copying the script alone is not enough: it derives the repo from its own location.

### Mac

1. Optional, to remove "LDict" from the microphone list: `tccutil reset Microphone local.ldict.daemon`. It must be done while the old bundle exists.
2. `scripts/macos/bundle.sh purge`. It removes the job with its label, the bundle, the socket, the logs and the old certificate, and leaves configuration and models. Close the applications that are dictating first.
3. `mv ~/Library/Application\ Support/ldict ~/Library/Application\ Support/local-dict-ai`
4. `git pull`, then `scripts/macos/bundle.sh install` and `scripts/macos/bundle.sh authorize`. The microphone permission must be given again, because it is tied to the bundle identifier. The new certificate is created by `install`.
5. Update the path in the calling applications, and possibly the link in the `PATH`: `~/Applications/LocalDictAI.app/Contents/MacOS/local-dict-ai`.

If the old `bundle.sh purge` is not available, the manual minimum is `launchctl bootout gui/$(id -u)/local.ldict.daemon`, **always with the label**: without it, it closes the session with all applications. Then delete `~/Library/LaunchAgents/local.ldict.daemon.plist` and `~/Applications/LDict.app`.

### PC-HOME

1. The daemon in use is the one compiled in the repo, not the one in `%LOCALAPPDATA%\Programs\ldict`. From the repo root: `target\release\ldict.exe service uninstall`. It stops the daemon and removes the Run value; data and configuration remain. `build.ps1 uninstall` is only for a copy installed with the script, which does not exist here.
2. `Rename-Item "$env:LOCALAPPDATA\ldict" local-dict-ai` and `Rename-Item "$env:APPDATA\ldict" local-dict-ai`.
3. `git pull`, then `scripts\windows\build.ps1 install` and, for start at login, `local-dict-ai.exe service install`. Defender might block the program with the new name (`os error 225`): `docs/windows.md` says how to allow it.
4. Update the path in the calling applications: `%LOCALAPPDATA%\Programs\local-dict-ai\local-dict-ai.exe`.

On both: `config.toml` remains valid, unless `model` contains an absolute path inside the old folder; `doctor` reports it as a missing model.

## Tests

- Today's tests with the new names, plus the socket length test and the guard test.
- Tests that load real jobs into launchd run only in CI, never on the user's Mac, as today.
- User tests, after the switchover:
  - Mac: microphone request in the name of Local Dict AI; dictation; reboot and permission still present; `bundle.sh update` without a new request; a calling application; checklist of `docs/macos.md`.
  - PC-HOME: start at login (sign out and back in); dictation; a calling application; checklist of `docs/windows.md`.
  - To check on the Mac: which name the microphone request, Privacy & Security and Login Items show, whether `Local Dict AI` or `LocalDictAI`, the file name. If the file name appears, it is possible to switch to `Local Dict AI.app`.

## Done when

Checks of `specs/README.md` green and CI green on the two systems. `git grep -n -E 'ldict|LDict|LDICT'` (case-sensitive, so `LocalDictAI` does not count) finds only the names of the library crates, `spikes/`, `docs/spikes/` and specs 01-19. Switchover and user tests done on the two machines.

## Choices made

The user asked to implement the plan as it was, so the recommended choices apply.

1. **Names**: those in the tables. If the file name, `LocalDictAI`, appears on the Mac, it is possible to switch to `Local Dict AI.app`.
2. **Cargo packages of the two executables**: renamed like the programs.
3. **Open work**: before the rename, the branch `t3/aggiornamento-tramite-release-github` entered with a merge, and the changes of `t3/scelta-e-cambio-del-modello`, which were not committed, with a commit. The `update` names (`local-dict-ai-release.json`, the zips, `LOCAL_DICT_AI_UPDATE_URL`) are therefore already the new ones. No release with the old names exists yet.

`docs/windows.md` no longer has the section on moving from `target\release` to the stable folder: it was only needed for the PC-HOME installation, which this spec takes care of.
