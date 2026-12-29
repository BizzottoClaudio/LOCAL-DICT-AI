# 13: GPU on Windows, language and vocabulary

Last part of M2. Ownership: `ldict-engine` (engine), `ldict-proto`, `ldictd`, `ldict`, related documentation and CI. Out of scope: service, `doctor`, microphone selection.

## To do

- **Vulkan:** `ldictd` with the `vulkan` feature runs on the RTX 5070 with the four models. Warm-up at load is already in `transcribe.rs`: verify it with the driver's shader cache empty and full.
- **GPU selection:** `gpu` key in `config.toml`. Absent: automatic choice with fallback to CPU. `"off"`: CPU. Otherwise the device name: if it does not exist, exit 6 with the list of available ones. `status` shows which device the model is loaded on, also in JSON.
- **Language:** `listen --language <code>`, which wins over `language` in configuration. Language not supported by the model: exit 6, with the reason; today it gives 70. Parakeet ignores it.
- **Vocabulary:** `listen --vocabulary <term>`, repeatable, and `vocabulary` key in configuration; the two lists are added together. A model that does not support it ignores it and reports it once on stderr, without changing the exit code. The stop keywords never enter it by themselves. The terms are user content: never in logs. Reasonable limits on number and length, exit 2 if exceeded.
- `PROTOCOL_VERSION` goes up. The options apply to the session and do not reload the model.
- `docs/windows.md`: requirements, build with Vulkan, manual start of the daemon, model, first dictation, common problems. Like `docs/macos.md`, short.
- CI: clean Vulkan build on Windows, on demand only, with SDK pinned to 1.4.350.0 and verified by hash. If it is not practical on the runners, say so and drop it.

## Tests

- Level 2: precedence between options and configuration, sum of the vocabularies, ignored vocabulary, rejected language, terms absent from logs, nonexistent GPU.
- On demand on PC-HOME: `real_models` on Windows too. The WAV is indicated with an environment variable, because there are no Italian system voices.
- Measurements on Vulkan for the four models through the daemon: load, first decoding, median and p95, 50 load, transcribe, unload cycles with GPU memory. Verify what the vocabulary really does on each family. Appended to `docs/spikes/02-windows-runtime.md`.

## Done when

Checks of `specs/README.md` green on Windows, also with the `vulkan` feature; on-demand CI green on the three systems; level 2 repeated 50 times without failures; real test with the four models on GPU.
