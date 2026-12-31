"""Pure frame selection and encoding for the original two-controller layout."""
from functools import lru_cache
from binascii import crc_hqx
from select import select
from hashlib import sha256
from dataclasses import dataclass, field
from threading import Event, Lock
from time import monotonic_ns, sleep

FPS = 15
PIXELS = 152
STRIDE = PIXELS * 3 + 1
BLACKOUT = bytes(STRIDE)


@dataclass(frozen=True)
class FrameFormat:
    """Source and receiver agreement. Each RGB triple precedes one shared duty byte."""
    pixels: int = PIXELS
    fps: int = FPS

    def __post_init__(self):
        if (type(self.pixels) is not int or not 1 <= self.pixels <= PIXELS or
                type(self.fps) is not int or not 5 <= self.fps <= 60 or
                (3 * self.pixels + 8) * self.fps > 8000):
            raise ValueError('unsupported frame size or serial rate')

    def frame_index(self, elapsed_ns: int) -> int:
        """Index from elapsed monotonic time. The caller owns end-of-track policy."""
        return elapsed_ns * self.fps // 1_000_000_000

    @property
    def stride(self):
        return 3 * self.pixels + 1

    @property
    def blackout(self):
        return bytes(self.stride)


DEFAULT_FORMAT = FrameFormat()


@dataclass(frozen=True)
class ReceiverProfile:
    """Output limits and matching receiver layout."""
    active_pixels: int = None
    brightness_per_mille: int = 375
    power_limit: int = 255
    audio_lead_ms: int = 0
    layout: FrameFormat = DEFAULT_FORMAT
    _scale: bytes = field(init=False, repr=False)

    def __post_init__(self):
        if not isinstance(self.layout, FrameFormat):
            raise ValueError('expected a FrameFormat')
        if self.active_pixels is None:
            object.__setattr__(self, 'active_pixels', self.layout.pixels)
        for value, limit in ((self.active_pixels, self.layout.pixels), (self.brightness_per_mille, 375),
                             (self.power_limit, 255), (self.audio_lead_ms, 5000)):
            if type(value) is not int or not 0 <= value <= limit:
                raise ValueError('unsupported receiver profile')
        scale = bytes(round(i * self.brightness_per_mille / 1000) for i in range(256))
        object.__setattr__(self, '_scale', scale)


NANO_V2 = ReceiverProfile()


_ZIGZAG = bytes((d << 1) ^ (d >> 8) for d in range(-128, 128))
_WIDTHS = bytes(min(5, (i + 1).bit_length() - 1) for i in range(256))


@lru_cache(maxsize=8)
def _guards(size):
    return int.from_bytes(bytes([128]) * size, 'little')


def _packed(rgb):
    # The predictor resets every packet. Estimate all widths in one pass.
    if len(rgb) < 9:
        return rgb
    # Quantization leaves bit seven free. Set it before subtracting the
    # previous RGB pixel so no byte borrows from its neighbour. This also
    # biases each signed difference by 128 for the zigzag lookup.
    size = len(rgb)
    values = int.from_bytes(rgb, 'little')
    previous = (values << 24) & ((1 << (8 * size)) - 1)
    delta = (values | _guards(size)) - previous
    codes = delta.to_bytes(size, 'little').translate(_ZIGZAG)
    widths = codes.translate(_WIDTHS)
    counts = [widths.count(i) for i in range(5)]
    n = len(rgb)
    cost, width, escaped = n, 0, n
    for k in range(1, 6):
        escaped -= counts[k-1]
        length = 3 + (k*n + 6)//7 + escaped
        if length < cost:
            cost, width = length, k
    if not width:
        return rgb
    out = bytearray([128 + width, n >> 7, n & 127])
    escape = (1 << width) - 1
    bits = used = 0
    for code, x in zip(codes, rgb):
        if code >= escape:
            code = escape | (x << width)
            bits |= code << used
            used += 7
        else:
            bits |= code << used
        used += width
        while used >= 7:
            out.append(bits & 127)
            bits >>= 7
            used -= 7
    if used:
        out.append(bits)
    return bytes(out)


