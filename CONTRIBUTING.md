# Contributing to CueSprocket

Start with the [local beacon](README.md#try-the-local-station). You can test a choice, timeout and restart with a browser and no electronics.

## Choose a small change

- For a protocol change, update [PROTOCOL.md](PROTOCOL.md) and add a deterministic test with an input, clock value, expected receipt and output row. Include a rejected or delayed input.
- For a driver, keep device access behind the appropriate Cargo feature. Test without hardware and describe any physical checks separately.
- For a quest, use generated signals and fictional participant keys. Keep authentication and physical identifiers in the host.

## Check your work

See [qualification](docs/qualification.md) for the pinned WebAssembly compiler, virtual station and ARM64 test dependencies.

Run the checks affected by your change from the repository root.

```sh
python3 -m unittest discover -s scenes
python3 firmware/check.py
(cd quest && mix test)
elixir simulator/run.exs --check
cargo test --manifest-path agent/Cargo.toml --all-features
cargo test --manifest-path agent/Cargo.toml --no-default-features
```

Run `sh verify.sh` to test the committed revision in a temporary directory. With a source archive it tests the extracted files. For uncommitted changes, use the individual commands above. CI also installs the Python wheel in isolation and compiles all three Nano variants.

## Before opening a pull request

1. Confirm you have permission to contribute under [Apache 2.0](LICENSE). For borrowed material, identify the original repository, revision, files, license and changes. Preserve applicable notices. If the terms are unclear, discuss the idea without pasting the material.
2. Keep recordings, artwork, production tracks, device captures, personal addresses, credentials and local configuration out of the entire commit history. Use generated fixtures. Check the author email you intend to expose before committing.
3. Describe the user-visible behavior, the checks you ran and any hardware you did not test. Flag protocol compatibility changes and new dependencies. Keep publishing and deployment separate from CI.

If a sensitive item is found, stop sharing the affected revision. Report the path and commit privately to the maintainer. Do not paste the value into an issue or a build log.
