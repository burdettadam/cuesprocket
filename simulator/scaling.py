"""Run each station count in a fresh process. Emit one JSON record per run."""

import argparse, json, subprocess, sys, time, tracemalloc
from pathlib import Path
from beacon import tracks, packet


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=6)
    parser.add_argument("--real", action="store_true")
    args = parser.parse_args()
    row = tracks["tag"].frame_at(0)
    for compress in (False, True):
        start = time.perf_counter()
        for i in range(5000):
            packet(row, False, seq=i, compress=compress)
        rate = 5000 / (time.perf_counter() - start)
        tracemalloc.start()
        for i in range(500):
            packet(row, False, seq=i, compress=compress)
        peak = tracemalloc.get_traced_memory()[1]
        tracemalloc.stop()
        print(
            json.dumps(
                dict(
                    adaptive=compress, frames_per_s=round(rate), peak_traced_bytes=peak
                )
            ),
            flush=True,
        )
    for n in (1, 2, 4, 8, 16):
        cmd = [
            sys.executable,
            str(Path(__file__).with_name("endurance.py")),
            "--seconds",
            str(args.seconds),
            "--stations",
            str(n),
        ]
        if args.real:
            cmd.append("--real")
        report = json.loads(subprocess.check_output(cmd))
        print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
