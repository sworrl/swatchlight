# Swatchlight

**A screen-as-a-lamp color picker for Windows.** Hold something against the top of your screen, press Space, and get its color as a hex code, RGB, or OKLCH — with a precise screen eyedropper for any PC that cannot do the glow trick.

[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0-or--later-2b2b2e.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-stable-dea584.svg)](https://www.rust-lang.org/)

![Swatchlight waiting for an object at the top of the screen](docs/assets/home.png)

Swatchlight is a Rust reimplementation and extension of the idea behind [nocamera](https://a90.com/nocamera) by Cody Collier: use the light from the screen and a light sensor to sample the color of a physical object. On MacBooks that sensor sits beside the camera and reports color. Most Windows PCs do not have one, so Swatchlight has three capture modes and picks the best available one.

## Install and launch

1. Run **`Swatchlight-Setup.exe`** from the [Releases](https://github.com/sworrl/swatchlight/releases) page. It installs for the current user (`%LOCALAPPDATA%\Programs\Swatchlight`), needs no administrator rights, and adds a **Swatchlight** folder to the Start Menu with the app, its uninstaller, and a GitHub link. A desktop shortcut is optional.
2. Launch **Swatchlight** from the Start Menu. Press Space (or click **Measure now**) to sample something, or use the screen eyedropper.
3. Press **Esc** to hide Swatchlight in the notification area. The tray icon and the global shortcut below stay available. **Ctrl+Q** (or the tray's **Quit Swatchlight** item) really quits.

### Global shortcut: Ctrl + Alt + Shift + C

While Swatchlight is running — normally in the tray — press **Ctrl+Alt+Shift+C from any app**. Windows hands the shortcut to Swatchlight, which comes forward and immediately starts the active capture (measure with Camera glow, or open the screen eyedropper). Use the tray icon's left click to just open Swatchlight, or its right-click menu for **Open**, **Measure now**, and **Quit**. The Capture mode screen shows whether the shortcut was registered and whether the tray icon is ready. If another app already owns the combination, Swatchlight says so there instead of silently failing. Launching Swatchlight again while it is already running does not start a second copy; it brings the running window forward.

The hotkey is implemented with the Win32 `RegisterHotKey` API and the tray with `Shell_NotifyIconW`. The installer intentionally does **not** create a startup entry or touch the Startup folder. After a reboot, launch Swatchlight once from the Start Menu (pin it there for one click); the global shortcut is then active again for that session.

Prefer no installer? `Swatchlight.exe` is also attached as a portable single-file build.

## Three ways to get the color

| Mode | What it uses | Camera | Works on |
| --- | --- | --- | --- |
| **Camera glow** | Built-in webcam as the reflected-light sensor. The screen shines white, then black, then white. | Indicator on | Any Windows PC with a webcam |
| **Light sensor** | Windows’ colour ambient-light sensor (`LightSensor.Chromaticity`, Windows 11 24H2+). | **Off** | Only hardware that exposes colour chromaticity |
| **Screen eyedropper** | A frozen GDI screen capture with a 15 × 15 pixel loupe. | Off | Every Windows PC |

**Auto** chooses Light sensor → Camera glow → Screen eyedropper. The webcam is never opened for Light sensor or Screen eyedropper, and in Auto the camera is not started when a colour light sensor is available.

### Camera glow

1. Put the object you want to sample **flat against the top centre of the screen, just under the webcam**, where the light glows. A matte surface works best.
2. Press **Space** (or click **Measure now**) while holding it there. The scan starts **immediately** — there is no aiming or lock-on wait. Keep it still for the three-second white → black → white pass.
3. The webcam opens only for this measurement and closes as soon as the scan ends. The screen shows white, blinks black once, then shows white again. The black frame measures the room’s own light and it is subtracted from the two white frames.
4. The new color fills the screen and is copied to the clipboard. Press **Space** for the next one.

![A measured color](docs/assets/result.png)

**Space is the whole interaction.** There is no preview step, no “hold steady until the ring fills,” and no automatic retry loop. Space starts sampling; if the object moves mid-scan and the reading is rejected as “It moved,” the camera closes and you press Space once to try again. The Windows Hello IR camera is **not** used for the reading: on this PC it sits about an inch to the right of the RGB camera, so it does not share the measurement region.

Webcam auto-exposure and white balance vary between models, and a webcam is not a calibrated colorimeter. For better results, press **W**, hold up **plain white paper** at the same spot, and let one scan finish. Swatchlight remembers that white reference in `%APPDATA%\Swatchlight\state.json`; until then the Camera glow idle screen reminds you to set white first. **To undo a white reference, press Shift+W or click Reset white to default** on the Camera glow screen. It clears only the active glow mode’s saved white and keeps your colored history. A white scan that comes back obviously tinted or too dim is rejected and the previous reference is kept, so an accidental W scan does not poison later colors. Camera glow is an approximation designed for designers and tinkerers, not a replacement for a spectrophotometer.

### Light sensor (camera off)

This is the closest Windows equivalent to nocamera’s approach. The screen lights the object, goes black, then lights it again while Swatchlight reads `IlluminanceInLux` and CIE xy chromaticity from the Windows `LightSensor` API. Those values become XYZ, the room is subtracted, and the result is normalized against a white-paper scan.

- Requires **Windows 11 24H2 or later** and a device whose ambient-light sensor actually exposes **Chromaticity**. Plenty of laptops report brightness only (lux), and desktops usually have no sensor at all. Capture mode shows **Unavailable** in those cases, and Auto falls through to the next option.
- The first time you use it, Swatchlight asks for a white reference. Hold white paper to the screen and press **Space**. Press **W** at any time to set it again.
- This path uses the public Windows sensor API, not a private driver. That makes it portable across PCs but dependent on vendors implementing colour chromaticity.
- **Testing note:** light-sensor mode compiles and its math/state is unit-tested, but the PC used to build v0.1.4 reports no colour light sensor. This backend has not yet been validated against real colour-sensor hardware. If yours has one, feedback is very welcome.

### Screen eyedropper

Press **Space** on the Screen eyedropper page. Swatchlight briefly hides itself, captures the current monitor, and reopens over a frozen copy of it:

- Move the mouse to sample. A round 15 × 15-pixel loupe shows the pixels and the exact live value.
- **Click** or **Enter** keeps the color. **Right-click** or **Esc** cancels.
- **Arrow keys** nudge by one pixel; hold **Shift** to nudge by ten.
- It samples the display where Swatchlight is open. Protected/DRM content may capture black; that is a Windows limitation.

![Swatchlight's screen eyedropper over a demo palette](docs/assets/screen-picker.png)

*The palette above is a synthetic demo board, not a claim about anyone's screen.*

## Your colors and formats

![The color history deck](docs/assets/history.png)

Every kept color is stored locally (up to 400 entries) and shown as a swatch card in **D — Colors**. Pick a card and copy it again in any format. History never leaves your PC.

| Key | What it does |
| --- | --- |
| **Space** | Measure with the active glow mode, start the screen picker, or prepare the next color |
| **Esc** | Go back, cancel a reading, or hide Swatchlight to the tray from the main screen |
| **Ctrl+Alt+Shift+C** | Global: show Swatchlight and start a capture from any app (while Swatchlight is running) |
| **Ctrl+Q** | Quit Swatchlight completely (from the main screen) |
| **D** | Open/close your colors |
| **C** | Cycle **Hex → RGB → OKLCH** and copy the shown color in that format |
| **Tab** | Open Capture mode |
| **W** | Set a white reference for Camera glow or Light sensor |
| **M** | Sound effects on/off |
| **?** / **H** | How it sees color |
| **← / →**, **Enter**, **Delete** | In Colors: choose, copy, remove |
| **1–4**, **R** | In Capture mode: choose Auto/Camera/Light sensor/Screen; retry hardware |

Measured colors are copied automatically when their scan completes. Hex is `#D12639`; RGB is `rgb(209, 38, 57)`; OKLCH is `oklch(… … …)`.

## Download and signature

Download **`Swatchlight-Setup.exe`** (recommended, per-user installer) or the portable **`Swatchlight.exe`** from the [Releases](https://github.com/sworrl/swatchlight/releases) page. The app is one portable executable with no background service and no network access; the installer adds the Start Menu folder, Start Menu shortcuts, an optional desktop shortcut, and a standard uninstaller entry in Settings → Apps.

Both release files are code-signed for this project on the build PC by **Falcon Technix** (certificate SHA-1 thumbprint `1DD591FE302792619448B852E6D30BB4CAB30833`, EKU Code Signing, valid to 2036-11-09, RFC 3161 timestamped). That certificate is **locally trusted on this PC only**. On another PC Windows will show an unknown-publisher warning until you import the public `Swatchlight-codesign.cer` from the release into *Trusted Root Certification Authorities* and *Trusted Publishers* — only do that if you trust the signer. The private key never leaves the build PC and is never committed.

Verify on Windows:

```powershell
Get-AuthenticodeSignature .\Swatchlight.exe | Format-List Status, StatusMessage, SignerCertificate
Get-FileHash .\Swatchlight.exe -Algorithm SHA256
```

## Privacy

- No network code, telemetry, analytics, accounts, or auto-update.
- No startup entry, scheduled task, or Startup-folder item. The installer only copies files and creates shortcuts; Swatchlight is resident in the tray only after you launch it.
- History, format choice, calibration values, and capture-mode preference are stored in `%APPDATA%\Swatchlight\state.json` unless `SWATCHLIGHT_STATE_DIR` overrides the directory.
- **Camera glow** opens the webcam only while a measurement is running (starting camera → white/black/white scan) and closes it when the scan ends, fails, is cancelled, or Swatchlight is hidden. It stays dark while idle, the result is showing, or history is open. **Light sensor** and **Screen eyedropper** do not touch the webcam. The audio cues are generated in memory.
- Screen eyedropper copies the current monitor into memory for the duration of the overlay and does not write it to disk. As with any screenshot tool, choose your moment if sensitive content is visible. Normal usage never captures the screen otherwise.

## How it works

```
screen white ──▶ object ──▶ reflected light ──▶ subtract black frame ──▶ normalize by white paper ──▶ sRGB
screen black ──▶ room light ──┘
```

- **Camera:** a small worker thread opens the first real webcam (virtual cameras are skipped unless no other exists), picks a smooth mode such as 640×480 at 30 fps, averages a central region, converts sRGB to linear light, and records the last part of each white/black/white phase. A scan is rejected if too little light returns or if the two white frames differ by more than about 38% (movement).
- **Light sensor:** XYZ is built from lux + xy (`X = lux·x/y`, `Y = lux`, `Z = lux·(1−x−y)/y`), sampled during white → black → white. A calibrated XYZ white reference is required so brightness in lux does not distort the result. If the two white frames disagree by more than 30%, the scan is rejected.
- **Color:** reflected light is divided channel-wise by the white reference. Readings brighter than white are scaled down together so hue is preserved instead of clipping. A contrast-aware ink picks dark or near-white text so every result stays legible. UI is custom-drawn with egui/glow; no WebView or browser is involved.
- **Resident helper:** a small Win32 message window owns the tray icon and `RegisterHotKey`; it wakes the egui thread with the hotkey/tray command. Closing the main window or pressing Esc hides it instead of ending the process. A named single-instance mutex ensures only one copy can own the camera and shortcut. No service or background process runs when Swatchlight is not open.

The light you see from the screen is not a calibrated D65 source, screens vary, and webcams have their own colour processing. Treat glow results as useful starting points; use the screen eyedropper for pixel-exact digital work.

## Build from source

**Windows 10/11 x64**, Rust stable, and a working C toolchain/linker (MSVC Build Tools or a Rust GNU toolchain). The build was made with `rustc 1.100.0`, default `x86_64-pc-windows-gnu`, on Windows 11 build 26300.

```powershell
git clone https://github.com/sworrl/swatchlight.git
cd swatchlight
cargo test
cargo build --release --locked
# -> target\release\swatchlight.exe

# optional: install Inno Setup 6 (winget install JRSoftware.InnoSetup), sign the exe, then:
pwsh -File scripts\build-installer.ps1 -SkipBuild
# -> dist\Swatchlight-Setup.exe
```

- The icon and version resource are embedded during the build if `windres` is on `PATH`. Without it, the build still succeeds and the runtime window icon is used.
- `installer/swatchlight.iss` builds the per-user installer with Start Menu shortcuts, optional desktop shortcut, and an uninstaller. It does not write Startup-folder entries.
- Fonts (Inter, SIL OFL 1.1) are embedded in the executable. No extra files are needed beside the exe.
- Screenshots in `docs/assets` were captured from the app using its environment-gated test harness; see [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for the harness variables and how the demo palette was made. The test harness is not required to run the app.

### Hardware tested

- Built-in Chicony USB 2.0 webcam: Camera glow flow, white/black/white scan, pour animation, history, and clipboard verified end to end on the build PC. It was pointed at the room rather than a physical swatch, so **physical color accuracy was not measured** here.
- Screen eyedropper: real GDI capture, frozen display, pixel sampling, keyboard/dev choose path, and resulting history entry verified.
- Color ambient-light sensor: unavailable on the build PC; logic covered by unit tests only. See the note above.
- Resident helper: `RegisterHotKey` registration succeeded and `Shell_NotifyIconW` added the tray icon on the build PC. A `WM_HOTKEY` was delivered to the resident window while Swatchlight was hidden; the window became visible, the screen eyedropper opened, and a color was kept. Esc-to-tray and hotkey wake were exercised. The tray right-click menu uses the same command queue.
- Bugfix checks for 0.1.1: a real OS-level Ctrl+Alt+Shift+C keypress (via `keybd_event`, not just a posted message) revealed the hidden window and started a Camera glow measurement. A second launch exited and revealed the first instance (one process, no second camera). The tray-hidden process used **0.00 CPU seconds over two seconds**. Camera worker threads appeared only during capture and were gone after the result.
- Speed regression check for 0.1.3: pressing Measure in the dev harness was already showing **Hold still at +0.42 s**, and the room-only scan returned to idle with “It moved” at **+3.82 s**, with no preview step, no stillness ring, and no automatic retry. Through the installed build's real Ctrl+Alt+Shift+C hotkey, the camera worker appeared within 0.27 s, the process went from 16 threads idle to 21 during capture and back to 16 at 4.01 s when the scan ended; after Esc the tray-hidden process again used 0.00 CPU seconds over two seconds. No IR worker is started.
- White reset checks for 0.1.4: with a saved camera reference, the Camera glow screen showed **Reset white to default (SHIFT+W)** and the Shift+W hint. Both the button action (dev harness) and a real `keybd_event` Shift+W cleared `camera_ref_linear` to null in a temporary state file and preserved its saved pick. After the reset the screen showed “White reset to the default”, removed the reset control, and returned to the default-white hint. The accidental reference `[0.1877, 0.0282, 0.2331]` (min/max channel ratio 0.12) is rejected by the new plausibility guard; neutral paper references pass. The real `%APPDATA%` copy was backed up and reset (37 picks preserved).
- Installer: built with Inno Setup 6.7.3, silently installed on the build PC (exit 0), verified the installed executable's signature, the Start Menu folder and shortcuts, and the uninstall registry entry. An uninstall removed the folder and shortcuts. Both release files were re-scanned with Microsoft Defender before publishing.
- 31 unit tests cover color conversion, ink contrast, scan subtraction/drift rejection, format strings, camera ROI, settings round-trips, glow/loupe rendering properties, camera privacy choice, sound headers, CLI-independent state math, and white-reference plausibility.

## Credits, name, and license

- **Swatchlight** is a play on a Pantone-style color swatch and a light that shines on it. It is not affiliated with Pantone, Apple, or Cody Collier. Apple and MacBook are trademarks of Apple Inc.; Pantone is a trademark of Pantone LLC.
- The idea started with [nocamera](https://a90.com/nocamera) by **Cody Collier** — read the original and its excellent write-up. Its MIT license notice is included in [LICENSES/nocamera-MIT.txt](LICENSES/nocamera-MIT.txt). No Swift code is copied; this is an independent Rust implementation with a Windows-first design.
- The icon is an original warm “backlit swatch” mark drawn for Swatchlight; no Apple icon or other vendor artwork is bundled.
- Inter is by Rasmus Andersson and is included under the SIL Open Font License 1.1 in [assets/fonts/Inter-LICENSE.txt](assets/fonts/Inter-LICENSE.txt).
- Swatchlight is licensed under **GNU AGPL v3.0 or later** — see [LICENSE](LICENSE). You can use, study, modify and redistribute it; if you distribute modified versions or run a modified network service, the AGPL's source-sharing terms apply.
