# Development notes

Swatchlight is a single Rust binary built around `eframe`/`egui` (glow backend), `nokhwa` for Media Foundation camera capture, `windows` for WinRT sensors and Win32, and `image` for PNG screenshots and the icon.

## Layout

| Path | Purpose |
| --- | --- |
| `src/main.rs` | DPI awareness, window creation, eframe entry point |
| `src/app.rs` | State machine, keyboard handling, all five screens, capture-mode logic |
| `src/camera.rs` | Webcam worker and central-region averaging |
| `src/sensor.rs` | Windows `LightSensor` chromaticity wrapper |
| `src/scan.rs` | Pure white → black → white math and rejection rules |
| `src/color.rs` | sRGB/OKLab/OKLCH, XYZ, calibration, contrast-aware ink |
| `src/ui.rs` | Fonts, glow and loupe texture generation, small drawing helpers |
| `src/platform.rs` | Clipboard, monitor info, GDI capture, cursor helpers |
| `src/config.rs` | State file format (serde JSON) |
| `src/sound.rs` | In-memory WAV cue synthesis and `PlaySoundW` playback |
| `src/hotkey.rs` | Resident tray icon, `RegisterHotKey`, and hidden Win32 message window |
| `src/dev.rs` | Environment-gated screenshot/smoke-test driver |
| `assets/` | Original icon, Win32 resource text, embedded Inter fonts |
| `docs/assets/` | Public README screenshots and the synthetic demo palette |

## Building and testing

```powershell
cargo test --locked
cargo build --release --locked
```

The release profile uses thin LTO, one codegen unit, symbol stripping, and `panic = "abort"`. The target is Windows x64. `build.rs` calls `windres` to embed the `.ico` and version block into a COFF resource object; if `windres` is not installed, it emits a Cargo warning and continues without embedded resources.

The source is formatted with rustfmt defaults:

```powershell
cargo fmt --all
```

## Environment-gated test harness

These variables are meant for reproducing UI captures and smoke tests. Normal use does not set them.

| Variable | Effect |
| --- | --- |
| `SWATCHLIGHT_STATE_DIR` | Override `%APPDATA%\Swatchlight` for state and history. Use a temporary folder for tests. |
| `SWATCHLIGHT_CAMERA_INDEX` | Force a camera index for testing (for example `1` for a second webcam). |
| `SWATCHLIGHT_DEV_SCRIPT` | A semicolon-separated script executed after startup. Without it, no automation runs. |
| `SWATCHLIGHT_SHOT_DIR` | Folder for `shot:name` PNG captures. Defaults to `.cache/shots` relative to the process working directory. The folder is git-ignored. |
| `SWATCHLIGHT_PICKER_PATTERN` | Make the screen eyedropper load a supplied PNG instead of capturing the live desktop. Used only for clean documentation captures; the normal GDI path is untouched. |

Example:

```powershell
$env:SWATCHLIGHT_STATE_DIR = "$env:TEMP\swatchlight-test"
$env:SWATCHLIGHT_SHOT_DIR = ".cache\shots"
$env:SWATCHLIGHT_DEV_SCRIPT = "wait:1700; shot:home; act:modes; wait:450; shot:modes; exit"
.\target\debug\swatchlight.exe
```

Script commands:

- `wait:<milliseconds>` pauses the script.
- `shot:<name>` asks egui for a framebuffer screenshot via `ViewportCommand::Screenshot` and saves `<name>.png`.
- `act:<name>` invokes the same action enum used by keys and buttons: `measure`, `back`, `history`, `how`, `modes`, `sound`, `format`, `white`, `copy`, `prev`, `next`, `delete`, `retry`, `cancelreading`, `esc`, `auto`, `camera`, `sensor`, `screen`, `quit`, `hide`, `show`, `hotkey`.
- `picker_at:<fraction_x>,<fraction_y>` places the screen-picker sample at a normalized position (for testing the picker without moving the real mouse).
- `picker_choose` / `picker_cancel` finish or cancel a screen pick. `exit` closes the app; `stay` leaves it open.

The harness is compiled into normal builds but inert unless `SWATCHLIGHT_DEV_SCRIPT` is set. Developers adding features should avoid relying on real desktop content for documentation shots: the palette board in `docs/assets/picker-demo-scene.png` is synthetic and generated from the bundled Inter fonts.

Screenshots are taken at the physical resolution of the display (3840 × 2400 on the build machine) and resized to 1600 × 1000 for the README.

## Resident helper and hotkey

`Resident::start` runs a small Win32 message loop on its own thread. It creates a hidden `SwatchlightResidentWindow`, registers `Ctrl+Alt+Shift+C` with `RegisterHotKey`, adds resource icon `#1` through `Shell_NotifyIconW`, and handles the tray callback and popup menu. Commands (`Open`, `Measure`, `Quit`) cross to the egui thread through a `Mutex<VecDeque<_>>`; the helper calls `Context::request_repaint` after revealing the main window with `ShowWindow`/`SetForegroundWindow`. This explicit reveal matters because winit may not schedule a hidden window for redraw.

