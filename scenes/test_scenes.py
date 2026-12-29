from hashlib import sha256
from cuesprocket_scenes import acknowledgement
from unittest import TestCase

from cuesprocket_scenes import (BLACKOUT, STRIDE, Track, packet, InteractiveScene,
                                BinaryPlayer, ReceiverProfile, play)


class SceneTest(TestCase):
    def test_wire_vectors(self):
        row = bytes([255]) * STRIDE
        self.assertEqual(packet(row, True), bytes.fromhex('ff7f01000000003f47'))
        self.assertEqual(packet(row, False, compress=False), bytes([255])+bytes([96])*456+bytes.fromhex('01000000013c14'))
        with self.assertRaises(ValueError):
            packet(row[:-1], False)

    def test_timeline(self):
        data = b''.join(bytes([i]) * STRIDE for i in range(1, 5))
        track = Track(data, 201, sha256(data).hexdigest())
        self.assertEqual(track.frame_at(-1), BLACKOUT)
        self.assertEqual(track.frame_at(66_666_666)[0], 1)
        self.assertEqual(track.frame_at(66_666_667)[0], 2)
        self.assertEqual(track.frame_at(200_000_000)[0], 4)
        self.assertEqual(track.frame_at(201_000_000), BLACKOUT)

    def test_extended_track_is_explicit_and_bounded(self):
        data = bytes([42]) * (STRIDE * 9000)
        digest = sha256(data).hexdigest()
        with self.assertRaises(ValueError):
            Track(data, 600000, digest, max_duration_ms=120000)
        long = Track(data, 600000, digest)
        self.assertEqual(long.frame_at(599999999999)[0], 42)
        self.assertEqual(long.frame_at(600000000000), BLACKOUT)
        for limit in (True, 0, 600001):
            with self.assertRaises(ValueError):
                Track(data, 600000, digest, max_duration_ms=limit)

    def test_invalid_tracks(self):
        for duration, digest in [(0, ""), (120001, ""), (67, ""), (1, "bad")]:
            with self.assertRaises(ValueError):
                Track(BLACKOUT, duration, digest)


