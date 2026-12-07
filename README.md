# android-audio-relay

Route Android device audio (microphone + speaker) over WiFi or USB to a Mac, with the Mac playing received audio as ordinary application audio — **no virtual audio device, no Android Developer options, no ADB dependency**.

A Mac microphone can also send audio back to the Android speaker for bidirectional relay (calls, monitoring, etc.).

---

## Repository

https://github.com/TacShot/android-audio-relay

---

## What it does

| Direction | Path |
|-----------|------|
| **Android mic → Mac speaker** | Downlink: Android `AudioRecord` → UDP → Mac default output device (ordinary app audio) |
| **Mac mic → Android speaker** | Uplink: Mac default input device → UDP → Android `AudioTrack` |

Both directions run independently, so a call can carry audio in both directions without collapsing to Bluetooth HFP narrowband quality.

---

## Key features

- **No Android Developer options** — works on stock Android 11+ (API 30) with a normal companion app
- **No virtual audio device on macOS** — output plays through the default system output device as ordinary app audio
- **No ADB dependency** — the Android app is a normal APK; no USB debugging required
- **Low latency target** — ≤80 ms round-trip on clean WiFi
- **Bidirectional** — independent downlink and uplink channels
- **Direction control** — run one direction at a time with `--no-uplink` / `--no-downlink`
- **Volume control** — `--volume` flag on the Mac client
- **WiFi transport** (v1); USB tethering transport planned (v2)

---

## Architecture

```
┌─────────────────┐                  ┌──────────────────┐
│   Android       │   WiFi / USB     │     macOS        │
│                 │                  │                  │
│  AudioRecord    │── UDP downlink ──│  default output  │
│  (mic)          │                  │  (app audio)     │
│                 │                  │                  │
│  AudioTrack     │◀── UDP uplink ───│  default input   │
│  (speaker)      │       ←──        │  (mic)           │
│                 │                  │                  │
│  TCP control    │◀─── TCP ─────────│  TCP control     │
│  port 47111     │   port 47111     │  port 47111      │
└─────────────────┘                  └──────────────────┘
```

- **Android side:** Java headless server (foreground service). Captures mic via `AudioRecord`, plays via `AudioTrack`. TCP control on 47111, UDP downlink 47112, UDP uplink 47113.
- **macOS side:** Rust client using `cpal` for default input/output devices. TCP control + UDP audio channels.
- **Wire protocol:** 28-byte header + payload + CRC32 trailer. S16LE PCM, 10 ms frames.

---

## Wire protocol (summary)

All packets share a fixed header:

| Offset | Size | Field | Value |
|--------|------|-------|-------|
| 0 | 4 | Magic | `0x41554452` ("AUDR") |
| 4 | 2 | Version | `1` |
| 6 | 1 | MsgType | `0` HELLO, `1` HELLO_ACK, `2` AUDIO_FRAME, `3` HEARTBEAT, `4` DISCONNECT, `5` ERROR |
| 7 | 1 | Flags | reserved |
| 8 | 4 | SeqNum | monotonic per channel |
| 12 | 8 | TimestampNS | monotonic nanoseconds, sender clock |
| 20 | 2 | SampleRate | 44100 or 48000 |
| 22 | 1 | Channels | 1 = mono |
| 23 | 1 | Format | `0` = S16LE |
| 24 | 4 | PayloadLen | N |
| 28 | N | Payload | raw S16LE PCM |
| 28+N | 4 | CRC32 | CRC32 of bytes [0..28+N) |

Recommended frame: 10 ms at 48 kHz mono = 960 bytes payload.

---

## Build

### Prerequisites

- **Android:** Android Studio with SDK 34, Java 17+
- **macOS:** Rust toolchain, Xcode command-line tools

### Android APK

```bash
cd android-server
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
export ANDROID_HOME="$HOME/Library/Android/sdk"
./gradlew assembleDebug
```

APK: `app/build/outputs/apk/debug/app-debug.apk`

Install on device:
```bash
adb install -r app/build/outputs/apk/debug/app-debug.apk
adb shell pm grant com.androidaudiorelay.server android.permission.RECORD_AUDIO
```

### macOS client

```bash
cargo build --workspace
cargo run --release -- -i <ANDROID_IP>
```

---

## Usage

```bash
# Full duplex (both directions)
./target/debug/relay-mac -i 192.168.29.163

# Phone mic → Mac speaker only (downlink)
./target/debug/relay-mac -i 192.168.29.163 --no-uplink

# Mac mic → phone speaker only (uplink)
./target/debug/relay-mac -i 192.168.29.163 --no-downlink

# With volume control
./target/debug/relay-mac -i 192.168.29.163 --volume 0.8

# Custom sample rate (0 = use cpal device default)
./target/debug/relay-mac -i 192.168.29.163 --sample-rate 48000
```

### Flags

| Flag | Default | Description |
|------|---------|-------------|
| `-i, --android-ip` | required | Android device IP address |
| `--control-port` | 47111 | TCP control port |
| `--sample-rate` | 0 (device default) | Audio sample rate in Hz |
| `--volume` | 1.0 | Output volume multiplier (0.0–2.0) |
| `--downlink` | true | Receive Android audio on Mac speakers |
| `--no-downlink` | — | Disable downlink |
| `--uplink` | true | Send Mac mic audio to Android speaker |
| `--no-uplink` | — | Disable uplink |

Press **Ctrl+C** to send DISCONNECT and exit cleanly.

---

## License

**Proprietary — All Rights Reserved**

Copyright (C) 2026 Sarthak Sharma (TacShot)

This software is proprietary and confidential. All rights reserved.

Redistribution, modification, reverse engineering, or distribution of this software in source or binary form is strictly prohibited without prior written permission from the copyright holder.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

---

## Project status

- **v1 (current):** WiFi transport, bidirectional audio, sample rate from device, volume control, direction flags
- **v2 (planned):** USB tethering transport, Opus codec slot, latency measurement, `full-apps` branch with Jetpack Compose Android UI + macOS GUI

---

## Author

**Sarthak Sharma** (GitHub: [TacShot](https://github.com/TacShot))  
sarthak01112004@gmail.com

Built as a college project — educational use.
