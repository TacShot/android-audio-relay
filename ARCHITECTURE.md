# android-audio-relay — Architecture & Slot Design

**Status:** Draft v0.1
**Maintainer:** TacShot
**Mac side:** Rust
**Android side:** Kotlin/Java (companion app) + headless server APK (main branch)

---

## 1. Modular "slot" architecture

The Mac client is built as a composition of swappable slots. Each slot is a Rust trait. Adding, removing, or modifying a feature means adding/removing a trait implementation — no changes to the core session loop.

```
┌─────────────────────────────────────────────────────────┐
│                    relay-mac (binary)                   │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌──────────┐│
│  │ Transport│  │  Audio   │  │  Codec   │  │  UI slot ││
│  │  slot    │  │  slot    │  │  slot    │  │ (TUI/GUI)││
│  └────┬─────┘  └────┬─────┘  └────┬─────┘  └────┬─────┘│
│       └─────────────┴─────────────┴─────────────┘      │
│                     Session Core                        │
│   (seq numbers, timestamps, heartbeat, CRC, reconnect)  │
└─────────────────────────────────────────────────────────┘
```

### Slot traits (planned)

| Slot | Trait name | v1 implementations | Future implementations |
|------|------------|-------------------|----------------------|
| Transport | `Transport` | `WifiTcpUdp` | `UsbRndis`, `BluetoothL2cap` |
| Audio input | `AudioInput` | `MacDefaultInput` (AVAudioEngine) | `AndroidMicViaJni` |
| Audio output | `AudioOutput` | `MacDefaultOutput` (AVAudioEngine) | `AndroidSpeakerViaJni` |
| Codec | `Codec` | `RawPcm16` | `Opus`, `Aac` |
| UI | `UiDriver` | `TuiRatatui`, `GuiEgui` | `SwiftAppKit` |

Each slot implements `start()`, `stop()`, `poll()` and exposes configuration via a `Config` struct. The core session owns a boxed trait object for each slot and swaps them at startup based on CLI flags or config file.

---

## 2. Crate layout (Rust workspace)

```
proto/          # relay-proto  — packet types, framing, CRC, protocol constants
transport/      # relay-transport — Transport trait + WifiTcpUdp implementation
audio/          # relay-audio — AudioInput/AudioOutput traits + cpal/AVAudioEngine bindings
codec/          # relay-codec — Codec trait + RawPcm16 implementation
core/           # relay-core — Session, heartbeat, seq-number tracking, reconnect logic
mac-client/     # relay-mac — binary that composes all slots (TUI or GUI)
android-server/ # relay-android — Kotlin/Java (see branch strategy below)
```

Each crate is its own Cargo package in a workspace (`Cargo.toml` at root). This keeps compile times low and lets you test the protocol crate without Android or macOS audio hardware.

---

## 3. Branch strategy (as agreed)

| Branch | Purpose | Android side | Mac side |
|--------|---------|--------------|----------|
| `main` | Minimal scrcpy-like build | Headless server APK (no Activities), pushed via `adb shell app_process` or launcher activity; `RECORD_AUDIO` + `INTERNET` permissions only | Rust CLI/TUI client that composes slots |
| `full-apps` | Full-featured build | Jetpack Compose app with UI, foreground service, pairing screen | Full macOS app (TUI + GUI) with all slots exposed |

Both branches share `proto/`, `transport/`, `audio/`, `codec/`, `core/` from `main`; only the binary/UI crates and Android module differ.

---

## 4. Android side (API 30+)

- **Permissions:** `RECORD_AUDIO`, `INTERNET`, `ACCESS_WIFI_STATE`, `FOREGROUND_SERVICE` (audio capture), `WAKE_LOCK`.
- **Audio capture:** `AudioRecord` with `MediaRecorder.AudioSource.MIC`, 48 kHz, mono, S16LE.
- **Audio playback:** `AudioTrack` with `STREAM_MUSIC` or `AudioManager.STREAM_VOICE_CALL`, same format.
- **Network:** plain Java `DatagramSocket` (UDP) for audio, `Socket` (TCP) for control.
- **Background:** foreground service with `FOREGROUND_SERVICE_MEDIA_PLAYBACK` or `type MediaPlayback` so audio capture survives screen-off (Android 11+ behavior).
- **No Developer options:** works on stock Android because it is a normal app with user-granted permissions.

---

## 5. macOS side (Rust)

- **Audio input/output:** `cpal` or raw `AVAudioEngine` via `objc2`/`mac-audio` bindings; default input/output devices — no virtual audio device, no kernel extension.
- **Transports:** `tokio` TCP/UDP sockets.
- **UI:** `ratatui` (TUI) first; `egui` (GUI) as second slot; both implement `UiDriver`.
- **Permissions:** macOS microphone permission (`NSMicrophoneUsageDescription`) requested at runtime; output uses default device (no permission needed).

---

## 6. Data flow for a call (v1)

1. User starts session on Mac; selects WiFi transport and enters Android IP (or picks discovered device via mDNS).
2. Android foreground service starts `AudioRecord` and opens UDP sockets.
3. Mac opens `AVAudioInputNode` (mic) and `AVAudioPlayerNode` (default output).
4. Downlink: Android mic samples → Opus/raw PCM → UDP → Mac player node → Mac speakers.
5. Uplink: Mac mic samples → Opus/raw PCM → UDP → Android `AudioTrack` → Android speaker.
6. Both directions run independently; latency measured per direction via timestamp difference.

---

## 7. What is intentionally NOT in v1

- Bluetooth transport (A2DP→HFP mic collapse; latency 100–250 ms).
- Virtual audio device on macOS (output is ordinary app audio via default device).
- Developer options / ADB requirement on Android.
- Encryption / TLS (add after latency baseline is proven; control channel can be wrapped later).

---

End of ARCHITECTURE.md
