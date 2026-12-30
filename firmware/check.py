"""Run from a checkout with Python 3 and a C++11 compiler."""

import os
import random
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parent / "scenes"))
from cuesprocket_scenes import STRIDE, packet, FrameFormat, ReceiverProfile

with TemporaryDirectory() as tmp:
    arm = "--arm64" in sys.argv
    compiler = (
        [
            sys.executable,
            "-m",
            "ziglang",
            "c++",
            "-target",
            "aarch64-linux-musl",
            "-nostdlib++",
            "-lc",
            "-O2",
        ]
        if arm
        else ["c++"]
    )
    runner = [os.getenv("QEMU_AARCH64", "qemu-aarch64")] if arm else []
    exe = Path(tmp) / "check"
    flags = (
        ["-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-no-pie"]
        if "--sanitize" in sys.argv
        else []
    )
    subprocess.run(
        [
            *compiler,
            *flags,
            "-std=c++11",
            "-Wall",
            "-Wextra",
            "-Werror",
            str(here / "check.cpp"),
            "-o",
            str(exe),
        ],
        check=True,
    )
    rows = [bytes((i + j) % 256 for j in range(STRIDE)) for i in range(256)]
    stream = bytearray(packet(bytes([96]) * STRIDE, False, delay_ms=44, compress=False))
    stream += bytearray().join(
        packet(row, tx, seq=i, delay_ms=50, compress=False)
        for tx in (False, True)
        for i, row in enumerate(rows)
    )
    for pixels in (96, 1):
        profile = ReceiverProfile(layout=FrameFormat(pixels, 15))
        stream += b"".join(
            packet(
                row[: profile.layout.stride],
                False,
                profile=profile,
                seq=i,
                delay_ms=50,
                compress=False,
            )
            for i, row in enumerate(rows)
        )
    stream += packet(rows[0], True, seq=16383, delay_ms=90)
    stream += packet(bytes(STRIDE), True, seq=0, cancel=True)

    rng = random.Random(81)
    samples = [bytes([x]) * STRIDE for x in range(0, 256, 8)]
    samples += [
        bytes(rng.randrange(bound) for _ in range(STRIDE))
        for bound in (4, 8, 16, 32, 64, 128, 256)
        for _ in range(20)
    ]
    # Exercise mixed literal/delta runs, including changes at RGB boundaries.
    for _ in range(512):
        row = bytearray(STRIDE)
        for j in range(3, STRIDE):
            row[j] = (row[j - 3] + rng.choice([-2, 0, 2, rng.randrange(256)])) % 256
        samples.append(bytes(row))
    sizes = []
    for i, row in enumerate(samples):
        frame = packet(row, False, seq=i)
        sizes.append(len(frame))
        stream += (
            len(frame).to_bytes(2, "big")
            + frame
            + packet(row, False, compress=False)[1:-7]
        )
    assert min(sizes) < 100 and max(sizes) == 464
    subprocess.run([*runner, str(exe)], input=stream, check=True)
    print("Verified adaptive packets, CRC failures and watchdog:", len(samples))
    print("Receiver layouts passed 1024 packet and recovery cases.")
