"""One output owner for the loopback station. Only admitted cues are dispatched."""

import os
import sys
import subprocess
import tempfile

from pathlib import Path
from threading import Thread, Event
from time import sleep

from receiver import build, load, VirtualPort


class Station:
    def __init__(self, stack):
        self.task = None
        import beacon

        self.tracks = beacon.tracks
        self.fallback = beacon.solid([20, 100, 120], 0, 500)
        from cuesprocket_scenes import OutputGroup

        self.group = OutputGroup()
        self.generation = 0
        self.status = {"state": "ready"}
        self.active = None
        self.ports = []
        self.reopen = None
        if os.getenv("CUE_PORTS"):
            import serial
            import json

            paths = json.loads(os.environ["CUE_PORTS"])
            if len(paths) != 2 or os.path.samefile(*paths):
                raise ValueError("need distinct ports")
            def open_pair():
                from contextlib import ExitStack
                with ExitStack() as opening:
                    fresh = [opening.enter_context(serial.Serial(
                        path, 115200, timeout=0.08, write_timeout=0.08
                    )) for path in paths]
                    sleep(2.5)
                    self.ports = fresh
                    opening.pop_all()
                return fresh

            self.reopen = open_pair
            open_pair()
            stack.callback(self.close_pair)
        else:
            for width in (456, 1):
                port = VirtualPort(load(os.environ["CUE_BUILD"], width), width)
                self.ports.append(port)
                stack.callback(port.close)
        stack.callback(self.stop)
        # Verify order and protocol with a paired blackout before reporting ready.
        self.player({}).stop()

    def close_pair(self):
        for port in self.ports:
            port.close()

    def stop(self):
        if self.task:
            self.group.cancel(f"g{self.generation}")
            self.task.join()
            self.task = None

    def dispatch(self, cue):
        # The port has one reader. Never allow redelivery to undo a newer pause.
        if cue is None or cue["generation"] <= self.generation:
            active = self.active
            if active is not None:
                current = active.health()
                if current['state'] == 'ready':
                    current['state'] = 'playing'
                return current
            return self.status
        self.stop()
        self.generation = cue["generation"]
        if cue.get("duration_ms"):
            self.status = {"state": "playing"}
            claimed = Event()
            self.task = Thread(target=self.run, args=(cue, claimed), daemon=True)
            self.task.start()
            claimed.wait()  # Cancellation must see the owner, even on immediate pause.
        elif self.status["state"] != "failed":
            self.status = {"state": "stopped"}
        return self.status

    def player(self, cue):
        from cuesprocket_scenes import BinaryPlayer, InteractiveScene

        track = self.tracks.get(cue.get("node"), self.fallback)
        node = dict(track="cue", open_ms=0, on={}, next=None)
        scene = InteractiveScene(
            f"g{self.generation}",
            dict(v=1, start="cue", nodes={"cue": node}),
            {"cue": track},
        )
        if self.reopen:
            if any(not port.is_open for port in self.ports):
                self.close_pair()
                self.reopen()
            return BinaryPlayer(scene, *self.ports, reopen=self.reopen, retries=1,
                                failure_policy='reconnect', keep_open=True)
        return BinaryPlayer(scene, *self.ports)

    def run(self, cue, claimed):
        try:
            player = self.player(cue)

            def acquire():
                self.active = player
                claimed.set()
                return player, None

            self.group.play(f"g{self.generation}", acquire, interruptible=True)
            self.status = player.health()
        except Exception as error:
            health = self.active.health() if self.active else {}
            self.status = dict(health, state='failed', reason=type(error).__name__)
        finally:
            self.active = None
            claimed.set()


def main():
    import argparse, json

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", nargs=2, metavar=("STRIP", "POWER"))
    parser.add_argument("--check", action="store_true")
    options = parser.parse_args()
    if options.live and options.check:
        parser.error("checks are virtual only")
    os.environ.pop("CUE_PORTS", None)
    if options.live:
        os.environ["CUE_PORTS"] = json.dumps(options.live)
    with tempfile.TemporaryDirectory() as tmp:
        os.environ["CUE_BUILD"] = tmp
        if not options.live:
            for width in (456, 1):
                build(tmp, width)
        args = ["elixir", str(Path(__file__).with_name("run.exs"))]
        if options.check:
            args.append("--check")
        return subprocess.call(args)


if __name__ == "__main__":
    sys.exit(main())
