# 19: `ldict doctor`

Closes M3, on both systems. Ownership: `ldict`, `ldict-proto` and `ldictd` as far as the report needs, `scripts/macos/bundle.sh` (permission), `docs/macos.md`, `docs/windows.md`.

## To do

- `ldict doctor` checks, in this order, and for each item states outcome and remedy: CLI and daemon versions, daemon reachable, registered at startup and from the right path, valid configuration, microphone permission, microphone that would be used, default model present, GPU that would be used or CPU, paths of configuration, models and logs.
  - Items do not hide one another: with the daemon stopped or of another version, or with a wrong configuration, everything that can be known is still reported.
  - An item that cannot be checked is "unknown", not "ok".
  - It does not open the microphone, does not load models, does not start or restart the daemon, except for what follows about the permission. It always finishes, even if a part does not respond.
- Permission on macOS, if not yet decided: `doctor` makes the request appear in the name of LDict, never of the terminal, waits for the answer and restarts the daemon. Bear in mind that the process asking may not see the answer: a new process sees it (`cmd_authorize` in `bundle.sh`). Denied: it says where to change it. After this spec the logic lives in a single place and `bundle.sh authorize` calls it. With `--format json`, or without a terminal, `doctor` never triggers the request and says how to do it.
- Exit code: 0 if you can dictate, warnings included; otherwise the one `listen` would give for the first problem. To be written in `PLAN.md`.
- `--format json`: an object with the items, stable and documented, suitable for applications.
- The report contains no dictated text or vocabulary terms.
- `status --format json`, if missing: it was planned in M3.

## Tests

- Level 2 with scripted daemon: each problem alone and several together, daemon stopped, blocked, of another version; permission in the three states and consent given during the wait, without real TCC; JSON; no opening of the microphone.
- On real macOS and Windows: `doctor` read-only.

## Done when

Checks of `specs/README.md` green and CI green on the two systems. The exit 5 messages and the documents point to `doctor` only for what it can do.
