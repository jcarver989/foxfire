# Foxfire

ACP clients for AI coding agents: a terminal UI, a native desktop app, browser and mobile relay clients, and the shared client libraries behind them.

## Download

Each product is released on its own, with its own version, and every [release](https://github.com/jcarver989/foxfire/releases) is titled with its product's name. The release marked **Latest** is always Foxfire Desktop.

| Release | What it is | Who needs it |
| --- | --- | --- |
| **Foxfire Desktop** | Native app for running and managing many agent threads. A `.dmg` for Apple Silicon Macs, plus Linux builds. | Most people. Start here. |
| **Foxfire CLI** | The `foxfire` terminal client. Also `cargo install foxfire`. | People who prefer the terminal. |
| **Foxfire Relay** | Serves a stdio ACP agent to the desktop, browser and mobile clients over WebSocket. | Running an agent on another machine, or sharing one. |
| **Foxfire Docker Runner** | Runs desktop Cloud threads in isolated containers on a local Docker engine. See [its setup guide](crates/foxfire-docker/README.md). | Self-hosting Cloud threads. |

## Run

```sh
cargo run -p foxfire                              # defaults to the Aether ACP agent
cargo run -p foxfire -- --agent "my-agent"        # any stdio ACP agent
cargo run -p foxfire-desktop -- --agent "my-agent"
```

The terminal binary is `foxfire`; the desktop binary is `foxfire-desktop`. The default terminal agent command is `aether acp`, which requires Aether on `PATH`. Foxfire is an ACP client, not an agent server.

Local stdio agents run in an embedded workspace, without a relay or a listening socket. Open the repository root to review and submit Git changes from **Files** on desktop. Each conversation owns its agent, and each open review has its own file selection and comparison base. Remote clients use one `/blocks/v1` connection for the conversation and private review views. Upgrade the apps, relay, and Docker image together; ACP WebSocket relay endpoints are not supported.

To measure desktop Cloud thread startup, run `RUST_LOG=warn,foxfire_startup=debug cargo run -p foxfire-desktop` and open a new thread. The logs split out launch, endpoint resolution, WebSocket upgrade, ACP initialization, session opening, and composer readiness. The endpoint timing includes any waits inside the configured command, such as a CLI readiness probe.

## Browser

Install the `wasm32-unknown-unknown` Rust target, `jq`, and `wasm-bindgen-cli` at the exact `wasm-bindgen` version in `Cargo.lock`. The syntax-highlighting dependencies also need a Clang that can target WebAssembly. If your default `clang` cannot, set `CC_wasm32_unknown_unknown` and `AR_wasm32_unknown_unknown` to the matching LLVM tools.

```sh
rustup target add wasm32-unknown-unknown
scripts/build-web
cargo install --locked miniserve  # once
miniserve --interfaces 127.0.0.1 --port 8000 --index index.html target/foxfire-web
```

Start a relay in the workspace you want the agent to use (replace `aether acp` with your agent's command). Only allow trusted clients: every connected client can read the full transcript, including tool inputs and outputs, embedded files and prompt metadata.

```sh
cargo run -p foxfire-relay -- serve --allow-origin http://localhost:8000 -- aether acp
```

Open <http://localhost:8000/?runtime=ws://127.0.0.1:7777/blocks/v1> and select the relay's thread. The relay owns the session: navigating back to Threads keeps your draft, and closing the page does not end the agent. There are no provisioning or stop controls for a relay. Use `wss://` when serving the page over HTTPS.

## iOS

On an Apple Silicon Mac with Xcode selected and a compatible iOS 17 or newer simulator runtime installed, run:

```sh
cargo rouge run ios
ROUGE_IOS_DEVICE="iPhone 17 Pro" cargo rouge run ios  # optionally choose by name or UDID
```

Start the local relay as above. The simulator connects to `ws://127.0.0.1:7777/blocks/v1` when you select its thread. No Apple account or signing credentials are needed for Simulator.

This is an internal preview. Before distributing it, verify keyboard composition and Send visibility on a real iPhone and confirm that the Threads and conversation flows work with VoiceOver.

To build for a physical device instead, run `cargo rouge build ios`. The resulting `.rouge/out/ios/unsigned-app.zip` needs signing before it can be installed on a phone. Neither command publishes anything. For TestFlight, replace the placeholder App Store Connect ID in `.framer/src/main.rs` and follow [PUBLISHING.md](PUBLISHING.md).

## Android

Install Android Studio and create a virtual device in its Device Manager. Rouge finds the SDK in Android Studio's default location (`~/Android/Sdk`, or `~/Library/Android/sdk` on macOS); set `ANDROID_HOME` if yours is elsewhere. In Android Studio's SDK Manager, also install **Android SDK Command-line Tools** from the SDK Tools tab. Then install Gradle 9.9 or newer, which runs on JDK 17 through 27, and the rest of the toolchain:

```sh
sudo pacman -S gradle      # or brew install gradle
cargo rouge setup android  # SDK platform 36, build tools, NDK, Rust target and cargo-ndk
```

Start the local relay as above. Boot an emulator or connect a USB device, then forward the device's loopback port to the development machine before launching the app:

```sh
adb reverse tcp:7777 tcp:7777
cargo rouge run android
```

The app connects to `ws://127.0.0.1:7777/blocks/v1`. If multiple devices are connected, use `adb -s SERIAL reverse tcp:7777 tcp:7777` and `ROUGE_ANDROID_DEVICE=SERIAL cargo rouge run android` for the same device.

This is also an internal preview. On a real device, verify keyboard composition, **Send** visibility, and the Threads and conversation flows with TalkBack. `cargo rouge build android` builds the release bundle for Google Play; see [PUBLISHING.md](PUBLISHING.md).

## Crates

- `foxfire-acp`: ACP transport, client utilities, conversation reduction, and optional Aether protocol extensions.
- `foxfire-runtime`: portable block contracts and typed clients, with an embedded Tokio host and JSON-RPC transport. See the [authoring and remote client examples](crates/foxfire-runtime/README.md).
- `foxfire-runtime-macros`: `#[block]`, `#[block_impl]`, and `BlockEvent`, re-exported by `foxfire_runtime::prelude`.
- `foxfire-core`: UI-independent session and runtime logic.
- `foxfire-blocks`: [workspace, agent, file tree and Git review blocks](crates/foxfire-blocks/README.md), backed by the headless ClankerDiff repository engine.
- `foxfire-review`: portable review state and errors for embedded and remote clients.
- `foxfire-review-ui`: shared review themes, palettes and pickers.
- `foxfire-review-ratatui`: terminal Markdown rendering and read-only tool patch previews.
- `foxfire-review-rouge`: graphical Git and Markdown review components.
- `foxfire`: the terminal client binary (`cargo install foxfire`).
- `foxfire-tui`: embeddable terminal UI.
- `foxfire-desktop`: native desktop client.
- `foxfire-ui`: Foxfire's Rouge views, workspace and relay connection shared by its graphical apps, and the session backend contract.
- `foxfire-web`: browser host for a relay's live session with `?runtime=ws://…`.
- `foxfire-mobile`: iOS and Android hosts for a live relay session.
- `foxfire-relay`: `foxfire-relay serve` hosts [workspace blocks without an agent](crates/foxfire-relay/README.md#workspace-blocks-without-an-agent) for [`foxfire api` and `foxfire block`](crates/foxfire/README.md#remote-blocks). Append `-- aether acp` to share an agent and add `--events` before `--` to [report activity on stdout](crates/foxfire-relay/README.md#activity-events).
- `foxfire-docker`: runs desktop Cloud threads in isolated, warm-built containers on a local Docker engine. See [its setup guide](crates/foxfire-docker/README.md).

## Configuration

Set `FOXFIRE_HOME` to override the default `~/.foxfire` directory.

| Data | Default location |
| --- | --- |
| Terminal settings | `~/.foxfire/settings.json` |
| Terminal themes | `~/.foxfire/themes/` |
| Desktop state | `~/.foxfire/desktop/state.json` |
| Desktop agents | `~/.foxfire/desktop/acp.json` |
| Project agents | `<project>/.foxfire/acp.json` |
| Terminal logs | `/tmp/foxfire-logs/foxfire.log.YYYY-MM-DD` |

This naming change does not automatically migrate configuration from the former clients. Copy existing settings, themes, desktop state, and agent catalogs to the locations above if you want to keep them. Aether's agent settings and sessions remain owned by Aether and should not be moved.

The `aether` modules, `_aether/*` methods, and `contextbridge/aether` metadata namespace describe Aether's ACP extensions, not Foxfire branding. They remain unchanged so Foxfire can interoperate with Aether; agents that implement only standard ACP are also supported.

See [terminal usage and embedding](crates/foxfire-tui/README.md) and [desktop activity motion](crates/foxfire-desktop/docs/activity-motion.md).