class InteractiveTest(TestCase):
    def setUp(self):
        from cuesprocket_scenes import InteractiveScene
        self.player = InteractiveScene
        self.tracks = {}
        for i, key in enumerate(('ask', 'win', 'idle'), 1):
            data = bytes([i]) * STRIDE + bytes([i + 10]) * STRIDE
            self.tracks[key] = Track(data, 100, sha256(data).hexdigest())
        self.plan = dict(v=1, start='a', nodes={
            'a': dict(track='ask', open_ms=20, on={'tap': 'b', 'retry': 'a'}, next='c'),
            'b': dict(track='win', open_ms=0, on={'stop': None}, next=None),
            'c': dict(track='idle', open_ms=0, on={}, next=None)})
        self.scene = self.player('demo', self.plan, self.tracks)
        self.tap = dict(v=1, run='demo', visit=0, action='tap')

    def test_window_and_fanout(self):
        step = self.scene.step
        self.assertEqual(step(19999999, self.tap)[0]['status'], 'early')
        ack, row = step(20000000, self.tap)
        self.assertEqual(ack, dict(v=1, run='demo', visit=1, node='b',
                                   started_ns=20000000, status='accepted'))
        for tx in (False, True):
            self.assertEqual(packet(row, tx), packet(bytes([2]) * STRIDE, tx))
        self.assertEqual(step(20000000, self.tap)[0]['status'], 'stale')
        self.assertEqual(step(119999999)[1][0], 12)
        self.assertEqual(step(120000000)[1], BLACKOUT)
        self.assertEqual(step(120000000, self.tap)[0]['status'], 'finished')

    def test_timeout_precedes_input(self):
        ack, row = self.scene.step(100000000, self.tap)
        self.assertEqual((ack['node'], ack['status'], row[0]), ('c', 'stale', 3))
        self.assertEqual(self.scene.step(180000000)[1][0], 13)
        with self.assertRaises(ValueError):
            self.scene.step(1)

    def test_revisit_and_stop(self):
        step = self.scene.step
        step(20000000, dict(self.tap, action='retry'))
        self.assertEqual(step(40000000, self.tap)[0]['status'], 'stale')
        step(40000000, dict(self.tap, visit=1))
        self.assertEqual(step(40000000, dict(self.tap, visit=2, action='stop'))[1], BLACKOUT)

    def test_bad_input_does_not_consume_choice(self):
        for change, result in [({'run': 'other'}, 'stale'), ({'action': 'skip'}, 'unknown'),
                               ({'v': True}, 'invalid'), ({'visit': False}, 'invalid'),
                               ({'action': []}, 'invalid'), ({'extra': 0}, 'invalid')]:
            ack, row = self.scene.step(30000000, dict(self.tap, **change))
            self.assertEqual((ack['status'], ack['visit'], row[0]), (result, 0, 1))

    def test_validate_before_play_and_bound_cycles(self):
        node = self.plan['nodes']['a']
        for change in [dict(track='missing'), dict(next='x'), dict(open_ms=100), dict(on=[])]:
            self.plan['nodes']['a'] = dict(node, **change)
            with self.assertRaises(ValueError):
                self.player('demo', self.plan, self.tracks)
        self.plan['nodes']['a'] = dict(node, next='a')
        ack, row = self.player('demo', self.plan, self.tracks).step(10**15)
        self.assertEqual((ack['visit'], ack['node'], row), (1024, None, BLACKOUT))

    def test_binary_playback_and_terminal_blackout(self):
        from cuesprocket_scenes import BinaryPlayer
        strip, power = Port(), Port()
        with BinaryPlayer(self.scene, strip, power) as player:
            self.assertEqual(player.step(20_000_000, self.tap)['status'], 'accepted')
            self.assertIsNone(player.step(120_000_000)['node'])
        for tx, port in enumerate((strip, power)):
            self.assertEqual(port.writes, [packet(bytes([2]) * STRIDE, tx, delay_ms=44), packet(BLACKOUT, tx, seq=1, cancel=True)])
        with self.assertRaises(RuntimeError):
            player.step(130_000_000)

    def test_cancel_and_invalid_timeouts(self):
        from cuesprocket_scenes import BinaryPlayer
        strip, power = Port(), Port()
        power.timeout = None
        with self.assertRaises(ValueError):
            BinaryPlayer(self.scene, strip, power)
        power.timeout = 0.08
        with BinaryPlayer(self.scene, strip, power) as player:
            player.step(0)
        self.assertEqual(power.writes[-1], packet(BLACKOUT, True, seq=1, cancel=True))

    def test_either_link_failure_stops_both_outputs(self):
        from cuesprocket_scenes import BinaryPlayer
        for index in (0, 1):
            for fault in ('short', 'timeout', 'disconnect', 'bad_ack'):
                ports = [Port(), Port()]
                ports[index].fault = fault
                player = BinaryPlayer(self.scene, *ports)
                with self.assertRaises(OSError):
                    player.step(0)
                self.assertTrue(player.closed)
                for tx, port in enumerate(ports):
                    self.assertEqual(port.writes[-1], packet(BLACKOUT, tx, seq=1, cancel=True))


class Port:
    closed = False

    def close(self):
        self.closed = True

    timeout = write_timeout = 0.08
    fault = None

    def __init__(self):
        self.writes = []
        self.stale = True

    def reset_input_buffer(self):
        self.stale = False

    def write(self, data):
        self.writes.append(data)
        if self.fault == 'disconnect':
            raise OSError('unplugged')
        return len(data) - (self.fault == 'short')

    def read(self, size):
        if self.stale or self.fault == 'bad_ack':
            return b'???'
        return b'' if self.fault == 'timeout' else acknowledgement(self.writes[-1])[:size]



class AudioClock:
    def __init__(self):
        self.now = self.starts = self.stops = 0
        self.fail_at = None

    def start(self):
        self.starts += 1

    def check(self):
        if self.fail_at is not None and self.now >= self.fail_at:
            raise OSError('audio failed')

    def stop(self):
        self.stops += 1

    def wait(self, seconds):
        self.now += round(seconds * 1_000_000_000)

    def run(self, player, **kwargs):
        return play(player, self, clock=lambda: self.now, wait=self.wait, **kwargs)


