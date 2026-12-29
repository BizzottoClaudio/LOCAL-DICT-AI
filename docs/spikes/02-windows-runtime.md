# Spike 2, Windows part: runtime and capture

Measurements of 2026-12-29 on PC-HOME. Program in `spikes/runtime/`, spec in `specs/03-spike-windows-runtime.md`.

## Proposal

- **GPU backend on Windows: Vulkan.** At steady state it is on par with CUDA (faster on Whisper Small, equivalent on the others), it starts first in every process and does not require distributing about 740 MB of NVIDIA DLLs.
- **Version to pin: `transcribe-cpp = "=0.6.0"`**, built with Vulkan SDK 1.4.350.0, the same version used by the project's CI.
- **Capture: `handy-recorder = "=0.1.2"`, confirmed with reservations.** It compiles and behaves well, but there was only a virtual microphone here: the test with a physical microphone, the unplugging and the suspension are missing.

Vulkan and 0.6.0 require three precautions in the daemon:

1. **Read the model file sequentially before loading it.** Without this, a load with the file not cached can take from a few seconds to over two minutes. With the pre-read, on Vulkan, it stays between 0.8 and 4 s in total.
2. **Do a warm-up decode when a model is installed or changed** (`models pull`, `models default`). The very first decode on Vulkan lasts 9-18 s, because the driver compiles the shaders.
3. **Do not count on cancellation with Parakeet and Qwen3-ASR.** The daemon must discard the result and answer `cancel` immediately, letting the decode finish in the background.

## Machine and tools

| Item | Value |
|---|---|
| CPU, RAM | AMD Ryzen 7 5700G (8 cores, AVX2), 64 GB |
| GPU | NVIDIA RTX 5070 12 GB, driver 621.47 (not modified) |
| System | Windows 11 Pro 10.0.26300, Defender active |
| Already present | Rust 1.99.1, VS Build Tools 2022 17.14 (MSVC 14.44, with CMake 3.31, Ninja and LLVM), CUDA 12.1 |
| Installed with winget | Vulkan SDK 1.4.350.0, CUDA Toolkit 12.9 |

- Vulkan SDK: installed in `C:\VulkanSDK\1.4.350.0` with `copy_only=1`, therefore without elevation and without global environment variables.
- CUDA 12.9: only the build subpackages, without driver; it asked for UAC confirmation. The installer moved the `CUDA_PATH` system variable from 12.1 to 12.9. 12.1 stayed installed.
- The 5700G's integrated graphics is exposed neither by Windows nor by Vulkan: only the RTX 5070 is visible, and it is the one `Backend::Auto` chooses.

## Build of `transcribe-cpp` 0.6.0

| Backend | Outcome | Time from scratch | Executable | Additional DLLs |
|---|---|---|---|---|
| CPU | Succeeded at the first attempt | 3 min 37 s | 7 MB | none |
| Vulkan | Succeeded after one link workaround | 4 min 25 s (3 min 15 s with Ninja) | 50 MB | `vulkan-1.dll`, provided by the driver |
| CUDA | Succeeded after four workarounds | 9 min 47 s, for the 5070 only | 49 MB | `cublasLt64_12.dll` (638 MB), `cublas64_12.dll` (98 MB), `cudart64_12.dll` |

All executables also require the Visual C++ runtime.

