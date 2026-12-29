# Work specs

Each spec is a unit assigned to a single agent. `PLAN.md` and `TEST-PLAN.md` remain the source: the spec only says what to do, where, and when it is done.

## Flow

1. `git fetch`, then branch `spec/NN-name` from `origin/main`, in its own worktree.
2. Touch only the files the spec owns. If a shared interface needs to change (traits, protocol types, the workspace `Cargo.toml` beyond your own dependencies), stop and write it in the report: the orchestrator decides.
3. Small commits, push the branch. Never push to `main`, never force push.
4. Before delivering: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
5. The orchestrator reviews, integrates into `main` and pushes.

For CI: `GH_TOKEN=$(gh auth token -u BizzottoClaudio) gh …`, without changing the active account. macOS and Windows run on every push; real engine and Vulkan build on demand, with `gh workflow run ci.yml --ref <branch>`.

The final report contains: branch and SHA, verification commands with their outcome, deviations from the plan, what was not verified.

Tests that load real jobs into launchd run only in CI, never on the user's Mac: `launchctl bootout gui/<uid>/` without a label closes the whole session with all applications, and it happened on 29/12/2026.

Always outside the repo: GGUF models, audio, voice corpus, certificates and keys. Code, commits and documents are in English.

## Status

| Spec | Machine | Depends on | Status |
|---|---|---|---|
| 01 foundations | Mac | - | integrated |
| 02 microphone permission spike | Mac | - | integrated; passed: the permission persists after update and reboot (29/12/2026) |
| 03 Windows runtime spike | PC-HOME | - | integrated; the user's tests are missing |
| 04 normalizer, matcher, segmenter | Mac | 01 | integrated |
| 05 state machine | Mac | 01 | integrated |
| 06 codec and Unix socket | Mac | 01 | integrated |
| 07 Windows named pipe | PC-HOME | 01 | integrated |
| 08 daemon and CLI | Mac | 04, 05, 06 | integrated |
| 08b daemon fixes | PC-HOME | 08 | integrated |
| 09 engine and VAD | Mac | 03, 08 | integrated |
| 10 microphone and macOS bundle | Mac | 02, 03, 08 | integrated; real dictation, update and reboot succeeded on 29/12/2026; the checklist is missing |
| 11 catalog and download | PC-HOME | 03 | integrated |
| 12 model commands | PC-HOME | 09, 11 | integrated |
| 13 GPU, language and vocabulary | PC-HOME | 12 | integrated |
| 14 microphone selection | PC-HOME | 10, 13 | integrated |
| 15 Windows service and autostart | PC-HOME | 12, 14 | integrated; real `service install` still to be tried, Defender may block it |
| 16 macOS service and autostart | Mac | 15 | integrated; the user's tests in `docs/macos.md` are missing |
| 17 idle unload, trailing silence, stdin | PC-HOME | 15 | integrated |
| 18 Windows delivery and page for applications | PC-HOME | 17 | integrated; real installation still to be tried |
| 19 `doctor` command | Mac | 16, 17 | integrated; the user's tests are missing |
| 20 rename to `local-dict-ai` | PC-HOME | 19 | integrated and installed on both machines; dictation tried on the Mac, the other user's tests are missing |
