"""Evaluate one choice against an immutable prompt. No player or ticket data."""

from hashlib import sha256
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scenes"))
from cuesprocket_scenes import InteractiveScene, Track, packet


def solid(rgb, duty, ms):
    data = (bytes(rgb) * 152 + bytes([duty])) * ((15 * ms + 999) // 1000)
    return Track(data, ms, sha256(data).hexdigest())


tracks = {
    "prompt": solid([12, 80, 160], 0, 6000),
    "tag": solid([255, 140, 32], 64, 800),
    "phone": solid([48, 255, 160], 96, 800),
}
plan = dict(
    v=1,
    start="prompt",
    nodes={
        "prompt": dict(
            track="prompt", open_ms=250, on={"rfid": "tag", "phone": "phone"}, next=None
        ),
        "tag": dict(track="tag", open_ms=0, on={}, next=None),
        "phone": dict(track="phone", open_ms=0, on={}, next=None),
    },
)


def evaluate(run, elapsed_ms, source):
    # Session serializes inputs and consumes the run after its first accepted choice.
    scene = InteractiveScene(run, plan, tracks)
    event = None if source == "start" else dict(v=1, run=run, visit=0, action=source)
    ack, row = scene.step(elapsed_ms * 1000000, event)
    name = ack["node"]
    duration = tracks[name].duration_ns // 1000000 if name else 0
    remaining = duration - (elapsed_ms - ack["started_ns"] // 1000000) if name else 0
    return dict(
        ack,
        duration_ms=remaining,
        rgb=list(row[:3]),
        power=packet(row, True)[1],
        strip=list(packet(row, False, compress=False)[1:4]),
    )


if __name__ == "__main__":
    import os
    from contextlib import ExitStack

    with ExitStack() as stack:
        if os.getenv("CUE_BUILD"):
            from station import Station

            station = Station(stack)
        for line in sys.stdin:
            args = json.loads(line)
            result = (
                station.dispatch(args[1]) if args[0] == "outputs" else evaluate(*args)
            )
            print(json.dumps(result), flush=True)
