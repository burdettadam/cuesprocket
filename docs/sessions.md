# Sessions and recovery

[Integration](integration.md) / [Protocol](../PROTOCOL.md)

## Quest interface

With Elixir 1.14 or later in the 1.x series, run `cd quest && mix test`. A sibling Mix application can depend on `{:cuesprocket, path: "../quest"}`. Implement `CueSprocket.Package` and register trusted modules using `CueSprocket.Registry.new([MyApp.Switch])`. The [test quest](../quest/test/registry_test.exs) demonstrates a tap that changes state. The host supplies persistence, media and device mappings.

### Interaction during playback

A scene intent can specify a string-valued `policy`. The station blocks input for the longest exclusive reservation in a batch. Other policies pass input to the quest package. The host interprets the policy when dispatching the next cue.

| Policy | Host and quest behavior |
| --- | --- |
| exclusive (default) | Hold new taps through the scheduled end. |
| interactive | The package checks the run, visit and choice window. Replace the prompt on an accepted choice. |
| interruptible | The package decides which events may cancel playback. Stop the old output before replacement. |
| nonblocking | Let unrelated activity continue alongside this cue. |

The station does not drive devices or arbitrate competing outputs. The simulator demonstrates interactive prompts followed by exclusive responses. Confirmed delivery accepts only exclusive batches so a second interaction cannot overwrite an unresolved batch.

### Storage cost and recovery

A first change writes a checkpoint. Up to 32 further changes each replace one journal slot. The next change writes a complete checkpoint with a new generation. Older slots are ignored and reused in order. Recovery reads at most 33 records and rejects a gap followed by a newer change in the same generation. This bounds the record count, not the number of players or the physical file size.

A normal tap stores the affected player and changed station fields. Ticket journal entries contain changed digests and deletions. A checkpoint includes the entire ticket map. A change to a pending delivery saves its updated batch. Every successful change still waits for DETS sync. These checks cover station process restarts. They cannot recover a lost disk or guarantee delivery of a physical effect. Back up a stopped station and preserve the file if recovery fails. Do not point a new build at an earlier format and expect automatic migration.

### Confirmed delivery and recovery

For a station that must recover interrupted shows, start with a **new** local file and pass `delivery: :confirmed` and `store_path: path` to Session.start_link. Both modes use storage format 3. Its header binds the file to a delivery mode, package slug and package version. Earlier snapshot files are rejected and left in place. Back up a stopped station before changing modes. Opening a file under the wrong mode fails. Switching to an empty file does not migrate progress.

1. Validate all referenced media before accepting a tap. Scene intents require a positive duration in milliseconds of at most 600,000 and may start up to 120,000 ms in the future.
2. On startup and after each accepted tap, read `Session.pending(pid)`. A pending batch includes the player, creation time, scenes and a stable delivery ID. Progress and the batch are synchronized together. New taps wait until resolution.
3. Deduplicate playback by batch ID and scene index. After an interruption, decide whether to resume, replay or explicitly skip the show. A crash between playback and confirmation can leave an already played batch pending. Avoid automatically replaying it.
4. After a scene completes, record its zero-based index durably under the delivery ID and call Session.acknowledge(pid, id, index). On restart supply completed_scenes: %{id => [0, 1]} to start_link with the actual saved receipts. Recovery consumes consecutive receipts and releases fully confirmed batches. Resume at next_index (zero for older batches). Review any uncertain effect before retrying it.
5. Call `Session.resolve(pid, batch.id, :completed)` after completion, or use `:skipped` for a deliberate skip. An obsolete ID cannot release another batch. UI events and notifications are transient.
