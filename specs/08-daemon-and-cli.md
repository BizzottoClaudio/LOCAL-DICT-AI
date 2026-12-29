# 08: daemon and CLI

Ownership: `crates/ldictd/`, `crates/ldict/`, `crates/ldict-engine/src/clock.rs` (`SystemClock` only), related dependencies. The rest is contract: `session` decides, the daemon executes the effects.

Out of scope: real engine, real VAD and microphone (next spec); autostart, `service`, `doctor`, `devices`, `models` (M2-M3).

## Daemon

- A single thread owns `Machine`; a single thread owns engine and model. Blocks in loading, in opening the microphone, in decoding or in writing to a client do not stop the machine or the capture.
- `cancel` frees the session even with decoding blocked; the next session starts clean.
- Engine panic: it becomes `DecodeFailed`, the daemon remains usable.
- Client that does not read: cancelled after the write timeout. Client that closes the connection: `ClientGone`.
- Audio freed according to `retained_from`; bounded memory even if the model never finishes loading.
- Orderly shutdown on system request, where available without `unsafe`.
- `config.toml`: `model`, `language` (default `it`), `silence_ms`, `max_duration_s`. Missing file: default values. Invalid file: clear error, not default values silently.
- Log to file without ever the transcribed text, unless the debug level is turned on by hand.
- Foreground test mode, behind a compile feature that is off by default: scripted source, VAD and engine read from a file, with gates controllable by the test across processes and an observable record of microphone openings and engine calls. A normal daemon must not be able to activate it.

## CLI

- `listen`, `stop`, `cancel`, `status` with the options planned for M1 in `PLAN.md`; `--model` made absolute by the CLI; `status --format json`.
- Exit codes of `ExitCode`, from every path, including usage errors and a dying daemon: in that case it prints the segments received and exits with 70.
- In `text` only the final text on stdout; diagnostics on stderr. UTF-8 without BOM with any code page and without a console. In `jsonl` each line goes out immediately.
- stdout closed by the consumer: silent cancellation, even while there are no events if the system allows it. Ctrl+C: cancelled.

## Tests

Level 2 of `TEST-PLAN.md`, on the real binaries, for everything that falls within this scope: "Session and concurrency", "Fault injection" (except the downloads), output encoding, single instance. One test per table row, with the names from the plan. The tests must also compile on Windows; if the named pipe is not yet in `main`, they are run later. CI jobs updated if the test feature needs to be activated.

## Done when

Checks of `specs/README.md` green also with the test feature on; `n_simultaneous_listens_exactly_one_ready_rest_busy` with the three variants; level 2 suite repeated 50 times without failures on macOS.
