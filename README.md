# CueSprocket

[![CI](https://github.com/burdettadam/cuesprocket/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/burdettadam/cuesprocket/actions/workflows/ci.yml) [![Release](https://img.shields.io/github/v/release/burdettadam/cuesprocket)](https://github.com/burdettadam/cuesprocket/releases)

CueSprocket turns a tag scan or phone tap into a timed light show. It tracks quest progress locally, so players can keep going offline.

![Harbor beacon simulation showing amber for a tag, mint for a phone and darkness on timeout](docs/beacon.gif)

**[Try the interactive demo](https://burdettadam.github.io/cuesprocket/)** — Play Harbor Lights and scrub the waveform to follow the LED ring, wireless lights and Bluetooth wristband.

[Engineering case study](docs/engineering.md) | [Hardware reference](docs/hardware.md) | [Pi measurements](docs/field-test.md) | [Test results](docs/qualification.md)

## Try the local station

On Linux, install Python 3.9+, a C++11 compiler, Elixir 1.15+ and Hex. The [reference station](docs/station.md) downloads dependencies on first use.

~~~sh
python3 simulator/station.py
~~~

Open [the local station](http://127.0.0.1:4080) and press **Start 6-second choice**. Scan the simulated tag for amber or tap the phone for mint.

## How it works

![A tag or phone triggers the Elixir station. The host routes scenes to a browser or lighting controllers and can schedule audio and Bluetooth through Rust.](docs/architecture.svg)

I built a tag reader with a Raspberry Pi and two Arduino Nanos. I wanted to change the show without reflashing either board. The [station](quest) remembers each player's progress. The [scene evaluator](scenes) uses elapsed time to select matching strip and power frames at 15 Hz. The [controllers](firmware) shut off after more than 320 ms without a valid frame.

## Build your own

Start with the [interactive Python example](examples/interactive-player/run.py) or the [Rust station](examples/linux-station). See [integration](docs/integration.md) and [wearable sources](docs/devices.md#compatibility-sources).

[Protocol v1](PROTOCOL.md) · [Contributing](CONTRIBUTING.md) · [Release notes](CHANGELOG.md) · [Apache 2.0](LICENSE)
