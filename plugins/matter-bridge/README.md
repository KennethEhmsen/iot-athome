# matter-bridge — Matter (CSA) WASM plugin

Will translate between Matter devices and IoT-AtHome's bus.

**Status: scaffold.** It builds, installs and logs, but translates nothing. The parts it needs around it do not exist yet either. Its MQTT filter is also one level too short for the topics in [ADR-0014](../../docs/adr/0014-matter-integration-architecture.md), so today it would receive nothing. All of this is step C in the [plan](../../docs/MATTER-PLAN.md).

```text
Matter device ─ matterjs-server ─ iot-matter-link ─ Mosquitto ─ matter-bridge ─ NATS
                └──────── Linux machine ────────┘               (this plugin)
```

## Build and install

```sh
cd plugins/matter-bridge
cargo build --release
cp target/wasm32-wasip2/release/matter_bridge.wasm plugin.wasm
cd ../..
iotctl plugin install plugins/matter-bridge --allow-unsigned
```

`.cargo/config.toml` sets the target to `wasm32-wasip2`. The plugin is outside the workspace, like the other plugins.

## License

Apache-2.0 OR MIT, same as the rest of the workspace.
