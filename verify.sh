#!/bin/sh
# Test committed HEAD in a temporary directory.
set -eu
cd "$(dirname "$0")"
for cmd in python3 c++ mix elixir cargo; do
  command -v "$cmd" >/dev/null || { echo "Missing $cmd" >&2; exit 1; }
done
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/source"
if [ -e .git ]; then
  git archive --format=tar HEAD > "$work/head.tar"
else
  # GitHub source archives do not include a .git directory.
  tar -cf "$work/head.tar" agent scenes quest firmware simulator examples docs/beacon.html
fi
tar -xf "$work/head.tar" -C "$work/source"
cd "$work/source"
python3 -m unittest discover -s scenes
PYTHONPATH=scenes python3 examples/basic-player/run.py
PYTHONPATH=scenes python3 examples/interactive-player/run.py
cargo run --manifest-path examples/linux-station/Cargo.toml --features ble
python3 firmware/check.py
python3 simulator/check_faults.py
python3 simulator/check_restart.py
python3 simulator/conformance.py
python3 simulator/endurance.py --seconds 30
python3 simulator/trace.py --check
(cd quest && mix test)
python3 simulator/station.py --check
cargo test --manifest-path agent/Cargo.toml --all-features
cargo test --manifest-path agent/Cargo.toml --no-default-features
if command -v arduino-cli >/dev/null; then
  sh firmware/build.sh
else
  echo 'Board builds skipped. Install Arduino CLI, AVR core and Adafruit NeoPixel to check all builds.' >&2
fi