Closing the main window, `Alt+F4`, or pressing Esc from the main screen cancels the close request and hides via `ShowWindow(SW_HIDE)`. `quit_requested` bypasses that interception for Ctrl+Q and the tray's Quit item. While hidden, the app requests repaints only once an hour and sleeps otherwise; the resident helper wakes it. `--tray` hides after the first frame, which gives the app a brief startup flash, but avoids winit visibility-state surprises. The installer no longer creates a startup shortcut (see the release checklist).

The helper was tested by finding `SwatchlightResidentWindow` and posting `WM_HOTKEY` (`wParam = 0x5A57`) while the main window was hidden. Both the hotkey registration and tray `NIM_ADD` reported success on the build PC. On a PC where the shortcut is already owned by another program, the Capture mode screen reports that fact.

## Hardware notes

- The physical camera probe (`nokhwa`) initially enumerates a 2880 × 1800, 1 fps YUYV mode on the build PC. `choose_format` selects the 640 × 480, 30 fps mode instead; the worker decodes frames in a dedicated thread.
- Some cameras return only black at first, or until a privacy shutter/permission is dealt with. The worker waits about 2.2 seconds of continuous black before marking the camera unavailable, with a specific message. Every other camera in the enumeration is skipped only if it looks virtual; `SWATCHLIGHT_CAMERA_INDEX` can override the choice.
- Camera colour is an approximation. The white reference is stored in linear-light sRGB after subtracting a black frame. A default reference of `[0.34, 0.34, 0.34]` is used until `W` is calibrated.
- `LightSensorBackend::probe` calls `LightSensor.GetDefault`, reads a sample, and checks that `Chromaticity` returns a valid x/y (Windows 11 24H2+). No colour sensor was present on the build machine. If a vendor only implements illuminance, the backend falls through to Camera/Screen in Auto and explains why in Capture mode.
- `needs_camera(mode, sensor_ready)` in `src/app.rs` is unit-tested: Auto never wakes a camera if a colour light sensor is available, and Sensor/Screen never use it. `CameraHandle` joins its worker on drop, which stops the stream.

## Screen capture notes

The process is per-monitor-v2 DPI aware. `capture_rect` BitBlts the monitor rectangle (`SRCCOPY | CAPTUREBLT`) into a top-down 32-bit DIB and converts BGRA to RGBA. The app hides its window for 170 ms so the desktop beneath can repaint, captures, then shows itself again over the frozen image. On the next frame the frozen texture is drawn edge to edge; pointer coordinates are mapped into capture pixels by the ratio of window size to texture size. Arrow keys operate in capture-pixel space, Shift moves ten pixels. The loupe is regenerated whenever the selected pixel changes; its 15 × 15 cells are premultiplied in the same gamma-space convention as egui's tinting.

Only the monitor containing the Swatchlight window is captured. That is deliberate in v0.1: supporting monitors with different DPI scaling needs a coordinate-space per monitor and a second overlay window, which is not yet implemented.

## Release checklist (used for v0.1.0)

1. `cargo fmt --all -- --check`, `cargo test --locked`, `cargo build --release --locked`.
2. Copy `target\release\swatchlight.exe` to `dist\Swatchlight.exe`.
3. Sign with the locally trusted **Falcon Technix** code-signing certificate (private key is in the build PC's `Cert:\CurrentUser\My`, never in this repo):

   ```powershell
   $cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object Subject -like 'CN=Falcon Technix*'
   Set-AuthenticodeSignature -FilePath .\dist\Swatchlight.exe -Certificate $cert -HashAlgorithm SHA256 -TimestampServer http://timestamp.digicert.com
   Get-AuthenticodeSignature .\dist\Swatchlight.exe | Format-List Status, SignerCertificate
   ```
4. Build and sign the installer: `pwsh -File scripts\build-installer.ps1 -SkipBuild`, then `Set-AuthenticodeSignature` on `dist\Swatchlight-Setup.exe` with the same certificate and timestamp.
5. Run a custom Microsoft Defender scan (`MpCmdRun.exe -Scan -ScanType 3 -File … -DisableRemediation`) on **both** release files, then silently install the fresh installer (`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`) and wait a few seconds. Confirm no new `Get-MpThreatDetection` entry appears for them. Do not add Startup-folder shortcuts from the installer: on the build PC that tripped Defender's `Trojan:Win32/Bearfoos.A!ml` heuristic and caused the setup file to be blocked after it ran. Rebuilding/re-signing the installer without that write scanned clean. Never disable or exclude Defender to make a release install; change the artifact instead.
6. Test launch from `%LOCALAPPDATA%\Programs\Swatchlight\Swatchlight.exe`, from the Start Menu shortcut, and with `--tray` + a posted `WM_HOTKEY` while hidden. Confirm `unins000.exe /VERYSILENT` removes the files and shortcuts.
7. Export only the public certificate, create `SHA256SUMS.txt`, publish the executable, installer, certificate, checksums, and source as a GitHub release, and tag the matching commit.
8. Test on a clean Windows profile where applicable. This PC's certificate is not publicly trusted; never upload the private key or `.pfx`.

The app version and Win32 `VERSIONINFO` block are both `0.1.0`. Bump `Cargo.toml`, `assets/swatchlight.rc` (`FILEVERSION` / `PRODUCTVERSION` and string fields), and the release tag together.
