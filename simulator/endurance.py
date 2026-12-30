"""Repeatable virtual time and optional real-time contention with independent stations."""

import argparse, json, resource, time, tempfile, threading
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from receiver import build, VirtualPort
from beacon import solid
from cuesprocket_scenes import BinaryPlayer, InteractiveScene, play


def run(libraries, seconds, real, loss, ready):
    now = 0

    def clock():
        return time.monotonic_ns() if real else now

    def wait(delta):
        nonlocal now
        if real:
            time.sleep(delta)
        else:
            now += max(1, round(delta * 1e9))

    class MeasuredPlayer(BinaryPlayer):
        recovery_ns = cancel_ns = None

        def pump(self, now, row=None):
            before = self.links[0].resyncs
            super().pump(now, row)
            if (
                self.links[0].resyncs > before
                and self.recovery_ns is None
                and hasattr(self, "first_loss")
            ):
                self.recovery_ns = clock() - self.first_loss

        def stop(self):
            if not self.closed:
                start = time.perf_counter_ns()
                super().stop()
                self.cancel_ns = time.perf_counter_ns() - start

    class Link(VirtualPort):
        writes = 0

        def write(self, data):
            self.writes += 1
            result = super().write(data)
            self.drop = self.width == 456 and data[-7] == 1 and self.writes == loss
            if self.drop:
                player.first_loss = clock()
            return result

        @property
        def in_waiting(self):
            count = super().in_waiting
            if count and self.drop:
                self.buffer.clear()
                return 0
            return count

    with ExitStack() as stack:
        ports = []
        for width, lib in libraries.items():
            port = Link(lib, width, lambda: clock() / 1e9)
            ports.append(port)
            stack.callback(port.close)
        unit = 60 if seconds % 60 == 0 else 1
        track = solid([86, 100, 120], 60, 1000 * unit)
        seconds //= unit
        nodes = {
            f"s{i}": dict(
                track="solid",
                open_ms=0,
                on={},
                next=f"s{i + 1}" if i + 1 < seconds else None,
            )
            for i in range(seconds)
        }
        scene = InteractiveScene(
            "soak", dict(v=1, start="s0", nodes=nodes), {"solid": track}
        )
        player = MeasuredPlayer(scene, *ports)
        ready.wait(timeout=60)
        result = play(player, clock=clock, wait=wait)
        report = player.health()
        assert result["node"] is None and all(not any(port.output()) for port in ports)
        if not real:
            assert (
                report["strip"]["recoveries"] == int(bool(loss))
                and not report["power"]["timeouts"]
            )
            assert not report["skipped"]
        return dict(
            recovery_ns=player.recovery_ns,
            cancel_ns=player.cancel_ns,
            **{
                k: report[k]
                for k in ("scheduled", "skipped", "lateness", "strip", "power")
            },
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stations", type=int, default=2)
    parser.add_argument("--seconds", type=int, default=30)
    parser.add_argument("--real", action="store_true")
    args = parser.parse_args()
    if not 1 <= args.stations <= 16 or not (
        2 <= args.seconds <= 120
        or (args.seconds % 60 == 0 and 120 < args.seconds <= 14400)
    ):
        parser.error(
            "use 1-16 stations and 2-120 seconds or whole minutes up to four hours"
        )
    with tempfile.TemporaryDirectory() as tmp:
        libs = {w: build(tmp, w) for w in (456, 1)}
        ready = threading.Barrier(args.stations)
        stop = threading.Event()

        def busy():
            while not stop.is_set():
                sum(range(5000))

        load = threading.Thread(target=busy)
        start = time.perf_counter()
        cpu = time.process_time()
        peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
        if args.real:
            load.start()
        try:
            with ThreadPoolExecutor(args.stations) as pool:
                results = list(
                    pool.map(
                        lambda i: run(
                            libs, args.seconds, args.real, 2 if i % 2 == 0 else 0, ready
                        ),
                        range(args.stations),
                    )
                )
        finally:
            stop.set()
            if args.real:
                load.join()
        print(
            json.dumps(
                dict(
                    real=args.real,
                    elapsed_s=time.perf_counter() - start,
                    cpu_s=time.process_time() - cpu,
                    peak_growth_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
                    - peak,
                    peak_kib=resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
                    stations=results,
                )
            )
        )


if __name__ == "__main__":
    main()
