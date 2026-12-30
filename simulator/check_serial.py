"""Run the station against two fresh Linux PTYs. Never accept external port names."""

import json
import os
import pty
import select
import subprocess
import tempfile
import serial
from beacon import plan, tracks
from cuesprocket_scenes import BinaryPlayer, InteractiveScene
from contextlib import ExitStack
from pathlib import Path
from threading import Thread, Event
from receiver import build, VirtualPort


def board(fd, rx, stop):
    while not stop.is_set():
        if select.select([fd], [], [], 0.002)[0]:
            rx.write(os.read(fd, 1024))
        n = rx.in_waiting
        if n:
            os.write(fd, rx.read(n))


def test_links(paths):
    # Keep errors on disposable PTYs, including a real kernel hangup.
    with ExitStack() as stack:

        def connect(path):
            return stack.enter_context(
                serial.Serial(path, 115200, timeout=0.08, write_timeout=0.08)
            )

        def player(strip, power):
            return BinaryPlayer(InteractiveScene("serial", plan, tracks), strip, power)

        strip, power = map(connect, paths)
        master, slave = pty.openpty()
        stack.callback(os.close, slave)
        bad = connect(os.ttyname(slave))
        try:
            for pair in [(power, strip), (strip, bad)]:
                try:
                    player(*pair).stop()
                except OSError:
                    continue
                raise AssertionError("startup accepted mismatched or silent receiver")
            active = player(bad, power)
            active.pump(0, tracks["tag"].frame_at(0))
        finally:
            os.close(master)
        try:
            active.pump(60000000)
        except OSError:
            assert active.closed and active.health()["state"] == "failed"
        else:
            raise AssertionError("unplugged controller was not detected")
        player(strip, power).stop()


def main():
    with ExitStack() as stack:
        tmp = stack.enter_context(tempfile.TemporaryDirectory())
        paths = []
        for width in (456, 1):
            master, slave = pty.openpty()
            stack.callback(os.close, master)
            stack.callback(os.close, slave)
            paths.append(os.ttyname(slave))
            rx = VirtualPort(build(tmp, width), width)
            stack.callback(rx.close)
            stop = Event()
            thread = Thread(target=board, args=(master, rx, stop))
            thread.start()
            stack.callback(thread.join)
            stack.callback(stop.set)
        test_links(paths)
        env = dict(os.environ, CUE_BUILD=tmp, CUE_PORTS=json.dumps(paths))
        subprocess.run(
            ["elixir", str(Path(__file__).with_name("run.exs")), "--check"],
            env=env,
            check=True,
            timeout=120,
        )
        print("Both pseudo-terminal routes passed")


if __name__ == "__main__":
    main()
