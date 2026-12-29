# 12: model commands

Second part of M2: connects `ldict-models` to daemon and CLI. Ownership: `ldict-proto`, `ldictd`, `ldict`, and in `ldict-models` only what the connection requires. Out of scope: GPU, `--vocabulary`, `--language`, `doctor`.

## To do

- `ldict models list | pull <id> | rm <id> | default <id>`, executed by the daemon on `<data>/models`. `list` and the progress of `pull` accept `--format json`. `PROTOCOL_VERSION` goes up.
- `listen --model` and `model` in `config.toml` accept a catalog id or a path. A value equal to an id is an id; any other value is a path, which the CLI makes absolute. Id not downloaded: exit 6, with the `pull` command to run in the message. Never an implicit download.
- `pull`: does not block sessions or other commands. Closing the connection or Ctrl+C cancels it and keeps the `.part`; the same on daemon shutdown, which must not wait for the network. A client that does not read does not block it.
- `rm`: first unloads the model from memory if it is the loaded one. If a session is using it, or a `pull` of the same id is in progress, it is busy. This also holds between the end of a session and the idle unload, and during a load.
- `default <id>`: only if downloaded. It modifies `config.toml` atomically preserving comments and other keys, and applies from the next session without restart.
- Exit codes: unknown id 2, busy 4, download failed or model not downloaded 6, cancelled 130. Update the table in `PLAN.md` where needed.
- Update `docs/macos.md`: the model step becomes `ldict models pull` and `ldict models default`.

## Tests

- Level 2 with local HTTP server; the address is changed only with the `scripted` feature, never from configuration or environment in a normal build.
- `rm_loaded_model_unloads_first`, `rm_during_session_is_busy`, `relative_model_path_resolved_by_cli`, `pull_does_not_block_a_session`, `shutdown_during_pull_is_prompt_and_resumable`, two `pull`s of the same id, blocked client, silent network, wrong hash, comments preserved by `default`.
- The model state keeps a single owner: if the `Machine` of `ldict-core` changes, update its properties.

## Done when

Checks of `specs/README.md` green on Windows, on-demand CI green on the three systems, level 2 repeated 50 times without failures, real test with the `transcribe-cpp` feature: `pull` of Whisper Small, `default`, session with `--wav`, `rm`.
