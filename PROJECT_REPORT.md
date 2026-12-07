# android-audio-relay — Project Report

**College project — educational use**
**Author:** Sarthak Sharma (GitHub: TacShot)
**Contact:** sarthak01112004@gmail.com
**Duration:** 6 months
**Status:** Planning / Architecture draft

---

## 1. Objective

Route Android device audio (microphone input + speaker output) over WiFi or USB to a Mac, with the Mac playing received audio as ordinary application audio and capturing its own microphone to send back. No Android Developer options, no virtual audio device on macOS, and low latency (target ≤80 ms round-trip on clean WiFi).

A secondary goal is to investigate splitting call audio across transports (e.g., downlink on WiFi, uplink on USB) to avoid Bluetooth's A2DP→HFP quality collapse when the microphone is active.

---

## 2. Scope

**In scope:**
- Android companion app (API 30+) capturing mic and playing received audio.
- macOS Rust client playing received audio on default output and capturing default input.
- WiFi transport (TCP control + UDP audio).
- USB transport via Android USB tethering (same sockets over RNDIS/NCM).
- Modular slot architecture (transport, audio, codec, UI as swappable traits).
- Two repo branches: `main` (minimal scrcpy-like) and `full-apps` (full Android app + full macOS app).
- Detailed documentation (protocol, architecture, weekly reports).
- Latency measurement and reporting.

**Out of scope (v1, revisit in months 4–6):**
- Bluetooth transport (quality/latency concerns).
- Virtual audio devices or kernel extensions on macOS.
- Developer options / ADB dependency.
- End-to-end encryption (add after baseline).
- Internet relay / tunneling (LAN only initially).

---

## 3. Methodology

1. Research existing tools (scrcpy, WO Mic, SoundWire, sndcpy, MirrorDock) and measured latency figures.
2. Define wire protocol and slot architecture.
3. Implement Rust protocol crate + Mac client (TUI first).
4. Implement Android headless server / companion app.
5. Integrate WiFi transport; measure latency.
6. Add USB transport via tethering; compare latency.
7. Document all findings in `docs/reports/`.
8. Optional months 5–6: Bluetooth exploration, full-apps branch polish.

---

## 4. Deliverables

- Source code (Rust workspace + Android Gradle project).
- `PROTOCOL.md` — wire specification.
- `ARCHITECTURE.md` — slot design and data flow.
- Weekly progress reports in `docs/reports/`.
- Final project report with latency measurements, transport comparison, and source walkthrough.
- Git repository with descriptive conventional commits.

---

## 5. Git conventions

- **Author:** TacShot <sarthak01112004@gmail.com>
- **Commit format:** `type(scope): description` (conventional commits)
- **Types:** `feat`, `fix`, `docs`, `refactor`, `test`, `chore`, `build`
- **Scope examples:** `proto`, `transport`, `audio`, `android`, `mac`, `docs`
- **No push to GitHub without explicit approval of `.gitignore` and branch strategy.**

---

## 6. Timeline (6 months)

| Month | Milestone |
|-------|-----------|
| 1 | Research complete; protocol + architecture drafted; repo setup approved |
| 2 | Rust protocol crate + Mac TUI client (WiFi only) |
| 3 | Android headless server; end-to-end WiFi audio; latency measurement |
| 4 | USB transport via tethering; latency comparison WiFi vs USB |
| 5 | Codec slot (Opus); full-apps branch Android UI |
| 6 | Full macOS GUI; final report; optional Bluetooth investigation |

---

## 7. Risks

- **WiFi jitter:** variable latency; mitigated by small frames + sequence numbers + silence concealment.
- **Android background audio restrictions:** API 30+ foreground service requirements; mitigated by `FOREGROUND_SERVICE` + wake lock.
- **macOS microphone permissions:** runtime permission dialog; mitigated by clear `NSMicrophoneUsageDescription` and graceful degradation.
- **Bluetooth HFP trap:** avoided in v1 by excluding Bluetooth; revisited only as output-only.

---

## 8. Success criteria

- One-way audio Android → Mac plays on Mac speakers as app audio (no virtual device).
- One-way audio Mac mic → Android plays on Android speaker.
- Round-trip latency ≤80 ms on clean local WiFi.
- USB transport achieves equal or lower latency than WiFi.
- Code is modular: a new transport or codec can be added as a new trait implementation without modifying core session logic.

---

End of PROJECT_REPORT.md
