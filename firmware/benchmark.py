"""Linux host microbenchmarks. Write local JSON and SVG into a chosen directory."""

import argparse
import json
import math
import platform
import random
import resource
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parent / "scenes"))
from cuesprocket_scenes import packet


def timing(values):
    ordered = sorted(values)
    return dict(
        ns={
            f"p{p}": ordered[math.ceil(len(values) * p / 100) - 1]
            for p in (50, 95, 99, 100)
        },
        frames_per_second=round(1e9 * len(values) / max(1, sum(values))),
    )


def measure(exe, rows, compress):
    stream = bytearray()
    intervals = []
    cpu = time.process_time_ns()
    wall = time.perf_counter_ns()
    for i, row in enumerate(rows):
        start = time.perf_counter_ns()
        frame = packet(row, False, seq=i % 16384, compress=compress)
        intervals.append(time.perf_counter_ns() - start)
        stream.extend(len(frame).to_bytes(2, "big"))
        stream.extend(frame)
    elapsed = time.perf_counter_ns() - wall
    utilization = (time.process_time_ns() - cpu) / elapsed
    out = subprocess.check_output([exe], input=stream)
    decode = list(map(int, out.splitlines()))
    if len(decode) != len(rows):
        raise RuntimeError("Incomplete decoder results")
    return dict(
        encode=timing(intervals),
        decode=timing(decode),
        bytes_per_frame=len(stream) / len(rows) - 2,
        encode_loop_cpu_percent=round(100 * utilization, 2),
    )


def chart(cases):
    svg = [
        '<svg xmlns="http://www.w3.org/2000/svg" width="640" height="202" viewBox="0 0 640 202">',
        '<rect width="640" height="202" fill="#101b2a" rx="12"/>',
        '<g fill="white" font-family="sans-serif" font-size="16">',
        '<text x="18" y="31">Mean strip bytes per frame   /   adaptive vs raw (464)</text>',
    ]
    for i, (name, case) in enumerate(cases.items()):
        y = 54 + 48 * i
        size = case["adaptive"]["bytes_per_frame"]
        svg.extend(
            [
                f'<text x="18" y="{y + 18}">{name}</text>',
                f'<rect x="115" y="{y}" width="410" height="24" fill="#364863"/>',
                f'<rect x="115" y="{y}" width="{410 * size / 464:.2f}" height="24" fill="#53dac1"/>',
                f'<text x="545" y="{y + 18}">{size:.1f}</text>',
            ]
        )
    return "\n".join(svg + ["</g></svg>", ""])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--frames", type=int, default=1000)
    args = parser.parse_args()
    if args.frames < 1:
        parser.error("positive frame count required")
    rng = random.Random(81)
    patterns = {
        "Solid": lambda i: bytes([i % 256, 80, 20]) * 152,
        "Gradient": lambda i: bytes((i + j // 3) % 256 for j in range(456)),
        "Noise": lambda i: rng.randbytes(456),
    }
    cases = {}
    with TemporaryDirectory() as tmp:
        exe = Path(tmp) / "decode"
        subprocess.run(
            [
                "c++",
                "-std=c++11",
                "-O2",
                "-Wall",
                "-Wextra",
                "-Werror",
                here / "bench.cpp",
                "-o",
                exe,
            ],
            check=True,
        )
        for name, pattern in patterns.items():
            rows = [pattern(i) + bytes(1) for i in range(args.frames)]
            raw = measure(exe, rows, False)
            adaptive = measure(exe, rows, True)
            ratio = adaptive["bytes_per_frame"] / raw["bytes_per_frame"]
            if ratio > 1:
                raise RuntimeError("adaptive expansion")
            cases[name] = dict(
                raw=raw, adaptive=adaptive, saved_percent=round(100 * (1 - ratio), 2)
            )
            print(
                name,
                adaptive["bytes_per_frame"],
                adaptive["encode"]["ns"],
                adaptive["decode"]["ns"],
            )
    result = dict(
        frames_per_case=args.frames,
        seed=81,
        python=platform.python_version(),
        machine=platform.machine(),
        compiler=subprocess.check_output(["c++", "--version"], text=True).splitlines()[
            0
        ],
        python_peak_rss_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
        cases=cases,
    )
    args.directory.mkdir(parents=True, exist_ok=True)
    (args.directory / "results.json").write_text(json.dumps(result, indent=2) + "\n")
    (args.directory / "compression.svg").write_text(chart(cases))


if __name__ == "__main__":
    main()
