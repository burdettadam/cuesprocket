# Changelog

## 0.2.0-rc.7

- Plan adaptive lossless RGB packets when loading tracks. Wire v2 keeps raw packets when packing would not help.
- Add playback limits, reply percentiles and transfer totals. Move scheduled commands instead of cloning their parameters.
- Bound output queues and controller waits, report terminal radio outcomes, and tolerate delayed reader initialization.

## 0.2.0-rc.6

- Stop playback during receiver startup and verify blackout before returning the port.
- Replace late_frames with slow_replies and missed_frames to distinguish slow exchanges from missed timeline slots and suppressed duplicates.
- Reuse wire and acknowledgment buffers, and count exchange errors, acknowledgment timeouts, reopens and recovery time.

## 0.2.0-rc.5

- Play fixed-rate tracks on an absolute Rust clock with bounded receiver recovery and independent idle verification.

## 0.2.0-rc.4

- Add output ownership, bounded radio sequences, playlist rotation and audio latency compensation. Graph v1 and wire v2 stay unchanged.

## 0.2.0-rc.3

- Select isolate, abort, reconnect or supervisor restart on receiver failure. Graph v1 and wire v2 remain unchanged.
- Report per-link health during playback and signal effect cancellation before serial retries.
- Add a Linux USB advertising stop example and receiver policy controls in the offline lab.
- Run python3 simulator/diagnose.py --help for generated timing signals, calibration, virtual soak tests and an explicit live blackout probe.

## 0.2.0-rc.2

- Order reference station interactions and pauses with output delivery. Reject duplicate or superseded commands and share the playback ownership code.
- Add generated choice and persistence checks, transport faults, browser trace comparison and independent package consumers.
- Report p50, p95 and p99 scheduler and acknowledgement timing. See [scaling trials](docs/qualification.md#scaling-trials) for measured costs and limits.
- Graph v1 and wire v2 are unchanged. Python uses 0.2.0rc2. The [live demo](https://burdettadam.github.io/cuesprocket/) is unchanged. Physical acceptance remains pending.

## 0.2.0-rc.1

Source candidate for graph v1 and wire v2. The wire format is unchanged. Rebuild the receiver firmware to get the watchdog fix.

- Discard partial and pending frames invalidated by watchdog blackout. The host recovers a lost acknowledgement independently per port.
- Exercise two compiled receivers with the [reference station](docs/station.md) or offline WebAssembly lab. No hardware is opened by default.
- Compare raw Rust and Python packets, verify adaptive output and run the receiver harness under ARM64 emulation. Track flash and static SRAM budgets for all three AVR builds.
- Use the optional audio argument to run silent playback directly. See [qualification](docs/qualification.md) for test methods and deferred physical measurements.

This candidate has no published registry packages or new Pi qualification. The Python distribution uses the equivalent PEP 440 version 0.2.0rc1.

## 0.1.0

First source release. Run the Harbor beacon with synthetic inputs, build an offline quest with Elixir, or use the Python player, Rust drivers and Arduino receivers independently.

- Use graph v1 with matching wire v2 receivers. The [integration guide](docs/integration.md) includes pinned installation examples and hardware setup.
- The implementation is unchanged from rc.3, including independent receiver recovery and the catalog fix for same-size writes within one filesystem clock tick.
- The graph protocol and optional MagicBand+ support remain experimental. See the [field tests](docs/field-test.md) for measurement limits.

## 0.1.0-rc.3

- Share per-port timeout recovery and suppress unchanged scaled output before compression. Startup uses immediate blackout. Scheduled playback health separates strip and power counters.
- Keep one BLE timer worker per broadcaster. Rust 1.87 or newer is required.
- Add three hardware-free examples and an integration guide. Test minimum Python and quest versions. Graph v1 and receiver wire v2 are unchanged.

## 0.1.0-rc.2

- Process due input before flushing queued frames and skip redundant graph ticks on empty polls.
- Compute RGB differences in parallel while retaining wire v2 and existing receiver firmware.
- Prewarm in manifest priority order. Limit retained cue vectors to 64 entries and 4 MiB and expose cache statistics.
- Reuse the dedicated Linux advertising socket and address within each finite sequence.

## 0.1.0-rc.1

First source candidate. The interactive graph uses protocol v1 and the serial receivers use wire v2. Upgrade the host and both receivers together. A v1 serial receiver cannot acknowledge these frames.

- Run the Harbor beacon locally with synthetic tag and phone events. The preview reports brightness-scaled RGB values even when transport compression is enabled.
- Schedule paired strip and power frames with explicit cancellation, deadline handling and timeout recovery.
- Persist session progress and reconcile interrupted delivery. Hardware support in the Rust agent is opt-in.
- See the [bench results and limitations](docs/field-test.md) and [protocol](PROTOCOL.md).

### Distribution scope

The candidate includes source, documentation and a silent synthetic example. Install from the checkout. No hosted service, production scene library, prebuilt firmware or registry package is supplied.

The Python module uses the standard library. Setuptools builds its wheel. The quest library uses OTP. The simulator separately resolves Phoenix, Bandit and Jason. Cargo resolves serde_json and optional serde, sha2, libc and serialport. The RFID feature uses serialport (MPL-2.0). Firmware builds use Arduino AVR core 1.8.6 and Adafruit NeoPixel 1.12.3. Check the exact linked dependencies and their notices before distributing compiled images or runtimes. The [wearable adapter](agent/src/magicband.rs) preserves the upstream MIT notice.
