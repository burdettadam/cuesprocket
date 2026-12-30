# Scenes and playback

[Integration](integration.md) / [Protocol](../PROTOCOL.md)

## Interactive scene protocol v1 (experimental)

See the [message definitions and wire examples](../PROTOCOL.md) for exact boundaries and packet vectors.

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
