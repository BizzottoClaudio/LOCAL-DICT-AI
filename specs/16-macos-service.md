# 16: macOS service and autostart

Third part of M3, macOS only. Ownership: `ldict` (`service`, autostart), `ldict-ipc` only where needed, `scripts/macos/bundle.sh`, `docs/macos.md`, CI. Out of scope: `doctor`, protocol, behavior on Windows.

## To do

- `ldict service install | uninstall | start | stop | restart` on macOS, without `sudo`, with the same outcomes as Windows (`PLAN.md`, "CLI contract").
  - `install` writes the LaunchAgent for the bundle in which `ldict` is located, loads it and starts the daemon. Repeatable; updates the plist if it has changed. Outside a `.app` bundle it refuses with a message pointing to `scripts/macos/bundle.sh install`: a daemon started elsewhere would use another app's permission.
  - `uninstall` stops the daemon and removes only the LaunchAgent. Bundle, configuration, models and logs remain.
  - `stop` goes through launchd, not through the protocol, with bounded wait; if the daemon does not exit it is terminated. The job stays loaded. It also works with a daemon of a different protocol version.
  - `start` and `restart` without installation: clear error.
- Autostart as on Windows (`listen`, `devices list`, `models`; never `status`, `stop`, `cancel`; `--no-start`), only with `launchctl kickstart` of the installed job, never by fork. Not installed: exit 3 with the command to run. Daemon that closes immediately: exit 3 with reason and log path.
- With `LDICT_HOME` set the installed job would serve another directory: the CLI does not start it and says so.
- The logic shared with Windows (waiting, reason from the log) is shared, not copied.
- A single place that knows what the plist looks like: `bundle.sh` keeps building, signing, replacement and permission, and for the rest calls `ldict service`. Its commands and the produced plist do not change for those who have already installed: `update` must work on an installation made with the current version.

## Tests

- Level 2 on macOS with real launchd, a label different from the installed one, temporary bundle, `HOME` and `LDICT_HOME`: repeated installation, path with spaces, autostart, several CLIs together and a single daemon, `stop` of a blocked daemon and of one with a different protocol, daemon that closes immediately, `uninstall` that leaves the data, `LDICT_HOME`, EOF on the stdout pipe.
- No test leaves jobs in launchd, processes or files, not even if it fails. If running them disturbs whoever is using the Mac (background item notifications), they are `#[ignore]` and run in CI, like the Windows ones.

## Done when

Checks of `specs/README.md` green on macOS, CI green on the two systems, service tests repeated 50 times without failures in CI or on the Mac. `PLAN.md`, `TEST-PLAN.md` and `docs/macos.md` updated, with the steps of the user's tests: update of the installation, login, killed daemon that restarts at the next `listen`.