| Problem | Workaround |
|---|---|
| Vulkan: `LNK1181: cannot open input file 'vulkan-1.lib'`. The static build names the library but does not say where it is | Our crate's `build.rs` adds `%VULKAN_SDK%\Lib`. In the product it is in `ldict-engine` |
| CUDA: 85 unresolved symbols. The link manifest does not list the CUDA libraries ([#79](https://github.com/handy-computer/transcribe.cpp/issues/79)) | `build.rs` adds `cudart`, `cublas`, `cublasLt`, `cuda` |
| CUDA: `unsupported Microsoft Visual Studio version`. With two toolkits, CMake combines nvcc 12.9 with the 12.1 headers | Pin `CUDAToolkit_ROOT` and put `v12.9\bin` at the head of `PATH` |
| CUDA: `The CUDA Toolkit v12.9 directory '' does not exist` | The shell predated the installation: open a new one |
| CUDA: the Visual Studio generator compiles the `.cu` files one at a time | Ninja generator, inside `vcvars64.bat` |

[#343](https://github.com/handy-computer/transcribe.cpp/issues/343) **does not occur with SDK 1.4.350.0**. It depends on a glslang change that is not included in any LunarG SDK up to 1.4.370.0, the most recent one. It hits those who use a newer shaderc and may hit the next SDKs: the version must be kept fixed until transcribe.cpp updates ggml.

## Measurements

Q8_0 quantization. Five Italian FLEURS passages from 15.1 to 18.6 s (CC-BY-4.0). Language `it` for Whisper and Qwen3-ASR, none for Parakeet. Times in milliseconds.

During the measurements the user's applications were open, at times occupying one or more cores. The token-by-token decoding part goes through the CPU and suffers from it: **differences below 20-30% between backends are not significant**. Where there are two values, they are the medians of two separate runs.

### Decoding and startup

| Model | Backend | Decoding, median | Maximum | First decode in the process | Load, file cached |
|---|---|---|---|---|---|
| Parakeet v3 | Vulkan | 168 / 188 | 434 | 173 / 272 | 897 / 1225 |
| | CUDA | 140 / 177 | 282 | 562 / 621 | 774 / 809 |
| | CPU | 1334 | 1723 | 1564 | 299 |
| Whisper Small | Vulkan | 137 / 135 | 194 | 197 / 224 | 795 / 595 |
| | CUDA | 261 / 266 | 579 | 711 / 643 | 518 / 383 |
| | CPU | 2270 | 3035 | 2192 | 68 |
| Whisper Large v3 Turbo | Vulkan | 162 / 193 | 334 | 226 / 210 | 1028 / 1023 |
| | CUDA | 166 / 186 | 362 | 723 / 540 | 1149 / 929 |
| | CPU | 9898 | 10861 | 9820 | 117 |
| Qwen3-ASR 1.7B | Vulkan | 332 / 310 | 590 | 395 / 449 | 2506 / 2887 |
| | CUDA | 411 / 352 | 672 | 815 / 931 | 2221 / 2764 |
| | CPU | 6814 | 9423 | 9868 | 265 |

- Samples: 25 decodes per run on GPU; on CPU 15 for Parakeet, 10 for Small, 5 for Turbo and Qwen3-ASR, in a single run.
- On GPU every model decodes a passage in less than 0.6 s, so the choice of model can be based on quality.
- On CPU Parakeet is usable (1.3 s), which is what M1 provides for. Turbo and Qwen3-ASR (7-10 s) are not.
- Loading on CPU is short because the weights stay mapped from the file.
- After 5 s of inactivity decoding does not slow down measurably. Longer pauses have not been tried.
- The transcriptions of the three backends coincide, except for one comma in a passage with Qwen3-ASR.

### Very first use

Executable never seen by the driver, first decode:

| Model | Vulkan, first process | Vulkan, second | CUDA, first process | CUDA, second |
|---|---|---|---|---|
| Parakeet v3 | 15,824 | 163 | 15,350 | 5,282 |
| Whisper Small | 11,603 | 170 | 2,377 | 593 |
| Whisper Large v3 Turbo | 9,267 | 208 | 551 | 532 |
| Qwen3-ASR 1.7B | 17,595 | 496 | 1,672 | 830 |

On Vulkan the cost repeats for every model. The cache belongs to the driver and is tied to the executable's name: it survived a modified binary and a change of folder, not a change of name. It is likely to be reset by updating the driver, but it has not been tried. The CUDA values are a single measurement, and Parakeet's 5.3 s did not recur afterwards (0.6 s).

### Loading with the file not cached

This is the case of the first `listen` after power-on. The file was removed from the Windows cache before each trial.

| Model | Without pre-read, observed values (s) | With pre-read: read + load (s) |
|---|---|---|
| Parakeet v3 | 1.4 - 49 | 1.2 - 1.7 |
| Whisper Small | 0.7 - 19 | 0.8 - 0.9 |
| Whisper Large v3 Turbo | 1.7 - 46 | 1.4 - 1.8 |
| Qwen3-ASR 1.7B | 3.4 - 125 | 3.7 - 3.9 |

On Windows transcribe.cpp 0.6.0 reads the weights for the GPU in 4 KB blocks: 188,000 reads for Parakeet. The cause is described in [PR #267](https://github.com/handy-computer/transcribe.cpp/pull/267), still open, which also points out the effect of Defender. It applies to both Vulkan and CUDA. A sequential read of the same file runs at about 1.6 GB/s. The ranges without pre-read combine trials on both backends; those with pre-read are from Vulkan.

### Cancellation

Time between the request and the return of the decode, ten trials per point, 15.8 s passage:

| Model | Backend | Full duration | Request at 10% | at 25% | at 50% and beyond |
|---|---|---|---|---|---|
| Whisper Small | Vulkan | 161 | 23 | 3 | 2-3 |
| | CUDA | 224 | 18 | 4 | 3-4 |
| Whisper Large v3 Turbo | Vulkan | 183 | 73 | 48 | 2-4 |
| | CUDA | 185 | 50 | 29 | 2-3 |
| Parakeet v3 | all | 139-163 (CPU 1172) | does not stop | does not stop | does not stop |
| Qwen3-ASR 1.7B | Vulkan, CUDA | 368, 494 | does not stop | does not stop | does not stop |

Parakeet and Qwen3-ASR declare `Feature::Cancellation`, but check the request only at the beginning: the decode runs to the end and returns the text. On GPU this means waiting at most the duration of one decode, on CPU over a second. Whisper does not stop during the encoder. The session remains usable after a cancellation.

### Memory over 200 load, transcribe, unload cycles

No growth proportional to the cycles in any of the eight combinations tried, and identical transcription in all 200 cycles. Values in MiB after unloading the model.

| Model | Backend | Committed memory, cycle 1 -> 200 | Resident, cycle 1 -> 200 | Free video memory, cycle 1 -> 200 |
|---|---|---|---|---|
| Parakeet v3 | Vulkan | 312 -> 1411 (flat from cycle 20) | 81 -> 158 | 11355 -> 10257 (flat from cycle 20) |
| Whisper Small | Vulkan | 362 -> 476 | 89 -> 180 | 11326 -> 11217 |
| Whisper Large v3 Turbo | Vulkan | 353 -> 493 | 87 -> 120 | 11324 -> 11221 |
| Qwen3-ASR 1.7B | Vulkan | 361 -> 437 | 89 -> 149 | 11324 -> 11313 |
| Parakeet v3 | CUDA | 1030 -> 1039 | 554 -> 563 | 11018 -> 11018 |
| Whisper Small | CUDA | 990 -> 876 | 515 -> 531 | 11018 -> 11018 |
| Whisper Large v3 Turbo | CUDA | 939 -> 888 | 515 -> 527 | 11018 -> 11018 |
| Parakeet v3 | CPU | 3 -> 11 | 10 -> 18 | - |

- **Unloading does not give everything back.** As long as the process lives about 0.35 GB stay committed with Vulkan and 1 GB with CUDA.
- **With Parakeet on Vulkan video memory sometimes stays occupied too**, in steps of about 340 MiB and then stable: 1.1 GB in the run of 200; 336 MiB in 5 processes out of 6 of 25 cycles; nothing in two trials of 12 and 40 cycles. Cause not identified. For the M4 idle unload: if all the memory needs to be recovered, the safe way is to terminate the process.
- The cycles ran alongside other loads, so their times are not reported.

## Capture with `handy-recorder` 0.1.2

| Test | Outcome |
|---|---|
| Compilation | Succeeded without intervention (requires Rust 1.88) |
| Device list | 24 ms; a single input, `HitPaw Virtual Audio Input`, reported as default, with a stable id |
| Microphone permission | `Granted`, read without a prompt |
| From the request to the first block | median 67-83 ms, maximum 104 ms, over 15 openings |
| The same, loading Parakeet in parallel | median 80 ms, maximum 83 ms; the model is ready after 0.7-1.0 s |
| Opening, stop, closing | about 26-43 ms, 5-15 ms, 2-3 ms |
| Conversion from 44.1 kHz stereo to 16 kHz mono | Correct, no samples lost |
| Nonexistent device | `DeviceUnavailable`, immediately |

`ready` therefore arrives in about 0.1 s both with a warm and a cold model, because capture does not wait for the model. The value is from a virtual device, which produced digital silence: a USB or Bluetooth microphone may be slower.

Verdict: adopt it, behind the `AudioSource` trait. Error types, closing and fault notification match what the plan needs. The risk is its young age (first version in October 2026, little used) and the dependency on a fork of cpal, `handy-cpal`: pinned version and cpal + rubato as fallback. The timeouts are fixed: 10 s without audio at opening, 5 s for a stall.

## Not tried

| What | Why |
|---|---|
| Physical microphone | None was connected |
| Unplugging the microphone and suspension with a session open | Reserved for the user by the spec; steps below |
| GPU after suspension | As above |
| GPU choice with integrated graphics active | That of the 5700G is not exposed; enabling it requires the BIOS and a reboot |
| Reset of the shader cache with a new driver | The drivers were not to be updated |
| CUDA 13.x, Vulkan SDKs after 1.4.350.0 | The versions of transcribe.cpp's CI were used |
| Transcription quality | Task of spike 3 |
| 200 cycles with Qwen3-ASR on CUDA; cancellation on CPU for Whisper and Qwen3-ASR | Skipped because of the long times |

### Steps for the user

From Git Bash, with `D` set to the data folder. The program does not save audio.

1. **Physical microphone.** Connect it, set it as default, then `$D/target-cpu/release/runtime-spike capture`. Expected: `first_chunk_ms` under 300 ms and `digitally_silent_chunks` close to zero.
2. **Unplugging.** `$D/target-cpu/release/runtime-spike capture --runs 1 --hold-s 30`, and unplug the microphone after a few seconds. Expected: `end_reason` with `RecorderFailed` and `DeviceLost`, and `failure.after_first_chunk_ms` shortly after the unplugging.
3. **Suspension with a session open.** Same command with `--hold-s 120`; suspend, resume after one minute. Expected: `RecorderFailed` with `Stalled` (or `DeviceLost`), not a hang.
4. **GPU after suspension.** `$D/target-vulkan/release/runtime-spike bench --backend vulkan --model $D/models/parakeet-tdt-0.6b-v3-Q8_0.gguf --runs 1 --idle-ms 60000 $D/audio/10017639081645832204.wav`; suspend during the one-minute pause and resume. Expected: complete JSON. An error or a crash means that the daemon must reload the model on wake.

## Repeating the measurements

```sh
export SPIKE_DATA=C:/ldict-spike          # outside the repo, about 7 GB
cd spikes/runtime
bash scripts/fetch-data.sh                # models and audio, with verified hashes
cmd //c 'scripts\build-windows.cmd vulkan'   # or cpu, cuda
bash scripts/measure.sh vulkan bench parakeet
python scripts/summarize.py $SPIKE_DATA/results
```

- `measure.sh <cpu|vulkan|cuda> <bench|cold|idle|cancel|cycles> <parakeet|small|turbo|qwen>`. For CUDA, `v12.9\bin` is needed in `PATH`. `RUNS` and `CYCLES` change the number of repetitions.
- The very first use is repeated by copying the executable under a new name, or by pointing the driver to an empty cache with `__GL_SHADER_DISK_CACHE_PATH`.
- Installing the SDKs, from PowerShell:

```powershell
winget install --id KhronosGroup.VulkanSDK -e -v 1.4.350.0 --override "--root C:\VulkanSDK\1.4.350.0 --accept-licenses --default-answer --confirm-command install copy_only=1"
# Only to compare CUDA; the product does not need it. Asks for UAC confirmation.
winget install --id Nvidia.CUDA -e -v 12.9 --override "-s -n nvcc_12.9 cudart_12.9 cublas_12.9 cublas_dev_12.9 nvml_dev_12.9 thrust_12.9 visual_studio_integration_12.9"
```

## Through the daemon

Measurements of 2026-12-29 for spec 13, same machine and same driver: `ldictd` and `ldict` in release, `vulkan` feature, audio from WAV. The times are those the daemon writes to the log. The user's applications were open and occupied 1.8 GB of video memory.

### Warm-up and times

A FLEURS passage that the segmenter leaves whole, 14.7 s of audio. The load includes the warm-up. Milliseconds.

| Model | Empty shader cache: load | first decode | Full cache: load | first decode | Steady state, median | p95 |
|---|---|---|---|---|---|---|
| Parakeet v3 | 16,883 | 105 | 1,052-1,365 | 102-108 | 105 | 111 |
| Whisper Small | 11,482 | 113 | 582-591 | 115-119 | 129 | 168 |
| Whisper Large v3 Turbo | 9,881 | 147 | 1,233-1,292 | 150-151 | 178 | 183 |
| Qwen3-ASR 1.7B | 17,620 | 352 | 2,505-2,619 | 278-279 | 300 | 305 |

One process with an empty cache, three with a full cache, 20 steady-state decodes. Model file in the Windows cache.

**Warm-up with just one second of silence was not enough.** Parakeet and Qwen3-ASR use different shaders for long segments, which were compiled at the first real decode:

| Model, empty cache | Warm-up with 1 s | First real decode (15 s) |
|---|---|---|
| Parakeet v3 | 2,583 | 13,397 |
| Whisper Small | 11,466 | 107 |
| Whisper Large v3 Turbo | 8,647 | 145 |
| Qwen3-ASR 1.7B | 5,522 | 9,653 |

Now the warm-up is done with 1 s and then with 15 s. What remains uncovered, one time only, is up to half a second for intermediate lengths (2 and 4 s). With a full cache the extra 15 s cost 50-100 ms per load.

The empty cache is obtained for that process only with `__GL_SHADER_DISK_CACHE_PATH`, which this driver honours on Windows too: the system one was not touched.

### Memory over 50 load, transcribe, unload cycles

Dedicated video memory of the process, from the Windows counters, in MiB. Identical transcription in all cycles.

| Model | With the model, cycle 1 -> 50 | Unloaded, cycle 1 -> 50 | Committed in RAM after unloading, 1 -> 50 |
|---|---|---|---|
| Parakeet v3 | 737 -> 1822 | 28 -> 1113 | 359 -> 1550 |
| Whisper Small | 402 -> 505 | 57 -> 159 | 368 -> 333 |
| Whisper Large v3 Turbo | 975 -> 1077 | 59 -> 161 | 363 -> 397 |
| Qwen3-ASR 1.7B | 2387 -> 2480 | 75 -> 167 | 217 -> 602 |

It confirms the spike: it grows in steps, not at every cycle, and with Parakeet it exceeds 1 GB. In a run of 200 it stopped at 1,176 MiB at cycle 43 and did not rise any further; the committed RAM stopped at about 1.6 GB.

### GPU choice

| Test | Outcome |
|---|---|
| No `gpu` key | `NVIDIA GeForce RTX 5070` |
| `gpu = "off"` | `CPU` |
| Name of the GPU | That GPU |
| Nonexistent name | Exit 6, with the list |
| Automatic, no GPU visible (`GGML_VK_VISIBLE_DEVICES=9`) | Falls back to CPU by itself |
| Automatic, not enough video memory (simulated with `GGML_VK_FORCE_MAX_BUFFER_SIZE`) | The library gives an error; `ldict-engine` retries on CPU, and succeeds |

### What the vocabulary does

All three families declare it. Seven FLEURS passages, each with the proper name or term it contains (Jamie Siminoff, Kashiwazaki Kariwa, Maciej Krezel, Robin Uthappa, Wi-Fi, Kundalini Yoga, Kruger National Park) and then with three unrelated terms (Kubernetes, pull request, deploy).

| Model | Mechanism in transcribe.cpp | Wrong without | Corrected with | Unrelated terms |
|---|---|---|---|---|
| Parakeet v3 | Raises the probability of the tokens of a term already begun | 5 | **0**: "Robin Tappa" becomes "Robin Utah" | Identical text |
| Whisper Small | Terms in the prompt, in place of the previous text; 223 tokens at most, the last ones are lost | 4 | 3, plus the surname Krezel alone | Never in the text; changes a few words elsewhere, for the worse too ("Adetto") |
| Whisper Large v3 Turbo | As above | 4 | 3, plus the surname Krezel alone | Never in the text; changes one comma |
| Qwen3-ASR 1.7B | Terms in the system message | 1 | The surname Krezel alone | Never in the text; changes a few words elsewhere |

- The vocabulary helps Whisper. Qwen3-ASR has little need of it. **With Parakeet, the model of the guides, it cannot be counted on.**
- These are just seven passages, from one voice reading: they indicate the direction, not a percentage. It has not been tried with the user's Italian mixed with English, nor with lists close to the limit.
- A term with a control token (`<|it|>`) makes the decode fail: that is why `<`, `>`, `[`, `]` are rejected beforehand.

### Repeating

```sh
cargo build --release --features ldictd/vulkan,ldictd/scripted
python spikes/runtime/scripts/daemon.py bench <model.gguf> "quello militare" 10495458855085781871.wav   # or cycles
```

The WAV must be closed by the keyword: that passage ends like that. The comparisons on the vocabulary and on the 1 s warm-up come from a test program that was not kept, which called `transcribe-cpp` directly.
