# Integration guide

## Pin the source revision

For Elixir, check out the tag next to your application and add {:cuesprocket, path: "../cuesprocket/quest"} to your Mix dependencies.

~~~sh
git clone --branch release/v0.2.0-rc.6 --depth 1 https://github.com/burdettadam/cuesprocket.git
python -m pip install 'cuesprocket-scenes @ git+https://github.com/burdettadam/cuesprocket.git@release/v0.2.0-rc.6#subdirectory=scenes'
~~~

~~~toml
[dependencies]
cuesprocket-agent = { git = "https://github.com/burdettadam/cuesprocket.git", branch = "release/v0.2.0-rc.6", features = ["audio", "rfid"] }
~~~

## What happens on a tap

1. The application identifies a player from a registered tag or an authenticated phone enrollment. It passes the same opaque player key for both.
2. Use `Session.tap_tag(pid, player, event)` or `Session.tap_phone(pid, ticket, event)`. The station processes the claim and interaction as one request. Ignored and rejected inputs leave the previous claim unchanged.
3. The package returns state and optional effects. The station saves progress, suppresses taps during exclusive playback and returns scene intents for the host to dispatch.
4. The Rust scheduler estimates clock offset. The Python encoder turns elapsed time into frames for two independent outputs. The firmware checks each frame before applying it and turns outputs off if the stream stops.

### Local persistence and phone lifecycle

Set `store_path:` on Session.start_link to use an Erlang DETS database. Use one application instance and one local file per station. A change to the quest slug or version requires migration or a new path. Store only serializable state. The process syncs each changed record before replying. Keep files private, stop the station before copying a backup and check storage errors before retrying effects. Storage and physical effect delivery are separate operations.

After authenticating a player, call `Session.issue_ticket(pid, player)` and keep the returned bearer ticket out of URLs, analytics and logs. Use a protected HTTP-only cookie with HTTPS for network deployments. Tickets expire after 12 hours. Reissue or use `Session.revoke_ticket(pid, player)` to invalidate a phone ticket. Revocation preserves progress and the station lease. Use a reliable system clock across reboots. The simulator uses synthetic enrollment on loopback only.

## Guides

- [Run the reference station](station.md)
- [Scenes and playback](scenes.md)
- [Sessions and recovery](sessions.md)
- [Device adapters and compatibility](devices.md)
- [Transport, timing and health](transport.md)
- [Hardware reference](hardware.md)
- [Qualification](qualification.md)

### Compatibility sources

See the [wearable source and license notes](devices.md#compatibility-sources).
