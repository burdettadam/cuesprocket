#!/bin/sh
# Test committed HEAD in a temporary directory.
set -eu
cd "$(dirname "$0")"
for cmd in git python3 c++ mix elixir cargo; do
  command -v "$cmd" >/dev/null || { echo "Missing $cmd" >&2; exit 1; }
done
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/source"
git archive --format=tar HEAD > "$work/head.tar"
tar -xf "$work/head.tar" -C "$work/source"
cd "$work/source"
python3 -m unittest discover -s scenes
python3 firmware/check.py
(cd quest && mix test)
elixir simulator/run.exs --check
cargo test --manifest-path agent/Cargo.toml --all-features
cargo test --manifest-path agent/Cargo.toml --no-default-features
if command -v arduino-cli >/dev/null; then
  arduino-cli compile --fqbn arduino:avr:nano firmware/CueReceiver
  arduino-cli compile --fqbn arduino:avr:nano --build-property compiler.cpp.extra_flags=-DCUE_PIXELS=96 firmware/CueReceiver
  arduino-cli compile --fqbn arduino:avr:nano --build-property compiler.cpp.extra_flags=-DCUE_POWER firmware/CueReceiver
else
  echo 'Board builds skipped. Install Arduino CLI, AVR core and Adafruit NeoPixel to check all builds.' >&2
fi
