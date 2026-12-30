# Can two Nanos stay on one clock?

At 15 frames per second, a host has 66.67 ms to deliver each update. One board drives 152 RGB pixels. The other changes a single PWM output. Giving each its own playback counter lets a missed update shift one output for the rest of the scene.

I put the timeline on the host. It derives both outputs from the same elapsed time, selects the current row after a stall and waits for a matching acknowledgement from each receiver. Repeated values can be suppressed within the refresh window. Cancellation sends an immediate blackout. A receiver that stops hearing valid frames has its own watchdog.

## Wire v2 bench run (v0.1.0-rc.1)

A 64-bit Linux Raspberry Pi host used the same agent source, Python encoder and receiver header as rc.1 with two USB Nano controllers, a PN532 reader and separate Bluetooth adapters for speaker playback and experimental advertising. The host application and installation-specific firmware wrappers are external. The shared receiver and packet encoder are in this repository.

| Observation | Result | Method |
| --- | ---: | --- |
| Paired update time | 53.32 ms maximum | Time from the first write to both matching replies over 90 pairs at 15 Hz during 44.1 kHz Bluetooth playback |
| Pairs over 66.67 ms | 0 of 90 | Six seconds of consecutive rows with raw encoding requested every fourth pair and adaptive encoding otherwise |
| Cancellation | 48.43 ms | One final immediate blackout until both replies |
| Scheduled start | 3 ms late | Separate server-triggered run, agent monotonic start minus scheduled start |
| Corrupt frame | No acknowledgement on either port | One altered checksum per board followed by 45 acknowledged black frames per board |

The slowest pair left 13.35 ms in that interval. These figures describe one setup. The reply measures serial handling. It cannot establish when a person saw light, heard sound or received a wearable effect. Long-run jitter and synchronization across hosts remain unmeasured.

## Long run with an external host (v0.1.0-rc.2)

Two physical controllers ran 4,530 positions in 302 seconds. The test discarded a strip reply at 214 seconds during a short 44.1 kHz Bluetooth audio clip. The strip resumed at 3212 after timing out at 3210. Power kept advancing. Both reached 4529 and acknowledged blackout. The external host owned recovery in rc.2. Audio played only around the injected loss.

## Why recovery moved into the library

One lost receipt used to stop unrelated devices. Replaying missed rows would shift the end of the show. A cancellation barrier establishes a known state on one receiver and lets it rejoin the current position. The rc.3 scheduler and host share that state machine. A disconnected serial device still requires transport recovery.

The independent gating test uses 15 rows with constant RGB and changing power. The strip sends five packets (400 bytes) instead of fifteen (1,200 bytes), excluding startup and shutdown. Power still receives all 15 updates. Savings depend on the content. Run python3 -m unittest discover -s scenes for this synthetic case and the virtual-hour test.

## Shared recovery on the Pi (v0.1.0-rc.3)

A second 302-second run used the shared FrameLink implementation on both outputs. With a short speaker clip playing, the test ignored one strip reply at 214 seconds. The strip resumed at row 3212 while the power output advanced three rows. Both finished at row 4529 and confirmed blackout. Neither channel exhausted its retries. A separate server-triggered scene completed two RGB advertising sequences alongside 44.1 kHz speaker playback. These observations confirm controller activity. They do not measure perceived synchronization or wearable response.

## Repeat the experiment

1. Build matching wire v2 receivers. The Nano sketch defaults to a 152-pixel GRB strip on D6. Compile with -DCUE_PIXELS=96 for the compact layout or -DCUE_POWER for D9 PWM. Match the encoder profile to the build. CI compiles all three variants. The compact build was not part of this bench run.
2. Open both ports at 115200 baud, wait for reset and discard boot output. Use generated rows and an independent local test sound. Check audio transport activity during the trial.
3. Use one monotonic origin and schedule row i at origin + i/15 seconds. Write both packets before waiting. Validate sequence and width independently. Record elapsed time through the second reply, timeouts and late starts separately. Stop on a mismatch and request blackout on both ports.
4. Compare against the [wire vectors](../PROTOCOL.md). Run python3 firmware/check.py for offline failure tests. A physical output timing claim needs separate camera or sensor measurements.

## What to install

Start with the [local station](../README.md#try-the-local-station) for software only. A hardware host supplies serial access, media, dispatch and clock integration. Linux BLE support is experimental. Keep the speaker and wearable adapters separate. The quest library and browser demo do not require a radio.
