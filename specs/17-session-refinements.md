# 17: idle unload, trailing silence, stdin

M4, on both systems. Ownership: `ldict-core`, `ldict-proto`, `ldictd`, `ldict` (`listen` and arguments), `docs/windows.md` for configuration and options. Out of scope: `service`, autostart, `bundle.sh`, `doctor`: spec 16 is working on them.

Before starting, check what already exists: complete it, do not redo it.

## To do

- **Idle unload.** The model is unloaded from memory after a period without sessions; default 1 hour, 0 disables it, key in `config.toml`. The count uses the clock that includes suspensions. Never during a session or a load; the next `listen` reloads. `status` shows that the model is not loaded.
- **`--silence-timeout <s>`.** Closes the session, with the text, after N seconds of silence following speech. It does not fire before someone has spoken: that is `--no-speech-timeout`. The closing reason is distinguishable in `jsonl`.
- **`--cancel-on-stdin-eof`.** Cancels the session when the CLI's stdin closes, hence also if the calling application crashes. Without the option stdin is not read. The data received is discarded. Stdin already closed at startup: immediate cancellation, without leaving the session open. On Windows it must work for pipe, file and console, without blocking the CLI's exit.
- Defined and tested interactions: keyword, `stop`, `cancel` and the three limits firing together.
- `PROTOCOL_VERSION` goes up only if the protocol changes. `PLAN.md` and `TEST-PLAN.md` updated.

## Tests

- `ldict-core`: table and properties extended to the new cases; mutation testing on `ldict-core` with no uncaught mutants.
- Level 2 with fake clock: idle expiry, 0, session starting at expiry, suspension, reload; silence with and without prior speech; stdin closed, closed immediately, caller killed, stdin never closed with normal exit.

## Done when

Checks of `specs/README.md` green on Windows, CI green on the two systems, new tests repeated 50 times without failures.
