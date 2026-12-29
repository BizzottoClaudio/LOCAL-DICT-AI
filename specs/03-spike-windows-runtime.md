# 03: runtime spike on Windows

Windows part of spike 2 of `PLAN.md`, on PC-HOME. Files owned: `spikes/runtime/`, `docs/spikes/02-windows-runtime.md`. Crate separate from the workspace; it will be reused on the Mac, so portable code.

## To do

- Detect the hardware and tools present. Install with winget only what is missing and needed (Rust, Build Tools, CMake, LLVM, Vulkan SDK, CUDA Toolkit), noting the versions. Do not update drivers. If a UAC confirmation is needed and does not arrive, carry on with the rest and report it.
- Build of `transcribe-cpp` on CPU, Vulkan and CUDA. Note version, commands, errors and remedies.
- Measurement program, with JSON output: cold load, decoding of clips of about 15-20 s, cancellation latency, memory over 200 load/transcribe/unload cycles, GPU devices seen and chosen.
- Measure the four models of the plan, one backend at a time. Audio: synthetic Italian voice or freely licensed clip; it is valid for timings, not for quality. Models and audio outside the repo.
- Try capture with `handy-recorder`: compilation, device listing, default device, time to first block. No audio saved.

Do not suspend or reboot the machine and do not close the user's applications: suspension and microphone disconnection go in the document as steps for the user.

## Done when

The document reports the measurements with the commands to repeat them and proposes the GPU backend for Windows, the version to pin and the verdict on `handy-recorder`. What could not be tried is listed with the reason.
