#include "Receiver.h"
#ifdef CUE_POWER
cuesprocket::Receiver<1> receiver;
struct CueOutput {
    uint8_t duty;
    void stage(uint16_t, uint8_t x) { duty = x; }
    void apply() { analogWrite(9, duty); }
    void off() { analogWrite(9, 0); }
    void ack(uint16_t seq, uint16_t width) {
        Serial.print(F("@2,"));
        Serial.print(seq);
        Serial.print(',');
        Serial.println(width);
    }
};
CueOutput output;
#else
#include <Adafruit_NeoPixel.h>
#ifndef CUE_PIXELS
#define CUE_PIXELS 152
#endif
static_assert(CUE_PIXELS >= 1 && CUE_PIXELS <= 152, "Unsupported Nano strip length");
Adafruit_NeoPixel pixels(CUE_PIXELS, 6, NEO_GRB + NEO_KHZ800);
cuesprocket::Receiver<3 * CUE_PIXELS> receiver;
struct CueOutput {
    uint8_t r, g;
    void stage(uint16_t i, uint8_t x) {
        if (i % 3 == 0)
            r = x;
        else if (i % 3 == 1)
            g = x;
        else
            pixels.setPixelColor(i / 3, r, g, x);
    }
    void apply() { pixels.show(); }
    void off() {
        pixels.clear();
        pixels.show();
    }
    void ack(uint16_t seq, uint16_t width) {
        Serial.print(F("@2,"));
        Serial.print(seq);
        Serial.print(',');
        Serial.println(width);
    }
};
CueOutput output;
#endif
// The sink owns pixel storage. Parser memory must remain independent of strip length.
static_assert(sizeof(receiver) <= 48, "Receiver SRAM budget exceeded");
void setup() {
#ifdef CUE_POWER
    pinMode(9, OUTPUT);
#else
    pixels.begin();
#endif
    output.off();
    Serial.begin(115200);
}

void loop() {
    receiver.poll(millis(), output);
    int value = Serial.read();
    if (value >= 0)
        receiver.feed(value, millis(), output);
}
