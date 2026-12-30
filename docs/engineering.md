# One clock, two controllers

I wanted to change a light show without reflashing a pair of Arduino Nanos. A second constraint mattered more during testing. A visitor can make a choice while a show is running. Both controllers need to follow the new scene even if one missed a frame.

## The decision that changed the design

A 152-pixel RGB frame and one PWM value take 457 bytes. Six seconds at 15 Hz would take 41,130 bytes uncompressed, more than the 30,720 bytes of sketch space in the Nano build. Generating effects on each board would save storage but would also put a copy of the timeline and transition rules on each device.

I kept tracks on the host and made each receiver responsible for one pending frame. The host selects a row by elapsed monotonic time. When it wakes late it skips to the current row. This can sacrifice a visual update, but the delay does not accumulate across the show.

| Boundary | Why it lives here | Cost |
| --- | --- | --- |
| [Elixir session](../quest/lib/cue_sprocket/session.ex) | One process serializes claims and progress at a station. | The application must reconcile persisted progress with external effects. |
| [Python evaluator](../scenes/cuesprocket_scenes.py) | The same code evaluates choices, samples tracks and generates packets for tests and playback. | The host must budget encoding and scheduling jitter. |
| [Rust agent](../agent) | Owns device adapters and scheduling when a deployment needs them. | Linux features and driver dependencies stay optional. |
| [C++ receiver](../firmware/CueReceiver/Receiver.h) | Decodes directly into sink storage and applies only a validated update. | Each link must identify its layout and acknowledge independently. |

A Python-only [example](../examples/basic-player/run.py) can exercise both outputs. The Elixir demo uses Python without Rust or attached boards. A physical host supplies dispatch and device access. The offline lab runs the C++ receiver in WebAssembly. Python generates the input packets. The browser models a host and synthetic deadlines.

## Harbor Lights

[The scene](../simulator/harbor.py) generates 240 rows and a final blackout. The Python player samples a Track and encodes two packets per row. The browser runs each packet through its own compiled receiver and checks the acknowledgement before caching output values. The player starts on a monotonic clock and switches to Web Audio at the current offset. If audio is blocked or stalls, the visual timeline continues. Nano A drives 152 pixels around a closed ring. Nano B controls the inductive transmitter via PWM, so the five passive LEDs share one brightness. A separate simulated BLE transmitter sends each burst color to a wristband. No Bluetooth APIs or actual radios are used. The waveform shows peaks from the same mono buffer that plays the firework effects. The packet flow animation illustrates routing. It does not measure hardware latency.

## A failure worth reproducing

An old recovery policy stopped both outputs when one lost a reply. Retrying the missed row might replay a stale effect. I moved recovery into FrameLink, with a separate instance per output. A late acknowledgement cannot release the barrier because the cancel has its own sequence number.

Open the [interactive demo](https://burdettadam.github.io/cuesprocket/), expand **Explore tag choices and receiver faults** and press **Step** twice, arm **Lose next ACK** on the strip, then step four more times. The [fixture generator](../simulator/trace.py) builds the receivers and a changing row every 66.67 ms.

| Row | Strip | Power |
| --- | --- | --- |
| 2 | Acknowledgement withheld | Update confirmed |
| 3 | Still waiting for the 100 ms deadline | Update confirmed |
| 4 | First sampled row past deadline. Cancel and confirm blackout | Update confirmed |
| 5 | Resume at current row | Update confirmed |

The lab uses a 44 ms latch delay and observes replies at the next row. In the separate [302-second Pi run](field-test.md#shared-recovery-on-the-pi-v010-rc3), the strip resumed at row 3212 after loss at 3210. Both outputs reached 4529. A disconnected cable still requires reopening the transport.

## Under load

![Worst station p95 scheduling delay in milliseconds for 1, 2, 4, 8 and 16 stations was 12, 12, 23, 24 and 31](scaling.svg)

I started each group behind a barrier so a slow startup could not spread the work across the trial. At sixteen simulated stations, p95 stayed below half a 66.67 ms frame interval, but p99 reached 60 ms. That leaves little room for additional work. See [methods and limits](qualification.md#scaling-trials) before using these numbers.

## When compression pays

![Mean wire bytes for three strip workloads](compression.svg)

On x86-64 Linux with Python 3.12.3 and GCC 13.3 at -O2, I compared 1,000 frames per pattern with compression enabled and disabled. These are one run's host timings in microseconds. The raw packet is 464 bytes. Output gating is excluded.

| Pattern | Adaptive bytes, mean | Encode p50 / p95 / p99 | Decode p50 / p95 / p99 |
| --- | ---: | ---: | ---: |
| Solid | 80.0 | 18.10 / 21.78 / 31.29 | 0.87 / 0.87 / 0.90 |
| Gradient | 146.7 | 23.45 / 29.31 / 40.79 | 1.09 / 1.13 / 1.47 |
| Noise | 464.0 | 4.54 / 4.81 / 10.20 | 2.10 / 2.30 / 2.31 |

Smooth rows trade CPU for bandwidth. With noise the encoder falls back to raw. The receiver benchmark times byte ingestion through acknowledgement with an in-memory sink. It excludes the serial link and LED hardware. Never infer AVR execution time or audible sync from these numbers.

## Reproduce on Linux

Run from the checkout with Python 3.9+, ziglang==0.13.0 and a C++11 compiler.

~~~sh
python3 firmware/benchmark.py /tmp/cuesprocket-results --frames 1000
python3 firmware/check.py --sanitize
python3 -m unittest discover -s scenes
python3 simulator/trace.py --check
~~~

The benchmark writes results.json and compression.svg. Compare the same compiler, machine, frame count and load. Seed 81 fixes the noise input. JSON includes nearest-rank percentiles in ns (p100 is the maximum), throughput, encoder loop CPU time as a percentage of wall time and peak Python process RSS including the test data. CI compares the deterministic byte chart and ignores timing variation.

After changing the beacon, run `python3 simulator/trace.py` to refresh the embedded data. For offline UI tests install Playwright and Chromium, then run `python3 simulator/check_demo.py`. Set CUE_CHROME to an existing Chrome executable if preferred. See the [hardware reference](hardware.md) for resource budgets and physical checks.
