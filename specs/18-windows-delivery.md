# 18: Windows delivery and page for applications

Part of M5 that does not depend on `doctor`. Ownership: `scripts/windows/`, `docs/`, `TEST-PLAN.md`, and the two flaky tests below. Out of scope: `ldict service` and autostart (spec 16), `doctor`, `scripts/macos/`.

## To do

- `scripts/windows/build.ps1`, the equivalent of `bundle.sh`, without administrator rights:
  - `build`: compiles `ldict.exe` and `ldictd.exe` in release with the features of `docs/windows.md` (Vulkan and microphone) and produces a zip with the two executables, version and commit. Clear error if a prerequisite is missing.
  - `install` and `update`: copy the two files into a stable folder outside the repo (`%LOCALAPPDATA%\Programs\ldict`), so that a cleanup of `target` does not remove the program; stop the daemon, replace by rename, restart. If the new copy does not respond they say so and the way to go back remains. Repeatable, even with the daemon running. Registration at startup is done only by `ldict service install`.
  - `uninstall`: removes registration and executables; configuration, models and logs remain.
  - Destination and data folders replaceable, for tests.
- `docs/integration.md`, for those who call `ldict` from an application on macOS or Windows: minimal example, `text` versus `jsonl` with the events, exit codes and what to do for each, `stop` and `cancel` with `--session`, end by silence, `--cancel-on-stdin-eof` and inherited pipes, UTF-8, microphone contention (exit 4). Short examples in Node and in Python, actually run against the scripted daemon. Nothing that is not true in the code.
- Flaky tests: `session_cancelled_before_the_opening…` and `commands_on_the_models…` rely on the order of two connections; fix them like the one in spec 17.

## Done when

Checks of `specs/README.md` green and CI green. `build` actually tried on PC-HOME; `install`, `update` and `uninstall` tried with temporary folders, without registry. The user's steps to move from the current installation to the new one are in `docs/windows.md`.
