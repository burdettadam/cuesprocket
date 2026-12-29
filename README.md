# CueSprocket

**Turn a tap into a timed light show, even when the network is down.**

A visitor has six seconds to answer a beacon. A tag turns the lights amber. A phone turns them mint. If nobody responds, the light goes out. The same quest can run in a browser demo or drive a host with two small lighting controllers.

[Try the beacon](#try-the-local-station) · [Protocol v1](PROTOCOL.md) · [Contribute](CONTRIBUTING.md) · [Apache 2.0](LICENSE)

![Harbor beacon simulation showing an amber tag response, a mint phone response and an unanswered prompt](docs/beacon.gif)

[Silent MP4, 14 seconds](docs/beacon.mp4) / [Pi measurements](docs/field-test.md) / [Release notes](CHANGELOG.md)

The animation uses synthetic inputs and the simulator's scene evaluator. In the rc.1 Raspberry Pi bench test, two lighting controllers acknowledged all 90 paired updates within the 66.67 ms frame interval during Bluetooth speaker playback.

## Why I built it

I wanted a physical prop that could remember a player's progress and respond to a new choice while a scene was running. Storing a growing library of shows on small controllers made every change a firmware change. I moved the tracks and timing decisions to the host. The controllers now need only the current frame and a way to turn themselves off if updates stop.

That split made three engineering decisions especially important.

| Problem | Design | How to check it |
| --- | --- | --- |
| A delayed tap can arrive after a loop returns to the same prompt. | Pair a fresh run label with a visit counter. Each accepted transition consumes one visit. | [Retry and boundary tests](scenes/test_scenes.py) |
| A busy host can miss frames. | Select the row from elapsed monotonic time at 15 Hz. Derive strip and power packets from the same row. | [Scene encoder](scenes/cuesprocket_scenes.py) |
| A cable can drop out in the middle of a show. | Check each packet before applying it and turn the output off after more than 320 ms without a valid frame. | [Receiver tests](firmware/check.cpp) |

## Architecture

```mermaid
flowchart TD
  Tag["Tag scan"] --> Station["Elixir station"]
  Phone["Phone ticket"] --> Station
  Station --> State["Local quest progress"]
  Station --> Host["Host dispatch"]
  Host --> Scene["Python scene evaluator"]
  Host --> Agent["Optional Rust scheduler and drivers"]
  Scene --> Demo["Browser preview"]
  Scene --> Row["One timed row at 15 Hz"]
  Row --> Strip["Strip receiver"]
  Row --> Power["Power receiver"]
  Strip -.->|Sequence and width| Host
  Power -.->|Sequence and width| Host
  Agent --> Audio["Host audio player"]
  Agent --> Radio["Optional Linux BLE"]
```

The diagram shows the integration points. The local demo connects the Elixir station to Python and previews the response in a browser. A physical installation supplies its own dispatch, serial transport and audio player. The two Nano targets can be tested without flashing a board.

**Start with one component.** Use [scenes](scenes) for track validation and binary framing, [quest](quest) for session ownership and persistence, [agent](agent) for clock estimation and optional device adapters, or [firmware](firmware) for the receiver. Install from source. No package registry is required for CueSprocket itself.

## Try the local station

Install Python 3.9+ (python3), Elixir 1.15+ and Hex, then run the following from the repository root. The first launch downloads dependencies. The demo binds to loopback and uses synthetic players. No hardware or media files are required.

```sh
elixir simulator/run.exs --check
elixir simulator/run.exs
```

Open http://127.0.0.1:4080. Select **Sound cues** if desired and press **Start 6-second choice**. Wait a quarter second and scan the tag for amber or tap the phone for mint. Each successful response advances one segment and locks playback for 800 ms. Try the other input on a second run. An unanswered prompt leaves progress unchanged. The station rejects a late response, even after a loop or reload. Pause suppresses input while the deadline continues. Restart discards the prompt.

The simulator calls the Python scene evaluator once per prompt or choice. The station validates the ticket or synthetic tag, owns the monotonic timer and serializes choices. The evaluator sees only a random run label, elapsed time and source. It returns a receipt with simulated strip and power values. The browser schedules a short optional indicator tone and light bar together using the audio output timestamp when available. This previews local timing. The Pi agent still owns the hardware and speaker.

For ordinary play, scan a tag without starting a choice. Try the second player to see the occupied response. Pause and resume the quest, then use the phone to advance the same beacon. Allow half a second for each cue. The default demo starts fresh on each launch. To try restart recovery, set a private path outside the checkout and launch twice with the same path.

```sh
umask 077
CUESPROCKET_DB="$HOME/.local/state/cuesprocket/beacon.dets" elixir simulator/run.exs
```

Pause after a scan, restart the process and reload the page. The segment count and pause should return. Resume and tap the phone. The page models a single registered browser. Each page load issues a new demo ticket, replacing the previous one.

`CueSprocket.Session` runs one process per station. The host resolves trusted player keys before calling `claim/3` with `:phone` or `:rfid`. Use `interact/3` to get a result with state, scene intents, UI events and notifications. A successful package callback returns `{:ok, %{state: new_state}}` with optional output lists. The two-hour lease excludes other players. Entertainment mode reserves the current player until resumed. The host owns authentication and chooses the persistence policy. Never expose the demo admin controls on a public network.

## Run an example

Run these from the root with Python 3.9+ in a virtual environment and Rust 1.87+ for the station. All three use generated input. No radio or serial port opens by default.

~~~sh
python -m pip install ./scenes
python examples/basic-player/run.py
python examples/interactive-player/run.py
cargo run --manifest-path examples/linux-station/Cargo.toml --features ble
~~~

The [basic player](examples/basic-player/run.py) prints separate strip and power statistics. For unloaded wire v2 receivers, install pyserial and supply --live STRIP_PORT POWER_PORT after checking port identity. The [choice example](examples/interactive-player/run.py) switches tracks on a simulated tap. The [Rust station](examples/linux-station) schedules lighting and previews optional advertising bytes in memory.

See the [integration guide](docs/integration.md) for package APIs, persistence, recovery, health metrics, audio, hardware and the [wearable compatibility sources](docs/integration.md#compatibility-sources). The optional adapter includes the upstream MIT notice. Keep it with the source.

## Verification and attribution

Run `sh verify.sh` from the repository root with Python 3.9+, C++11, Elixir 1.15+, Hex and Rust. The script tests a temporary copy of the committed revision (HEAD). Dependencies may need internet access on first use. Board compilation also requires Arduino CLI, the AVR core and Adafruit NeoPixel. A skipped board build leaves hardware qualification pending.

The [Harbor beacon animation](docs/beacon.mp4) and GIF use generated graphics, synthetic events and the [beacon evaluator](simulator/beacon.py). Both are silent. The visualization shows a choice, its response and the timeout path. It is separate from the [physical measurements](docs/field-test.md). The Rust and Elixir modules and receiver derive from the project’s scanner implementation. The host supplies its own content and player configuration. Review third-party dependencies and any compiled firmware separately before distribution.

## Before sharing

Manually review the source, history, commit messages, third-party notices and built distributions separately. Keep deployments, real identifiers, artwork, recordings and show data outside this repository. Use synthetic fixtures.

## License

CueSprocket is licensed under the [Apache License, Version 2.0](LICENSE). Third-party dependencies retain their own licenses. The project license does not grant rights to media supplied by users.
