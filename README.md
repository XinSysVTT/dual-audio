# DualAudio

**Play the same Windows sound out of two headphones at the same time — no drivers, no installer, no account, and no reboot.**

DualAudio is a tiny (~555 KB) single-file Rust app for Windows 10/11 that mirrors live system audio from any playback device (like a USB mic headphone jack, 3.5mm jack, USB headset, wireless dongle, or Bluetooth headphones) to a second playback device at the same time.

- **OS:** Windows 10 / Windows 11 (64-bit)
- **Size:** ~555 KB (`DualAudio.exe`) — single portable executable
- **Install:** None (no admin rights, no virtual audio driver, no reboot)
- **Dependencies:** Built-in Windows system DLLs only (no .NET, Python, or Electron)
- **Download:** [**Get the latest `DualAudio.exe` from GitHub Releases**](https://github.com/XinSysVTT/dual-audio/releases/latest)

---

## Explain It Like I'm 10

### The problem
Imagine a radio that only has **one** headphone plug. If you and a friend both want to watch a video, listen to music, or play a game on the same computer, normally Windows only lets **one** pair of headphones hear the sound at a time.

### What DualAudio does
DualAudio is like a super-fast helper sitting inside your computer. It quietly listens to everything going into **Headphone #1** and instantly makes an exact copy that plays out of **Headphone #2** at the same time. Both people hear the same sound — and each person can adjust their own volume!

### How to use it in 4 tiny steps
1. **Download it:** Grab `DualAudio.exe` from the [Releases page](https://github.com/XinSysVTT/dual-audio/releases/latest) and put it anywhere you like (like your Desktop or Downloads folder).
2. **Open it:** Double-click `DualAudio.exe`.
   - *First time seeing a blue "Windows protected your PC" box?* That happens because DualAudio is a free, unsigned indie app instead of buying an expensive company certificate. If you trust this repo (or built it yourself), click **More info** → **Run anyway**.
3. **Pick your two headphones:**
   - Top box (**Primary Audio**): Leave it on **Follow Windows Default** — that automatically uses whichever headphones your PC is already playing through. (Or pick Headphone #1 from the list.)
   - Middle box (**Secondary Audio**): Pick Headphone #2 from the list (for example, your wireless USB headset). DualAudio tries to pre-pick your second device for you automatically the first time you open it.
4. **Hit "Start Mirroring":** That's it! Put both pairs on and press play on a video, song, or game. Both headphones should play together.

### What the buttons and sliders do (in plain words)
- **Primary Volume & Mute:** Turns Headphone #1 up, down, or quiet. *(Heads up: muting Headphone #1 in Windows also quiets what gets copied to Headphone #2 — it's like turning down the radio before copying it!)*
- **Secondary Volume & Mute:** Turns Headphone #2 up, down, or quiet **without** changing Headphone #1. It even goes all the way up to **150%** in case the second headphones are naturally quieter.
- **Delay Offset:** Wireless headphones sometimes get sound a tiny split-second *later* than wired headphones. That makes them sound like an echo — like two people clapping slightly off-beat. Moving **Delay Offset** holds the faster headphones back by a tiny fraction of a second (measured in milliseconds, where `1000 ms = 1 second`) so both clap on the exact same beat!
- **Swap Devices:** Flips Headphone #1 and Headphone #2 in one click. Handy if your wireless headset is the slower one — make it **Primary**, then use **Delay Offset** to slow down the wired headphones to match it.
- **Hide to Tray:** Tucks the window out of sight so your taskbar stays clean. Look for the tiny **headphones icon next to the Windows clock** (click the little `^` arrow if it's tucked away):
  - **Gray/blue icon** = paused / stopped
  - **Green icon** = actively sharing sound to both headphones

---

## Detailed Guide

### Controls Reference

| Section | Control | What it does | Saved? |
| --- | --- | --- | :---: |
| **Status Bar** | Status text + `Signal` meter | Shows live state (`Mirroring Active`, `Stopped`, `Reconnecting...`, `Paused (Same Device Selected)`, or `Error`), sample rates (e.g. `48.0 kHz -> 48.0 kHz`), estimated latency, and live audio level | — |
| **Primary Audio (Source)** | Dropdown | Choose **Follow Windows Default (\<device\>)** or pin a specific playback endpoint | Yes |
| | `Refresh` | Re-scans active Windows playback devices (plug/unplug also auto-refreshes) | — |
| | `Volume` (`0–100%`) / `Mute` | Reads and controls the **Windows endpoint volume & mute** on the Primary device | Managed by Windows |
| **Secondary Audio (Mirror To)** | Dropdown | Choose the second playback endpoint that receives the mirrored audio | Yes |
| | `Volume` (`0–150%`) / `Mute` | Software gain applied **only** to Secondary (with a soft limiter above 95% so boosts above 100% don't harsh-clip) | Yes |
| **Sync & Options** | `Delay Offset` (`0–500 ms`) | Extra buffer delay in `5 ms` steps added on top of the `~25 ms` base buffer (displayed as `X ms (+25)`) | Yes |
| | `Reset` | Resets Delay Offset back to `0 ms` | Yes |
| | `Auto-start mirroring on launch` | Immediately begins mirroring when `DualAudio.exe` opens | Yes |
| | `Minimize to tray on close` | Clicking the window `X` button hides it to the system tray instead of exiting | Yes |
| **Footer** | `Start Mirroring` / `Stop Mirroring` | Starts or stops the audio mirror | — |
| | `Swap Devices` | Swaps Primary and Secondary (resolving **Follow Windows Default** to a concrete device first if needed) and restarts mirroring if active | Yes |
| | `Hide to Tray` | Hides the main window while mirroring continues in the background | — |

### System Tray Icon & Menu
- **Left-click or double-click:** Show / hide the main window.
- **Right-click menu:**
  - **Show DualAudio / Hide to Tray** (default action)
  - **Start Mirroring / Stop Mirroring**
  - **Mute Secondary** (shows a checkmark when muted)
  - **Quit** (cleanly stops mirroring, saves settings, and exits)

> **Tip:** DualAudio is single-instance. Launching `DualAudio.exe` again while it is already running simply brings the existing window to the front.

### Start Automatically with Windows (Optional)
1. Open DualAudio, pick your devices, and check **Auto-start mirroring on launch** (and **Minimize to tray on close**).
2. Press `Win + R`, type `shell:startup`, and press **Enter**.
3. Right-click inside that folder → **New → Shortcut** → browse to `DualAudio.exe`.
4. To start hidden in the tray, edit the shortcut's **Target** and add `--minimized` at the end (for example: `"C:\Tools\DualAudio.exe" --minimized`).

### Saved Configuration
Settings are stored as plain JSON at:
```text
%APPDATA%\DualAudio\config.json
```
*(Saved devices are matched by Windows endpoint ID first, with a case-insensitive friendly-name fallback in case Windows reassigns a USB port ID. If the file is missing or corrupted, DualAudio safely falls back to defaults.)*

---

## Troubleshooting & FAQ

**One headset sounds slightly behind the other (echo / out of sync).**
Wireless headsets (2.4 GHz dongles and especially Bluetooth) usually add extra hardware latency that Windows can't speed up. Click **Swap Devices** so the slower wireless headset is **Primary**, then raise **Delay Offset** until the faster wired headset lines up.

**It says "Paused (Same Device Selected)".**
DualAudio prevents you from mirroring a device back onto itself (which would create an instant screeching feedback loop). Pick a different device under **Secondary Audio**, or switch your Windows Default output to a different device.

**I muted my Primary headphones and Secondary went quiet too.**
Because DualAudio captures the live mix playing to the Primary device via Windows WASAPI loopback (instead of installing a virtual sound card driver), muting the Primary endpoint in Windows mutes the captured feed. To quiet only your own ears while your friend keeps listening, lower the physical volume dial on your headphones/mic jack instead, or use **Swap Devices** so Secondary is the one you mute in DualAudio.

**I unplugged or replugged a USB headset.**
DualAudio listens for Windows audio device notifications (`IMMNotificationClient`). It automatically refreshes the dropdowns, tracks **Follow Windows Default** changes, and enters **Reconnecting...** (retrying every second) until the headset comes back online.

**Why did Windows SmartScreen warn me?**
The release binary is compiled directly from this open-source repository without a paid commercial code-signing certificate. You can verify the SHA-256 checksum listed on each release, or build `DualAudio.exe` straight from source yourself using the instructions below.

**Two classic Bluetooth headphones stutter.**
That is usually a hardware limit of your PC's Bluetooth adapter sharing A2DP bandwidth across two streams. USB headsets, 3.5mm jacks, 2.4 GHz wireless dongles (like Logitech G LIGHTSPEED), and mixed pairs (e.g., Bluetooth + USB/wired) are generally rock-solid.

---

## How It Works Under the Hood

DualAudio is a pure-Rust zero-driver audio mirror built directly on native Windows APIs:

- **WASAPI Loopback Capture + Silent Render Keepalive:** Captures the live shared-mode mix of any playback endpoint using `AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK`. Because Windows stops firing loopback packets when all apps are silent/paused, DualAudio also maintains a best-effort silent render keepalive client on the Primary endpoint (`AUDCLNT_BUFFERFLAGS_SILENT`) so events stay clocked continuously.
- **Audio Formats & Surround Channels:** Safely reads packed `WAVEFORMATEX` / `WAVEFORMATEXTENSIBLE` mix formats supporting `f32`, 16-bit PCM, 24-bit packed, 24-in-32 (left-justified MSB), and 32-bit PCM. Downmixes mono, stereo, 5.1, and 7.1 inputs to stereo and maps stereo cleanly to FL/FR (zeroing extra channels) on multi-channel outputs — including 8-channel **Logitech G HUB** 7.1 USB endpoints.
- **Lock-Free Buffering & Clock-Drift Sync:** Connects capture and render worker threads (`Pro Audio` MMCSS priority) via a lock-free SPSC ring buffer (`131,072` stereo frames) and a 4-point **Catmull-Rom cubic resampler** driven by a critically damped PI controller (`kp = 0.20`, `ki = 0.008`, ±0.5% max rate trim). Handles mismatched sample rates (e.g., `44.1 kHz ↔ 48 kHz`) and independent hardware crystal clock drift over long sessions without clicks or slow desync.
- **Click-Free Gain & Limiting:** Smooths volume/mute transitions per sample, applies a soft `tanh` limiter above `0.95` so `150%` Secondary boost doesn't harsh-clip, and crossfades/ramps on prebuffer, delay jumps, and underrun recovery.
- **Native Win32 UI & Embedded Resources:** Uses a single-instance, Per-Monitor V2 DPI-aware Win32 window with `Segoe UI` fonts, `Common-Controls v6`, and procedural dual-headphone icons embedded directly into `.rsrc` by a pure-Rust AMD64 COFF resource builder (`src/pe_rsrc.rs`) — no `windres`/`rc.exe` required.
- **Loopback vs. Virtual Audio Drivers:** Unlike kernel-driver mixers (such as VoiceMeeter), a no-driver loopback app doesn't require installing a signed virtual sound card or rebooting, at the tradeoff that muting/delaying the Primary endpoint itself happens at the Windows endpoint level rather than inside a virtual bus.

---

## Building from Source

### On Windows

```powershell
cargo test
cargo build --release
```

The built executable is written to `target\release\DualAudio.exe`.

### Cross-compile from Linux (with Zig or MinGW)

Ensure the Windows GNU target is installed (`rustup target add x86_64-pc-windows-gnu`) and `zig` (or `x86_64-w64-mingw32-gcc` / `cc`) is available on `PATH` (or via `ZIG=/path/to/zig` or `~/.local/zig/zig`):

```bash
cargo test --offline
cargo build --release --target x86_64-pc-windows-gnu --offline
```

The built executable is written to `target/x86_64-pc-windows-gnu/release/DualAudio.exe`.