class PlaybackTest(TestCase):
    def player(self, repeats=1, **profile):
        self.strip, self.power = Port(), Port()
        data = b''.join(bytes([(i * 4) % 248 + 4]) * STRIDE for i in range(1800))
        track = Track(data, 120000, sha256(data).hexdigest())
        nodes = {f'n{i}': dict(track='track', open_ms=0, on={'stop': None},
                              next=f'n{i+1}' if i+1 < repeats else None)
                 for i in range(repeats)}
        scene = InteractiveScene('show', dict(v=1, start='n0', nodes=nodes), {'track': track})
        return BinaryPlayer(scene, self.strip, self.power, profile=ReceiverProfile(**profile))

    def test_profile_limits_and_wire_compatibility(self):
        for args in [dict(active_pixels=153), dict(brightness_per_mille=376),
                     dict(power_limit=-1), dict(audio_lead_ms=True), dict(audio_lead_ms=5001)]:
            with self.assertRaises(ValueError):
                ReceiverProfile(**args)
        row = bytes([255]) * STRIDE
        profile = ReceiverProfile(active_pixels=1, brightness_per_mille=200, power_limit=51)
        strip = packet(row, False, profile=profile, compress=False)
        self.assertEqual(len(strip), 464)
        self.assertEqual(strip[1:-7], bytes([51]) * 3 + bytes(453))
        self.assertEqual(packet(row, True, profile=profile)[1], 25)
        for i in range(256):
            self.assertEqual(packet(bytes([i]) * STRIDE, False, compress=False)[1], round(i * 0.375))

    def test_narrow_choice_and_short_followup(self):
        def node(ms, opening, choices):
            data = bytes([42])*STRIDE*((ms*15+999)//1000)
            tracks['t'+str(ms)] = Track(data, ms, sha256(data).hexdigest())
            return dict(track='t'+str(ms), open_ms=opening, on=choices, next=None)
        tracks = {}
        nodes = dict(a=node(260,250,{'tap':'b'}), b=node(5,0,{}))
        scene = InteractiveScene('run', dict(v=1,start='a',nodes=nodes), tracks)
        timer = AudioClock()
        player = BinaryPlayer(scene,Port(),Port())
        result = timer.run(player,poll=lambda: dict(v=1,run='run',visit=0,action='tap') if timer.now>=250000000 else None)
        self.assertEqual((timer.now,result['visit']), (255000000,2))

    def test_fragmented_ack_never_hides_a_choice(self):
        for opening, delay in [(205, 45), (250, 60)]:
            timer = AudioClock()
            class Delayed(Port):
                def write(self, data):
                    self.ready = timer.now + delay * 1_000_000
                    self.reply = acknowledgement(data)
                    return super().write(data)
                @property
                def in_waiting(self):
                    return 3 if timer.now >= self.ready else 0
                def read(self, size):
                    chunk, self.reply = self.reply[:size], self.reply[size:]
                    return chunk
            data = b''.join(bytes([i])*STRIDE for i in range(4))
            tracks = dict(a=Track(data, opening+10, sha256(data).hexdigest()),
                          b=Track(BLACKOUT, 5, sha256(BLACKOUT).hexdigest()))
            nodes = dict(a=dict(track='a', open_ms=opening, on={'tap':'b'}, next=None),
                         b=dict(track='b', open_ms=0, on={}, next=None))
            scene = InteractiveScene('run', dict(v=1,start='a',nodes=nodes), tracks)
            def poll():
                if timer.now >= opening*1_000_000:
                    return dict(v=1,run='run',visit=0,action='tap')
            result = timer.run(BinaryPlayer(scene,Delayed(),Port()),poll=poll)
            self.assertEqual((result['visit'],timer.now), (2,(opening+5)*1_000_000))

    def test_gate_refreshes_static_rows_and_sends_changes(self):
        from cuesprocket_scenes import FrameGate
        gate = FrameGate()
        sends = [i for i in range(900) if gate.due(BLACKOUT, i*1_000_000_000//15)]
        self.assertEqual(sends, list(range(0,900,3)))
        self.assertTrue(gate.due(bytes([4])*STRIDE, 60_000_000_000))
        self.assertEqual(gate.skipped,600)

    def test_blackout_retry_and_preroll(self):
        timer = AudioClock()
        player = self.player(audio_lead_ms=250)
        times = []
        def read(size):
            times.append(timer.now)
            if len(times) == 3:
                return b''
            return acknowledgement(self.strip.writes[-1])
        self.strip.read = read
        timer.run(player, cancelled=lambda: timer.now >= 250_000_000)
        self.assertEqual(times, [0,206_000_000,250_000_000,250_000_000])
        self.assertEqual([f[-7] for f in self.power.writes], [2,1,2,2])

    def test_readiness_wait_and_deadline(self):
        for interactive in (False, True):
            timer = AudioClock()
            class Board(Port):
                def write(self,data):
                    self.ready = timer.now + 45_000_000
                    return super().write(data)
                @property
                def in_waiting(self):
                    return 99 if timer.now >= self.ready else 0
            waits = []
            def wait(seconds):
                waits.append(seconds)
                timer.wait(seconds)
            def ready(ports,seconds):
                wait(min(seconds,(min(p.ready for p in ports)-timer.now)/1e9))
            data = b''.join(bytes([i%200])*STRIDE for i in range(900))
            track = Track(data,60000,sha256(data).hexdigest())
            node = dict(track='t',open_ms=0,on={'tap':None} if interactive else {},next=None)
            scene = InteractiveScene('demo',dict(v=1,start='a',nodes=dict(a=node)),dict(t=track))
            player = BinaryPlayer(scene,Board(),Board())
            play(player,timer,wait=wait,wait_readable=ready,clock=lambda:timer.now)
            self.assertEqual((timer.now,player.health()["scheduled"]),(60_000_000_000,900))
            self.assertLessEqual(len(waits), 14000 if interactive else 4500)
            print('scheduler waits / minute',interactive,len(waits))

    def test_virtual_hour_without_drift(self):
        audio = AudioClock()
        player = self.player(30, audio_lead_ms=500)
        # Emulate time spent waiting for the slower serial acknowledgement.
        def ack(size):
            audio.now += 45_000_000
            return acknowledgement(self.strip.writes[-1])
        self.strip.read = ack
        result = audio.run(player)
        self.assertEqual((result['node'], result['visit']), (None, 30))
        self.assertEqual((audio.starts, audio.stops), (1, 1))
        self.assertEqual(audio.now, 3_600_500_000_000 + 90_000_000)
        for tx, port in enumerate((self.strip, self.power)):
            self.assertEqual(len(port.writes), 54002)
            self.assertEqual(port.writes[0], packet(BLACKOUT, tx, cancel=True))
            self.assertEqual(port.writes[-1], packet(BLACKOUT, tx, seq=54001%16384, cancel=True))

    def test_stall_skips_frames_and_accepts_stop(self):
        audio = AudioClock()
        player = self.player()
        def poll():
            if audio.now == 0:
                audio.now += 220_000_000
            elif audio.now > 220_000_000:
                return dict(v=1, run='show', visit=0, action='stop')
        self.assertEqual(audio.run(player, poll=poll)['status'], 'accepted')
        self.assertEqual([p[1] for p in self.power.writes], [0, 2, 8, 0])
        self.assertEqual(audio.stops, 1)

    def test_failure_and_cancellation_clean_up_both_devices(self):
        for fault in ('speaker', 'serial', 'cancel'):
            player = self.player()
            audio = AudioClock()
            def poll():
                if fault == 'serial':
                    self.power.fault = 'bad_ack'
            if fault == 'cancel':
                self.assertIsNone(audio.run(player, cancelled=lambda: audio.now > 0))
            else:
                if fault == 'speaker':
                    audio.fail_at = 1
                with self.assertRaises(OSError):
                    audio.run(player, poll=poll)
            self.assertTrue(player.closed)
            self.assertEqual((audio.starts, audio.stops), (1, 1))
            for tx, port in enumerate((self.strip, self.power)):
                self.assertEqual(port.writes[-1][-7], 2)


class RecoveryTest(TestCase):
    def setUp(self):
        from cuesprocket_scenes import FrameFormat
        self.layout = FrameFormat(48, 30)
        data = b''.join(bytes([v]) * self.layout.stride for v in (32, 64, 96))
        track = Track(data, 100, sha256(data).hexdigest(), layout=self.layout)
        plan = dict(v=1, start='a', nodes={
            'a': dict(track='light', open_ms=0, on={'next': 'b'}, next='b'),
            'b': dict(track='light', open_ms=0, on={}, next=None)})
        self.scene = InteractiveScene('demo', plan, {'light': track})
        self.profile = ReceiverProfile(layout=self.layout)
        self.strip, self.power = Port(), Port()

    def player(self, **opts):
        return BinaryPlayer(self.scene, self.strip, self.power, profile=self.profile, **opts)

    def test_bad_format_and_rate(self):
        from cuesprocket_scenes import FrameFormat
        for args in [(0, 15), (153, 10), (152, 30), (30, 4), (True, 10)]:
            with self.assertRaises(ValueError):
                FrameFormat(*args)
        with self.assertRaises(ValueError):
            BinaryPlayer(self.scene, self.strip, self.power)
        self.assertEqual(self.strip.writes, [])

    def test_reconnect_discards_old_frame_and_stale_ack(self):
        fresh = Port(), Port()
        waits = []
        def reopen():
            if len(waits) == 1:
                raise OSError('unavailable')
            return fresh
        self.power.fault = 'timeout'
        player = self.player(reopen=reopen, backoff=waits.append)
        player.step(0)
        self.assertTrue(self.strip.closed and self.power.closed)
        self.assertEqual(waits, [0.05, 0.1])
        self.assertEqual(player.health()['recoveries'], 1)
        self.assertIsNotNone(player.health()['last_ack_ns'])
        self.assertEqual([p[1] for p in fresh[1].writes], [0])
        player.step(70_000_000)
        self.assertEqual([p[1] for p in fresh[1].writes], [0, 48])
        player.stop()
        self.assertTrue(all(port.closed for port in fresh))
        self.assertTrue(all(len(p) <= 152 for p in fresh[0].writes))

    def test_exhaustion_stops_both_devices(self):
        waits = []
        def offline():
            raise OSError('offline')
        self.strip.fault = 'short'
        player = self.player(reopen=offline, retries=3, backoff=waits.append)
        with self.assertRaises(OSError):
            player.step(0)
        self.assertEqual(waits, [0.05, 0.1, 0.2])
        self.assertEqual(player.health()['state'], 'failed')
        self.assertTrue(player.closed and self.strip.closed and self.power.closed)

    def test_node_audio_stops_before_replacement(self):
        from cuesprocket_scenes import NodeAudio
        log = []
        class Handle:
            def __init__(self, key):
                self.key = key
            def start_at(self, offset):
                log.append((self.key, offset))
            def check(self):
                pass
            def stop(self):
                log.append(self.key)
        audio = NodeAudio({k: Handle(k) for k in ('a', 'b')})
        timer = AudioClock()
        event = dict(v=1, run='demo', visit=0, action='next')
        play(self.player(), audio, clock=lambda: timer.now, wait=timer.wait,
             poll=lambda: event if timer.now else None)
        self.assertEqual(log, [('a', 0), 'a', ('b', 0), 'b'])
        self.assertEqual(self.power.writes[-1][1], 0)

    def test_ownership_and_interruption(self):
        from cuesprocket_scenes import OutputGroup
        group, timer = OutputGroup(), AudioClock()
        def poll():
            with self.assertRaisesRegex(RuntimeError, 'busy'):
                group.play('other', lambda: self.fail('must not open competing ports'))
            self.assertFalse(group.cancel('old'))
            self.assertTrue(group.cancel('demo'))
        self.assertIsNone(group.play('demo', lambda: (self.player(), timer), interruptible=True,
                                     poll=poll, clock=lambda: timer.now, wait=timer.wait))
        self.assertFalse(group.cancel('demo'))
        self.assertEqual(timer.stops, 1)
        self.assertEqual(self.power.writes[-1][1], 0)

    def test_initial_reset_and_repeated_link_loss(self):
        pairs = [(self.strip, self.power)]
        def unplugged():
            raise OSError('reset failed')
        def reopen():
            self.assertTrue(all(port.closed for port in pairs[-1]))
            pairs.append((Port(), Port()))
            return pairs[-1]
        self.strip.reset_input_buffer = unplugged
        player = self.player(reopen=reopen, backoff=lambda delay: None)
        for i in range(1000):
            pairs[-1][i % 2].fault = 'bad_ack'
            player.step(i * 100_000)
            self.assertEqual(pairs[-1][1].writes[0][1], 0)
        player.stop()
        self.assertEqual(player.health()['recoveries'], 1001)
        self.assertTrue(all(port.closed for pair in pairs for port in pair))

    def test_cancellation_during_poll_cannot_turn_on_outputs(self):
        timer = AudioClock()
        cancelled = []
        timer.run(self.player(), poll=lambda: cancelled.append(True),
                  cancelled=lambda: bool(cancelled))
        self.assertEqual([row[1] for row in self.power.writes], [0, 0])


class LinkContract(TestCase):
    def test_sequence_wrap_and_width(self):
        for seq in (0,127,128,16383):
            for power,width in ((True,1),(False,456)):
                frame = packet(BLACKOUT, power, seq=seq, cancel=True)
                self.assertEqual(acknowledgement(frame), f'@2,{seq},{width}'.encode()+bytes([13,10]))
        for bad in (-1,True,16384):
            with self.assertRaises(ValueError):
                packet(BLACKOUT, True, seq=bad)
        with self.assertRaises(ValueError):
            packet(BLACKOUT, True, delay_ms=1, cancel=True)

    def test_mapped_track_rejects_corruption(self):
        from tempfile import TemporaryDirectory
        from pathlib import Path
        with TemporaryDirectory() as folder:
            path = Path(folder)/'synthetic.rgb'
            path.write_bytes(BLACKOUT)
            track = Track.from_file(path, 60, sha256(BLACKOUT).hexdigest())
            try:
                self.assertEqual(track.frame_at(0), BLACKOUT)
            finally:
                track.close()
            with self.assertRaises(ValueError):
                Track.from_file(path, 60, 'bad')


class DelayedPortTest(TestCase):
    def simulate(self, fps, pixels, delay, stop=None):
        from cuesprocket_scenes import FrameFormat
        timer = AudioClock()
        layout = FrameFormat(pixels, fps)
        frames = b''.join(bytes([2*i+2])*layout.stride for i in range(fps))
        track = Track(frames, 1000, sha256(frames).hexdigest(), layout=layout)
        writes, steps = [], []

        class Slow(Port):
            @property
            def in_waiting(self):
                return 99 if timer.now >= self.ready else 0

            def write(self, data):
                self.ready = timer.now + delay * 1_000_000
                writes.append(data[1])
                return super().write(data)

        class Scene(InteractiveScene):
            def step(self, *args):
                steps.append(timer.now)
                return super().step(*args)

        def poll():
            if stop and timer.now >= stop * 1_000_000:
                return dict(v=1, run='run', visit=0, action='stop')

        node = dict(track='a', open_ms=0, on={'stop': None}, next=None)
        scene = Scene('run', dict(v=1, start='a', nodes={'a': node}), {'a': track})
        player = BinaryPlayer(scene, Port(), Slow(), profile=ReceiverProfile(layout=layout))
        timer.run(player, poll=poll)
        self.assertLessEqual(len(steps), fps + 1)
        return writes

    def test_latest_due_frame_wins(self):
        self.assertEqual(self.simulate(30, 48, 65), [0, *range(1, 30, 2), 0])

    def test_stop_wins_over_queued_frame(self):
        self.assertEqual(self.simulate(15, 152, 75, 75), [0, 1, 0])


class IndependentLinkTest(TestCase):
    def player(self, strip, power):
        data = b''.join(bytes([12])*456 + bytes([i*12]) for i in range(15))
        track = Track(data, 1000, sha256(data).hexdigest())
        node = dict(track='t', open_ms=0, on={}, next=None)
        scene = InteractiveScene('run', dict(v=1, start='a', nodes={'a': node}), {'t': track})
        return BinaryPlayer(scene, strip, power)

    def test_static_strip_refresh_and_metrics(self):
        strip, power = Port(), Port()
        player = self.player(strip, power)
        AudioClock().run(player)
        stats = player.health()
        self.assertEqual([len(p.writes)-2 for p in (strip, power)], [5, 15])
        self.assertEqual(sum(map(len, strip.writes[1:-1])), 400)
        self.assertEqual(stats['strip']['suppressed'], 10)
        self.assertEqual(stats['lateness']['samples'], 15)
        self.assertEqual(stats['skipped'], 0)
        self.assertEqual(stats['strip']['acknowledgement']['samples'], 5)

    def test_one_lost_reply_does_not_stop_peer(self):
        class Loss(Port):
            @property
            def in_waiting(self):
                return 0 if len(self.writes) == 2 else 99
        strip, power = Loss(), Port()
        player = self.player(strip, power)
        AudioClock().run(player)
        self.assertEqual([x[-7] for x in strip.writes[:4]], [2, 1, 2, 1])
        self.assertEqual(player.health()['strip']['recoveries'], 1)
        self.assertEqual(player.health()['power']['sent'], 15)

    def test_stale_reply_and_exhausted_barrier(self):
        from cuesprocket_scenes import FrameLink
        link = FrameLink(False)
        old = link.prepare(BLACKOUT, 0)
        cancel = link.expire(.101)
        self.assertFalse(link.accept(acknowledgement(old).strip(), .102))
        self.assertTrue(link.recovering)
        self.assertEqual(cancel[-7], 2)
        for t in (.21, .32):
            self.assertEqual(link.expire(t)[-7], 2)
        self.assertIsNone(link.expire(.43))
        self.assertTrue(link.abandoned)
        self.assertEqual(link.failures, 1)
        self.assertIsNone(link.expected)
