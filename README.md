# CueSprocket

CueSprocket turns a tag scan or phone tap into a timed light show. It tracks quest progress locally, so players can keep going offline.

![Harbor beacon simulation showing amber for a tag, mint for a phone and darkness on timeout](docs/beacon.gif)

## Try the local station

You need Python 3.9+ (`python3`), Elixir 1.15+ and Hex. The first run downloads dependencies. No hardware or media files are required.

Run these commands from the repository root.

~~~sh
elixir simulator/run.exs --check
elixir simulator/run.exs
~~~

Open [the local station](http://127.0.0.1:4080) and press **Start 6-second choice**. After a quarter second, scan the simulated tag for amber or tap the phone for mint. Each choice advances the quest one segment. Let the timer expire and the beacon goes dark without advancing.

## How it works

![A tag or phone triggers the Elixir station. The host routes scenes to a browser or lighting controllers and can schedule audio and Bluetooth through Rust.](docs/architecture.svg)

I built CueSprocket so I could change a show without reflashing the controllers. The [station](quest) remembers each player's progress. The [scene evaluator](scenes) uses elapsed time to select matching strip and power frames at 15 Hz. The [controllers](firmware) shut off after more than 320 ms without a valid frame.

In a [Raspberry Pi bench test](docs/field-test.md), both controllers acknowledged all 90 paired updates within the 66.67 ms frame interval while a Bluetooth speaker played audio.

## Build your own

Start with the [interactive Python example](examples/interactive-player/run.py) or the [Rust station](examples/linux-station). The [integration guide](docs/integration.md) covers the package APIs, hardware setup and [wearable adapter sources](docs/integration.md#compatibility-sources).

[Protocol v1](PROTOCOL.md) · [Contributing](CONTRIBUTING.md) · [Release notes](CHANGELOG.md) · [Apache 2.0](LICENSE)
