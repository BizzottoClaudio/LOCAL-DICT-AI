# Runtime on macOS with Metal

Measurements of 2026-12-29 on the development Mac, with `spikes/runtime/`, the same models and passages as `02-windows-runtime.md`. Spec in `specs/09-engine-and-vad.md`.

## Conclusions

- **Parakeet v3 is the fastest**: 0.13 s for a passage of 15-19 s. Whisper Small 0.23 s, Turbo and Qwen3-ASR about 0.65 s.
- **Warm loading is not noticeable**: 0.1-0.25 s, pre-read included.
- **On Metal no warm-up decode is needed.** The very first one costs 0.2-0.3 s more, against the 9-18 s of Vulkan.
- **The first start of a new executable can take about 3.5 s**, spent on Metal initialization. In the daemon they are paid at startup, before it starts listening, because the VAD uses the same library: they do not fall on `listen`.
- **Cancellation behaves as on Windows**: Parakeet and Qwen3-ASR do not stop, Whisper only after the encoder, which with Turbo on Metal lasts over 0.5 s.
- **Unloading gives back all the GPU memory**, unlike Vulkan.

## Machine

Apple M4 Pro (12 cores, 24 GB), macOS 26.6.2, mains power. `transcribe-cpp` 0.6.0 with the `metal` feature only, compiled in 33 s with Homebrew's CMake; no libraries to distribute. The user's applications were open and another agent was working on the machine: load average between 1.8 and 2.8 during decodes and cancellations, up to 4.6 in the after-inactivity test of Qwen3-ASR.

## Decoding and loading

Q8_0, times in milliseconds, 25 decodes per model (5 passages for 5 runs).

| Model | Decoding, median | p95 | Maximum | First decode in the process | Pre-read, file cached | Load, file cached | Reload in the process |
|---|---|---|---|---|---|---|---|
| Parakeet v3 | 130 | 149 | 152 | 141 | 42 | 66 | 20 |
| Whisper Small | 225 | 245 | 246 | 259 | 15 | 66 | 23 |
| Whisper Large v3 Turbo | 646 | 720 | 762 | 681 | 45 | 85 | 31 |
| Qwen3-ASR 1.7B | 671 | 716 | 718 | 732 | 110 | 136 + 11 for session | 103 |

- An earlier run, with a slightly higher load, gives medians within 10%.
- After 5 s of inactivity the medians rise little: 166, 271, 695, 707 ms (5 samples each).
- Compared with the RTX 5070 with Vulkan, Parakeet is on par; the others are 1.7 to 4 times slower.

## Very first use

Executable copied under a never-used name, in milliseconds.

| Model | Load, first process | second | First decode, first process | second |
|---|---|---|---|---|
| Parakeet v3 | 3507 | 58 | 453 | 140 |
| Whisper Small | 65 | 59 | 550 | 261 |
| Whisper Large v3 Turbo | 69 | 68 | 830 | 678 |
| Qwen3-ASR 1.7B | 136 | 129 | 958 | 723 |

The 3.5 s are the compilation of the ggml shaders at the first initialization of Metal, and do not depend on the model: loading the VAD, which runs on CPU, was enough. They recurred for every new build of `ldictd` (3.8 s, then 0.06 s) and for a copy of it under another name (3.5 s), not for the copies of the measurement program tried right after the first. What identifies an executable for the Metal cache was not clarified.

## Cancellation

Milliseconds between the request and the return, median of ten trials, 15.8 s passage.

| Model | Full duration | Request at 10% | at 25% | at 50% | at 75% | at 90% |
|---|---|---|---|---|---|---|
| Parakeet v3 | 129 | does not stop | | | | |
| Whisper Small | 242 | 101 | 66 | 3 | 2 | 0 |
| Whisper Large v3 Turbo | 664 | 510 | 410 | 244 | 81 | 1 |
| Qwen3-ASR 1.7B | 760 | does not stop | | | | |

The session remains usable. The daemon answers `cancel` immediately anyway; the next session waits at most for the end of the decode.

## 200 load, transcribe, unload cycles

Values in MiB after unloading.

| Model | Resident, cycle 1 -> 200 | Free GPU memory, cycle 1 -> 200 | Different transcriptions |
|---|---|---|---|
| Parakeet v3 | 188 -> 204 (flat from cycle 30) | 18185 -> 18185 | 1 |
| Whisper Small | 117 -> 145 | 18185 -> 18185 | 1 |
| Whisper Large v3 Turbo | 119 -> 158 (flat from cycle 30) | 18185 -> 18185 | 1 |
| Qwen3-ASR 1.7B | 142 -> 164 | 18185 -> 18185 | 1 |

Whisper Small still grows by about 1 MiB every 30 cycles at the end of the test: negligible, but it is not flat. The cycles ran alongside compilations, so their times are not reported.

## VAD

Silero on CPU, in 30 ms blocks: 37 ms for 18.6 s of audio, worst block 0.3 ms. The number of threads changes nothing.

## Observations for spike 3

Alice synthetic voice, "…per i colleghi, fine dettatura" said without a pause: Parakeet and Qwen3-ASR recognize the keyword, Whisper Turbo writes "fine dittatura" and Small "fine d'ettatura", so they do not stop. After a pause all four recognize it.

On noise or silence lasting up to 1 s Parakeet writes nothing; Turbo writes "Grazie." or "Grazie a tutti.", Small "Sottotitoli e revisione a cura di QTSS", Qwen3-ASR "sì". It matters only if the VAD lets them through.

## Not tried

| What | Why |
|---|---|
| Loading with the file not cached | `purge` requires `sudo`: excluded by the spec |
| Shader cache after a reboot or a macOS update | Requires rebooting the machine |
| GPU after suspension | Reserved for the user |
| Use on battery or in power saving | The Mac was plugged in |

## Repeating the measurements

```sh
export SPIKE_DATA=~/ldict-spike      # outside the repo, about 5 GB
cd spikes/runtime
bash scripts/fetch-data.sh           # models and audio, with verified hashes
CARGO_TARGET_DIR=$SPIKE_DATA/target-metal cargo build --release --locked --features metal
bash scripts/measure.sh metal bench parakeet   # bench, idle, cancel, cycles
python3 scripts/summarize.py $SPIKE_DATA/results
```

## End-to-end test

Real `ldictd` and `ldict`, real engine and VAD, audio from a WAV generated on the spot with the macOS Alice voice. It tries every GGUF in the folder and prints times and transcriptions:

```sh
LDICT_REAL_MODELS=~/ldict-spike/models cargo test --workspace \
  --features ldictd/scripted,ldictd/metal --test blackbox real_models
```

Without the variable the tests write `SKIPPED`. By hand, with one's own 16 kHz mono WAV and two terminals, after `cargo build --workspace` with the same features:

```sh
# The daemon stops at the end of stdin: Ctrl+D.
LDICT_HOME=/tmp/ldict-prova target/debug/ldictd --wav dettatura.wav
# In the other terminal.
LDICT_HOME=/tmp/ldict-prova target/debug/ldict listen --stop-keyword "fine dettatura" --model <absolute path>.gguf
```
