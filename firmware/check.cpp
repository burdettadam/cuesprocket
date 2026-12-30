#include "CueReceiver/Receiver.h"
#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>

template <unsigned N> struct Sink {
    unsigned frames = 0, stops = 0;
    uint8_t value[N] = {};
    void stage(uint16_t i, uint8_t x) { value[i] = x; }
    void apply() { ++frames; }
    void ack(uint16_t seq, uint16_t width) { assert(width == N && seq == frames - 1); }
    void off() { ++stops; }
};

template <unsigned N> void check() {
    cuesprocket::Receiver<N> rx;
    Sink<N> sink;
    uint8_t bytes[N + 8];
    uint32_t now = 0xffffff80 - 256 * 100;
    for (unsigned i = 0; i < 256; ++i) {
        assert(fread(bytes, 1, sizeof bytes, stdin) == sizeof bytes);
        now += 150;
        rx.feed(255, now - 100, sink);
        assert(!rx.feed(0, now, sink));
        rx.feed(255, now, sink);
        rx.feed(128, now, sink);
        assert(!rx.feed(0, now, sink));
        bytes[1] ^= 1;
        for (auto b : bytes)
            rx.feed(b, now, sink);
        assert(sink.frames == i);
        bytes[1] ^= 1;
        rx.feed(255, now, sink);
        rx.feed(42, now, sink);
        for (auto b : bytes)
            rx.feed(b, now, sink);
        assert(sink.frames == i);
        rx.poll(now + 49, sink);
        assert(sink.frames == i);
        rx.poll(now + 50, sink);
        assert(sink.frames == i + 1);
        for (unsigned j = 0; j < N; ++j)
            assert(sink.value[j] == 2 * bytes[j + 1]);
    }
    rx.poll(now + 370, sink);
    assert(!sink.stops);
    rx.poll(now + 371, sink);
    rx.poll(now + 372, sink);
    assert(sink.stops == 1);
}

// A byte at exactly 85 ms is valid. Exercise both sides across millis() rollover.
void boundaries() {
    const uint32_t start = 0xfffffff0U;
    cuesprocket::Receiver<1> rx;
    Sink<1> sink;
    rx.feed(255, start, sink);
    assert(rx.feed(1, start + 85, sink));
    rx.feed(255, start + 90, sink);
    assert(!rx.feed(1, start + 176, sink));
    assert(rx.local() && !sink.frames);
    static_assert(sizeof(rx) == sizeof(cuesprocket::Receiver<456>),
                  "Parser must not buffer a strip");
}
// NeoPixel blackout destroys staged bytes. An interrupted frame must never be acknowledged.
struct SharedBuffer : Sink<456> {
    void off() {
        ++stops;
        for (auto &v : value)
            v = 0;
    }
    void ack(uint16_t, uint16_t width) {
        assert(width == 456);
        ++replies;
    }
    unsigned replies = 0;
};
void watchdog() {
    uint8_t data[464];
    assert(fread(data, 1, sizeof data, stdin) == sizeof data);
    const uint32_t start = 0xffffff00U;
    for (unsigned split = 1; split <= sizeof data; ++split) {
        cuesprocket::Receiver<456> rx;
        SharedBuffer sink;
        auto send = [&](uint32_t now) {
            for (auto b : data)
                rx.feed(b, now, sink);
            rx.poll(now + 44, sink);
        };
        send(start);
        for (unsigned j = 0; j < split; j++)
            rx.feed(data[j], start + 344, sink);
        rx.poll(start + 364, sink);
        assert(sink.stops == 0);
        rx.poll(start + 365, sink);
        for (unsigned j = split; j < sizeof data; j++)
            rx.feed(data[j], start + 366, sink);
        rx.poll(start + 388, sink);
        assert(sink.replies == 1 && sink.frames == 1 && sink.stops == 1 && !rx.busy());
        send(start + 400);
        assert(sink.replies == 2 && sink.frames == 2 && sink.value[0] == 72);
    }
}
int main() {
    watchdog();
    boundaries();
    check<456>();
    check<1>();
    check<288>();
    check<3>();
    struct CancelSink {
        unsigned stops = 0, acks = 0;
        void stage(uint16_t, uint8_t) {}
        void apply() { assert(false); }
        void off() { ++stops; }
        void ack(uint16_t seq, uint16_t width) {
            assert(seq == 0 && width == 1);
            ++acks;
        }
    } sink;
    cuesprocket::Receiver<1> rx;
    for (unsigned i = 0; i < 18; ++i) {
        int byte = getchar();
        assert(byte != EOF);
        rx.feed(byte, 0xfffffff0U + i, sink);
    }
    rx.poll(100, sink);
    assert(sink.stops == 1 && sink.acks == 1 && !rx.busy());
    assert(!rx.local());
    rx.release();
    assert(rx.local());
    cuesprocket::Receiver<456> strip;
    Sink<456> pixels;
    for (unsigned i = 0; i < 10000; ++i) {
        int high = getchar();
        if (high == EOF)
            break;
        unsigned n = high * 256 + getchar();
        uint8_t encoded[464], expected[456];
        assert(n <= sizeof encoded && n >= 9);
        assert(fread(encoded, 1, n, stdin) == n);
        assert(fread(expected, 1, 456, stdin) == 456);
        uint32_t now = i * 100;
        encoded[n - 1] ^= 1;
        for (unsigned j = 0; j < n; ++j)
            strip.feed(encoded[j], now, pixels);
        assert(pixels.frames == i);
        encoded[n - 1] ^= 1;
        for (unsigned j = 0; j < n; ++j)
            strip.feed(encoded[j], now, pixels);
        assert(pixels.frames == i + 1 && !strip.local());
        for (unsigned j = 0; j < 456; ++j)
            assert(pixels.value[j] == 2 * expected[j]);
    }
    assert(pixels.frames > 0);
    strip.poll(1100000, pixels);
    assert(pixels.stops == 1 && !strip.local());
    assert(getchar() == EOF);
}
