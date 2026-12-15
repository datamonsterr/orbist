---
name: mobile-test
description: >
  Fast real-device mobile automation, screenshot observation, and manual QA setup for
  Orbist Android (Redmi Note 14 via USB or Tailscale/Wi-Fi) and future iOS devices
  (powered by callstack/agent-device + ADB/CoreDevice). Trigger on: "test mobile app",
  "run mobile automation", "test on redmi", "setup ios device", "mobile screenshots".
---

# Orbist Real-Device Mobile Testing (`mobile-test`)

Drives real Android (Redmi Note 14) and future iOS devices against Orbist's native
apps (`dev.orbist.android` / `dev.orbist.ios`) using `callstack/agent-device` as the
unified cross-platform accessibility/action layer plus direct ADB/CoreDevice transport
helpers. Every step captures a PNG screenshot, normalized UI tree JSON, and runs fast
deterministic layout/keyboard/semantics checks.

## 1. Check readiness

```bash
.agents/skills/mobile-test/scripts/doctor
```

## 2. Connect a real device

### Android — Redmi Note 14 (USB preferred, Tailscale/Wi-Fi fallback)

Xiaomi HyperOS / MIUI requires **three** toggles under *Settings → Additional settings → Developer options*:
1. **USB debugging**
2. **Install via USB**
3. **USB debugging (Security settings)** (required so `uiautomator` / `adb input` can tap & type)

Plug via USB cable → select *File Transfer (MTP)* → tap *Allow*, then verify:

```bash
.agents/skills/mobile-test/scripts/setup-device android --keep-awake
```

Optional one-time wireless/Tailscale handoff while plugged into USB:

```bash
.agents/skills/mobile-test/scripts/setup-device android --enable-tcpip
# Later, without USB (ensure Tailscale is open on Redmi Note 14):
.agents/skills/mobile-test/scripts/setup-device android --connect 100.91.255.106:5555
```

> **Note on Bluetooth:** Android ADB does not run natively over Bluetooth. Use **USB** (fastest;
> automatically runs `adb reverse` so `orbist-mobile` works over loopback with zero firewall config)
> or **Tailscale / Wi-Fi TCP-IP**. If no Wi-Fi/USB is available, enable Bluetooth tethering (PAN)
> on the phone and connect over TCP-IP (`--connect <bt-pan-ip>:5555`).

### Future iOS Setup (iPhone / iPad, iOS 18+)

Real iOS builds and XCUITest/CoreDevice UI automation require a macOS host with Xcode 27.1+.
Check status and exact Mac + iPhone onboarding steps:

```bash
.agents/skills/mobile-test/scripts/setup-device ios
```

Once a Mac + iPhone are ready (Developer Mode ON, `npm i -g agent-device`, `AGENT_DEVICE_IOS_TEAM_ID` set):

```bash
# Directly on macOS, or from this Linux machine via SSH:
ORBIST_IOS_MAC_HOST=<mac-ssh-host> .agents/skills/mobile-test/scripts/run --platform ios
```

## 3. Run fast automated journeys & capture screenshots

```bash
# Full automated suite (M01–M06): builds/caches debug APK by input fingerprint, installs,
# pairs against isolated orbist-mobile companion, tests portrait+landscape+keyboard, alerts, revoke.
.agents/skills/mobile-test/scripts/run

# Run specific journeys or skip APK build:
.agents/skills/mobile-test/scripts/run --journeys M01,M02,M03 --no-install
.agents/skills/mobile-test/scripts/run --from-ci                 # fetch CI APK instead of local Gradle
.agents/skills/mobile-test/scripts/run --include-manual          # include M07 QR / I07-E19 & E20 traces
.agents/skills/mobile-test/scripts/run --dry-run                 # inspect plan without a phone
```

### Journey matrix

| ID | Covers | Spec |
| --- | --- | --- |
| `M01` | Local sample isolation, fixed reply, tabs (`tab-tasks`, `tab-activity`, `tab-panels`), settings, clean leave | `I07` |
| `M02` | `orbist://join` deep link confirm, paired workspace, single-use link reuse rejection | `I07`, `I07-E22`, `I07-E32` |
| `M03` | Live companion roundtrip: send message, receive reply, answer Yes card, complete note, reconnect after force-stop | `I07`, `I07-E02` |
| `M04` | Portrait & landscape rotation with soft keyboard open (occlusion check) + light/dark mode capture | `I07`, `I07-E17` |
| `M05` | Settings pages, version, theme switcher, live card alert opt-in + notification check + opt-out | `I07`, `I07-E24` |
| `M06` | Companion `remove` revocation → `RemovedScreen`, lockout persists across relaunch | `I07`, `I07-E29`, `I07-E31` |
| `M07` | Optional manual camera QR scan & `ORBIST_PLATFORM_TRACES` export (`I07-E19`, `I07-E20`) | `I07-E19`, `I07-E20` |

## 4. Observe, save, and analyze screenshots

Every run saves artifacts under `.agents/skills/mobile-test/state/runs/<YYYYMMDD-HHMMSSZ>/` (git-ignored):

- `steps/001-M01-join-screen.png` — raw device PNG per step
- `steps/001-M01-join-screen.snapshot.json` — normalized accessibility nodes, viewport, keyboard bounds
- `manifest.json` — machine-readable summary, timings, SHA-256 hashes, check results
- `report.md` — Markdown defect table & screenshot links
- `index.html` — self-contained visual gallery with interactive UI bounding-box & keyboard overlays

Inspect, diff runs, or generate a vision-model audit prompt:

```bash
.agents/skills/mobile-test/scripts/analyze report
.agents/skills/mobile-test/scripts/analyze compare <before-run-dir> <after-run-dir> --fail-on-regression
.agents/skills/mobile-test/scripts/analyze review-prompt
# Publish sanitized screenshots/logs to GitHub mdt-evidence, file sub-issues, and delete local run dir:
.agents/skills/mobile-test/scripts/analyze publish --remove-local
# Or run & publish in one command:
.agents/skills/mobile-test/scripts/run --file-issues --remove-local
# Clean up any leftover local runs:
.agents/skills/mobile-test/scripts/analyze cleanup
```

## 5. Manual / exploratory device control

```bash
.agents/skills/mobile-test/scripts/device snapshot
.agents/skills/mobile-test/scripts/device tap open-sample      # or @e3 or 540,1200
.agents/skills/mobile-test/scripts/device fill message-input "hello"
.agents/skills/mobile-test/scripts/device screenshot /tmp/phone.png
.agents/skills/mobile-test/scripts/device rotate landscape
.agents/skills/mobile-test/scripts/device theme dark
```