def packet(row: bytes, tx: bool, *, profile=NANO_V2, seq=0, delay_ms=0, cancel=False, compress=True) -> bytes:
    """Encode one row for the power bridge (tx=True) or strip (False)."""
    return _encode(_scaled(row, tx, profile), tx, seq, delay_ms, cancel, compress)


def _scaled(row, tx, profile):
    if len(row) != profile.layout.stride:
        raise ValueError("expected one complete frame")
    if tx:
        data = bytes([min(row[-1], profile.power_limit) >> 1])
    else:
        data = row[:profile.active_pixels * 3].translate(profile._scale).ljust(profile.layout.stride - 1, b'\0')
    return data


def _encode(data, tx, seq, delay_ms, cancel, compress):
    if type(seq) is not int or not 0 <= seq < 16384 or type(delay_ms) is not int or not 0 <= delay_ms <= 127:
        raise ValueError('invalid sequence or deadline')
    if cancel and (delay_ms or any(data)):
        raise ValueError('cancel requires immediate blackout')
    if compress and not tx and not cancel:
        data = _packed(data)
    data += bytes([2 if cancel else 1, seq >> 7, seq & 127, delay_ms])
    crc = crc_hqx(data, 0xffff)
    return b'\xff' + data + bytes([crc >> 14, (crc >> 7) & 127, crc & 127])


def acknowledgement(frame):
    seq = frame[-6] * 128 + frame[-5]
    width = frame[2]*128 + frame[3] if frame[1] >= 128 else len(frame)-8
    return f'@2,{seq},{width}'.encode() + bytes([13, 10])


