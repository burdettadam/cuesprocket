// One simulated device per instance. The same receiver runs in the browser and station.
#include "CueReceiver/Receiver.h"
#ifndef WIDTH
#define WIDTH 456
#endif
struct Device {
    cuesprocket::Receiver<WIDTH> receiver;
    uint8_t staged[WIDTH] = {}, visible[WIDTH] = {};
    int reply = -1;
    void stage(uint16_t i, uint8_t x) { staged[i] = x; }
    void apply() {
        for (unsigned i = 0; i < WIDTH; i++)
            visible[i] = staged[i];
    }
    void off() {
        for (unsigned i = 0; i < WIDTH; i++)
            staged[i] = visible[i] = 0;
    }
    void ack(uint16_t seq, uint16_t) { reply = seq; }
};
extern "C" {
#ifdef __wasm__
static Device instance;
Device *create() { return &instance; }
#else
Device *create() { return new Device; }
void destroy(Device *d) { delete d; }
// Cross the Python/native boundary once per packet, especially under contention.
void receive_frame(Device *d, const uint8_t *bytes, unsigned n, uint32_t now) {
    for (unsigned i = 0; i < n; i++)
        d->receiver.feed(bytes[i], now, *d);
}
#endif
void ingest(Device *d, uint8_t byte, uint32_t now) { d->receiver.feed(byte, now, *d); }
int tick(Device *d, uint32_t now) {
    d->receiver.poll(now, *d);
    int result = d->reply;
    d->reply = -1;
    return result;
}
int sample(Device *d, unsigned i) { return i < WIDTH ? d->visible[i] : -1; }
}
