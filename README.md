# DualAudio

Portable, zero-driver Windows 10/11 utility (~568 KB `.exe`) that mirrors live audio from any playback device (e.g., your **USB mic headphone jack**) to a second playback device (e.g., your **Logitech G wireless USB headset**) at the same time.

No admin install, no virtual audio driver, and no reboot required.

## Download

Grab the latest pre-built `DualAudio.exe` from [GitHub Releases](https://github.com/XinSysVTT/dual-audio/releases/latest).

## Quick Setup (USB Mic Headphones + Logitech G USB Dongle)

1. Run `DualAudio.exe` (launch with `--minimized` if you want it to start in the system tray).
2. Under **Primary Audio (Source)**, keep **Follow Windows Default** or explicitly pick your mic's headphone output.
3. Under **Secondary Audio (Mirror To)**, pick your Logitech G wireless headset (auto-selected on first launch if present).
4. Click **Start Mirroring**.
5. Adjust **Volume** (`0–150%` on Secondary with soft-limiting) or **Delay Offset** (`0–500 ms` on top of the ~25 ms base buffer) if you want to tighten sync between wired and wireless headsets.
   - Tip: If the wireless headset feels slightly behind the wired headphones, click **Swap Devices** so the wireless headset is **Primary** and add delay on the wired headphones instead.

Settings are saved automatically to `%APPDATA%\DualAudio\config.json`.

## Features

- **WASAPI Loopback + Silent Keepalive:** Mirrors any playback endpoint (USB, 3.5mm, 2.4 GHz dongle, Bluetooth, HDMI) without needing Stereo Mix, and keeps loopback events firing during silence.
- **Format & Channel Handling:** Supports `f32`, 16-bit PCM, 24-bit packed, 24-in-32, and 32-bit PCM, plus 5.1/7.1 downmix and stereo output to 7.1 Logitech G HUB endpoints.
- **Adaptive Clock-Drift Correction:** Catmull-Rom cubic resampling with a critically damped PI controller handles sample-rate differences (e.g., 44.1 kHz ↔ 48 kHz) and USB hardware clock drift smoothly without clicks or drift.
- **Hot-Plug & Feedback Guard:** Auto-refreshes devices, reconnects if a headset is unplugged/re-plugged, and pauses safely if Primary and Secondary resolve to the same device.
- **Native Win32 Window & System Tray:** Single-instance, Per-Monitor V2 DPI-aware, minimizes to tray on close, swaps between slate (idle) and emerald (active) tray icons.

## Build & Test

### Cross-compile from Linux (with Zig or MinGW)

Ensure `x86_64-pc-windows-gnu` is installed (`rustup target add x86_64-pc-windows-gnu`) and `zig` (or `x86_64-w64-mingw32-gcc` / `cc`) is available on `PATH` (or via `ZIG=/path/to/zig` or `~/.local/zig/zig`):

```bash
cargo test --offline
cargo build --release --target x86_64-pc-windows-gnu --offline
```

### Build on Windows

```powershell
cargo test
cargo build --release
```
