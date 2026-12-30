// Host CPU cost only. Read length-prefixed wire packets outside the timer.
#include "CueReceiver/Receiver.h"
#include <chrono>
#include <cstdio>
struct Probe {
    unsigned replies = 0;
    volatile uint8_t samples[456];
    void stage(uint16_t i, uint8_t value) { samples[i] = value; }
    void ack(uint16_t, uint16_t) { ++replies; }
    void apply() {}
    void off() {}
};
int main() {
    using namespace std::chrono;
    cuesprocket::Receiver<456> receiver;
    Probe sink;
    uint8_t frame[464];
    for (int high; (high = getchar()) != EOF;) {
        int low = getchar();
        if (low == EOF)
            return 1;
        size_t length = high * 256 + low;
        if (length > sizeof(frame) || fread(frame, 1, length, stdin) != length)
            return 1;
        auto start = steady_clock::now();
        for (size_t i = 0; i < length; ++i)
            receiver.feed(frame[i], 0, sink);
        auto ns = duration_cast<nanoseconds>(steady_clock::now() - start).count();
        if (sink.replies != 1)
            return 2;
        sink.replies = 0;
        printf("%lld\n", static_cast<long long>(ns));
    }
    return ferror(stdin) ? 1 : 0;
}
