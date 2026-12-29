# 07: Windows named pipe

Machine: PC-HOME. Ownership: `crates/ldict-ipc/src/windows.rs` (or submodules under `windows/`), the `windows-sys` features in `crates/ldict-ipc/Cargo.toml`, `Cargo.lock` if needed, tests in `crates/ldict-ipc/tests/` with names starting with `windows_`. The documentation of the module and of the `ldict-ipc` traits is the contract; `MemoryTransport` is its reference.

## Tests

- `pipe_created_with_reject_remote_and_first_instance`, `concurrent_clients_never_see_pipe_busy`, `two_daemons_race_exactly_one_survives` (also across processes, repeated).
- DACL read from the real pipe: access for the current user only.
- The client verifies that the pipe belongs to the current user before writing, and opens with a limited impersonation level.
- Write timeout, `shutdown` that unblocks a `read`, blocked read that does not block writing, data already written arriving before the end, killed client that closes the connection within one second.
- Same pipe name for paths that differ only in case.

The `unsafe` stays confined to this module, with a `SAFETY` comment per block. No buffer or `OVERLAPPED` may be freed with an operation still in progress.

## Done when

Checks of `specs/README.md` green on Windows; the race tests repeated at least 200 times without failures.
