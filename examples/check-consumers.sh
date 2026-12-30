#!/bin/sh
# Consume the public APIs outside the source tree. Run one target or all.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
case ${1:-all} in
  python)
    python3 -m venv env
    cp -R "$root/scenes" scenes
    env/bin/python -m pip wheel --no-deps -w wheels ./scenes
    env/bin/python -m pip install --no-deps wheels/*.whl
    for example in basic-player interactive-player; do
      cp "$root/examples/$example/run.py" run.py
      env/bin/python -I run.py
    done
    env/bin/python -I -c 'from cuesprocket_scenes import packet, BLACKOUT; assert len(packet(BLACKOUT, False)) == 77 and len(packet(BLACKOUT, False, cancel=True)) == 464 and len(packet(BLACKOUT, True)) == 9'
    ;;
  rust)
    mkdir src
    cat > Cargo.toml <<TOML
[package]
name = "wire-consumer"
version = "0.0.0"
edition = "2021"
[dependencies]
cuesprocket-agent = { path = "$root/agent", default-features = false }
TOML
    cat > src/main.rs <<'RS'
use cuesprocket_agent::wire::{encode, Command};
fn main() {
    for width in 0..=457 {
        let bytes = vec![0; width];
        for seq in [0, 127, 128, 16383, 16384] {
            let frame = encode(&bytes, seq, Command::Blackout);
            let valid = width == 1 || (3..=456).contains(&width) && width % 3 == 0;
            assert_eq!(frame.is_some(), valid && seq < 16384);
            if let Some(data) = frame { assert_eq!(data.len(), width + 8); }
        }
    }
}
RS
    cargo run --quiet
    ;;
  elixir)
    cat > mix.exs <<'EX'
defmodule External.MixProject do
  use Mix.Project
  def project do
    [app: :external, version: "0.0.1", deps: [{:cuesprocket, path: System.fetch_env!("QUEST")}]]
  end
end
EX
    QUEST="$root/quest" mix run -e 'alias CueSprocket.Session; {:error, :invalid_ticket} = Session.tap_phone(nil, "bad", %{})'
    ;;
  arduino)
    mkdir Standalone CueReceiver
    cp "$root/firmware/CueReceiver/Receiver.h" CueReceiver/
    cat > Standalone/Standalone.ino <<'INO'
#include <Receiver.h>
cuesprocket::Receiver<1> receiver;
struct Sink {
    void stage(uint16_t, uint8_t) {}
    void apply() {}
    void off() {}
    void ack(uint16_t, uint16_t) {}
} sink;
void setup() { Serial.begin(115200); }
void loop() {
    if (Serial.available()) receiver.feed(Serial.read(), millis(), sink);
    receiver.poll(millis(), sink);
}
INO
    arduino-cli compile --fqbn arduino:avr:nano --library "$work/CueReceiver" Standalone
    ;;
  all) for target in python rust elixir arduino; do sh "$root/examples/check-consumers.sh" "$target"; done ;;
  *) exit 2 ;;
esac
