# 15: Windows service and autostart

Second part of M3, Windows only. Ownership: `ldict`, `ldict-ipc` where the process needs it, `ldictd` for the bare minimum, `docs/windows.md`. The macOS service and `doctor` are later specs: on macOS and Linux `service` exits with 2 and on macOS points to `scripts/macos/bundle.sh`.

## To do

- `ldict service install | uninstall | start | stop | restart`, without administrator rights.
  - `install`: value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` with the absolute path, quoted, of `ldictd.exe` next to `ldict.exe`; then start. Repeatable, and updates the path if it has changed.
  - `uninstall`: stops the daemon and removes only its own value. Configuration, models and logs remain.
  - `stop`: orderly shutdown, with bounded wait; if the daemon does not respond, its PID is terminated, after verifying that it really is this user's `ldictd`. It must work even with a daemon of a different protocol version.
- Autostart: if no daemon responds, `listen`, `devices list` and `models` start it and retry with increasing wait and an overall limit. `status`, `stop` and `cancel` start nothing. `--no-start` disables it. If the daemon closes immediately, exit 3 with the reason and the log path.
- Detached process: no console, no inherited handles (whoever reads the CLI's stdout from a pipe must see EOF when the CLI exits), outside the caller's job when permitted; if it is not, it is started anyway.
- Several CLIs starting at once: a single daemon survives and all use it.
- `unsafe` only in `ldict-ipc/src/windows/sys.rs`, if needed; prefer safe libraries for the registry.

## Tests

- Level 2 on Windows, with a temporary `LDICT_HOME` and a registry value name different from the real one, which the tests always remove: `autostart_from_cli_in_job`, `stdout_pipe_reaches_eof_after_autostart`, `n_simultaneous_autostarts_one_daemon`, daemon that closes immediately, `stop` of a blocked daemon and of one with a different protocol, PID reused by another process, path with spaces, repeated `install`.
- No test leaves processes or registry values, not even if it fails.

## Done when

Checks of `specs/README.md` green on Windows, on-demand CI green on the three systems, level 2 repeated 50 times without failures. The real start at login is a user test: write its steps in `docs/windows.md`.
