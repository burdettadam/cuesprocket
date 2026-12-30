# Device adapters and compatibility

[Integration](integration.md) / [Protocol](../PROTOCOL.md)

## Rust device library

Run `cargo test --manifest-path agent/Cargo.toml --all-features` from the repository root. To use the crate from a sibling project, add this dependency to Cargo.toml and select the features you need.

```toml
[dependencies]
cuesprocket-agent = { path = "../cuesprocket/agent", features = ["audio", "rfid"] }
```

The default library includes clock offset estimation, scene parsing, command scheduling, LED duration limits and hardware traits. Enable the optional `rfid` feature for `pn532::Pn532Scanner::open` over HSU serial. Import `hardware::BandScanner` for polling and rearming. Configure the port, baud rate, timeout, reader name, absence window, rescan window and autobaud in the host. Keep tag identifiers local and out of logs. The host supplies network transport and the application lifecycle. The audio feature resolves local files through a host manifest and launches the configured player. The JSON strip and power drivers and their `usb` and `legacy-json` features were removed. Use matching wire v2 receivers for binary playback. Check `worker_error` for an abnormal audio process exit. Speaker connectivity remains unknown without feedback.

## Optional wearable broadcasts

Enable the Rust agent's `ble` feature. Without it the wearable modules are excluded. A normal build or test never opens a controller. This example constructs and checks an advertisement in memory.

~~~rust
use cuesprocket_agent::magicband::Light;
let ad = Light::Rgb6([12, 30, 48]).advertisement(None).unwrap();
assert_eq!(ad.bytes().len(), 19);
~~~

### Hardware boundary

- [ble.rs](../agent/src/ble.rs) provides a Radio trait, bounded manufacturer data and a Broadcaster that serializes replacement. Use Advertisement::manufacturer for your own non-connectable devices. Supply your own permitted company identifier and 1–24 bytes. Legacy packets are limited to 31 bytes including flags and framing.
- [ble_linux.rs](../agent/src/ble_linux.rs) implements Radio over Linux HCI. Select a powered, dedicated advertising adapter by index and supply the speaker adapter index separately. LinuxRadio::new rejects a shared index and duplicate in-process ownership. The host must verify the mapping after reboot and exclude other processes from that adapter. The system must permit Bluetooth controller access. The library does not pair devices, change audio routing or power up controllers.
- [magicband.rs](../agent/src/magicband.rs) implements BandEffectEmitter. MagicBand+ is an experimental compatibility target. The profile uses company ID 0x0183, random static advertising addresses, 20 ms ADV_IND and a default three-second window. Advertisements are visible to nearby devices. Use only in a controlled space with consenting participants. Controller success does not prove a band reacted.

For a live Linux host, construct MagicBand::new(LinuxRadio::new(advertising_index, Some(speaker_index))?) and retain it for the scene. Call emit_effect from a dedicated device worker at the scheduled cue time. Starting and replacing an effect wait for controller responses. Keep these calls off the frame loop. Drop expired work instead of replaying it. Call stop on scene cancellation and shutdown. One lazy worker per broadcaster handles expiry and replacement. Stop waits for cleanup before the next sequence starts. A process crash or disconnected adapter can prevent cleanup, so check controller state before reuse.

| Effect | Input |
| --- | --- |
| rgb6 | Integer red, green and blue from 0 through 63, optional vibration code 5, 6, 7, 8, 10 or 11 |
| wake or fast_ping | Explicit wake request |
| off | Broadcast a light-off command |
| stop | End local advertising without transmitting a new effect |
| Registered name | Supply a preset or light_mode string, or use the name as the effect |

The typed Light API also supports a single five-bit color (timing 3, 4, 6 or 9 and mask 0–4), dual colors and five independent colors. Duration precedence is broadcast_duration_ms, duration_ms, seconds, then broadcast_seconds. Valid windows are 100–30,000 ms. Broadcast duration and the wearable's local effect duration are independent.

Use register(name, body) for permitted host-owned presets. Pass decoded manufacturer bytes without flags or company ID. Register mode aliases explicitly. The adapter checks framing and length only. No preset database, choreography, observed device addresses or personal identifiers ship with the adapter. Health reports controller lifecycle only. Recreate the adapter after persistent controller failure.

### Compatibility sources

The Linux transport derives from the station driver. The adapter implements the packet layouts described in [Haw8411's MagicBand+ Lights](https://github.com/Haw8411/magic-band-plus-lights/blob/f0fd00b66f04960644d268547113270443bbc506/protocols/magicband.c). That project credits [EMCOT](https://emcot.world/Disney_MagicBand%2B_Bluetooth_Codes) for example payloads. CueSprocket builds colors from input values and implements fixed operations including the wake command, which matches the upstream CC_2 example. It does not ship either project's command catalog, media or device captures. The [upstream MIT notice](https://github.com/Haw8411/magic-band-plus-lights/blob/f0fd00b66f04960644d268547113270443bbc506/LICENSE) is preserved in [magicband.rs](../agent/src/magicband.rs). Keep it with the adapter. MagicBand and MagicBand+ are trademarks of Disney Enterprises, Inc. This project is independent and has no Disney affiliation or endorsement.

Run `cargo test --manifest-path agent/Cargo.toml --features ble` for mock-radio, controller response and generated packet checks. Before deploying, verify expiry, cancellation, speaker isolation and visual response with your own equipment.