class Track:
    """Validated in-memory track. Use a monotonic elapsed time in nanoseconds."""

    def __init__(self, data: bytes, duration_ms: int, digest: str, *, layout=DEFAULT_FORMAT,
                 max_duration_ms=600000, _mapped=False):
        if not isinstance(layout, FrameFormat):
            raise ValueError('expected a FrameFormat')
        self.layout = layout
        if type(max_duration_ms) is not int or not 1 <= max_duration_ms <= 600000:
            raise ValueError("invalid track duration limit")
        if type(duration_ms) is not int or not 1 <= duration_ms <= max_duration_ms:
            raise ValueError("duration outside the supported range")
        self.duration_ns = duration_ms * 1_000_000
        self._mapped = _mapped
        self.data = data if _mapped else bytes(data)
        if len(self.data) != layout.stride * ((duration_ms * layout.fps + 999) // 1000):
            raise ValueError("frame count does not match duration")
        if sha256(self.data).hexdigest() != digest:
            raise ValueError("track checksum mismatch")

    @classmethod
    def from_file(cls, path, duration_ms, digest, **options):
        """Map an immutable release asset. Keep the file unchanged while in use."""
        import mmap
        with open(path, 'rb') as source:
            data = mmap.mmap(source.fileno(), 0, access=mmap.ACCESS_READ)
        try:
            return cls(data, duration_ms, digest, _mapped=True, **options)
        except BaseException:
            data.close()
            raise

    def close(self):
        if self._mapped:
            self.data.close()

    def frame_at(self, elapsed_ns: int) -> bytes:
        """Skip missed frames. Return an all-off row outside playback."""
        if not 0 <= elapsed_ns < self.duration_ns:
            return self.layout.blackout
        offset = self.layout.frame_index(elapsed_ns) * self.layout.stride
        return self.data[offset:offset + self.layout.stride]


class InteractiveScene:
    """Single-writer v1 player. Supply local elapsed nanoseconds in order."""

    def __init__(self, run, plan, tracks):
        if not self._name(run) or not self._fields(plan, 'v', 'start', 'nodes'):
            raise ValueError('invalid scene header')
        nodes = plan['nodes']
        if (type(plan['v']) is not int or plan['v'] != 1 or type(nodes) is not dict
                or not 1 <= len(nodes) <= 256 or not self._name(plan['start'])
                or plan['start'] not in nodes):
            raise ValueError('unsupported version or invalid graph')
        self._nodes = {}
        self.layout = None
        for name, node in nodes.items():
            if not self._name(name) or not self._fields(node, 'track', 'open_ms', 'on', 'next'):
                raise ValueError('invalid node')
            key, start, choices, target = (node[k] for k in ('track', 'open_ms', 'on', 'next'))
            if not self._name(key) or not isinstance(tracks.get(key), Track):
                raise ValueError('missing track')
            track = tracks[key]
            if self.layout is not None and self.layout != track.layout:
                raise ValueError('mixed track layouts')
            self.layout = track.layout
            if type(start) is not int or not 0 <= start * 1000000 < track.duration_ns:
                raise ValueError('invalid window')
            if type(choices) is not dict or len(choices) > 32 or not all(map(self._name, choices)):
                raise ValueError('invalid actions')
            for dest in [target, *choices.values()]:
                if dest is not None and (not self._name(dest) or dest not in nodes):
                    raise ValueError('unknown destination')
            self._nodes[name] = track, start * 1000000, choices.copy(), target
        self.run, self.node = run, plan['start']
        self.visit = self.started_ns = self._last = 0

    @staticmethod
    def _name(value):
        return (type(value) is str and 1 <= len(value) <= 64 and value.isascii()
                and value.replace('-', '_').isidentifier())

    @staticmethod
    def _fields(obj, *keys):
        return type(obj) is dict and obj.keys() == set(keys)

    def _enter(self, dest, at):
        self.visit += 1
        self.node = dest if self.visit < 1024 else None
        self.started_ns = at

    def step(self, now_ns, event=None):
        """Return a JSON-ready receipt and one row for both packet encoders."""
        if type(now_ns) is not int or now_ns < self._last:
            raise ValueError('expected nondecreasing elapsed nanoseconds')
        self._last = now_ns
        while self.node is not None:
            track, opening, choices, target = self._nodes[self.node]
            end = self.started_ns + track.duration_ns
            if now_ns < end:
                break
            self._enter(target, end)

        status = 'tick'
        if event is not None:
            if (not self._fields(event, 'v', 'run', 'visit', 'action')
                    or type(event['v']) is not int or event['v'] != 1
                    or type(event['visit']) is not int or event['visit'] < 0
                    or not self._name(event['run']) or not self._name(event['action'])):
                status = 'invalid'
            elif self.node is None:
                status = 'finished'
            elif event['run'] != self.run or event['visit'] != self.visit:
                status = 'stale'
            elif now_ns < self.started_ns + opening:
                status = 'early'
            elif event['action'] not in choices:
                status = 'unknown'
            else:
                self._enter(choices[event['action']], now_ns)
                status = 'accepted'

        row = self.layout.blackout
        if self.node is not None:
            row = self._nodes[self.node][0].frame_at(now_ns - self.started_ns)
        return dict(v=1, run=self.run, visit=self.visit, node=self.node,
                    started_ns=self.started_ns, status=status), row


class FrameGate:
    """Repeat delivered content only to refresh the 320 ms watchdog."""
    def __init__(self):
        self.last = None
        self.sent = self.skipped = 0

    def due(self, value, now_ns):
        if self.last == value and now_ns - self.at < 150_000_000:
            self.skipped += 1
            return False
        self.last, self.at = value, now_ns
        self.sent += 1
        return True


class Timing:
    """Bounded, one-millisecond buckets. Percentiles saturate at 100 ms."""
    def __init__(self):
        self.bins = [0] * 101
        self.count = self.maximum = 0

    def add(self, ns):
        ns = max(0, int(ns))
        self.count += 1
        self.maximum = max(self.maximum, ns)
        self.bins[min(100, (ns + 999999) // 1000000)] += 1

    def report(self):
        result = dict(samples=self.count, max_ns=self.maximum)
        for percentile in (50, 95, 99):
            left = (self.count * percentile + 99) // 100
            for bucket, count in enumerate(self.bins):
                left -= count
                if left <= 0:
                    result[f'p{percentile}_ms'] = bucket
                    break
        return result


class FrameLink:
    """One receiver. Deadlines use monotonic seconds. Only a matching ACK
    can release the cancellation barrier. The caller supplies live rows.
    """
    def __init__(self, tx, profile=NANO_V2):
        self.tx, self.profile = tx, profile
        self.serial_seq = self.misses = self.resyncs = self.failures = 0
        self.last_ack_ns = None
        self.latency = Timing()
        self.begin()

    def begin(self):
        self.expected = self.queued = None
        self.partial = b''
        self.deadline = self.consecutive = 0
        self.stopping = self.recovering = self.abandoned = False
        self.gate = FrameGate()

    def health(self):
        return dict(last_ack_ns=self.last_ack_ns, sent=self.gate.sent, suppressed=self.gate.skipped,
                    timeouts=self.misses, recoveries=self.resyncs,
                    failures=self.failures, abandoned=self.abandoned,
                    acknowledgement=self.latency.report())

    def service_track(self, now, track, start, index, transmit, stop, timeout):
        """Advance one receiver by absolute time, skipping obsolete rows."""
        if self.stopping:
            if now >= self.deadline:
                timeout(now)
            return index, max(.001, self.deadline - now)
        if track is None:
            return index, .25
        duration = track.duration_ns / 1e9
        elapsed = now - start
        if elapsed < 0:
            return index, -elapsed
        if elapsed >= duration:
            stop(now)
            return -1, .1
        if self.expected and self.deadline:
            if now >= self.deadline:
                timeout(now)
                return -1, .1
            return index, max(.001, min(self.deadline - now, duration - elapsed))
        ns = int(elapsed * 1e9)
        frame = track.layout.frame_index(ns)
        if frame > index:
            transmit(track.frame_at(ns), now=now)
            index = frame
        return index, max(.001, min(duration, (frame + 1) / track.layout.fps) - elapsed)

    def prepare(self, row, now, cancel=False):
        value = _scaled(row, self.tx, self.profile)
        if not cancel and not self.gate.due(value, round(now * 1e9)):
            return None
        delay = 0 if cancel else _delay(self.profile)
        frame = _encode(value, self.tx, self.serial_seq, delay, cancel, True)
        self.serial_seq = (self.serial_seq + 1) % 16384
        self.expected = acknowledgement(frame).strip()
        self.sent_at = now
        self.deadline = now + .1
        return frame

    def barrier(self, now, resume=False):
        self.stopping, self.recovering = True, resume
        self.queued = None
        self.retries = 2
        return self.prepare(self.profile.layout.blackout, now, True)

    def expire(self, now):
        if not self.expected or now < self.deadline:
            return None
        self.misses += 1
        if self.stopping:
            if self.retries:
                self.retries -= 1
                return self.prepare(self.profile.layout.blackout, now, True)
            self.expected = None
            self.deadline = 0
            self.stopping = self.recovering = False
        else:
            self.consecutive += 1
            if self.consecutive <= 2:
                return self.barrier(now, True)
        self.abandoned = True
        self.failures += 1
        if self.expected:
            return self.barrier(now)
        return None

    def accept(self, line, now):
        if not self.expected or line != self.expected:
            return False
        self.last_ack_ns = round(now * 1e9)
        self.latency.add((now - self.sent_at) * 1e9)
        self.expected = None
        self.deadline = 0
        if self.recovering:
            self.resyncs += 1
            self.gate.last = None
        else:
            self.consecutive = 0
        self.stopping = self.recovering = False
        return True


def _delay(profile):
    return (profile.layout.stride + 7) * 10000 // 115200 + 4


class RestartRequired(OSError):
    """The supervising host must open a fresh session before accepting work."""


def receiver_fault(link, policy):
    """Map terminal loss to a host action without restarting a process here."""
    if policy not in ('isolate', 'abort', 'restart', 'reconnect'):
        raise ValueError('invalid receiver failure policy')
    if link.abandoned and policy != 'isolate':
        error = RestartRequired if policy == 'restart' else OSError
        raise error(('power' if link.tx else 'strip') + ' receiver exhausted retries')


class BinaryPlayer:
    """Single-writer bridge to two dedicated CueReceiver serial ports.

    Supplying reopen transfers both ports to this player. A failed pair
    is discarded before the next handshake.
    """

    def __init__(self, scene, strip, power, *, profile=NANO_V2, reopen=None,
                 retries=3, backoff=sleep, failure_policy='isolate', keep_open=False):
        self.keep_open = keep_open
        if failure_policy == 'reconnect' and (reopen is None or not retries):
            raise ValueError('reconnect requires a port factory and retries')
        self.failure_policy = failure_policy
        self.fault = None
        self.interrupted = lambda: False
        if not isinstance(profile, ReceiverProfile):
            raise ValueError('expected a receiver profile')
        self.profile = profile
        if strip is power or not isinstance(scene, InteractiveScene):
            raise ValueError('expected a scene and distinct ports')
        if scene.layout != profile.layout:
            raise ValueError('scene and receiver layouts disagree')
        if type(retries) is not int or not 0 <= retries <= 5:
            raise ValueError('invalid retry limit')
        self._scene = scene
        self._reopen, self._retries, self._backoff = reopen, retries, backoff
        self._ports = (strip, power)
        self.closed = False
        self.state = 'ready'
        self.attempts = self.recoveries = 0
        self.last_ack_ns = None
        self.links = [FrameLink(tx, profile) for tx in (False, True)]
        receiver_fault(self.links[0], failure_policy)
        self.pending = []
        self.lateness = Timing()
        self.scheduled = self.skipped = 0
        try:
            self._prepare()
        except OSError as fault:
            self._recover(fault)

    def health(self):
        degraded = any(link.abandoned for link in self.links)
        state = 'degraded' if degraded and not self.closed else self.state
        return dict(state=state, fault=self.fault, attempts=self.attempts, recoveries=self.recoveries,
                    last_ack_ns=self.last_ack_ns,
                    scheduled=self.scheduled, skipped=self.skipped, lateness=self.lateness.report(),
                    strip=self.links[0].health(), power=self.links[1].health())

    def _prepare(self):
        if len(self._ports) != 2 or self._ports[0] is self._ports[1]:
            raise ValueError('expected two distinct serial ports')
        for port in self._ports:
            if getattr(port, 'baudrate', 115200) != 115200:
                raise ValueError('v2 receivers require 115200 baud')
            for timeout in (port.timeout, port.write_timeout):
                if timeout is None or not 0 < timeout <= 0.1:
                    raise ValueError('use bounded serial timeouts of at most 100 ms')
        for port in self._ports:
            port.reset_input_buffer()

    @property
    def latch_ms(self):
        return _delay(self.profile)

    def _write_pair(self, row, cancel=False):
        # Schedule both latches relative to the first byte on each link.
        delay = 0 if cancel else self.latch_ms
        frames = [packet(row, link.tx, profile=self.profile, seq=link.serial_seq,
                         delay_ms=delay, cancel=cancel) for link in self.links]
        for link in self.links:
            link.serial_seq = (link.serial_seq + 1) % 16384
        for port, data in zip(self._ports, frames):
            if port.write(data) != len(data):
                raise OSError('short serial write')
        return list(zip(self._ports, map(acknowledgement, frames)))

    def _send(self, row, cancel=False):
        for port, expected in self._write_pair(row, cancel):
            if port.read(len(expected)) != expected:
                raise OSError('wrong sequence, receiver width or missing acknowledgement')
        self.last_ack_ns = monotonic_ns()
        for link in self.links:
            link.last_ack_ns = self.last_ack_ns

    def pump(self, now, row=None):
        # Service both ports independently. Keep at most the latest live row.
        seconds = now / 1e9
        self.pending = []
        try:
            for port, link in zip(self._ports, self.links):
                if row is not None and not link.abandoned:
                    link.queued = row
                if link.expected:
                    size = len(link.expected) + 2 - len(link.partial)
                    available = getattr(port, 'in_waiting', max(1, size))
                    if available:
                        link.partial += port.read(min(available, max(1, size)))
                        if len(link.partial) > 48 or (link.partial and not link.partial.startswith(b'@')):
                            raise OSError('invalid frame acknowledgement')
                        if b'\n' in link.partial:
                            line, link.partial = link.partial.split(b'\n', 1)
                            if link.accept(line.rstrip(b'\r'), seconds):
                                stamps = [item.last_ack_ns for item in self.links]
                                if None not in stamps:
                                    self.last_ack_ns = min(stamps)
                frame = link.expire(seconds)
                if link.abandoned:
                    self.fault = 'power' if link.tx else 'strip'
                    receiver_fault(link, self.failure_policy)
                if frame is None and not link.expected and not link.abandoned and link.queued is not None:
                    frame = link.prepare(link.queued, seconds)
                    link.queued = None
                if frame is not None:
                    if port.write(frame) != len(frame):
                        raise OSError('short serial write')
                if link.expected:
                    self.pending.append((port, link))
            if self.pending:
                self.deadline = min(round(link.deadline * 1e9) for _, link in self.pending)
                self.deadline = max(now + 1, self.deadline)
        except OSError as fault:
            self.pending = []
            self._recover(fault)

    def _disconnect(self):
        for tx, port in enumerate(self._ports):
            try:
                port.write(packet(self.profile.layout.blackout, bool(tx), profile=self.profile, seq=self.links[tx].serial_seq, cancel=True))
            except Exception:
                pass
            if self._reopen is not None:
                try:
                    port.close()
                except Exception:
                    pass
        self._ports = ()

    def _recover(self, fault):
        terminal = any(link.abandoned for link in self.links)
        self._disconnect()
        self.closed = True
        self.state = 'failed'
        if isinstance(fault, RestartRequired):
            raise fault
        if self.failure_policy == 'restart' and isinstance(fault, OSError):
            raise RestartRequired(str(fault)) from fault
        if self.failure_policy == 'abort' or (terminal and self.failure_policy != 'reconnect'):
            raise fault
        if self._reopen is None or not isinstance(fault, OSError) or not self._retries:
            raise fault
        for attempt in range(self._retries):
            self.state = 'recovering'
            self.attempts += 1
            try:
                delay = 0.05 * 2 ** attempt
                if self._backoff is sleep:
                    while delay > 0 and not self.interrupted():
                        sleep(min(0.02, delay))
                        delay -= 0.02
                else:
                    self._backoff(delay)
                if self.interrupted():
                    raise InterruptedError('recovery cancelled')
                self._ports = tuple(self._reopen())
                self._prepare()
                self._send(self.profile.layout.blackout, True)
                for link in self.links:
                    link.begin()
                self.recoveries += 1
                break  # Only the next live tick may restore light.
            except BaseException as error:
                self._disconnect()
                self.state = 'failed'
                if isinstance(error, InterruptedError) or not isinstance(error, OSError) or attempt + 1 == self._retries:
                    raise
        self.closed = False
        self.state = 'connected'

    def _deliver(self, row, final):
        try:
            if final:
                self.pending = []
                for attempt in range(3):
                    try:
                        for port in self._ports:
                            port.reset_input_buffer()
                        self._send(row, True)
                        break
                    except OSError:
                        if attempt == 2:
                            raise
            else:
                self._send(row)
        except BaseException as fault:
            self._recover(fault)
        self.closed = final
        self.state = 'stopped' if final else 'connected'
        if final and not self.keep_open and self._reopen is not None:
            for port in self._ports:
                try:
                    port.close()
                except OSError:
                    pass

    def step(self, now_ns, event=None, *, on_frame=None):
        if self.closed:
            raise RuntimeError('playback has ended')
        receipt, row = self._scene.step(now_ns, event)
        if on_frame is not None:
            on_frame(receipt)
        self._deliver(row, receipt['node'] is None)
        return receipt

    def stop(self):
        if not self.closed:
            self._deliver(self.profile.layout.blackout, True)

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, traceback):
        if exc_type is None:
            self.stop()
        else:
            try:
                self.stop()
            except Exception:
                pass  # Preserve the caller's original failure.



class NodeAudio:
    """Dedicated prevalidated audio handles keyed by node. Missing nodes are silent."""

    def __init__(self, handles):
        self.handles = dict(handles)
        if None in self.handles:
            raise ValueError('terminal node cannot play audio')
        self.current = self.visit = None

    def select(self, node, visit, offset_ns):
        if visit == self.visit:
            return
        self.stop()
        self.current = self.handles.get(node)
        if self.current is not None:
            self.current.start_at(offset_ns)
        self.visit = visit

    def check(self):
        if self.current is not None:
            self.current.check()

    def stop(self):
        if self.current is not None:
            self.current.stop()
        self.current = self.visit = None


class OutputGroup:
    """Serialize owners of a physical output pair, including cleanup."""

    def __init__(self):
        self._lock = Lock()
        self._owner = None

    def cancel(self, run):
        with self._lock:
            if self._owner is None or self._owner[0] != run or not self._owner[2]:
                return False
            self._owner[1].set()
            return True

    def play(self, run, factory, *, interruptible=False, **options):
        stop = Event()
        with self._lock:
            if self._owner is not None:
                raise RuntimeError('outputs busy')
            self._owner = (run, stop, interruptible)
        try:
            player, audio = factory()
            with player:
                if player._scene.run != run:
                    raise ValueError('run mismatch')
                return play(player, audio, cancelled=stop.is_set, **options)
        finally:
            with self._lock:
                self._owner = None


def play(player, audio=None, *, stop_effects=lambda: None, poll=lambda: None, cancelled=lambda: False,
         clock=monotonic_ns, wait=sleep, wait_readable=None):
    """Run continuous or per-node audio and interactive lighting on one clock.

    For sound the host provides a dedicated, prevalidated audio handle. start() launches
    asynchronously, check() raises on playback failure, stop() is idempotent.
    poll() returns one event or None without blocking. Cancellation returns None.
    """
    if player.closed:
        raise RuntimeError('playback has ended')
    player.interrupted = cancelled
    with player:
        if cancelled():
            return None
        try:
            # Establish a known output state before the speaker pre-roll.
            try:
                player._send(player.profile.layout.blackout, True)
            except OSError as fault:
                player._recover(fault)
            per_node = isinstance(audio, NodeAudio)
            if per_node:
                audio.select(player._scene.node, player._scene.visit, 0)
            elif audio is not None:
                audio.start()
            player.state = 'playing'
            previous = clock()
            epoch = previous + player.profile.audio_lead_ms * 1_000_000
            # Pre-stage the first output so the receiver latch consumes lead time.
            advance = min(player.profile.audio_lead_ms, player.latch_ms) * 1_000_000
            due = epoch - advance
            last_visit, last_frame = 0, -1
            render_at = epoch
            staged = False
            while not cancelled():
                if audio is not None:
                    audio.check()
                now = clock()
                if now < previous:
                    raise ValueError('clock moved backwards')
                previous = now
                if now < due:
                    player.pump(now)
                    # Wait on the remaining descriptors only. Keep cancellation bounded.
                    wake = min(due, now + 20_000_000)
                    if player.pending:
                        wake = min(wake, player.deadline)
                        ports = [port for port, _ in player.pending]
                        if wait_readable is not None:
                            wait_readable(ports, (wake-now)/1e9)
                            continue
                        if wait is sleep and all(hasattr(p, 'fileno') for p in ports):
                            try:
                                select(ports, [], [], (wake-now)/1e9)
                                continue
                            except (OSError, ValueError):
                                pass  # Non-selectable serial handles on some platforms.
                    wait((wake-now)/1e9)
                    continue
                elapsed = now - epoch
                scene = player._scene
                if elapsed < 0:
                    track = scene._nodes[scene.node][0]
                    player.pump(now, track.frame_at(0))
                    staged = True
                    due = epoch
                    continue
                event = poll()
                if cancelled():
                    return None
                visit = scene.visit
                # Empty input polls still service serial replies. Advance the
                # graph only for input, a render deadline or a node boundary.
                end = scene.started_ns + scene._nodes[scene.node][0].duration_ns
                if event is not None or now >= render_at or elapsed >= end:
                    receipt, row = scene.step(elapsed, event)
                if visit != scene.visit or now >= render_at:
                    if per_node:
                        audio.select(scene.node, scene.visit, elapsed - scene.started_ns)
                    if scene.node is None:
                        return receipt
                    if not staged or visit != scene.visit or elapsed >= 1_000_000_000 // scene.layout.fps:
                        player.pump(now, row)
                    staged = False
                    fps = scene.layout.fps
                    frame = scene.layout.frame_index(elapsed - scene.started_ns)
                    if last_visit != scene.visit:
                        last_visit, last_frame = scene.visit, -1
                    player.scheduled += 1
                    player.skipped += max(0, frame - last_frame - 1)
                    last_frame = frame
                    player.lateness.add(elapsed - scene.started_ns - (frame * 1_000_000_000 + fps - 1) // fps)
                    render_at = epoch + scene.started_ns + ((frame + 1) * 1_000_000_000 + fps - 1) // fps
                else:
                    player.pump(now)
                track, opening, actions, _ = scene._nodes[scene.node]
                start = epoch + scene.started_ns
                due = min(render_at, start + track.duration_ns)
                if actions:
                    due = min(due, now + 5_000_000)
                    if now < start + opening:
                        due = min(due, start + opening)
            return None
        finally:
            # Signal independent outputs before waiting for serial acknowledgements.
            try:
                try:
                    stop_effects()
                finally:
                    if audio is not None:
                        audio.stop()
            finally:
                player.stop()


def load_playlists(paths, *, layout=DEFAULT_FORMAT):
    """Return slot -> (mapped track, id). Caller owns the returned mappings."""
    import json
    from pathlib import Path
    tracks, identities = {}, {}
    try:
        for source in paths:
            path = Path(source)
            local = set()
            entries = json.loads(path.read_text(encoding='utf-8'))
            if not isinstance(entries, list):
                raise ValueError('expected a playlist array')
            for entry in entries:
                if not isinstance(entry, dict):
                    raise ValueError('expected a track object')
                name, slot, duration, digest = (entry.get(k) for k in ('id', 'slot', 'duration_ms', 'sha256'))
                if (not isinstance(name, str) or not name.isascii() or not name.replace('_', '').isalnum()
                        or type(slot) is not int or not 1 <= slot <= 255 or slot in local
                        or type(duration) is not int or not isinstance(digest, str)):
                    raise ValueError('invalid or duplicate playlist entry')
                local.add(slot)
                file = (path.parent / (name + '.rgb')).resolve(strict=True)
                if file.parent != path.parent.resolve():
                    raise ValueError('track outside playlist')
                identity = (file, name, duration, digest)
                if slot in identities:
                    if identities[slot] != identity:
                        raise ValueError('conflicting slot')
                    continue
                tracks[slot] = (Track.from_file(file, duration, digest, layout=layout), name)
                identities[slot] = identity
        return tracks
    except BaseException:
        for track, _ in tracks.values():
            track.close()
        raise


def write_serial(fd, data, timeout_ms=150):
    """Complete one nonblocking packet under a single deadline."""
    import os
    deadline = monotonic_ns() + timeout_ms * 1_000_000
    pending = memoryview(data)
    while pending:
        remaining = deadline - monotonic_ns()
        if remaining <= 0:
            raise TimeoutError('serial write stalled')
        try:
            count = os.write(fd, pending)
        except BlockingIOError:
            select([], [fd], [], remaining / 1e9)
            continue
        if count <= 0:
            raise OSError('serial write stopped')
        pending = pending[count:]


def calibration_offset(samples, limit_ms=1000):
    """Median observed output minus reference in milliseconds, for send-ahead."""
    from statistics import median
    if type(limit_ms) is not int or limit_ms < 0:
        raise ValueError('invalid calibration limit')
    offsets = []
    for reference, observed in samples:
        if type(reference) is not int or type(observed) is not int:
            raise ValueError('expected millisecond timestamps')
        offsets.append(observed - reference)
    if len(offsets) < 3:
        raise ValueError('need three measurements')
    return max(-limit_ms, min(limit_ms, round(median(offsets))))
