# CueSprocket Protocol 1.0

**Experimental** · [Python implementation](scenes/cuesprocket_scenes.py) · [Conformance tests](scenes/test_scenes.py) · [Nano receiver](firmware/CueReceiver/Receiver.h)

A scene is a graph of short, preloaded tracks. The station selects the active track and the current row. A controller only needs to recognize and apply a complete packet. The JSON messages below describe the host interface. They never travel down the Nano serial link.

## 1. Prepare a run

Validate each track before starting. Supply its bytes, duration in whole milliseconds (1–600,000) and lowercase SHA-256 hex digest of those bytes. In the default profile at 15 frames per second, a track contains `ceil(duration_ms × 15 / 1000)` rows. A row is 152 RGB triples in physical order and one duty byte, 457 bytes total. All components are unsigned bytes.

For a custom profile, agree on P physical pixels and F frames per second before building the strip firmware or encoding tracks. Use 1–152 pixels, 5–60 Hz and (3P + 8) × F ≤ 8000 bytes per second. The limit reserves serial bandwidth for device processing. Build the strip with CUE_PIXELS=P. A track has ceil(duration_ms × F / 1000) rows of 3P + 1 bytes each. A scene uses one layout throughout. The duration and digest alone cannot identify a layout. Keep the layout alongside track metadata.

Bind names to validated tracks locally. Choose a fresh run name. Use JSON objects with unique keys and only the fields shown. Names are 1–64 ASCII characters. Replace hyphens with underscores for validation, then require an identifier beginning with a letter or underscore, followed by letters, digits or underscores. Keep the original spelling for lookup.

```json
{
  "v": 1,
  "start": "ask",
  "nodes": {
    "ask": {"track": "blue", "open_ms": 250, "on": {"tap": "reply"}, "next": null},
    "reply": {"track": "mint", "open_ms": 0, "on": {}, "next": null}
  }
}
```

Use 1–256 nodes and at most 32 actions per node. Each target is an existing node name or `null` to finish. The nonnegative integer `open_ms` must be strictly less than the local track duration. In this example blue lasts 6,000 ms and mint lasts 800 ms.

## 2. Submit a tick or choice

One writer serializes calls to `step(now_ns, event)`. Use nondecreasing integer nanoseconds elapsed since the run began. Omit the event for a tick. The station authenticates the participant, debounces physical reads and maps input to an action. Never pass a raw tag identifier, ticket or client timestamp in the event.

```json
{"v":1,"run":"demo_1","visit":0,"action":"tap"}
```

At 250,000,000 ns the event above produces this receipt and the first row of mint.

```json
{"v":1,"run":"demo_1","visit":1,"node":"reply","started_ns":250000000,"status":"accepted"}
```

The receipt describes the state **after** processing. Visit zero is the initial node. Increment on every transition, including a self-loop. A retry must carry its original run and visit. Replacing the visit on a retry can turn a duplicate into a new choice.

| Order | Evaluation | Result |
| --- | --- | --- |
| 1 | Advance through expired nodes at their scheduled ends | Follow `next` before evaluating input. End after 1,024 visits. |
| 2 | No event | `tick` |
| 3 | Wrong fields, version, names or visit type or range | `invalid` |
| 4 | No active node | `finished` |
| 5 | Wrong run or visit | `stale` |
| 6 | Before opening | `early` |
| 7 | Action absent from the current node | `unknown` |
| 8 | Valid action | `accepted` and enter its destination at `now_ns` |

A rejected choice cannot restart the track. If no node remains, return a null node and an all-zero row. A decreasing clock raises an error. Use integer arithmetic for the current row index, `floor((now_ns − started_ns) × F / 1,000,000,000)`. A delayed tick skips missed rows.

### Boundary examples

| Elapsed | Input | Expected result |
| --- | --- | --- |
| 249,999,999 ns | tap on visit 0 | early, blue continues |
| 250,000,000 ns | tap on visit 0 | accepted, mint starts |
| 250,000,000 ns | same event again | stale, mint continues |
| 1,050,000,000 ns | tick | null node, blackout |
| 6,000,000,000 ns | first tap in a fresh unanswered run | finished, blackout |

## 3. Receiver frames, wire version 2

Use dedicated 115200 baud 8N1 links. Configure the same physical layout on both ends. Raw packets have N + 8 bytes. N is 3 times the physical pixel count for a strip and 1 for the power bridge. The maximum default packets are 464 and 9 bytes.

| Field | Encoding |
|---|---|
| Start | FF, restarts framing and supersedes a pending latch |
| Payload | N bytes, each 0 to 127. Scale RGB with ties-to-even rounding at 375 per mille by default. Halve capped duty with integer division. Receivers double each value. |
| Operation | 1 for show, 2 for immediate cancel and blackout with zero payload |
| Sequence | Two seven-bit bytes, most significant first, modulo 16384 |
| Execution time | 0 to 127 ms from receipt of FF, zero for cancel |
| CRC | CRC-16 with polynomial 0x1021, initial FFFF, unreflected, no final XOR over payload through execution time. Send as three seven-bit groups, most significant first. |

RGB frames may replace the raw payload with a packed one. After FF, a marker of 128 + k (k from 1 to 5) precedes N as two seven-bit groups, high first. For each channel, subtract the previous pixel's same channel, starting with zero. Encode nonnegative differences as twice the difference and negative ones as twice the magnitude minus one. Codes below 2^k minus one occupy k bits. Otherwise emit k one bits followed by the absolute seven-bit sample. Pack least significant bits first into seven-bit bytes, padding the last group with zero bits. Stop after N decoded samples. The CRC covers the transmitted bytes including marker and width. The encoder minimizes total size and uses raw data on ties. Power and cancel always use raw encoding.

Install sender and firmware together. The graph format is unchanged. Wait for board startup. Send an initial blackout on both links. Each receiver replies after application with ASCII @2,sequence,width followed by CR LF. Fields are decimal and width is N. Require a matching protocol, sequence and width before playback. No fallback. Keep one frame outstanding per port. Ignore stale replies. After a timeout, cancel the affected link with a fresh sequence and require its matching reply before resuming. Reopen the pair on transport failure. Partial frames expire after an 85 ms byte gap. When polled more than 320 ms after the last applied frame, the watchdog clears active output. If blackout invalidates partial or staged bytes, the receiver discards that frame without an acknowledgement. A new sync byte is required. A complete update already due at poll time applies first.

The timestamp is relative to each board's frame start. When both outputs change, write both links together with the same delay (44 ms at 152 pixels). Late packets apply on validation. USB scheduling, clock error and strip refresh still affect physical alignment. No common hardware clock is assumed. The host checks input at most 5 ms apart while runnable and wakes at node and input boundaries. Playback waits on readable descriptors or the next deadline while the boards acknowledge, coalesces pending rows, and refreshes identical output after 150 ms at the next frame. A terminal blackout supersedes pending frames and makes up to three bounded attempts. Use serial ports with in_waiting for nonblocking reads. The first frame uses up to one latch delay of audio pre-roll. A short node can still finish before its light reaches the device. Budget full transmission, latch and acknowledgement time when authoring shows.

For all-255 input, default scaling, sequence zero and immediate show, power is FF 7F 01 00 00 00 00 3F 47. Strip is FF followed by 456 copies of 60 then 01 00 00 00 01 3C 14. Examples use hexadecimal.
