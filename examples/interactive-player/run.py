"""Simulate a tap at 250 ms. Replace the event with a validated host input."""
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
print(receipt, 'encoded lengths', len(strip), len(power))
