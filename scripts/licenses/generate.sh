#!/bin/bash
# Writes THIRD-PARTY-LICENSES.txt, which goes into the packages of a release.
# To run again when the dependencies change. It needs cargo-about:
# cargo install cargo-about --locked --features cli
set -euo pipefail

cd "$(dirname "$0")/../.."
cargo about generate --locked --fail --workspace \
    --config scripts/licenses/about.toml \
    --features local-dict-ai-daemon/microphone,local-dict-ai-daemon/metal,local-dict-ai-daemon/vulkan \
    --output-file THIRD-PARTY-LICENSES.txt scripts/licenses/about.hbs
