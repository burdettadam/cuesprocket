# Two-controller reference

![USB links, Nano pins and nominal frame timing](hardware.svg)

## Parts and signal mapping

| Quantity | Part | Interface |
| ---: | --- | --- |
| 1 | Linux host with two USB serial ports | One monotonic clock and two independent links |
| 2 | Classic Arduino Nano with ATmega328P and USB data cables | Wire v2 at 115200 baud, 8N1 |
| 1 | GRB 800 kHz addressable strip | Strip board D6 to first pixel DIN, 152 pixels or 96 with compact profile |
| 1 | PWM input stage for the selected load | Second board D9 to a compatible external driver input |
| Per load | Matching external supply, protection and wiring | Size from actual part specifications and peak load |
| Optional | PN532, Bluetooth speaker and separate BLE adapter | Supplied by the installation host |

This signal schematic leaves the load circuit to the installation. D9 carries a logic signal. Use a driver suited to the load. Reference each non-isolated signal to the corresponding ground. Check input levels, power domains and connector polarity against device specifications. The published bench setup does not define a universal power circuit.

## Build and memory

Install Arduino CLI, arduino:avr@1.8.6 and Adafruit NeoPixel 1.12.3. Run `sh firmware/build.sh`. This compiles only. With CLI 1.2.2 and the Nano target, the watchdog fix added 16 bytes of flash per strip build and 20 bytes for PWM over ca9ae9e. Static SRAM stayed unchanged. The build enforces flash ceilings of 5,200 and 3,500 bytes and static SRAM ceilings of 256 and 224 bytes respectively.

| Profile | Build flag | Flash / 30,720 B | Static SRAM / 2,048 B | Pixel buffer | Remaining before other runtime use |
| --- | --- | ---: | ---: | ---: | ---: |
| 152 RGB | default | 5,088 | 256 | 456 | 1,336 |
| 96 RGB | -DCUE_PIXELS=96 | 5,082 | 256 | 288 | 1,504 |
| PWM | -DCUE_POWER | 3,372 | 223 | 0 | 1,825 |

The last column subtracts globals and three bytes per pixel. Stack, allocator overhead and other heap use still consume that space. The compile-time 48-byte parser limit is included in static SRAM. The receiver stages samples in the sink, so there is no second strip buffer. A valid checksum and command are required before application.

## One update at 15 Hz

The 152-pixel raw frame carries 456 samples plus eight framing bytes. At ten serial bits per byte, 464 bytes take 40.28 ms. The nine-byte power packet takes 0.78 ms on its own port. Send both without waiting between ports. At 15 Hz the full-size raw stream uses 6,960 of 11,520 available bytes per second on the strip link.

For this layout the host requests a 44 ms delay from each receiver's first byte. That includes transfer time. Late frames apply after validation. USB scheduling, actual link speeds and pixel output take time too. The [53.32 ms maximum paired reply](field-test.md) left 13.35 ms in that six-second run. An acknowledgement cannot establish physical light or audio onset.

## Bring-up and diagnosis

1. Start with loads disconnected. Identify each serial port, wait for reset, clear boot text and request blackout. Check reply widths of 456 or 288 for the strip and 1 for PWM. A mismatch suggests reversed ports or the wrong build.
2. For missing replies, compare the [wire vectors](../PROTOCOL.md), baud rate, sequence and CRC. A gap over 85 ms discards a partial frame. A fresh sync byte starts a new frame.
3. For flicker, compare frame deadlines and per-port health. Constant output still needs refresh. The receiver clears active output after more than 320 ms without an applied frame when polled. This software watchdog depends on the loop running.
4. For a lost reply, check the affected link's timeout, cancel acknowledgement and rejoin. For unplugged hardware, reopen the transport and verify blackout before playback.

## Physical checks still required

Repeat the [bench procedure](field-test.md#repeat-the-experiment) with the actual build and fixtures. Capture serial starts, D6 output and D9 changes on the same timebase. Add a photodiode and microphone for perceived output timing. Report p50, p95, p99, maximum skew and missed deadlines separately from host timings. Test loss on each port, reset, disconnected input and watchdog blackout. The compact profile has compile and host coverage only.
