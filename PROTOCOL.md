# android-audio-relay — Wire Protocol Specification

**Status:** Draft v0.1
**Maintainer:** TacShot (sarthak01112004@gmail.com)
**Target:** Android 11+ (API 30) ↔ macOS (Rust client)
**Transports:** WiFi (TCP control + UDP audio), USB tethering (same sockets over RNDIS/NCM)

---

## 1. Design goals

- **Low latency:** small fixed-size audio frames, no mandatory receive buffering, sequence numbers for out-of-order/drop detection.
- **Bidirectional:** separate downlink (Android → Mac speaker) and uplink (Mac mic → Android speaker) channels so a call does not collapse to Bluetooth HFP narrowband.
- **Transport-agnostic:** the same framing rides over WiFi sockets or USB tethering; Bluetooth can be added later as another transport slot.
- **No virtual audio device on Mac:** output goes to the default system output device as ordinary app audio; input comes from the default input device.

---

## 2. Topology

```
Android device                          Mac computer
+-----------+                           +------------------+
| AudioRecord| --mic samples--> [Socket] | [Socket] <-- AVAudioEngine --> Default output
|           |                           |                  (app audio, no virtual device)
| AudioTrack| <--mic samples-- [Socket] | [Socket] --> AVAudioInputNode --> Default input
+-----------+                           +------------------+
      ^                                       ^
      |                                       |
  Control channel (TCP, reliable)            |
  Audio downlink   (UDP, one direction)      |
  Audio uplink     (UDP, other direction)    |
```

- **Control channel (TCP):** pairing, hello/ack, sample-rate negotiation, heartbeat, disconnect, metadata.
- **Audio downlink (UDP):** Android mic → Mac speaker. One socket.
- **Audio uplink (UDP):** Mac mic → Android speaker. One socket.
- For calls, both audio sockets run simultaneously over the same transport (WiFi or USB tethering). Bluetooth is intentionally out of scope for v1 because activating the mic forces the A2DP→HFP profile switch.

---

## 3. Packet format (all transports)

Every packet on every channel starts with the same 20-byte fixed header. Audio payload follows immediately.

```
Offset  Size  Field              Description
0       4     Magic              0x41554452 ("AUDR") little-endian
4       2     Version            Protocol version (currently 0x0001)
6       1     MsgType            0x00 HELLO, 0x01 HELLO_ACK, 0x02 AUDIO_FRAME,
                                0x03 HEARTBEAT, 0x04 DISCONNECT, 0x05 ERROR
7       1     Flags              bit0: reliable-required, bit1: end-of-stream,
                                bit2-bit7: reserved
8       4     SeqNum             Monotonically increasing per channel
12      8     TimestampNS        Monotonic nanoseconds (sender clock)
20      2     SampleRate         44100 or 48000
22      1     Channels           1 = mono, 2 = stereo
23      1     Format             0x00 = S16LE, 0x01 = F32LE, 0x02 = Opus
24      4     PayloadLen         N (0 for control messages)
28      N     Payload            Opus-encoded or raw PCM frame
28+N    4     CRC32              CRC32 of bytes [0 .. 28+N)
```

**Recommended frame size:** 10 ms of audio (480 samples at 48 kHz mono S16LE = 960 bytes payload; ~980 bytes total). This keeps per-packet latency under ~5 ms plus transport delay.

---

## 4. Control messages

### HELLO (client → server, TCP)
Sent after TCP connection. Contains sender identity, supported sample rates, channel count, and preferred codec.

### HELLO_ACK (server → client, TCP)
Confirms negotiated parameters: chosen sample rate, channels, codec, downlink port, uplink port, session ID.

### HEARTBEAT (both directions, TCP, every 1 s)
Keeps NAT/firewall bindings alive and measures RTT. Missing 3 heartbeats = link dead.

### DISCONNECT (both directions, TCP)
Graceful shutdown; flushes audio sockets and closes.

---

## 5. Session flow

1. Mac client resolves Android IP (WiFi scan, mDNS, or USB tethering interface `rndis0`/`enX`).
2. TCP control connection opened to Android port `47111`.
3. HELLO → HELLO_ACK negotiates: 48 kHz / mono / S16LE, downlink UDP port `47112`, uplink UDP port `47113`.
4. Android binds AudioRecord (mic) and AudioTrack (speaker).
5. Mac binds AVAudioInputNode (mic) and AVAudioPlayerNode (speaker, default output device).
6. Audio frames flow on both UDP sockets simultaneously.
7. Either side sends DISCONNECT to tear down.

---

## 6. Latency budget (targets)

| Component | Target |
|-----------|--------|
| Android AudioRecord capture | ≤10 ms |
| Encode (Opus / raw PCM) | ≤2 ms |
| WiFi transport | 2–20 ms (LAN), variable on congested networks |
| Mac AVAudioEngine output | ≤10 ms |
| **End-to-end one-way** | **≤40 ms typical over clean WiFi** |
| **End-to-end round-trip (call)** | **≤80 ms typical over clean WiFi** |

Bluetooth is explicitly excluded from v1 because SBC/AAC add 100–250 ms and the HFP profile switch collapses mic quality when input is requested.

---

## 7. Error handling

- Corrupt CRC → drop frame, send NACK on control channel (optional, to avoid congestion collapse).
- Out-of-order SeqNum → buffer for up to 2 frames, then drop and insert silence (concealment).
- Missing heartbeat ×3 → tear down and attempt reconnect with exponential backoff.

---

## 8. Future slots (post-v1)

- **Bluetooth transport:** output-only A2DP first; uplink via WiFi/USB to avoid HFP collapse.
- **Opus codec slot:** replaces raw S16LE for lower bandwidth on congested WiFi.
- **System audio capture slot (Android):** `AudioPlaybackCaptureManager` (API 29+) for relaying app audio, not just mic.
- **USB direct slot:** Android USB audio accessory mode (requires USB debugging on some OEMs — treat as optional).

---

## 9. Reference implementations (for study, not copying)

- scrcpy: client/server split, headless Android server APK, per-stream sockets, minimal buffering.
- WO Mic: TCP control + UDP audio, 48 kHz / 16-bit / mono, Linux `snd-aloop` virtual device (we deliberately avoid this on macOS).
- sndcpy: Android 10+ audio forwarding over ADB (requires Developer options — we avoid).

---

End of PROTOCOL.md
