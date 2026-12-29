# CueSprocket

**Turn a tap into a timed light show, even when the network is down.**

A visitor has six seconds to answer a beacon. A tag turns the lights amber. A phone turns them mint. If nobody responds, the light goes out. The same quest can run in a browser demo or drive a host with two small lighting controllers.

[Try the beacon](#try-the-local-station) · [Protocol v1](PROTOCOL.md) · [Contribute](CONTRIBUTING.md) · [Apache 2.0](LICENSE)

![Harbor beacon simulation showing an amber tag response, a mint phone response and an unanswered prompt](docs/beacon.gif)

[Silent MP4, 14 seconds](docs/beacon.mp4) / [Pi measurements](docs/field-test.md) / [Release notes](CHANGELOG.md)

The animation uses synthetic inputs and the simulator's scene evaluator. On a separate Raspberry Pi installation, two lighting controllers acknowledged all 90 paired updates within the 66.67 ms frame interval during Bluetooth speaker playback.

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

## What happens on a tap

1. The application identifies a player from a registered tag or an authenticated phone enrollment. It passes the same opaque player key for both.
2. Use `Session.tap_tag(pid, player, event)` or `Session.tap_phone(pid, ticket, event)`. The station processes the claim and interaction as one request. Ignored and rejected inputs leave the previous claim unchanged.
3. The package returns state and optional effects. The station saves progress, suppresses taps during exclusive playback and returns scene intents for the host to dispatch.
4. The Rust scheduler estimates clock offset. The Python encoder turns elapsed time into frames for two independent outputs. The firmware checks each frame before applying it and turns outputs off if the stream stops.

### Local persistence and phone lifecycle

Set `store_path:` on Session.start_link to use an Erlang DETS database. Use one application instance and one local file per station. A change to the quest slug or version requires migration or a new path. Store only serializable state. The process syncs each changed record before replying. Keep files private, stop the station before copying a backup and check storage errors before retrying effects. Storage and physical effect delivery are separate operations.

After authenticating a player, call `Session.issue_ticket(pid, player)` and keep the returned bearer ticket out of URLs, analytics and logs. Use a protected HTTP-only cookie with HTTPS for network deployments. Tickets expire after 12 hours. Reissue or use `Session.revoke_ticket(pid, player)` to invalidate a phone ticket. Revocation preserves progress and the station lease. Use a reliable system clock across reboots. The simulator uses synthetic enrollment on loopback only.

## Interactive scene protocol v1 (experimental)

See the [message definitions and wire examples](PROTOCOL.md) for exact boundaries and packet vectors.

A station can invite a choice during playback. In this example a tap after 200 ms switches both lighting outputs to a response immediately. Without a tap the prompt ends at 500 ms. Run after installing the scenes package.

```python
from hashlib import sha256
from cuesprocket_scenes import InteractiveScene, Track, packet

def solid(rgb, power):
    data = (bytes(rgb) * 152 + bytes([power])) * 8
    return Track(data, 500, sha256(data).hexdigest())

tracks = {'blue': solid([0, 0, 24], 0), 'green': solid([0, 32, 0], 32)}
plan = {'v': 1, 'start': 'prompt', 'nodes': {
    'prompt': {'track': 'blue', 'open_ms': 200, 'on': {'tap': 'reply'}, 'next': None},
    'reply': {'track': 'green', 'open_ms': 0, 'on': {}, 'next': None}}}
scene = InteractiveScene('demo_1', plan, tracks)
initial, _ = scene.step(0)
event = {'v': 1, 'run': initial['run'], 'visit': initial['visit'], 'action': 'tap'}
receipt, row = scene.step(250_000_000, event)
assert receipt['node'] == 'reply' and receipt['status'] == 'accepted'
strip, power = packet(row, False), packet(row, True)
assert scene.step(750_000_000)[0]['node'] is None
```

The plan, input and receipt are JSON objects. Use unique keys. Bind each track name to the same validated content before playback. Use a fresh run label per playback. Labels are ASCII identifiers up to 64 characters with hyphens also allowed. Limit each plan to 256 nodes and each node to 32 actions. A null destination ends playback. Cycles stop after 1,024 visits.

Serialize ticks and inputs on one station clock. Pass elapsed monotonic nanoseconds from the start of the run. The station authenticates the participant and maps a fresh scan or phone choice to an action. Keep raw tag IDs and tickets outside these messages. Preserve the original run and zero-based visit on retries. Debounce held tags before submission.

The window includes open_ms and excludes the track end. Expired nodes follow next at their scheduled boundary before input evaluation. The first accepted action starts its destination at receipt time and increments visit, even on a self-loop. A receipt identifies the resulting node and its start offset in started_ns. A null node yields blackout. Ticks report tick. Inputs report accepted, early, unknown, stale, invalid or finished. Ignored inputs never reset playback.

This is a host-side contract. Use matching wire version 2 receivers. The host handles transport, audio alignment and shutdown blackout. Only route input to interactive playback for explicitly enabled scenes.

## Scene playback primitives

With Python 3.9+ in a virtual environment, run the following from the repository root.

```sh
python -m pip install ./scenes
python -m unittest discover -s scenes
```

Each default 15 Hz row contains 152 RGB triples in physical order followed by one shared power duty byte. `Track(data, duration_ms, digest)` checks the length and SHA-256 hex digest. Use elapsed monotonic nanoseconds to skip missed frames. Send a blackout at shutdown. Use `play` for scheduling and `BinaryPlayer` for serial writes and acknowledgements.

```python
from hashlib import sha256
from cuesprocket_scenes import Track, packet

row = bytes([16, 0, 8]) * 152 + bytes([0])
track = Track(row, 60, sha256(row).hexdigest())
frame = track.frame_at(0)
assert len(packet(frame, tx=False)) <= 464
assert len(packet(frame, tx=True)) == 9
```

## Quest interface

With Elixir 1.14 or later in the 1.x series, run `cd quest && mix test`. A sibling Mix application can depend on `{:cuesprocket, path: "../quest"}`. Implement `CueSprocket.Package` and register trusted modules using `CueSprocket.Registry.new([MyApp.Switch])`. The [test quest](quest/test/registry_test.exs) demonstrates a tap that changes state. The host supplies persistence, media and device mappings.

### Interaction during playback

A scene intent can specify a string-valued `policy`. The station blocks input for the longest exclusive reservation in a batch. Other policies pass input to the quest package. The host interprets the policy when dispatching the next cue.

| Policy | Host and quest behavior |
| --- | --- |
| exclusive (default) | Hold new taps through the scheduled end. |
| interactive | The package checks the run, visit and choice window. Replace the prompt on an accepted choice. |
| interruptible | The package decides which events may cancel playback. Stop the old output before replacement. |
| nonblocking | Let unrelated activity continue alongside this cue. |

The station does not drive devices or arbitrate competing outputs. The simulator demonstrates interactive prompts followed by exclusive responses. Confirmed delivery accepts only exclusive batches so a second interaction cannot overwrite an unresolved batch.

### Storage cost and recovery

A first change writes a checkpoint. Up to 32 further changes each replace one journal slot. The next change writes a complete checkpoint with a new generation. Older slots are ignored and reused in order. Recovery reads at most 33 records and rejects a gap followed by a newer change in the same generation. This bounds the record count, not the number of players or the physical file size.

A normal tap stores the affected player and changed station fields. A ticket change saves the current ticket map so that deletions survive restart. A change to a pending delivery saves its updated batch. Every successful change still waits for DETS sync. These checks cover station process restarts. They cannot recover a lost disk or guarantee delivery of a physical effect. Back up a stopped station and preserve the file if recovery fails. Do not point a new build at an earlier format and expect automatic migration.

### Confirmed delivery and recovery

For a station that must recover interrupted shows, start with a **new** local file and pass `delivery: :confirmed` and `store_path: path` to Session.start_link. Both modes use storage format 3. Its header binds the file to a delivery mode, package slug and package version. Earlier snapshot files are rejected and left in place. Back up a stopped station before changing modes. Opening a file under the wrong mode fails. Switching to an empty file does not migrate progress.

1. Validate all referenced media before accepting a tap. Scene intents require a positive duration in milliseconds of at most 600,000 and may start up to 120,000 ms in the future.
2. On startup and after each accepted tap, read `Session.pending(pid)`. A pending batch includes the player, creation time, scenes and a stable delivery ID. Progress and the batch are synchronized together. New taps wait until resolution.
3. Deduplicate playback by batch ID and scene index. After an interruption, decide whether to resume, replay or explicitly skip the show. A crash between playback and confirmation can leave an already played batch pending. Avoid automatically replaying it.
4. After a scene completes, record its zero-based index durably under the delivery ID and call Session.acknowledge(pid, id, index). On restart supply completed_scenes: %{id => [0, 1]} to start_link with the actual saved receipts. Recovery consumes consecutive receipts and releases fully confirmed batches. Resume at next_index (zero for older batches). Review any uncertain effect before retrying it.
5. Call `Session.resolve(pid, batch.id, :completed)` after completion, or use `:skipped` for a deliberate skip. An obsolete ID cannot release another batch. UI events and notifications are transient.

## Rust device library

Run `cargo test --manifest-path agent/Cargo.toml --all-features` from the repository root. To use the crate from a sibling project, add this dependency to Cargo.toml and select the features you need.

```toml
[dependencies]
cuesprocket-agent = { path = "../cuesprocket/agent", features = ["audio", "rfid"] }
```

The default library includes clock offset estimation, scene parsing, command scheduling, LED duration limits and hardware traits. Enable the optional `rfid` feature for `pn532::Pn532Scanner::open` over HSU serial. Import `hardware::BandScanner` for polling and rearming. Configure the port, baud rate, timeout, reader name, absence window, rescan window and autobaud in the host. Keep tag identifiers local and out of logs. The host supplies network transport and the application lifecycle. The audio feature resolves local files through a host manifest and launches the configured player. The JSON strip and power drivers and their `usb` and `legacy-json` features were removed. Use matching wire v2 receivers for binary playback. Check `worker_error` for an abnormal audio process exit. Speaker connectivity remains unknown without feedback.

## Optional wearable broadcasts

Enable the Rust agent's `ble` feature. Without it the wearable modules are excluded. A normal build or test never opens a controller. This example constructs and checks an advertisement in memory.

~~~rust
use cuesprocket_agent::magicband::Light;
let ad = Light::Rgb6([12, 30, 48]).advertisement(None).unwrap();
assert_eq!(ad.bytes().len(), 19);
~~~

### Hardware boundary

- [ble.rs](agent/src/ble.rs) provides a Radio trait, bounded manufacturer data and a Broadcaster that serializes replacement. Use Advertisement::manufacturer for your own non-connectable devices. Supply your own permitted company identifier and 1–24 bytes. Legacy packets are limited to 31 bytes including flags and framing.
- [ble_linux.rs](agent/src/ble_linux.rs) implements Radio over Linux HCI. Select a powered, dedicated advertising adapter by index and supply the speaker adapter index separately. LinuxRadio::new rejects a shared index and duplicate in-process ownership. The host must verify the mapping after reboot and exclude other processes from that adapter. The system must permit Bluetooth controller access. The library does not pair devices, change audio routing or power up controllers.
- [magicband.rs](agent/src/magicband.rs) implements BandEffectEmitter. MagicBand+ is an experimental compatibility target. The profile uses company ID 0x0183, random static advertising addresses, 20 ms ADV_IND and a default three-second window. Advertisements are visible to nearby devices. Use only in a controlled space with consenting participants. Controller success does not prove a band reacted.

For a live Linux host, construct MagicBand::new(LinuxRadio::new(advertising_index, Some(speaker_index))?) and retain it for the scene. Call emit_effect from a dedicated device worker at the scheduled cue time. Starting and replacing an effect wait for controller responses. Keep these calls off the frame loop. Drop expired work instead of replaying it. Call stop on scene cancellation and shutdown. The timer ends advertising on expiry. A process crash or disconnected adapter can prevent cleanup, so check controller state before reuse.

| Effect | Input |
| --- | --- |
| rgb6 | Integer red, green and blue from 0 through 63, optional vibration code 5, 6, 7, 8, 10 or 11 |
| wake or fast_ping | Explicit wake request |
| off | Broadcast a light-off command |
| stop | End local advertising without transmitting a new effect |
| Registered name | Supply a preset or light_mode string, or use the name as the effect |

The typed Light API also supports a single five-bit color (timing 3, 4, 6 or 9 and mask 0–4), dual colors and five independent colors. Duration precedence is broadcast_duration_ms, duration_ms, seconds, then broadcast_seconds. Valid windows are 100–30,000 ms. Broadcast duration and the wearable's local effect duration are independent.

Use register(name, body) for permitted host-owned presets. Pass decoded manufacturer bytes without flags or company ID. Register mode aliases explicitly. The adapter checks framing and length only. No preset database, choreography, observed device addresses or personal identifiers ship with the adapter. Health reports controller lifecycle only. Recreate the adapter after persistent controller failure.

### Compatibility sources

The Linux transport derives from the station driver. The adapter implements the packet layouts described in [Haw8411's MagicBand+ Lights](https://github.com/Haw8411/magic-band-plus-lights/blob/f0fd00b66f04960644d268547113270443bbc506/protocols/magicband.c). That project credits [EMCOT](https://emcot.world/Disney_MagicBand%2B_Bluetooth_Codes) for example payloads. CueSprocket builds colors from input values and implements fixed operations including the wake command, which matches the upstream CC_2 example. It does not ship either project's command catalog, media or device captures. The [upstream MIT notice](https://github.com/Haw8411/magic-band-plus-lights/blob/f0fd00b66f04960644d268547113270443bbc506/LICENSE) is preserved in [magicband.rs](agent/src/magicband.rs). Keep it with the adapter. MagicBand and MagicBand+ are trademarks of Disney Enterprises, Inc. This project is independent and has no Disney affiliation or endorsement.

Run `cargo test --manifest-path agent/Cargo.toml --features ble` for mock-radio, controller response and generated packet checks. Before deploying, verify expiry, cancellation, speaker isolation and visual response with your own equipment.

## Binary receiver

Run `python3 firmware/check.py` with a C++11 compiler. This uses generated rows from the Python encoder to test both receiver sizes without physical devices. It checks corrupt frames, interrupted transfers, recovery and timer rollover.

The CueReceiver sketch accepts only the binary stream at 115200 baud. It cannot answer the JSON drivers' discovery commands. Keep existing dual-mode firmware installed on hosts using those drivers. To embed binary reception in another sketch, include Receiver.h, feed bytes with the current millis() value and poll during idle periods. The sink applies validated data and switches off after more than 320 ms without a valid frame.

The default sketch targets 152 GRB pixels on D6 with Adafruit NeoPixel. Defining CUE_POWER at compile time selects active-high PWM on D9 instead. Both builds echo protocol 1, sequence and payload width after latching. Validate board memory, timing and output polarity before deployment.

### Choosing a physical layout

For a 96-pixel strip compile with `-DCUE_PIXELS=96`. Choose the same layout when constructing every Track and ReceiverProfile. The initial blackout checks the compiled payload width at 115200 baud. A mismatched width fails the handshake. Verify the physical port mapping and firmware before attaching outputs.

~~~python
from cuesprocket_scenes import FrameFormat, ReceiverProfile, Track
layout = FrameFormat(pixels=96, fps=20)
profile = ReceiverProfile(layout=layout)
track = Track(data, duration_ms, digest, layout=layout)
~~~

See [wire sizes and rate bounds](PROTOCOL.md). Lowering active_pixels alone preserves the existing firmware packet size.

### Playback with a soundtrack

Use one host clock for a continuous soundtrack and both lighting outputs. Pass a fresh scene and a dedicated audio handle with three methods. The host resolves and validates the asset before playback. The handle's start() launches playback asynchronously, check() raises if playback fails, and stop() releases the handle even after partial startup. Keep all three calls bounded. The host owns the serial port lifetime.

~~~python
from cuesprocket_scenes import BinaryPlayer, ReceiverProfile, play

profile = ReceiverProfile(active_pixels=96, brightness_per_mille=250,
                          power_limit=128, audio_lead_ms=0)
player = BinaryPlayer(scene, strip, power, profile=profile)
receipt = play(player, audio, poll=next_event, cancelled=stop_requested)
~~~

Pass nonblocking callbacks. next_event() returns an event or None. stop_requested() returns a boolean. Cancellation returns None. Normal completion returns the final receipt. Errors propagate after cleanup. A scene transition changes lighting while the same soundtrack continues. The host decides when to start a different soundtrack.

The default NANO_V2 profile keeps all 152 pixels, a 375 per mille RGB scale, the full 0–255 input duty range and zero audio lead. Reducing active_pixels alone keeps the physical width with unused pixels black. Limits can only reduce output. For a delayed speaker, measure the extra audio latency relative to the lights and set audio_lead_ms between 0 and 5000. Playback clears both outputs before starting the audio and delays the lighting timeline by that amount. The clock starts when start() returns. No speaker feedback is assumed.

The virtual-hour regression runs 30 consecutive two-minute nodes with a simulated 45 ms acknowledgement delay. It checks 54,000 scheduled rows plus initial and final blackout on each port. This covers host scheduling. Measure actual audio drift, serial timing and power-off behavior separately on hardware.

### Transitions and shared devices

Pass NodeAudio({"intro": intro, "response": response}) to play for per-visit audio. Each prevalidated handle provides start_at(offset_ns), check() and stop(). Stop precedes replacement. Missing nodes are silent. The offset lets the handle seek past missed time. Audio lead applies at initial launch. Subsequent transitions require low-latency handles.

Share one OutputGroup per physical output pair. Call group.play(run, factory, interruptible=True) with a fresh run ID. The factory opens the pair and returns (player, audio) only after acquiring ownership. A busy group rejects another owner. From a separate control thread call group.cancel(run), wait for play to return and then request replacement. A stale run cannot cancel the next one. Use separate groups for independent hardware.

### Paired binary playback

Use two dedicated, already initialized serial ports at 115200 baud, with pySerial-compatible reads and writes. Set both read and write timeouts to 80 ms on each port. Wait for the boards to finish booting before playback. Keep legacy JSON drivers off these ports.

~~~python
from time import monotonic_ns
from cuesprocket_scenes import BinaryPlayer

# For lighting alone the host can supply its own 15 Hz loop.
with BinaryPlayer(scene, strip, power) as player:
    start = monotonic_ns()
    for event in ticks():  # None on ticks without input
        receipt = player.step(monotonic_ns() - start, event)
        if player.closed:
            break
~~~

The player writes both frames before reading acknowledgements and sends blackout on completion or cancellation. By default a short write, disconnect or invalid acknowledgement ends the run and triggers independent best-effort blackout writes. The receiver watchdog handles unreachable outputs. Acknowledgements echo the protocol, sequence and payload width. After an error, close both ports, reinitialize the boards and create a fresh player. Never replay queued frames to catch up.

To opt into reconnect, pass reopen=open_pair and retries=3 to BinaryPlayer. The player owns both ports in this mode. The factory must return two fresh initialized ports in strip and power order, bound its own open time and clean up partial opens. On an I/O failure the player closes both, backs off from 50 ms exponentially and requires a confirmed blackout before the next tick. Retry limits range from zero to five. The original scene clock keeps running. Check player.health() for state, cumulative attempts, recoveries and the last paired acknowledgement in monotonic nanoseconds. An acknowledgement confirms packet acceptance only.

Before connecting a live installation, test with unloaded outputs. Verify port identity, blackout on each disconnect, recovery after reconnect, held-tag behavior and audio alignment. An audio worker running does not establish speaker connectivity. Treat a Bad clock snapshot as unusable for synchronized starts.

## Verification and attribution

Run `sh verify.sh` from the repository root with Python 3.9+, C++11, Elixir 1.15+, Hex and Rust. The script tests a temporary copy of the committed revision (HEAD). Dependencies may need internet access on first use. Board compilation also requires Arduino CLI, the AVR core and Adafruit NeoPixel. A skipped board build leaves hardware qualification pending.

The [Harbor beacon animation](docs/beacon.mp4) and GIF use generated graphics, synthetic events and the [beacon evaluator](simulator/beacon.py). Both are silent. The visualization shows a choice, its response and the timeout path. It is separate from the [physical measurements](docs/field-test.md). The Rust and Elixir modules and receiver derive from the project’s scanner implementation. The host supplies its own content and player configuration. Review third-party dependencies and any compiled firmware separately before distribution.

## Before sharing

Manually review the source, history, commit messages, third-party notices and built distributions separately. Keep deployments, real identifiers, artwork, recordings and show data outside this repository. Use synthetic fixtures.

## License

CueSprocket is licensed under the [Apache License, Version 2.0](LICENSE). Third-party dependencies retain their own licenses. The project license does not grant rights to media supplied by users.

## Reproduce timing and failure tests

Run cargo run --release --manifest-path agent/Cargo.toml --example leases to measure the median of five synthetic schedules per size. This measures lease normalization on sorted cues, excluding input construction. Compare the same machine, compiler and build profile. The reverse traversal indexes the next off command per zone while retaining stable ordering at equal timestamps.

Use python3 -m unittest discover -s scenes for narrow windows, cancellation and a virtual hour of playback. Run python3 firmware/check.py for host-side receiver tests. Hardware acceptance still requires measuring latch skew, unplugging each output and watching watchdog recovery. Use Track.from_file(path, duration_ms, digest) for immutable assets and call close() when done. Keep mapped files unchanged throughout the run.

### Receiver wire version 2

Update both receivers and the host together. The graph format stays unchanged. Firmware checks exercise packed and raw frames, CRC rejection, cancellation and watchdog transitions. Use the raw encoder option compress=False when comparing encoded values. On selectable serial descriptors the scheduler waits for readiness, input windows or the next deadline. The wait_readable callback accepts pending ports and a timeout in seconds for alternate event loops.

On Linux the agent's ble feature includes catalog::Catalog. Load one or more local manifests with id, slot, duration_ms and sha256 fields. Each ID names a sibling .rgb file. Rebuild the index when current returns false. Prewarming and lookups share a 64-entry least-recently-used cache. Replace files atomically while idle.
