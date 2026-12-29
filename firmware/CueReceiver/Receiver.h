#pragma once
#include <stdint.h>
namespace cuesprocket {
// The sink stages bytes without touching visible hardware. One pending frame.
template<uint16_t N> class Receiver {
    static_assert(N == 1 || (N >= 3 && N <= 456 && N % 3 == 0), "Unsupported output size");
    uint16_t cursor = 0xffff, crc = 0xffff, seq = 0;
    uint32_t lastByte = 0, lastFrame = 0, received = 0, origin = 0;
    uint8_t op = 0, delayMs = 0;
    enum Owner : uint8_t { Idle, Local, Stream } owner = Local;
    bool pending = false;
    uint16_t bits = 0;
    uint8_t width = 0, header = 0, used = 0, rgb[3] = {};
    bool literal = false;

    // Consume one seven-bit group, staging only complete decoded samples.
    template<class Sink> void unpack(uint8_t x, Sink& sink) {
        if (header) {
            if (x != (header == 2 ? N >> 7 : N & 127)) cursor = 0xffff;
            --header;
            return;
        }
        bits |= uint16_t(x) << used;
        used += 7;
        while (cursor < N) {
            uint8_t count = literal ? 7 : width;
            if (used < count) return;
            uint8_t mask = (1U << count) - 1;
            uint8_t code = bits & mask;
            bits >>= count;
            used -= count;
            if (!literal && code == mask) { literal = true; continue; }
            uint8_t& prev = rgb[cursor % 3];
            int value = literal ? code : prev + ((code & 1) ? -1 - (code >> 1) : code >> 1);
            if (value < 0 || value > 127) { cursor = 0xffff; return; }
            literal = false;
            prev = value;
            sink.stage(cursor++, prev * 2);
        }
        if (bits) cursor = 0xffff;
    }
public:
    bool busy() const { return owner == Stream || pending || cursor != 0xffff; }
    bool local() const { return owner == Local && !busy(); }
    void release() { owner = Local; pending = false; cursor = 0xffff; }
    template<class Sink> void poll(uint32_t now, Sink& sink) {
        if (now - lastByte > 85) cursor = 0xffff;
        if (pending && now - origin >= delayMs) {
            pending = false;
            owner = op == 1 ? Stream : Idle;
            if (owner == Stream) { lastFrame = now; sink.apply(); }
            else sink.off();
            sink.ack(seq, N);
        }
        if (owner == Stream && now - lastFrame > 320) { owner = Idle; sink.off(); }
    }
    template<class Sink> bool feed(uint8_t x, uint32_t now, Sink& sink) {
        poll(now,sink);
        if (x == 255) {
            pending = false; origin = lastByte = now;
            width = 0;
            cursor = 0; crc = 0xffff; received = 0; return true;
        }
        if (cursor == 0xffff) return false;
        bool packed = N > 1 && !cursor && !width && x >= 129 && x <= 133;
        if (!packed && x > 127) { cursor = 0xffff; return true; }
        lastByte = now;
        if (cursor < N+4) {
            crc ^= uint16_t(x) << 8;
            for (uint8_t i=0; i<8; ++i) crc = (crc << 1) ^ ((crc & 0x8000) ? 0x1021 : 0);
            if (packed) {
                width = x - 128; header = 2; bits = used = 0; literal = false;
                rgb[0] = rgb[1] = rgb[2] = 0;
                return true;
            }
            if (width && cursor < N) { unpack(x, sink); return true; }
            if (cursor < N) sink.stage(cursor, x * 2);
            else if (cursor == N) op = x;
            else if (cursor == N+1) seq = uint16_t(x) << 7;
            else if (cursor == N+2) seq |= x;
            else delayMs = x;
        } else received = (received << 7) | x;
        if (++cursor == N+7) {
            cursor = 0xffff;
            if (received == crc && (op == 1 || (op == 2 && !delayMs))) {
                pending = true; poll(now,sink);
            }
        }
        return true;
    }
};
}
