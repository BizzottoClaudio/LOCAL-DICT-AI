# Embedded VAD model

`silero-vad-v6.2-F32.gguf` ends up inside `local-dict-ai-daemon`. It is the only model allowed in the repo.

| Item | Value |
|---|---|
| Source | `handy-computer/silero-vad-v6.2-gguf` on Hugging Face, commit `a9b2d61c20ae4ddf3644edb34969e8185a485448` |
| Size | 1,241,056 bytes |
| SHA-256 | `0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6` |
| License | MIT, `silero-vad.LICENSE`; provenance of the conversion in `silero-vad.NOTICE` |

Verification: `shasum -a 256 crates/ldict-engine/assets/*.gguf`.
