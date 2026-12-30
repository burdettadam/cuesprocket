# Transport, timing and health

[Integration](integration.md) / [Protocol](../PROTOCOL.md)

## Binary receiver

Run `python3 firmware/check.py` with a C++11 compiler. This uses generated rows from the Python encoder to test both receiver sizes without physical devices. It checks corrupt frames, interrupted transfers, recovery and timer rollover.

The CueReceiver sketch accepts only the binary stream at 115200 baud. It cannot answer the JSON drivers' discovery commands. Keep existing dual-mode firmware installed on hosts using those drivers. To embed binary reception in another sketch, include Receiver.h, feed bytes with the current millis() value and poll during idle periods. The sink applies validated data and switches off after more than 320 ms without a valid frame.

The default sketch targets 152 GRB pixels on D6 with Adafruit NeoPixel. Defining CUE_POWER at compile time selects active-high PWM on D9 instead. Both builds echo wire protocol 2, sequence and payload width after latching. Validate board memory, timing and output polarity before deployment.

### Choosing a physical layout

For a 96-pixel strip compile with `-DCUE_PIXELS=96`. Choose the same layout when constructing every Track and ReceiverProfile. The initial blackout checks the compiled payload width at 115200 baud. A mismatched width fails the handshake. Verify the physical port mapping and firmware before attaching outputs.

~~~python
from cuesprocket_scenes import FrameFormat, ReceiverProfile, Track
layout = FrameFormat(pixels=96, fps=20)
profile = ReceiverProfile(layout=layout)
track = Track(data, duration_ms, digest, layout=layout)
~~~

See [wire sizes and rate bounds](../PROTOCOL.md). Lowering active_pixels alone preserves the existing firmware packet size.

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

The synchronous step method writes both frames before reading acknowledgements and sends blackout on completion or cancellation. By default a short write, disconnect or invalid acknowledgement ends the run and triggers independent best-effort blackout writes. The receiver watchdog handles unreachable outputs. Acknowledgements echo the protocol, sequence and payload width. After an error, close both ports, reinitialize the boards and create a fresh player. Never replay queued frames to catch up.

To opt into reconnect, pass reopen=open_pair and retries=3 to BinaryPlayer. The player owns both ports in this mode. The factory must return two fresh initialized ports in strip and power order, bound its own open time and clean up partial opens. On an I/O failure the player closes both, backs off from 50 ms exponentially and requires a confirmed blackout before the next tick. Retry limits range from zero to five. The original scene clock keeps running. Check player.health() for state, cumulative attempts, recoveries and the last paired acknowledgement in monotonic nanoseconds. An acknowledgement confirms packet acceptance only.

Before connecting a live installation, test with unloaded outputs. Verify port identity, blackout on each disconnect, recovery after reconnect, held-tag behavior and audio alignment. An audio worker running does not establish speaker connectivity. Treat a Bad clock snapshot as unusable for synchronized starts.

## Reproduce timing and failure tests

Run cargo run --release --manifest-path agent/Cargo.toml --example leases to measure the median of five synthetic schedules per size. This measures lease normalization on sorted cues, excluding input construction. Compare the same machine, compiler and build profile. The reverse traversal indexes the next off command per zone while retaining stable ordering at equal timestamps.

Use python3 -m unittest discover -s scenes for narrow windows, cancellation and a virtual hour of playback. Run python3 firmware/check.py for host-side receiver tests. Hardware acceptance still requires measuring latch skew, unplugging each output and watching watchdog recovery. Use Track.from_file(path, duration_ms, digest) for immutable assets and call close() when done. Keep mapped files unchanged throughout the run.

### Receiver wire version 2

Update both receivers and the host together. The graph format stays unchanged. Firmware checks exercise packed and raw frames, CRC rejection, cancellation and watchdog transitions. Use the raw encoder option compress=False when comparing encoded values. On selectable serial descriptors the scheduler waits for readiness, input windows or the next deadline. The wait_readable callback accepts pending ports and a timeout in seconds for alternate event loops.

On Linux the agent's ble feature includes catalog::Catalog. Load one or more local manifests with id, slot, duration_ms and sha256 fields. Each ID names a sibling .rgb file. Rebuild the index when current returns false. Prewarming favors earlier manifests. The least-recently-used cache retains up to 64 entries and 4 MiB of cue vector capacity. Use stats() to inspect hits, misses, compilations and retained bytes. Replace files atomically while idle.

## Scheduled playback health

The play loop sends an immediate raw cancellation before starting audio. Each FrameLink compares scaled output before compression. It refreshes unchanged values on the first scheduled row after 150 ms. A missing reply after 100 ms starts a cancellation with a fresh sequence on that port. Only its matching reply permits recovery. The latest row replaces any backlog. Two consecutive resynchronizations are allowed. A third loss or three unanswered cancellation attempts retire that link for the scene. The peer continues. Final blackout is attempted on both ports and an unconfirmed shutdown can still raise. A write error or disconnect uses the paired reopen policy above.

Read player.health() after playback. scheduled counts render decisions and skipped counts omitted rows within visited tracks. lateness measures time past the selected row boundary. Each strip and power entry reports sends, suppressions, timeouts, recoveries, failures and acknowledgement latency. The latency includes host polling. Histograms use 1 ms buckets capped at 100 ms for p95. The maximum is recorded separately in nanoseconds. These are host observations and do not measure visible onset.
