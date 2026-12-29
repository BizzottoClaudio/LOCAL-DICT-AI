# 06: codec and Unix socket

Ownership: `crates/ldict-proto/src/codec.rs`, `crates/ldict-ipc/src/unix.rs`, tests in `crates/ldict-ipc/tests/` with names starting with `unix_`. The documentation of the `ldict-ipc` modules and traits is the contract; `MemoryTransport` is its reference.

## Tests

- Codec: round trip, arbitrary bytes, huge lines with bounded memory, invariance to chunking, different version recognized even with an unknown `body`. Message text never ends up in errors.
- Socket: `stale_socket_file_is_recovered`, `two_daemons_race_exactly_one_survives` (also across processes and with an orphan socket present, repeated), `socket_dir_is_0700_and_socket_0600`, `existing_0755_dir_is_tightened_at_startup`, a directory that is a symlink or belongs to others is rejected.
- Write timeout, `shutdown` that unblocks a `read`, data already written arriving before the end, `BrokenPipe` instead of SIGPIPE, path beyond the `sockaddr_un` length limit with a clear error.

## Done when

Checks of `specs/README.md` green on macOS and in Linux CI; the race tests repeated at least 200 times without failures.
