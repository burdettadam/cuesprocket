"""Refresh the fixture in the offline walkthrough from Python packets and the Nano parser."""

import argparse
import json
from pathlib import Path
from beacon import evaluate, tracks
from harbor import harbor
from cuesprocket_scenes import FrameLink


def module(width):
    # Pinned Zig bundles Clang, LLD and freestanding headers. Embed no runtime.
    from base64 import b64encode
    from tempfile import TemporaryDirectory
    import subprocess, sys

    source = Path(__file__).resolve().parents[1] / "firmware" / "virtual.cpp"
    with TemporaryDirectory() as tmp:
        out = Path(tmp) / "receiver.wasm"
        subprocess.run(
            [
                sys.executable,
                "-m",
                "ziglang",
                "cc",
                "-target",
                "wasm32-freestanding",
                "-nostdlib++",
                "-Oz",
                "-ffreestanding",
                "-nostdlib",
                "-fno-exceptions",
                "-fno-rtti",
                "-Wl,--no-entry",
                "-Wl,--export=create",
                "-Wl,--export=ingest",
                "-Wl,--export=tick",
                "-Wl,--export=sample",
                "-Wl,--strip-all",
                f"-DWIDTH={width}",
                source,
                "-o",
                out,
            ],
            check=True,
        )
        return b64encode(out.read_bytes()).decode()


def lab(tx):
    from base64 import b64encode
    from cuesprocket_scenes import packet, BLACKOUT

    width = 1 if tx else len(BLACKOUT) - 1

    def encode(row, i, cancel=False):
        data = packet(row, tx, seq=i, delay_ms=0 if cancel else delay, cancel=cancel)
        return b64encode(data).decode()

    delay = FrameLink(tx).prepare(BLACKOUT, 0)[-4]
    rows = []
    for i in range(32):
        row = bytes([(i * 23) % 256, 80, 160]) * 152 + bytes([(i * 21) % 256])
        rows.append([encode(row, i), encode(BLACKOUT, i, True)])
    return dict(wasm=module(width), width=width, rows=rows, delay=delay)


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
    return dict(show=harbor(), states=states, open_ms=250, links=[lab(False), lab(True)])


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
