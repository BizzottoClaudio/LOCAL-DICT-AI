# 01: foundations

Fix the interfaces on which the wave 1 agents will work in parallel. Do not implement the logic.

## Structure

| Crate | Contents |
|---|---|
| `crates/ldict-core` | Pure logic, no I/O: modules `normalize`, `matcher`, `segmenter`, `session` |
| `crates/ldict-proto` | Private protocol messages (JSON lines, integer version), events, `stop_reason`, exit codes; module `codec` |
| `crates/ldict-ipc` | Transport trait, in-memory version, modules `unix` and `windows` |
| `crates/ldict-engine` | Traits `Engine`, `Vad`, `AudioSource`, `Clock` and scripted versions; real implementations behind features that are off by default |
| `crates/ldictd` | Daemon |
| `crates/ldict` | CLI |

## To do

- Complete and documented public traits and types, including the signatures of the pure modules and the session's `event -> state + effects`. They must cover M1 and not prevent M2-M4, without adding speculative API.
- Working and tested scripted implementations of `Engine`, `Vad`, `AudioSource`, `Clock` and in-memory transport: everyone else needs them.
- Map `stop_reason`/error/text -> exit code implemented, with the test `exit_code_matrix`.
- The rest compiles as an explicit stub (`todo!()`), with no fake tests.
- Toolchain pinned in `rust-toolchain.toml`, `.gitignore`, `.gitattributes` (LF).
- GitHub Actions CI: Linux (fmt, clippy, test) on every push; macOS ARM and Windows x64 (clippy, test) only on `main` and on demand, because the repo is private and those minutes cost more.

## Done when

Local checks green, Linux CI green on the branch, on-demand run green on macOS and Windows. One agent can write each of: normalize+matcher+segmenter, session, codec+unix, windows, without touching the others' files.
