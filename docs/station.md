# Run the reference station

From a Linux checkout with Python 3.9+, C++11, Elixir 1.15+ and Hex, run the following. The first launch resolves the web dependencies. No board, cloud account, Rust installation or media library is needed.

~~~sh
python3 simulator/station.py
~~~

Open http://127.0.0.1:4080. Choose **Start 6-second choice**, wait at least 250 ms and use a tag or phone. A choice advances the segment once. Try waiting out the next prompt. Refresh health after playback to see separate strip and power counters. The browser preview and optional sound are illustrative.

The launcher compiles two temporary shared libraries from [virtual.cpp](../firmware/virtual.cpp). The Elixir session decides whether to accept an input. It sends admitted effects through its Python port to one worker that owns both links. The station orders admission and output dispatch in a single mailbox. Each command has a generation. The worker ignores older or repeated generations, including cues delayed past a pause. OutputGroup owns cancellation through blackout. A replacement waits for the previous worker to finish. These generations belong to one worker lifetime and are independent of persisted quest progress. The worker uses the production scheduler, packet encoder, watchdog and acknowledgements. It reports playback errors separately from accepted progress. Progress and physical effects are not atomic. For durable delivery see [confirmed receipts](sessions.md#confirmed-delivery-and-recovery).

## Restart

Choose a private, writable directory outside the checkout. Restart with the same path and refresh the browser. Progress and pause state persist. An in-flight choice expires on process restart. Refreshing replaces the browser ticket.

~~~sh
umask 077
mkdir -p "$HOME/.local/state/cuesprocket"
CUESPROCKET_DB="$HOME/.local/state/cuesprocket/demo.dets" python3 simulator/station.py
~~~

The station binds to loopback. Keep its synthetic identities and demo administration controls local. For just the browser preview run *elixir simulator/run.exs*. To check the full stack without listening on a port run *python3 simulator/station.py --check*.

## Optional serial transport

Only after the [hardware checks](hardware.md), install pyserial in the Python environment, verify both device paths with the loads disconnected and pass **--live STRIP_PORT POWER_PORT** to the launcher. This explicitly enables both real outputs including PWM. The 152-pixel wire v2 board comes first. Never use a guessed port order. The automated checks refuse live mode. The reference app has no BLE transmitter and uses simulated reader inputs.

## Single-file browser lab

Save [beacon.html](beacon.html) and open it locally. No dependencies or network requests are required. Play Harbor Lights to see the LED ring, coil-powered LEDs and Bluetooth wristband follow the firework sounds. If the browser blocks audio, the scene continues silently. Tap **Enable sound** to retry. Drag the waveform to inspect a row. Expand **Explore tag choices and receiver faults** for the separate choice preview and link tests. The lab runs two independent C++ receivers compiled to WebAssembly. Its host model samples at 15 Hz and uses one changing test row per step. Speed controls only the viewing rate. Pause and step through late replies, or unplug one simulated receiver. Uncheck disconnect before retries run out or reset to start a fresh pair. The byte counts include cancellation packets. The displayed output comes from the receiver sink. The model excludes USB transfer and physical LED timing.

[Build and test instructions](qualification.md)
