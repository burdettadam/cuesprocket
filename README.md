# CueSprocket

CueSprocket turns a tag scan or phone tap into a timed light show. It tracks quest progress locally, so players can keep going offline.

![Harbor beacon simulation showing amber for a tag, mint for a phone and darkness on timeout](docs/beacon.gif)

**[Download the offline demo](https://github.com/burdettadam/cuesprocket/raw/refs/heads/main/docs/beacon.html)** and open the HTML file in a browser. Try both taps or drop a controller reply. No installation required.

[Engineering case study](docs/engineering.md) ? [Hardware reference](docs/hardware.md) ? [Pi measurements](docs/field-test.md)

## Try the local station

For the full simulator, install Python 3.9+, Elixir 1.15+ and Hex. Run from the repository root. The first launch downloads dependencies.

~~~sh
elixir simulator/run.exs --check
elixir simulator/run.exs
~~~

Open [the local station](http://127.0.0.1:4080) and press **Start 6-second choice**. After a quarter second, scan the simulated tag for amber or tap the phone for mint. Each choice advances the quest one segment. Let the timer expire and the beacon goes dark without advancing.

## How it works

![A tag or phone triggers the Elixir station. The host routes scenes to a browser or lighting controllers and can schedule audio and Bluetooth through Rust.](docs/architecture.svg)

I built CueSprocket so I could change a show without reflashing the controllers. The [station](quest) remembers each player's progress. The [scene evaluator](scenes) uses elapsed time to select matching strip and power frames at 15 Hz. The [controllers](firmware) shut off after more than 320 ms without a valid frame.

## Build your own

Start with the [interactive Python example](examples/interactive-player/run.py) or the [Rust station](examples/linux-station). The [integration guide](docs/integration.md) covers the package APIs, hardware setup and [wearable adapter sources](docs/integration.md#compatibility-sources).

[Protocol v1](PROTOCOL.md) · [Contributing](CONTRIBUTING.md) · [Release notes](CHANGELOG.md) · [Apache 2.0](LICENSE)
