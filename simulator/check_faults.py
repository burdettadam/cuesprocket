"""Run the production host against compiled receivers. No external device paths."""

import os
import random
import tempfile
import unittest
from contextlib import ExitStack
from unittest.mock import patch
from beacon import plan, tracks
from receiver import VirtualPort, build
from station import Station
from cuesprocket_scenes import BinaryPlayer, InteractiveScene, BLACKOUT


class Faults(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.root = tmp.name
        cls.libs = {n: build(tmp.name, n) for n in (456, 1)}

    def port(self, n):
        p = VirtualPort(self.libs[n], n, lambda: self.ms / 1000)
        self.addCleanup(p.close)
        return p

    def setUp(self):
        self.ms = 0
        self.strip, self.power = self.port(456), self.port(1)
        self.scene = InteractiveScene("test", plan, tracks)
        self.player = BinaryPlayer(self.scene, self.strip, self.power)

    def tick(self, ms, value=None):
        self.ms = ms
        row = None if value is None else bytes([value]) * 457
        self.player.pump(ms * 1000000, row)

    def test_silent_after_start(self):
        from cuesprocket_scenes import RestartRequired
        for policy in ('isolate', 'reconnect', 'abort', 'restart'):
            for side in range(2):
                with self.subTest(policy=policy, side=side):
                    ports = self.port(456), self.port(1)
                    fresh = self.port(456), self.port(1)
                    self.ms = 0
                    self.player = BinaryPlayer(self.scene, *ports, reopen=lambda: fresh,
                                               failure_policy=policy, backoff=lambda _: None)
                    self.player._send(BLACKOUT, True)
                    def lose():
                        for ms in range(0, 600, 10):
                            self.tick(ms, 150 if ms % 70 == 0 else None)
                    with patch.object(ports[side], 'read', return_value=b''):
                        if policy in ('abort', 'restart'):
                            error = RestartRequired if policy == 'restart' else OSError
                            with self.assertRaises(error):
                                lose()
                            self.assertTrue(self.player.closed)
                            self.assertEqual(self.player.attempts, 0)
                        else:
                            lose()
                            health = self.player.health()
                            if policy == 'isolate':
                                self.assertEqual(health['state'], 'degraded')
                                self.assertTrue(any(ports[1-side].output()))
                            else:
                                self.assertEqual(health['recoveries'], 1)
                                self.assertTrue(all(any(port.output()) for port in fresh))
                        self.assertEqual(self.player.health()['fault'], ('strip', 'power')[side])

    def test_stop_signals_precede_blocking_cleanup(self):
        from cuesprocket_scenes import play
        from unittest.mock import Mock
        events = []
        audio = Mock()
        audio.start.side_effect = lambda: events.append('started')
        audio.stop.side_effect = lambda: events.append('audio')
        stop = self.player.stop
        def shutdown():
            events.append('blackout')
            stop()
        with patch.object(self.player, 'stop', shutdown):
            play(self.player, audio, cancelled=lambda: bool(events),
                 stop_effects=lambda: events.append('radio'))
        self.assertEqual(events[:4], ['started', 'radio', 'audio', 'blackout'])

    def test_calibration(self):
        from diagnose import calibration, generate
        from pathlib import Path
        import wave
        with tempfile.TemporaryDirectory() as directory:
            dest = Path(directory) / 'signals'
            points = generate(dest)['expected_ms']
            with wave.open(str(dest / 'clicks.wav')) as sound:
                samples = sound.readframes(sound.getnframes())
            light = (dest / 'pulses.rgb').read_bytes()
            for ms in points:
                self.assertEqual(samples[ms*48-1:ms*48+1], bytes([128, 144]))
                self.assertEqual(light[ms*15//1000*457], 64)
            rows = [dict(audio=t+106, strip=t+6, power=t+12) for t in points]
            rows[3]['audio'] += 300
            report = calibration(dict(observed_ms=rows))
            self.assertEqual(report['audio']['lag_ms'], 100)
            self.assertEqual(report['power']['lag_ms'], 6)
            with self.assertRaises(ValueError):
                calibration(dict(observed_ms=rows[::-1]))

    def test_pause_beats_redelivery(self):
        with (
            patch.dict(os.environ, CUE_BUILD=self.root, CUE_PORTS=""),
            ExitStack() as stack,
        ):
            station = Station(stack)
            for gen in range(1, 20, 2):
                cue = dict(node="prompt", duration_ms=6000, generation=gen)
                self.assertEqual(station.dispatch(cue)["state"], "playing")
                station.dispatch(dict(generation=gen + 1))
                for g in (gen, gen + 1):
                    self.assertEqual(
                        station.dispatch(dict(cue, generation=g))["state"], "stopped"
                    )
                self.assertFalse(any(any(p.output()) for p in station.ports))

    def test_swapped_and_silent_startup(self):
        with self.assertRaises(OSError):
            BinaryPlayer(self.scene, self.power, self.strip).stop()
        with (
            patch.object(self.power, "read", return_value=b""),
            self.assertRaises(OSError),
        ):
            self.player.stop()
        self.assertTrue(self.player.closed)

    def test_short_write_stops_pair(self):
        self.tick(0, 120)
        self.tick(60)
        self.assertTrue(any(self.power.output()))
        write = self.strip.write

        def partial(data):
            return write(data[:8] if data[-7] == 1 else data)

        with (
            patch.object(self.strip, "write", partial),
            self.assertRaisesRegex(OSError, "short"),
        ):
            self.tick(70, 200)
        self.assertTrue(self.player.closed)
        self.assertFalse(any(self.power.output()))

    def test_device_loss_reopens_pair_without_replaying(self):
        fresh = self.port(456), self.port(1)
        self.player = BinaryPlayer(
            self.scene,
            self.strip,
            self.power,
            reopen=lambda: fresh,
            backoff=lambda _: None,
        )
        self.tick(0, 180)
        self.strip.close()
        self.tick(55)
        self.assertEqual(self.player.recoveries, 1)
        self.assertFalse(any(any(p.output()) for p in fresh))
        self.tick(70, 200)
        self.tick(130)
        self.assertTrue(all(any(p.output()) for p in fresh))
        self.player.stop()

    def test_restart_mid_frame_keeps_peer_advancing(self):
        self.tick(0, 100)
        self.strip.close()
        self.strip.handle = self.strip.lib.create()
        self.tick(67, 150)
        first = self.power.output()
        self.tick(110)
        self.tick(120)
        self.tick(135, 210)
        self.tick(195)
        self.assertNotEqual(first, self.power.output())
        self.assertTrue(any(self.strip.output()))
        self.assertEqual([link.resyncs for link in self.player.links], [1, 0])
        self.assertEqual(self.player.links[1].misses, 0)

    def test_late_duplicate_cannot_confirm_blackout(self):
        self.tick(0, 150)
        self.ms = 60
        stale = self.strip.read(self.strip.in_waiting)
        self.tick(101, 180)
        link = self.player.links[0]
        self.strip.buffer[:0] = stale * 2
        for ms in (102, 103):
            self.tick(ms)
            self.assertTrue(link.recovering)
        self.tick(104)
        self.assertEqual(link.resyncs, 1)
        self.assertFalse(any(self.strip.output()))
        self.tick(135, 200)
        self.tick(195)
        self.assertTrue(any(self.strip.output()))

    def test_generated_choice_windows(self):
        rng = random.Random(782)
        for i in range(512):
            scene = InteractiveScene("active", plan, tracks)
            ms = rng.choice([0, 249, 250, 5999, 6000, rng.randrange(7000)])
            run = rng.choice(["active", "old"])
            visit = rng.randrange(2)
            event = dict(
                v=1, run=run, visit=visit, action=rng.choice(["phone", "rfid"])
            )
            receipt, row = scene.step(ms * 1000000, event)
            expected = (
                "finished"
                if ms >= 6000
                else "stale"
                if run != "active" or visit
                else "early"
                if ms < 250
                else "accepted"
            )
            self.assertEqual(receipt["status"], expected, (i, event, ms))
            if expected == "accepted":
                self.assertEqual(scene.step(ms * 1000000, event)[0]["status"], "stale")
            self.assertEqual(scene.step(7000000000)[1], BLACKOUT)


if __name__ == "__main__":
    unittest.main()
