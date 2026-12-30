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
        self.cancel = Event()
        self.status = {"state": "ready"}
        self.ports = []
        if os.getenv("CUE_PORTS"):
            import serial
            import json

            paths = json.loads(os.environ["CUE_PORTS"])
            if len(paths) != 2 or os.path.samefile(*paths):
                raise ValueError("need distinct ports")
            for path in paths:
                self.ports.append(
                    stack.enter_context(
                        serial.Serial(path, 115200, timeout=0.08, write_timeout=0.08)
                    )
                )
            sleep(2.5)
        else:
            for width in (456, 1):
                port = VirtualPort(load(os.environ["CUE_BUILD"], width), width)
                self.ports.append(port)
                stack.callback(port.close)
        stack.callback(self.stop)
        # Verify order and protocol with a paired blackout before reporting ready.
        self.player({}).stop()

    def stop(self):
        self.cancel.set()
        if self.task:
            self.task.join()

    def dispatch(self, cue):
        if cue is not None:
            self.stop()
            if cue.get("duration_ms"):
                self.cancel.clear()
                self.status = {"state": "playing"}
                self.task = Thread(target=self.run, args=(cue,), daemon=True)
                self.task.start()
            else:
                self.status = {"state": "stopped"}
        return self.status

    def player(self, cue):
        from beacon import tracks, solid
        from cuesprocket_scenes import BinaryPlayer, InteractiveScene

        track = tracks.get(cue.get("node")) or solid([20, 100, 120], 0, 500)
        node = dict(track="cue", open_ms=0, on={}, next=None)
        scene = InteractiveScene(
            "station", dict(v=1, start="cue", nodes={"cue": node}), {"cue": track}
        )
        return BinaryPlayer(scene, *self.ports)

    def run(self, cue):
        from cuesprocket_scenes import play

        try:
            player = self.player(cue)
            play(player, cancelled=self.cancel.is_set)
            self.status = player.health()
        except Exception as error:
            self.status = {"state": "failed", "reason": type(error).__name__}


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
