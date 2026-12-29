#!/usr/bin/env bash
# Downloads the four models and the Italian clips, at pinned commits, into
# $SPIKE_DATA (outside the repository). Needs curl, tar and sha256sum.
set -euo pipefail
: "${SPIKE_DATA:?set SPIKE_DATA to a folder outside the repo}"
HF=https://huggingface.co

# Compared by hand: the sha256sum of macOS does not have the options of GNU.
matches() { [ "$(sha256sum "$1" 2>/dev/null | cut -d' ' -f1)" = "$2" ]; }
fetch() { # url file sha256
  matches "$2" "$3" && return
  curl -sSL --fail -o "$2" "$1"
  matches "$2" "$3" || { echo "$2: wrong hash" >&2; return 1; }
  echo "$2: OK"
}
model() { fetch "$HF/handy-computer/$1/resolve/$2/$3" "$3" "$4"; }

mkdir -p "$SPIKE_DATA/models" "$SPIKE_DATA/audio/fleurs"
cd "$SPIKE_DATA/models"
model parakeet-tdt-0.6b-v3-gguf d8d8c32cb2017c57e5307767343e97870f8a7f53 \
  parakeet-tdt-0.6b-v3-Q8_0.gguf 5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7
model whisper-small-gguf 4afdc7942ecf1997f359deae48a63506b062eac4 \
  whisper-small-Q8_0.gguf 9b9c8811bbcc82a7766f0fb0925614bdacb0923b2cc630daeac17108b655b860
model whisper-large-v3-turbo-gguf 18ada752005f5fddef499256f9a458d0b37a203a \
  whisper-large-v3-turbo-Q8_0.gguf 257aa7ec9121c22c167d5e2c49e3e76b4ba0e6e27ebc13074eba0a80f8190220
model Qwen3-ASR-1.7B-gguf 0e0a596e3959c3f3f2ab7d443a5b6f0f4a4bba6f \
  Qwen3-ASR-1.7B-Q8_0.gguf 9a0d81792dfea2d5f278b8a63deb3ea6e02139ce42c2301f32ea19c4f77526b7

# FLEURS it_it, dev split, CC-BY-4.0. Five clips between 15 and 19 s.
cd "$SPIKE_DATA/audio/fleurs"
fetch "$HF/datasets/google/fleurs/resolve/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data/it_it/audio/dev.tar.gz" \
  dev.tar.gz 9ebd7a079958e9980b3f2d91766a968fbc4d60c615a775b064acfe5bd2bc4472
tar xzf dev.tar.gz -C .. --strip-components=1 \
  dev/10017639081645832204.wav dev/10327170623321529944.wav dev/10414497742223347304.wav \
  dev/10440812955873094304.wav dev/10495458855085781871.wav
