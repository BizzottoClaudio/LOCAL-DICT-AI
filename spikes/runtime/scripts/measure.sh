#!/usr/bin/env bash
# usage: measure.sh <backend> <bench|cold|idle|cancel|cycles> <parakeet|small|turbo|qwen>
# Reads models and audio from $SPIKE_DATA; writes JSON to $SPIKE_DATA/results.
set -euo pipefail
D=${SPIKE_DATA:?set SPIKE_DATA to the folder holding models/ and audio/}
B=$1 W=$2 K=$3
case $K in
  parakeet) M=parakeet-tdt-0.6b-v3-Q8_0.gguf L= ;;
  small)    M=whisper-small-Q8_0.gguf L="--language it" ;;
  turbo)    M=whisper-large-v3-turbo-Q8_0.gguf L="--language it" ;;
  qwen)     M=Qwen3-ASR-1.7B-Q8_0.gguf L="--language it" ;;
  *) echo "unknown model: $K (parakeet, small, turbo, qwen)" >&2; exit 2 ;;
esac
mkdir -p "$D/results"
A=("$D"/audio/*.wav)
X=${SPIKE_BIN:-$D/target-$B/release/runtime-spike}
C="--backend $B --model $D/models/$M $L"
O=$D/results/$B-$K-$W
# The program can empty the file cache only on Windows.
E=--evict-cache; [ "$(uname)" = Darwin ] && E=
case $W in
  bench)  "$X" bench $C --runs "${RUNS:-5}" $E --preread "${A[@]}" ;;
  # Without the pre-read a cold load can take minutes.
  cold)   timeout 300 "$X" bench $C --runs 1 --evict-cache "${A[0]}" ;;
  idle)   "$X" bench $C --runs "${RUNS:-1}" --idle-ms 5000 "${A[@]}" ;;
  cancel) "$X" cancel $C --runs "${RUNS:-10}" "${A[0]}" ;;
  cycles) "$X" cycles $C --cycles "${CYCLES:-200}" "${A[0]}" ;;
esac > "$O.json" 2> "$O.log"
