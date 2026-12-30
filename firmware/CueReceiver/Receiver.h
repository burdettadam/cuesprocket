#pragma once
#include <stdint.h>
namespace cuesprocket {
// The sink stages bytes without touching visible hardware. One pending frame.
template <uint16_t N> class Receiver {
    static_assert(N == 1 || (N >= 3 && N <= 456 && N % 3 == 0), "Unsupported output size");
    // Payload, metadata and checksum share one cursor. Waiting requires sync.
    enum : uint16_t {
        Waiting = 0xffff,
        Metadata = N,
        Checksum = Metadata + 4,
        Complete = Checksum + 3
    };
    enum : uint8_t { Sync = 255, Show = 1, Cancel = 2, PackedBase = 128, MaxWidth = 5 };
    static constexpr uint32_t ByteGapMs = 85, WatchdogMs = 320;
    // On AVR an out-of-line byte update adds 12 to 14 bytes of flash.
#ifdef __AVR__
    __attribute__((always_inline))
#endif
    inline void
    updateCrc(uint8_t x) {
        crc ^= uint16_t(x) << 8;
        for (uint8_t i = 0; i < 8; ++i)
            crc = (crc << 1) ^ ((crc & 0x8000) ? 0x1021 : 0);
    }
    uint16_t cursor = Waiting, crc = 0xffff, seq = 0;
    uint32_t lastByte = 0, lastFrame = 0, received = 0, origin = 0;
    uint8_t op = 0, delayMs = 0;
    enum Owner : uint8_t { Idle, Local, Stream } owner = Local;
    bool pending = false;
    uint16_t bits = 0;
    uint8_t width = 0, header = 0, used = 0, rgb[3] = {};
    bool literal = false;

    // Consume one seven-bit group, staging only complete decoded samples.
    template <class Sink> void unpack(uint8_t x, Sink &sink) {
        if (header) {
            if (x != (header == 2 ? N >> 7 : N & 127))
                cursor = Waiting;
            --header;
            return;
        }
        bits |= uint16_t(x) << used;
        used += 7;
        while (cursor < N) {
            uint8_t count = literal ? 7 : width;
            if (used < count)
                return;
            uint8_t mask = (1U << count) - 1;
            uint8_t code = bits & mask;
            bits >>= count;
            used -= count;
            if (!literal && code == mask) {
                literal = true;
                continue;
            }
            uint8_t &prev = rgb[cursor % 3];
            int value = literal ? code : prev + ((code & 1) ? -1 - (code >> 1) : code >> 1);
            if (value < 0 || value > 127) {
                cursor = Waiting;
                return;
            }
            literal = false;
            prev = value;
            sink.stage(cursor++, prev * 2);
        }
        if (bits)
            cursor = Waiting;
    }

  public:
    bool busy() const { return owner == Stream || pending || cursor != Waiting; }
    bool local() const { return owner == Local && !busy(); }
    void release() {
        owner = Local;
        pending = false;
        cursor = Waiting;
    }
    template <class Sink> void poll(uint32_t now, Sink &sink) {
        if (now - lastByte > ByteGapMs)
            cursor = Waiting;
        if (pending && now - origin >= delayMs) {
            pending = false;
            owner = op == Show ? Stream : Idle;
            if (owner == Stream) {
                lastFrame = now;
                sink.apply();
            } else
                sink.off();
            sink.ack(seq, N);
        }
        if (owner == Stream && now - lastFrame > WatchdogMs) {
            // Blackout may erase the sink's staging buffer. Require fresh sync
            // and leave the interrupted sequence unacknowledged for link recovery.
            cursor = Waiting;
            pending = false;
            owner = Idle;
            sink.off();
        }
    }
    template <class Sink> bool feed(uint8_t x, uint32_t now, Sink &sink) {
        poll(now, sink);
        if (x == Sync) {
            pending = false;
            origin = lastByte = now;
            width = 0;
            cursor = 0;
            crc = 0xffff;
            received = 0;
            return true;
        }

        if (cursor == Waiting)
            return false;
        bool packed = N > 1 && !cursor && !width && x > PackedBase && x <= PackedBase + MaxWidth;
        if (!packed && x > 127) {
            cursor = Waiting;
            return true;
        }
        lastByte = now;
        if (cursor < Checksum) {
            updateCrc(x);
            if (packed) {
                width = x - PackedBase;
                header = 2;
                bits = used = 0;
                literal = false;
                rgb[0] = rgb[1] = rgb[2] = 0;
                return true;
            }
            if (width && cursor < Metadata) {
                unpack(x, sink);
                return true;
            }
            if (cursor < Metadata)
                sink.stage(cursor, x * 2);
            else if (cursor == Metadata)
                op = x;
            else if (cursor == Metadata + 1)
                seq = uint16_t(x) << 7;
            else if (cursor == Metadata + 2)
                seq |= x;
            else
                delayMs = x;
        } else
            received = (received << 7) | x;
        if (++cursor == Complete) {
            cursor = Waiting;
            if (received == crc && (op == Show || (op == Cancel && !delayMs))) {
                pending = true;
                poll(now, sink);
            }
        }
        return true;
    }
};
} // namespace cuesprocket
