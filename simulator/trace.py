"""Refresh the fixture in the offline walkthrough from production Python code."""

import argparse
import json
from pathlib import Path
from beacon import evaluate, tracks
from cuesprocket_scenes import FrameLink


def recovery():
    strip, power = FrameLink(False), FrameLink(True)
    events = []
    for i in range(10):
        now = i / 15
        # Accelerated synthetic link exercise. A changing row defeats suppression.
        row = bytes([20 * i, 80, 160]) * 152 + bytes([20 * i])
        for name, link in [("Strip", strip), ("Power", power)]:
            if link.expected:
                frame = link.expire(now)
                if frame is None:
                    continue
                action = "Blackout confirmed"
            else:
                frame = link.prepare(row, now)
                if frame is None:
                    continue
                action = "Update confirmed"
            if i == 2 and link is strip:
                action = "Reply lost"
            else:
                if not link.accept(link.expected, now + 0.045):
                    raise RuntimeError("Unexpected sequence")
            events.append([i, name, action, len(frame)])
    if strip.resyncs != 1 or power.gate.sent != 10:
        raise RuntimeError("Recovery trace changed")
    return events


def fixture():
    states = {key: evaluate("demo", 250, key) for key in ("rfid", "phone")}
    states["start"] = evaluate("demo", 0, "start")
    duration = states["start"]["duration_ms"]
    assert evaluate("demo", 249, "rfid")["status"] == "early"
    assert evaluate("demo", duration, "phone")["status"] == "finished"
    assert all(states[k]["status"] == "accepted" for k in ("rfid", "phone"))
    for state in states.values():
        row = tracks[state["node"]].frame_at(0)
        state["bytes"] = [len(FrameLink(tx).prepare(row, 0)) for tx in (False, True)]
    return dict(states=states, open_ms=250, events=recovery())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    page = Path(__file__).resolve().parents[1] / "docs" / "beacon.html"
    text = page.read_text(encoding="utf-8")
    marker = "const fixture = "
    before, rest = text.split(marker)
    _, after = rest.split("\n", 1)
    data = json.dumps(fixture(), separators=(",", ":"))
    updated = before + marker + data + ";\n" + after
    if args.check:
        if updated != text:
            raise SystemExit("Refresh with python3 simulator/trace.py")
    else:
        page.write_text(updated, encoding="utf-8")
