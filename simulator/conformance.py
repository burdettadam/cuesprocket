"""Prove raw interoperability at the seven-bit boundary and compare adaptive output."""

import json
import random
import subprocess
import tempfile
from pathlib import Path
from receiver import VirtualPort, build
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scenes"))
from cuesprocket_scenes import packet, acknowledgement, ReceiverProfile, FrameFormat

root = Path(__file__).resolve().parents[1]


def cases():
    rng = random.Random(73)
    for width in (1, 3, 288, 456):
        profile = ReceiverProfile(layout=FrameFormat(max(1, width // 3), 15))
        for i in range(128):
            cancel = i % 13 == 0
            n = profile.layout.stride
            row = bytes(n) if cancel else rng.randbytes(n) if i % 2 else bytes([i]) * n
            seq = (16380 + i) % 16384
            delay = 0 if cancel else i
            options = dict(profile=profile, seq=seq, delay_ms=delay, cancel=cancel)
            raw = packet(row, width == 1, compress=False, **options)
            adaptive = packet(row, width == 1, **options)
            yield (list(raw[1:-7]), seq, delay, cancel), raw, adaptive


def main():
    vectors = list(cases())
    encoded = subprocess.check_output(
        [
            "cargo",
            "run",
            "--quiet",
            "--manifest-path",
            str(root / "agent/Cargo.toml"),
            "--example",
            "wire_vectors",
        ],
        text=True,
        input="".join(json.dumps(v[0]) + "\n" for v in vectors),
    ).splitlines()
    assert len(encoded) == len(vectors)
    with tempfile.TemporaryDirectory() as tmp:
        libraries = {w: build(tmp, w) for w in (1, 3, 288, 456)}
        for ((payload, seq, delay, cancel), raw, adaptive), line in zip(
            vectors, encoded
        ):
            rust = bytes(json.loads(line))
            assert rust == raw, (len(payload), seq)
            for data in (rust, adaptive):
                clock = 0
                port = VirtualPort(libraries[len(payload)], len(payload), lambda: clock)
                try:
                    port.write(data)
                    if delay:
                        assert not port.in_waiting
                    clock = (delay + 0.1) / 1000
                    response = acknowledgement(raw)
                    assert (
                        port.in_waiting == len(response)
                        and port.read(len(response)) == response
                    )
                    assert port.output() == bytes(x * 2 for x in payload)
                finally:
                    port.close()
    print(
        len(vectors), "raw matches and", 2 * len(vectors), "C++ output and ACK checks"
    )


if __name__ == "__main__":
    main()
