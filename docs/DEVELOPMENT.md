# Development notes

Swatchlight is a single Rust binary built around `eframe`/`egui` (glow backend), `nokhwa` for Media Foundation camera capture, `windows` for WinRT sensors and Win32, and `image` for PNG screenshots and the icon.

## Layout

| Path | Purpose |
| --- | --- |
| `src/main.rs` | DPI awareness, window creation, eframe entry point |
| `src/app.rs` | State machine, keyboard handling, all five screens, capture-mode logic |
| `src/camera.rs` | Webcam worker and central-region averaging |
| `src/infrared.rs` | Windows Hello IR sensor-camera worker (Media Foundation, native L8 frames) |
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

Closing the main window, `Alt+F4`, or pressing Esc from the main screen cancels the close request and hides to the tray. `quit_requested` bypasses that interception for Ctrl+Q and the tray's Quit item. While hidden, the app requests repaints only once an hour and sleeps otherwise; the resident helper wakes it. `--tray` hides after the first frame, which gives the app a brief startup flash but avoids winit visibility-state surprises. The installer does not create a startup shortcut (see the release checklist).

**Do not hide with only `ShowWindow(SW_HIDE)` or `Visible(false)`.** With this winit/eframe/OpenGL combination on Windows, the event loop spins at 100% CPU while hidden. The working sequence is: send `ViewportCommand::Minimized(true)`, wait about 180 ms for winit to process it, then hide the native window only if it is still minimized (`hide_after_minimize_later`). If a hotkey restored it during that short delay, `IsIconic` is false and the delayed helper does nothing. The helper's `show_window_handle` restores and foregrounds the cached main HWND; the app then sends `Visible(true)` and `Focus`. In 0.1.1, hiding via Esc/`--tray` measured 0.00 CPU seconds over two seconds, and a real `keybd_event` Ctrl+Alt+Shift+C restored it. Posting `WM_HOTKEY` (`wParam = 0x5A57`) to `SwatchlightResidentWindow` is useful for tests.

**One copy only.** `platform::acquire_single_instance` creates `Local\Swatchlight.SingleInstance.v1`. A second launch posts `SHOW_EXISTING_MSG` to the helper window and exits; the owner reveals and foregrounds its window. `Resident::set_main_window` caches the exact HWND from the running instance, so hotkey reveals never depend on `FindWindow("Swatchlight")` once set. Before 0.1.1, multiple copies each held a camera or tried to register the same hotkey, and title-based lookup could hide/reveal the wrong copy; that was the cause of hung cameras and dead hotkeys.

**Camera lifetime.** The camera is enumerated with `nokhwa::query` at startup but never opened there. Pressing Measure creates `CameraHandle::spawn()` and `IrHandle::spawn()`, then enters `Phase::Warmup`. When RGB is ready the app enters `Phase::Aiming`; the viewfinder shows the mirrored RGB frame, IR picture-in-picture, brackets over the measurement ROI and a progress ring. RGB and IR frame-to-frame motion is measured on normalized 24 × 24 luma thumbnails of the ROI, so a global brightness/exposure shift is not treated as movement. After 1.0 s below both thresholds the app enters `Hold` → `Scan` automatically; Space during Aiming starts the scan immediately. A failed scan with `ScanProblem::Moved` returns to Aiming with the camera session still open (two automatic retries), resetting the motion history. Success, `TooDark`, exhausted retries, Esc, hiding, or a 25-second aiming timeout drops the handles. `CameraHandle::drop` and `IrHandle::drop` set a stop flag and wait at most 350 ms, then detach instead of blocking the UI. `camera_present` remembers the hardware exists so idle/Mode UI still reports Camera glow as ready; after a real failure Auto falls back to Screen. Thread count evidence: 0.1.1 had 16 threads idle, 21 during RGB capture, 16 after the result; the installed 0.1.2 build had 16 idle, 25 while aiming with RGB+IR, and 16 again after cancel + hide, with 0.00 hidden CPU seconds over two seconds.

**Windows Hello IR access.** The IR camera is `USB\VID_04F2&PID_B865&MI_02` on the build PC. Its ordinary `KSCATEGORY_VIDEO_CAPTURE` interfaces are disabled by Windows, while `KSCATEGORY_SENSOR_CAMERA` (`{24e552d7-6523-47f7-a647-d3465bf1f5ca}`) is enabled. With `MFEnumDeviceSources`, set `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE` to `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID` and also set `MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_CATEGORY` to the sensor-camera GUID. This is the same category-selection mechanism Chromium uses to expose Windows Hello IR cameras; no private ioctl, Windows Hello face template, biometric API, or custom driver is involved. On this machine `GetNativeMediaType(0)` is `MFVideoFormat_L8` at 640 × 360, 15 fps; setting RGB32/NV12 fails in the source reader, so the worker keeps the native L8 media type. Do not convert/display raw L8 as RGB directly: the UI stretches its min/max range for the small grayscale inset. If enumeration/activation fails, `IrStatus::Unavailable` is advisory and aiming continues with RGB only. While aiming, compare the RGB ROI and IR ROI motion thresholds (`AIM_RGB_STABLE = 0.20`, `AIM_IR_STABLE = 0.45`; z-scored mean absolute thumbnail difference). These were calibrated against static room frames in debug (`rgb` about 0.04–0.18, `ir` about 0.10–0.29) and are not a physical-accuracy guarantee. `tools/ir_probe` is an ignored developer probe (do not commit it); delete any captured IR frames — they are ordinary camera images.

The helper was tested with both a posted `WM_HOTKEY` (`wParam = 0x5A57`) and a real `keybd_event` Ctrl+Alt+Shift+C while the main window was hidden. Both the hotkey registration and tray `NIM_ADD` reported success on the build PC. On a PC where the shortcut is already owned by another program, the Capture mode screen reports that fact.

## Hardware notes

- The physical camera probe (`nokhwa`) initially enumerates a 2880 × 1800, 1 fps YUYV mode on the build PC. `choose_format` selects the 640 × 480, 30 fps mode instead; the worker decodes frames in a dedicated thread.
- Some cameras return only black at first, or until a privacy shutter/permission is dealt with. The worker waits about 2.2 seconds of continuous black before marking the camera unavailable, with a specific message. Every other camera in the enumeration is skipped only if it looks virtual; `SWATCHLIGHT_CAMERA_INDEX` can override the choice.
- Camera colour is an approximation. The white reference is stored in linear-light sRGB after subtracting a black frame. A default reference of `[0.34, 0.34, 0.34]` is used until `W` is calibrated.
- `LightSensorBackend::probe` calls `LightSensor.GetDefault`, reads a sample, and checks that `Chromaticity` returns a valid x/y (Windows 11 24H2+). No colour sensor was present on the build machine. If a vendor only implements illuminance, the backend falls through to Camera/Screen in Auto and explains why in Capture mode.
- `needs_camera(mode, sensor_ready)` in `src/app.rs` is unit-tested: Auto never wakes a camera if a colour light sensor is available, and Sensor/Screen never use it. `CameraHandle` joins its worker on drop, which stops the stream.

## Screen capture notes

The process is per-monitor-v2 DPI aware. `capture_rect` BitBlts the monitor rectangle (`SRCCOPY | CAPTUREBLT`) into a top-down 32-bit DIB and converts BGRA to RGBA. The app hides its window for 170 ms so the desktop beneath can repaint, captures, then shows itself again over the frozen image. On the next frame the frozen texture is drawn edge to edge; pointer coordinates are mapped into capture pixels by the ratio of window size to texture size. Arrow keys operate in capture-pixel space, Shift moves ten pixels. The loupe is regenerated whenever the selected pixel changes; its 15 × 15 cells are premultiplied in the same gamma-space convention as egui's tinting.

Only the monitor containing the Swatchlight window is captured. That is deliberate in v0.1: supporting monitors with different DPI scaling needs a coordinate-space per monitor and a second overlay window, which is not yet implemented.

## Release checklist (used for v0.1.2)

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
6. Test launch from `%LOCALAPPDATA%\Programs\Swatchlight\Swatchlight.exe`, from the Start Menu shortcut, and with `--tray` + a real Ctrl+Alt+Shift+C (`keybd_event`) while hidden. Check hidden CPU over two seconds is ~0, launch a duplicate copy and confirm one process remains, run one Camera glow measurement and confirm worker threads vanish afterward, then confirm `unins000.exe /VERYSILENT` removes the files and shortcuts.
7. Export only the public certificate, create `SHA256SUMS.txt`, publish the executable, installer, certificate, checksums, and source as a GitHub release, and tag the matching commit.
8. Test on a clean Windows profile where applicable. This PC's certificate is not publicly trusted; never upload the private key or `.pfx`.

The app version and Win32 `VERSIONINFO` block are both `0.1.2`. Bump `Cargo.toml`, `assets/swatchlight.rc` (`FILEVERSION` / `PRODUCTVERSION` and string fields), and the release tag together.
