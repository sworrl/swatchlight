//! Swatchlight: a real-world color picker for Windows.
//!
//! The glow path is a Rust take on nocamera's screen-as-a-lamp idea. The
//! Windows-specific twist is that a colour-capable ambient-light sensor is
//! rare, so a webcam is used as the reflected-light sensor when one is
//! available, and a precise screen eyedropper covers every PC that has neither.

use crate::camera::{CameraHandle, CameraStatus};
use crate::color::{
    camera_bounce_to_rgb, ink_for, srgb_to_linear, xyz_bounce_to_rgb, ColorFormat, Rgb,
};
use crate::config::{AppState, Pick, PreferredMode};
use crate::dev::{self, DevHarness, DevStep};
use crate::hotkey::{HotkeyInfo, Resident, ResidentCommand, HOTKEY_LABEL};
use crate::infrared::{IrFrame, IrHandle, IrStatus};
use crate::platform::{self};
use crate::scan::{ScanData, ScanKind, ScanProblem, ScanSummary};
use crate::sensor::{LightSensorBackend, SensorReading, SensorStatus};
use crate::sound::SoundBank;
use crate::ui::{self, Weight, INK, PAGE, WARM};
use eframe::egui::{
    self, Align2, Color32, ColorImage, Context, CursorIcon, Id, Key, Painter, Pos2, Rect, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};
use std::time::{Duration, Instant};

const HOLD_TIME: f32 = 0.32;
const CAMERA_STEPS: [f32; 3] = [0.95, 0.70, 0.95];
const CAMERA_TAIL: f32 = 0.36;
const SENSOR_STEPS: [f32; 3] = [0.55, 0.45, 0.45];
const SENSOR_TAIL: f32 = 0.20;
const POUR_TIME: f32 = 1.25;
const DEFAULT_CAMERA_REF: [f64; 3] = [0.34, 0.34, 0.34];
const OFFWHITE: Color32 = Color32::from_rgb(241, 241, 239);
const DANGER: Color32 = Color32::from_rgb(164, 73, 52);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Camera,
    Sensor,
    Screen,
}

impl Backend {
    fn label(self) -> &'static str {
        match self {
            Self::Camera => "Camera glow",
            Self::Sensor => "Light sensor",
            Self::Screen => "Screen eyedropper",
        }
    }

    fn pill(self) -> &'static str {
        match self {
            Self::Camera => "CAMERA GLOW",
            Self::Sensor => "LIGHT SENSOR",
            Self::Screen => "SCREEN EYEDROPPER",
        }
    }

    fn kind(self) -> Option<ScanKind> {
        match self {
            Self::Camera => Some(ScanKind::Camera),
            Self::Sensor => Some(ScanKind::Sensor),
            Self::Screen => None,
        }
    }

    fn label_of_mode(mode: PreferredMode) -> &'static str {
        match mode {
            PreferredMode::Auto => "Auto",
            PreferredMode::Camera => "Camera glow",
            PreferredMode::Sensor => "Light sensor",
            PreferredMode::Screen => "Screen eyedropper",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Home,
    How,
    History,
    Modes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Warmup,
    Aiming,
    Hold,
    Scan,
    Pour,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    HomeEscape,
    Measure,
    CaptureNow,
    CancelReading,
    ToggleHistory,
    ToggleHow,
    ToggleModes,
    ToggleSound,
    Format,
    SetWhite,
    CopyCurrent,
    Back,
    HistPrev,
    HistNext,
    HistCopy,
    HistDelete,
    RetryHardware,
    SelectMode(PreferredMode),
    Quit,
}

struct Hint {
    key: &'static str,
    label: String,
    action: Option<Action>,
    optional: bool,
}

impl Hint {
    fn new(
        key: &'static str,
        label: impl Into<String>,
        action: Option<Action>,
        optional: bool,
    ) -> Self {
        Self {
            key,
            label: label.into(),
            action,
            optional,
        }
    }
}

#[derive(Clone)]
struct ChipView {
    rgb: Rgb,
    pick: Pick,
}

struct Flash {
    text: String,
    born: Instant,
    dur: f32,
}

struct Note {
    title: String,
    sub: String,
    until: Instant,
}

struct ScanCtx {
    kind: ScanKind,
    data: ScanData,
    steps: [f32; 3],
    tail: f32,
    total: f32,
    last_seq: u64,
    last_step: Option<usize>,
    calibrating: bool,
}

#[derive(Clone, Copy)]
struct PendingResult {
    rgb: Rgb,
    backend: Backend,
}

#[derive(Clone, Copy)]
struct BgTween {
    from: Color32,
    to: Color32,
    start: Instant,
    dur: f32,
}

struct LastBounce {
    kind: ScanKind,
    bounce: [f64; 3],
}

struct PickerState {
    rgba: Vec<u8>,
    width: usize,
    height: usize,
    texture: TextureHandle,
    px: usize,
    py: usize,
    loupe: Option<TextureHandle>,
    loupe_px: usize,
    loupe_py: usize,
}

const AIM_DWELL: f32 = 1.0;
const AIM_TIMEOUT: f32 = 25.0;
const AIM_GRID: usize = 24;
const AIM_RGB_STABLE: f32 = 0.20;
const AIM_IR_STABLE: f32 = 0.45;

struct AimCtx {
    started: Instant,
    stable_since: Option<Instant>,
    prev_rgb: Option<Vec<f32>>,
    prev_ir: Option<Vec<f32>>,
    last_rgb_seq: u64,
    last_ir_seq: u64,
    motion_rgb: f32,
    motion_ir: f32,
    retries: u8,
    calibrating: bool,
    preview: Option<TextureHandle>,
    ir_preview: Option<TextureHandle>,
    ir_available: bool,
    after_move: bool,
}

pub struct SwatchlightApp {
    state: AppState,
    glow_tex: TextureHandle,
    camera: Option<CameraHandle>,
    ir_camera: Option<IrHandle>,
    aim: Option<AimCtx>,
    camera_present: bool,
    camera_name: Option<String>,
    camera_problem: Option<String>,
    sensor: LightSensorBackend,
    last_sensor: Option<SensorReading>,
    sounds: SoundBank,

    started: Instant,
    screen_width: f32,
    view: View,
    phase: Phase,
    phase_started: Instant,
    pending_calibration: bool,
    warmup_calibrating: bool,
    scan: Option<ScanCtx>,
    pending_result: Option<PendingResult>,
    pour_color: Rgb,
    last_bounce: Option<LastBounce>,

    chip: Option<ChipView>,
    note: Option<Note>,
    flash: Option<Flash>,
    bg: BgTween,
    hist_sel: usize,
    picker: Option<PickerState>,
    dev_virtual_picker: bool,
    dev: Option<DevHarness>,
    resident: Option<Resident>,
    quit_requested: bool,
    hidden: bool,
    start_hidden: bool,
    hidden_once: bool,
    main_hwnd: Option<isize>,
}

impl SwatchlightApp {
    pub fn new(cc: &eframe::CreationContext<'_>, state: AppState) -> Self {
        ui::install_fonts(&cc.egui_ctx);
        let now = Instant::now();
        let glow_tex = ui::make_glow_texture(&cc.egui_ctx);
        let sensor = LightSensorBackend::probe();
        let sounds = SoundBank::new(state.sound);
        let resident = Some(Resident::start(&cc.egui_ctx));
        let start_hidden = std::env::args().any(|a| a == "--tray");
        let camera_wanted = needs_camera(state.preferred_mode, sensor.is_ready());
        let (camera_present, camera_name, camera_problem) = if camera_wanted {
            match crate::camera::probe_camera() {
                Ok(Some(name)) => (true, Some(name), None),
                Ok(None) => (false, None, Some("No webcam was found on this PC.".into())),
                Err(e) => (false, None, Some(e)),
            }
        } else {
            (false, None, None)
        };
        let app = Self {
            state,
            glow_tex,
            camera: None,
            ir_camera: None,
            aim: None,
            camera_present,
            camera_name,
            camera_problem,
            sensor,
            last_sensor: None,
            sounds,
            started: now,
            screen_width: 1280.0,
            view: View::Home,
            phase: Phase::Idle,
            phase_started: now,
            pending_calibration: false,
            warmup_calibrating: false,
            scan: None,
            pending_result: None,
            pour_color: Rgb::WHITE,
            last_bounce: None,
            chip: None,
            note: None,
            flash: None,
            bg: BgTween {
                from: PAGE,
                to: PAGE,
                start: now,
                dur: 0.0,
            },
            hist_sel: 0,
            picker: None,
            dev_virtual_picker: false,
            dev: DevHarness::from_env(now),
            resident,
            quit_requested: false,
            hidden: false,
            start_hidden,
            hidden_once: false,
            main_hwnd: None,
        };
        // The camera is enumerated above but never opened here: it wakes only
        // for the seconds a measurement needs it.
        app
    }

    fn hide_to_tray(&mut self, ctx: &Context, now: Instant) {
        if self.hidden {
            return;
        }
        if matches!(
            self.phase,
            Phase::Warmup | Phase::Aiming | Phase::Hold | Phase::Scan
        ) {
            self.scan = None;
            self.pending_result = None;
            self.phase = Phase::Idle;
            self.pending_calibration = false;
            self.warmup_calibrating = false;
            self.camera = None;
            self.ir_camera = None;
            self.aim = None;
            self.fade_bg_to(PAGE, 0.25, now);
        }
        // Tell winit/eframe, not just Win32: a raw ShowWindow(SW_HIDE) leaves
        // winit's event loop spinning at 100% CPU on this Windows build.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        if let Some(raw) = self.main_hwnd {
            platform::hide_after_minimize_later(raw, 180);
        }
        self.hidden = true;
        // Nothing to animate while hidden. The resident helper calls
        // request_repaint as soon as the hotkey or tray menu wakes us.
        ctx.request_repaint_after(Duration::from_secs(3600));
    }

    fn show_window(&mut self, ctx: &Context) {
        match self.main_hwnd {
            Some(raw) => {
                platform::show_window_handle(raw);
            }
            None => {
                platform::show_main_window();
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.hidden = false;
    }

    fn hotkey_info(&self) -> HotkeyInfo {
        self.resident
            .as_ref()
            .map(|r| r.info())
            .unwrap_or(HotkeyInfo {
                registered: false,
                tray_added: false,
                detail: "resident helper is not running".into(),
            })
    }

    fn handle_resident_commands(&mut self, ctx: &Context, now: Instant) {
        let commands = self
            .resident
            .as_ref()
            .map(|r| r.drain())
            .unwrap_or_default();
        for cmd in commands {
            match cmd {
                ResidentCommand::Open => self.show_window(ctx),
                ResidentCommand::Measure => {
                    self.show_window(ctx);
                    if self.view != View::Home {
                        self.view = View::Home;
                        self.note = None;
                    }
                    if self.phase == Phase::Idle && self.picker.is_none() {
                        self.start_or_prime_reading(ctx, now);
                    }
                }
                ResidentCommand::Quit => {
                    self.quit_requested = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn camera_needed(&self) -> bool {
        needs_camera(self.state.preferred_mode, self.sensor.is_ready())
    }

    fn refresh_camera_presence(&mut self) {
        self.camera = None;
        self.warmup_calibrating = false;
        match crate::camera::probe_camera() {
            Ok(Some(name)) => {
                self.camera_present = true;
                self.camera_name = Some(name);
                self.camera_problem = None;
            }
            Ok(None) => {
                self.camera_present = false;
                self.camera_name = None;
                self.camera_problem = Some("No webcam was found on this PC.".into());
            }
            Err(e) => {
                self.camera_present = false;
                self.camera_name = None;
                self.camera_problem = Some(e);
            }
        }
    }

    fn sync_camera_for_mode(&mut self) {
        self.camera = None;
        self.warmup_calibrating = false;
        if self.camera_needed() {
            self.refresh_camera_presence();
        } else {
            self.camera_present = false;
            self.camera_name = None;
            self.camera_problem = None;
        }
    }

    // ---------------------------------------------------------------------
    // Developer smoke-test harness (environment gated; see dev.rs)
    // ---------------------------------------------------------------------

    fn process_dev_screenshots(&self, ctx: &Context) {
        let Some(dev) = &self.dev else {
            return;
        };
        let shots: Vec<(String, std::sync::Arc<egui::ColorImage>)> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|event| {
                    if let egui::Event::Screenshot {
                        user_data, image, ..
                    } = event
                    {
                        let name = user_data.data.as_ref()?.downcast_ref::<String>()?.clone();
                        Some((name, image.clone()))
                    } else {
                        None
                    }
                })
                .collect()
        });
        for (name, image) in shots {
            let path = dev.shot_dir.join(format!("{name}.png"));
            match dev::save_color_image(&image, &path) {
                Ok(()) => eprintln!("Swatchlight dev: wrote {}", path.display()),
                Err(e) => eprintln!("Swatchlight dev: could not write {}: {e}", path.display()),
            }
        }
    }

    fn dev_tick(&mut self, ctx: &Context, now: Instant) {
        loop {
            let Some(dev) = self.dev.as_mut() else {
                return;
            };
            if let Some(done) = dev.done_since {
                if dev.exit_when_done
                    && now.saturating_duration_since(done) > Duration::from_millis(250)
                {
                    self.quit_requested = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    self.dev = None;
                }
                return;
            }
            if now < dev.next_at {
                return;
            }
            let Some(step) = dev.steps.pop_front() else {
                dev.done_since = Some(now);
                continue;
            };
            match step {
                DevStep::Wait(ms) => dev.next_at = now + Duration::from_millis(ms),
                DevStep::Shot(name) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                        name,
                    )));
                    dev.next_at = now + Duration::from_millis(220);
                }
                DevStep::Stay => dev.next_at = now + Duration::from_secs(3600),
                DevStep::Exit => {
                    self.quit_requested = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    self.dev = None;
                    return;
                }
                other => {
                    self.dev_perform(other, ctx, now);
                    if let Some(dev) = self.dev.as_mut() {
                        dev.next_at = now + Duration::from_millis(90);
                    }
                }
            }
        }
    }

    fn dev_perform(&mut self, step: DevStep, ctx: &Context, now: Instant) {
        match step {
            DevStep::Act(name) => {
                let action = match name.as_str() {
                    "measure" => Some(Action::Measure),
                    "capturenow" => Some(Action::CaptureNow),
                    "back" => Some(Action::Back),
                    "history" => Some(Action::ToggleHistory),
                    "how" => Some(Action::ToggleHow),
                    "modes" => Some(Action::ToggleModes),
                    "sound" => Some(Action::ToggleSound),
                    "format" => Some(Action::Format),
                    "white" => Some(Action::SetWhite),
                    "copy" => Some(Action::CopyCurrent),
                    "prev" => Some(Action::HistPrev),
                    "next" => Some(Action::HistNext),
                    "delete" => Some(Action::HistDelete),
                    "retry" => Some(Action::RetryHardware),
                    "cancelreading" => Some(Action::CancelReading),
                    "esc" => Some(if self.view == View::Home {
                        Action::HomeEscape
                    } else {
                        Action::Back
                    }),
                    "auto" => Some(Action::SelectMode(PreferredMode::Auto)),
                    "camera" => Some(Action::SelectMode(PreferredMode::Camera)),
                    "sensor" => Some(Action::SelectMode(PreferredMode::Sensor)),
                    "screen" => Some(Action::SelectMode(PreferredMode::Screen)),
                    "quit" => Some(Action::Quit),
                    "hide" => Some(Action::HomeEscape),
                    "show" => {
                        self.show_window(ctx);
                        None
                    }
                    "hotkey" => {
                        self.show_window(ctx);
                        if self.view != View::Home {
                            self.view = View::Home;
                            self.note = None;
                        }
                        if self.phase == Phase::Idle && self.picker.is_none() {
                            self.start_or_prime_reading(ctx, now);
                        }
                        None
                    }
                    other => {
                        eprintln!("Swatchlight dev: unknown act {other:?}");
                        None
                    }
                };
                if let Some(action) = action {
                    self.apply_action(action, ctx, now);
                }
            }
            DevStep::PickerAt(x, y) => {
                if let Some(p) = self.picker.as_mut() {
                    p.px =
                        (x.clamp(0.0, 1.0) * (p.width.saturating_sub(1)) as f32).round() as usize;
                    p.py =
                        (y.clamp(0.0, 1.0) * (p.height.saturating_sub(1)) as f32).round() as usize;
                    self.dev_virtual_picker = true;
                }
            }
            DevStep::PickerChoose => {
                if let Some(p) = self.picker.as_ref() {
                    let rgb = ui::sample_pixel(&p.rgba, p.width, p.height, p.px, p.py);
                    self.picker = None;
                    self.dev_virtual_picker = false;
                    self.begin_pour_for_screen(rgb, now);
                }
            }
            DevStep::PickerCancel => {
                self.picker = None;
                self.dev_virtual_picker = false;
                self.fade_bg_to(PAGE, 0.2, now);
            }
            _ => {}
        }
    }

    fn save(&self) {
        if let Err(e) = self.state.save() {
            eprintln!("Swatchlight: could not save state: {e}");
        }
    }

    fn camera_status(&self) -> CameraStatus {
        self.camera
            .as_ref()
            .map(|c| c.status())
            .unwrap_or_else(|| CameraStatus::Unavailable("No camera backend is running.".into()))
    }

    fn camera_ready(&self) -> bool {
        self.camera_present || matches!(self.camera_status(), CameraStatus::Ready { .. })
    }

    fn auto_starting(&self) -> bool {
        self.phase == Phase::Warmup
            && self.state.preferred_mode == PreferredMode::Auto
            && self.camera.is_some()
    }

    fn active_backend(&self) -> Backend {
        match self.state.preferred_mode {
            PreferredMode::Camera => Backend::Camera,
            PreferredMode::Sensor => Backend::Sensor,
            PreferredMode::Screen => Backend::Screen,
            PreferredMode::Auto => {
                if self.sensor.is_ready() {
                    Backend::Sensor
                } else if self.camera_ready() {
                    Backend::Camera
                } else {
                    Backend::Screen
                }
            }
        }
    }

    fn backend_ready(&self, b: Backend) -> bool {
        match b {
            Backend::Camera => self.camera_ready(),
            Backend::Sensor => self.sensor.is_ready(),
            Backend::Screen => true,
        }
    }

    fn backend_reason(&self, b: Backend) -> String {
        match b {
            Backend::Camera => match self.camera_status() {
                CameraStatus::Starting => String::new(),
                CameraStatus::Ready { .. } => String::new(),
                CameraStatus::Unavailable(reason) => reason,
            },
            Backend::Sensor => match self.sensor.status() {
                SensorStatus::Ready => String::new(),
                SensorStatus::Unavailable(reason) => reason,
            },
            Backend::Screen => String::new(),
        }
    }

    fn current_bg(&self, now: Instant) -> Color32 {
        if self.bg.dur <= 0.0 {
            return self.bg.to;
        }
        let t = ease(now.saturating_duration_since(self.bg.start).as_secs_f32() / self.bg.dur);
        ui::mix_color(self.bg.from, self.bg.to, t)
    }

    fn fade_bg_to(&mut self, target: Color32, dur: f32, now: Instant) {
        let from = self.current_bg(now);
        self.bg = BgTween {
            from,
            to: target,
            start: now,
            dur,
        };
    }

    fn set_bg_now(&mut self, color: Color32, now: Instant) {
        self.bg = BgTween {
            from: color,
            to: color,
            start: now,
            dur: 0.0,
        };
    }

    fn flash(&mut self, text: impl Into<String>, now: Instant) {
        self.flash = Some(Flash {
            text: text.into(),
            born: now,
            dur: 2.5,
        });
    }

    fn live_status_text(&self) -> String {
        if self.auto_starting() {
            return "checking for a color light sensor and webcam…".into();
        }
        match self.active_backend() {
            Backend::Camera => match self.camera.as_ref().map(|c| c.status()) {
                Some(CameraStatus::Starting) => "webcam  starting…  ·  camera on".into(),
                Some(CameraStatus::Ready { .. }) => {
                    match self.camera.as_ref().and_then(|c| c.latest()) {
                        Some(sample) => format!(
                            "webcam  R {:5.1}  G {:5.1}  B {:5.1}  ·  camera on",
                            sample.rgb_encoded[0] * 255.0,
                            sample.rgb_encoded[1] * 255.0,
                            sample.rgb_encoded[2] * 255.0
                        ),
                        None => "webcam  starting…  ·  camera on".into(),
                    }
                }
                Some(CameraStatus::Unavailable(_)) => "webcam  unavailable".into(),
                None if self.camera_present => "webcam  idle  ·  opens only while measuring".into(),
                None => "webcam  unavailable".into(),
            },
            Backend::Sensor => {
                if let Some(reading) = self.last_sensor {
                    format!(
                        "sensor  X {:5.1}  Y {:5.1}  Z {:5.1}  ·  camera off",
                        reading.xyz[0], reading.xyz[1], reading.xyz[2]
                    )
                } else if self.sensor.is_ready() {
                    "sensor  waiting for a reading…  ·  camera off".into()
                } else {
                    "sensor  no color ambient-light sensor on this PC".into()
                }
            }
            Backend::Screen => "eyedropper  exact sRGB pixels, no camera".into(),
        }
    }

    fn mode_pill_text(&self) -> String {
        if self.phase == Phase::Warmup {
            "STARTING CAMERA…".into()
        } else {
            self.active_backend().pill().into()
        }
    }

    fn sensor_calibrated(&self) -> bool {
        self.state.sensor_ref_xyz.is_some()
    }

    fn camera_calibrated(&self) -> bool {
        self.state.camera_ref_linear.is_some()
    }

    // ---------------------------------------------------------------------
    // State machine
    // ---------------------------------------------------------------------

    fn sync(&mut self, now: Instant) {
        self.sounds.enabled = self.state.sound;
        if self.sensor.is_ready() {
            self.last_sensor = self.sensor.read();
        } else {
            self.last_sensor = None;
        }
        if self.note.as_ref().is_some_and(|n| now >= n.until) {
            self.note = None;
        }
        if self
            .flash
            .as_ref()
            .is_some_and(|f| now.saturating_duration_since(f.born).as_secs_f32() > f.dur)
        {
            self.flash = None;
        }
        if self.pending_calibration && self.view == View::Home && self.phase == Phase::Idle {
            let b = self.active_backend();
            if b == Backend::Screen || !self.backend_ready(b) {
                self.pending_calibration = false;
            }
        }
        // If a webcam disappears or stops returning frames mid-scan, explain it
        // rather than letting the scan quietly time out.
        let camera_scan_interrupted = self
            .scan
            .as_ref()
            .is_some_and(|s| s.kind == ScanKind::Camera)
            && matches!(self.phase, Phase::Hold | Phase::Scan)
            && !self
                .camera
                .as_ref()
                .is_some_and(|c| matches!(c.status(), CameraStatus::Ready { .. }));
        if camera_scan_interrupted {
            let reason = self
                .camera
                .as_ref()
                .map(|c| match c.status() {
                    CameraStatus::Unavailable(r) => r,
                    _ => "The camera stopped returning frames.".into(),
                })
                .unwrap_or_else(|| "The camera closed unexpectedly.".into());
            self.camera = None;
            self.ir_camera = None;
            self.aim = None;
            self.camera_present = false;
            self.camera_problem = Some(reason.clone());
            self.warmup_calibrating = false;
            self.scan = None;
            self.phase = Phase::Idle;
            self.pending_calibration = false;
            self.fade_bg_to(PAGE, 0.3, now);
            self.note = Some(Note {
                title: "The camera stopped".into(),
                sub: format!("{reason} Press Space to try again, or choose another capture mode."),
                until: now + Duration::from_secs(5),
            });
            self.sounds.fail();
        }
    }

    fn advance(&mut self, ctx: &Context, now: Instant) {
        match self.phase {
            Phase::Warmup => self.update_warmup(ctx, now),
            Phase::Aiming => self.update_aiming(ctx, now),
            Phase::Hold => {
                if now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32()
                    >= HOLD_TIME
                {
                    self.phase = Phase::Scan;
                    self.phase_started = now;
                    let latest_seq = self
                        .camera
                        .as_ref()
                        .and_then(|c| c.latest())
                        .map(|s| s.seq)
                        .unwrap_or(0);
                    if let Some(scan) = self.scan.as_mut() {
                        scan.last_seq = latest_seq;
                        scan.last_step = None;
                    }
                }
            }
            Phase::Scan => self.update_scan(now),
            Phase::Pour => {
                if now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32()
                    >= POUR_TIME
                {
                    self.complete_pour(now);
                }
            }
            Phase::Idle => {}
        }
    }

    /// Open the webcam only for a measurement. It stays dark while Idle and is
    /// closed as soon as the scan ends, is cancelled, or the window is hidden.
    fn begin_camera_warmup(&mut self, calibrating: bool, now: Instant) {
        self.camera = None;
        self.camera = Some(CameraHandle::spawn());
        self.ir_camera = Some(IrHandle::spawn());
        self.aim = None;
        self.phase = Phase::Warmup;
        self.phase_started = now;
        self.warmup_calibrating = calibrating;
        self.pending_calibration = false;
        self.note = None;
        self.flash = None;
        self.chip = None;
        self.pending_result = None;
        self.fade_bg_to(PAGE, 0.2, now);
        self.sounds.tick();
    }

    fn update_warmup(&mut self, _ctx: &Context, now: Instant) {
        if now
            .saturating_duration_since(self.phase_started)
            .as_secs_f32()
            > 8.0
        {
            self.fail_warmup("The camera did not start within eight seconds.".into(), now);
            return;
        }
        let status = self.camera.as_ref().map(|c| c.status());
        match status {
            Some(CameraStatus::Starting) => {}
            Some(CameraStatus::Ready { .. }) => {
                self.begin_aiming(now);
            }
            Some(CameraStatus::Unavailable(reason)) => self.fail_warmup(reason, now),
            None => self.fail_warmup("The camera did not open.".into(), now),
        }
    }

    fn begin_aiming(&mut self, now: Instant) {
        let calibrating = self.warmup_calibrating;
        self.warmup_calibrating = false;
        self.phase = Phase::Aiming;
        self.phase_started = now;
        self.scan = None;
        self.note = None;
        self.flash = None;
        self.aim = Some(AimCtx {
            started: now,
            stable_since: None,
            prev_rgb: None,
            prev_ir: None,
            last_rgb_seq: 0,
            last_ir_seq: 0,
            motion_rgb: 0.0,
            motion_ir: 0.0,
            retries: 0,
            calibrating,
            preview: None,
            ir_preview: None,
            ir_available: false,
            after_move: false,
        });
        self.sounds.tick();
    }

    fn update_aiming(&mut self, ctx: &Context, now: Instant) {
        let Some(mut aim) = self.aim.take() else {
            self.phase = Phase::Idle;
            return;
        };
        if now.saturating_duration_since(aim.started).as_secs_f32() > AIM_TIMEOUT {
            self.camera = None;
            self.ir_camera = None;
            self.phase = Phase::Idle;
            self.aim = None;
            self.fade_bg_to(PAGE, 0.3, now);
            self.note = Some(Note {
                title: "The camera went back to sleep".into(),
                sub: "Press Space or Ctrl+Alt+Shift+C when you’re ready to measure again.".into(),
                until: now + Duration::from_secs(5),
            });
            self.sounds.tick();
            return;
        }

        if let Some(sample) = self.camera.as_ref().and_then(|c| c.latest()) {
            if sample.seq > aim.last_rgb_seq {
                aim.last_rgb_seq = sample.seq;
                let thumb = roi_luma_thumb(
                    &sample.preview.rgba,
                    sample.preview.width,
                    sample.preview.height,
                    AIM_GRID,
                );
                let motion = match &aim.prev_rgb {
                    Some(prev) => mean_abs_diff(prev, &thumb),
                    None => 0.0,
                };
                aim.motion_rgb = if aim.prev_rgb.is_some() {
                    aim.motion_rgb * 0.45 + motion * 0.55
                } else {
                    0.0
                };
                aim.prev_rgb = Some(thumb);
                let image = ColorImage::from_rgba_unmultiplied(
                    [sample.preview.width, sample.preview.height],
                    &sample.preview.rgba,
                );
                aim.preview = Some(ctx.load_texture("aim-rgb", image, TextureOptions::LINEAR));
            }
        }
        if let Some(frame) = self.ir_camera.as_ref().and_then(|i| i.latest()) {
            if frame.seq > aim.last_ir_seq {
                aim.last_ir_seq = frame.seq;
                let thumb = ir_luma_thumb(&frame, AIM_GRID);
                let motion = match &aim.prev_ir {
                    Some(prev) => mean_abs_diff(prev, &thumb),
                    None => 0.0,
                };
                aim.motion_ir = if aim.prev_ir.is_some() {
                    aim.motion_ir * 0.45 + motion * 0.55
                } else {
                    0.0
                };
                aim.prev_ir = Some(thumb);
                aim.ir_available = true;
                let mut rgb = Vec::with_capacity((frame.width * frame.height * 3) as usize);
                let span = (frame.max.saturating_sub(frame.min)).max(1) as f32;
                for &v in frame.data.iter() {
                    let g = (((v.saturating_sub(frame.min)) as f32 / span) * 255.0)
                        .clamp(0.0, 255.0) as u8;
                    rgb.extend_from_slice(&[g, g, g]);
                }
                let image =
                    ColorImage::from_rgb([frame.width as usize, frame.height as usize], &rgb);
                aim.ir_preview = Some(ctx.load_texture("aim-ir", image, TextureOptions::LINEAR));
            }
        }
        if let Some(ir) = &self.ir_camera {
            if matches!(ir.status(), IrStatus::Unavailable(_)) {
                aim.ir_available = false;
                aim.prev_ir = None;
            }
        }
        let locked =
            aim.motion_rgb < AIM_RGB_STABLE && (!aim.ir_available || aim.motion_ir < AIM_IR_STABLE);
        if locked {
            let since = *aim.stable_since.get_or_insert(now);
            if now.saturating_duration_since(since).as_secs_f32() >= AIM_DWELL {
                let calibrating = aim.calibrating;
                self.aim = Some(aim);
                self.start_glow_scan(Backend::Camera, calibrating, now);
                return;
            }
        } else {
            aim.stable_since = None;
        }
        self.aim = Some(aim);
    }

    fn start_scan_from_aim(&mut self, now: Instant) {
        if self.phase != Phase::Aiming {
            return;
        }
        let Some(calibrating) = self.aim.as_ref().map(|a| a.calibrating) else {
            return;
        };
        self.start_glow_scan(Backend::Camera, calibrating, now);
    }

    fn fail_warmup(&mut self, reason: String, now: Instant) {
        self.camera = None;
        self.ir_camera = None;
        self.aim = None;
        self.camera_present = false;
        self.camera_problem = Some(reason.clone());
        self.phase = Phase::Idle;
        self.warmup_calibrating = false;
        self.pending_calibration = false;
        self.fade_bg_to(PAGE, 0.3, now);
        self.note = Some(Note {
            title: "Camera glow couldn’t start".into(),
            sub: format!("{reason} Press Space to try again, or choose another capture mode."),
            until: now + Duration::from_secs(6),
        });
        self.sounds.fail();
    }

    fn update_scan(&mut self, now: Instant) {
        let Some(scan) = self.scan.as_ref() else {
            self.phase = Phase::Idle;
            return;
        };
        let e = now
            .saturating_duration_since(self.phase_started)
            .as_secs_f32();
        let (total, steps, tail, kind) = (scan.total, scan.steps, scan.tail, scan.kind);
        if e >= total {
            self.finish_scan(now);
            return;
        }
        let (step, x) = scan_phase_at(e, steps);
        let capture = x >= (steps[step] - tail);
        let prev_step = scan.last_step;
        match kind {
            ScanKind::Camera => {
                if capture {
                    let sample = self.camera.as_ref().and_then(|c| c.latest());
                    if let (Some(sample), Some(scan)) = (sample, self.scan.as_mut()) {
                        if sample.seq > scan.last_seq {
                            scan.last_seq = sample.seq;
                            let lin = [
                                srgb_to_linear(sample.rgb_encoded[0]),
                                srgb_to_linear(sample.rgb_encoded[1]),
                                srgb_to_linear(sample.rgb_encoded[2]),
                            ];
                            scan.data.add(step, lin);
                        }
                    }
                }
            }
            ScanKind::Sensor => {
                if capture {
                    if let Some(reading) = self.sensor.read() {
                        self.last_sensor = Some(reading);
                        if let Some(scan) = self.scan.as_mut() {
                            scan.data.add(step, reading.xyz);
                        }
                    }
                }
            }
        }
        if prev_step != Some(step) {
            if let Some(scan) = self.scan.as_mut() {
                scan.last_step = Some(step);
            }
            if step == 1 {
                self.sounds.tick();
            }
        }
    }

    fn finish_scan(&mut self, now: Instant) {
        let Some(scan) = self.scan.take() else {
            self.phase = Phase::Idle;
            return;
        };
        let calibrating = scan.calibrating;
        let reference_camera = self.state.camera_ref_linear.unwrap_or(DEFAULT_CAMERA_REF);
        let reference_sensor = self.state.sensor_ref_xyz;

        let result: Result<ScanSummary, ScanProblem> = match scan.kind {
            ScanKind::Camera => {
                let ref_lum = 0.2126 * reference_camera[0]
                    + 0.7152 * reference_camera[1]
                    + 0.0722 * reference_camera[2];
                scan.data.finish(ref_lum * 0.07, 0.38)
            }
            ScanKind::Sensor => {
                if calibrating {
                    scan.data.finish(0.005, 0.30)
                } else {
                    let min = reference_sensor.map(|r| r[1] * 0.07).unwrap_or(0.005);
                    scan.data.finish(min, 0.30)
                }
            }
        };

        match result {
            Err(problem) => {
                // A transient movement should not throw the user back to the
                // beginning. Keep the live camera session open, re-arm the
                // targeting ring, and try the scan again automatically.
                if scan.kind == ScanKind::Camera && matches!(problem, ScanProblem::Moved { .. }) {
                    let rgb_seq = self.camera.as_ref().and_then(|c| c.latest()).map(|s| s.seq);
                    let ir_seq = self
                        .ir_camera
                        .as_ref()
                        .and_then(|i| i.latest())
                        .map(|f| f.seq);
                    if let Some(aim) = self.aim.as_mut() {
                        if aim.retries < 2 {
                            aim.retries += 1;
                            aim.after_move = true;
                            aim.stable_since = None;
                            aim.prev_rgb = None;
                            aim.prev_ir = None;
                            aim.motion_rgb = 0.0;
                            aim.motion_ir = 0.0;
                            if let Some(seq) = rgb_seq {
                                aim.last_rgb_seq = seq;
                            }
                            if let Some(seq) = ir_seq {
                                aim.last_ir_seq = seq;
                            }
                            self.phase = Phase::Aiming;
                            self.phase_started = now;
                            self.pending_calibration = false;
                            self.fade_bg_to(PAGE, 0.25, now);
                            self.sounds.tick();
                            return;
                        }
                    }
                }
                self.camera = None;
                self.ir_camera = None;
                self.aim = None;
                self.phase = Phase::Idle;
                self.pending_calibration = false;
                self.fade_bg_to(PAGE, 0.35, now);
                let (title, sub) = match problem {
                    ScanProblem::TooDark => (
                        "Nothing came back",
                        "Press it flat against the top of the screen, right where it glows. Very dark things can’t be read.",
                    ),
                    ScanProblem::Moved { .. } => (
                        "It moved",
                        "Keep it held flat and still against the screen, then press Space to try again.",
                    ),
                    ScanProblem::Incomplete => (
                        "The reading was interrupted",
                        "Keep the object against the top of the screen while the scan runs, then press Space to try again.",
                    ),
                };
                self.note = Some(Note {
                    title: title.into(),
                    sub: sub.into(),
                    until: now + Duration::from_secs(5),
                });
                self.sounds.fail();
            }
            Ok(summary) => {
                // The three phases are in memory now; release both cameras.
                self.camera = None;
                self.ir_camera = None;
                self.aim = None;
                self.last_bounce = Some(LastBounce {
                    kind: scan.kind,
                    bounce: summary.bounce,
                });
                if calibrating {
                    match scan.kind {
                        ScanKind::Camera => {
                            let r = summary.bounce;
                            if r.iter().all(|v| v.is_finite() && *v > 1e-5) {
                                self.state.camera_ref_linear = Some(r);
                            }
                        }
                        ScanKind::Sensor => {
                            if summary.bounce.iter().all(|v| v.is_finite()) {
                                self.state.sensor_ref_xyz = Some(summary.bounce);
                            }
                        }
                    }
                    self.save();
                    self.phase = Phase::Idle;
                    self.pending_calibration = false;
                    self.fade_bg_to(PAGE, 0.35, now);
                    self.note = Some(Note {
                        title: "White is set".into(),
                        sub: "Every color is now measured against it. Hold up anything, then press Space.".into(),
                        until: now + Duration::from_secs(5),
                    });
                    self.sounds.done();
                    return;
                }
                let rgb = match scan.kind {
                    ScanKind::Camera => camera_bounce_to_rgb(summary.bounce, reference_camera),
                    ScanKind::Sensor => match reference_sensor {
                        Some(reference) => xyz_bounce_to_rgb(summary.bounce, reference),
                        None => Rgb::WHITE,
                    },
                };
                let backend = match scan.kind {
                    ScanKind::Camera => Backend::Camera,
                    ScanKind::Sensor => Backend::Sensor,
                };
                self.pour_color = rgb;
                self.pending_result = Some(PendingResult { rgb, backend });
                self.phase = Phase::Pour;
                self.phase_started = now;
                self.chip = None;
                self.note = None;
                self.flash = None;
                self.pending_calibration = false;
                self.sounds.done();
            }
        }
    }

    fn complete_pour(&mut self, now: Instant) {
        let Some(p) = self.pending_result.take() else {
            self.phase = Phase::Idle;
            return;
        };
        let pick = self.state.record_pick(p.rgb.to_array(), p.backend.label());
        self.chip = Some(ChipView { rgb: p.rgb, pick });
        self.set_bg_now(p.rgb.to_color32(), now);
        self.phase = Phase::Idle;
        self.note = None;
        self.pending_calibration = false;
        self.save();
        let formatted = p.rgb.format(self.state.format);
        match platform::set_clipboard_text(&formatted) {
            Ok(()) => self.flash(format!("Copied {formatted}"), now),
            Err(e) => self.flash(format!("Couldn’t copy — {e}"), now),
        }
    }

    fn begin_pour_for_screen(&mut self, rgb: Rgb, now: Instant) {
        self.pour_color = rgb;
        self.pending_result = Some(PendingResult {
            rgb,
            backend: Backend::Screen,
        });
        self.phase = Phase::Pour;
        self.phase_started = now;
        self.chip = None;
        self.note = None;
        self.flash = None;
        self.pending_calibration = false;
        self.view = View::Home;
        self.sounds.tick();
    }

    fn cancel_reading(&mut self, now: Instant) {
        self.scan = None;
        self.pending_result = None;
        self.phase = Phase::Idle;
        self.warmup_calibrating = false;
        self.camera = None;
        self.ir_camera = None;
        self.aim = None;
        self.pending_calibration = false;
        self.fade_bg_to(PAGE, 0.30, now);
        self.flash("Reading cancelled", now);
        self.sounds.tick();
    }

    fn start_glow_scan(&mut self, backend: Backend, calibrating: bool, now: Instant) {
        let Some(kind) = backend.kind() else {
            return;
        };
        if !self.backend_ready(backend) {
            let reason = self.backend_reason(backend);
            self.flash(reason, now);
            self.sounds.fail();
            return;
        }
        let (steps, tail) = match kind {
            ScanKind::Camera => (CAMERA_STEPS, CAMERA_TAIL),
            ScanKind::Sensor => (SENSOR_STEPS, SENSOR_TAIL),
        };
        let total = steps.iter().sum::<f32>();
        self.scan = Some(ScanCtx {
            kind,
            data: ScanData::new(kind),
            steps,
            tail,
            total,
            last_seq: 0,
            last_step: None,
            calibrating,
        });
        self.phase = Phase::Hold;
        self.phase_started = now;
        self.pending_calibration = false;
        self.note = None;
        self.flash = None;
        self.chip = None;
        self.pending_result = None;
        self.fade_bg_to(PAGE, 0.2, now);
        self.sounds.tick();
    }

    fn start_or_prime_reading(&mut self, ctx: &Context, now: Instant) {
        if self.view != View::Home || self.phase != Phase::Idle || self.picker.is_some() {
            return;
        }
        if self.auto_starting() {
            self.flash("Getting the webcam ready — one moment.", now);
            return;
        }
        let backend = self.active_backend();
        if !self.backend_ready(backend) {
            let reason = self.backend_reason(backend);
            self.flash(reason, now);
            self.sounds.fail();
            return;
        }
        match backend {
            Backend::Screen => {
                self.pending_calibration = false;
                self.begin_screen_picker(ctx, now);
            }
            Backend::Sensor if !self.sensor_calibrated() => {
                // The prompt on screen already asks for something white, so
                // Space can start the calibration scan directly.
                self.start_glow_scan(Backend::Sensor, true, now);
            }
            Backend::Camera => {
                self.begin_camera_warmup(self.pending_calibration, now);
            }
            Backend::Sensor => {
                self.start_glow_scan(backend, self.pending_calibration, now);
            }
        }
    }

    fn set_white(&mut self, now: Instant) {
        if self.view != View::Home || self.phase != Phase::Idle || self.picker.is_some() {
            return;
        }
        if self.auto_starting() {
            self.flash("Getting the webcam ready — one moment.", now);
            return;
        }
        let backend = self.active_backend();
        if backend == Backend::Screen {
            self.flash(
                "White calibration is for glow modes. Screen eyedropper reads pixels directly.",
                now,
            );
            self.sounds.tick();
            return;
        }
        if !self.backend_ready(backend) {
            let reason = self.backend_reason(backend);
            self.flash(reason, now);
            self.sounds.fail();
            return;
        }
        if self.pending_calibration {
            self.pending_calibration = false;
            self.flash("Calibration cancelled", now);
            return;
        }
        self.pending_calibration = true;
        self.note = None;
        self.flash = None;
        self.chip = None;
        self.fade_bg_to(PAGE, 0.32, now);
        self.sounds.tick();
    }

    fn copy_current(&mut self, ctx: &Context, now: Instant) {
        let Some(chip) = &self.chip else {
            self.start_or_prime_reading(ctx, now);
            return;
        };
        let text = chip.rgb.format(self.state.format);
        match platform::set_clipboard_text(&text) {
            Ok(()) => {
                self.flash(format!("Copied {text}"), now);
                self.sounds.tick();
            }
            Err(e) => self.flash(format!("Couldn’t copy — {e}"), now),
        }
    }

    fn cycle_format(&mut self, now: Instant) {
        self.state.format = self.state.format.next();
        let view = self.view;
        let target: Option<Rgb> = if view == View::History {
            self.state
                .picks
                .get(self.hist_sel)
                .map(|p| Rgb::from_array(p.rgb))
        } else {
            self.chip.as_ref().map(|c| c.rgb)
        };
        match target {
            Some(rgb) => {
                let text = rgb.format(self.state.format);
                match platform::set_clipboard_text(&text) {
                    Ok(()) => self.flash(format!("Copied {text}"), now),
                    Err(e) => self.flash(format!("Couldn’t copy — {e}"), now),
                }
            }
            None => self.flash(format!("Color format: {}", self.state.format.name()), now),
        }
        self.sounds.tick();
        self.save();
    }

    fn toggle_sound(&mut self, now: Instant) {
        self.state.sound = !self.state.sound;
        self.sounds.enabled = self.state.sound;
        if self.state.sound {
            self.sounds.tick();
        }
        self.flash(
            if self.state.sound {
                "Sound on"
            } else {
                "Sound off"
            },
            now,
        );
        self.save();
    }

    fn open_history(&mut self, _now: Instant) {
        if self.phase != Phase::Idle || self.picker.is_some() {
            return;
        }
        self.hist_sel = self.state.picks.len().saturating_sub(1);
        self.view = View::History;
        self.sounds.tick();
    }

    fn close_overlay(&mut self, now: Instant) {
        if self.chip.is_none() {
            self.fade_bg_to(PAGE, 0.25, now);
        }
        self.view = View::Home;
        self.sounds.tick();
    }

    fn select_mode(&mut self, mode: PreferredMode, now: Instant) {
        self.state.preferred_mode = mode;
        self.sync_camera_for_mode();
        self.pending_calibration = false;
        self.view = View::Home;
        self.note = None;
        let text = if mode == PreferredMode::Auto {
            if self.auto_starting() {
                "Auto capture — checking the webcam…".to_string()
            } else {
                format!("Auto capture — using {}", self.active_backend().label())
            }
        } else {
            format!("Capture mode: {}", Backend::label_of_mode(mode))
        };
        self.flash(text, now);
        self.sounds.tick();
        self.save();
    }

    fn retry_hardware(&mut self, now: Instant) {
        self.sensor = LightSensorBackend::probe();
        self.camera = None;
        self.sync_camera_for_mode();
        self.pending_calibration = false;
        self.flash("Checking this PC’s camera and light sensor again…", now);
        self.sounds.tick();
    }

    fn history_click_copy(&mut self, now: Instant) {
        let Some(p) = self.state.picks.get(self.hist_sel).cloned() else {
            return;
        };
        let text = Rgb::from_array(p.rgb).format(self.state.format);
        match platform::set_clipboard_text(&text) {
            Ok(()) => self.flash(format!("Copied {text}"), now),
            Err(e) => self.flash(format!("Couldn’t copy — {e}"), now),
        }
        self.sounds.tick();
    }

    fn history_delete(&mut self, now: Instant) {
        if self.state.picks.is_empty() {
            return;
        }
        let idx = self.hist_sel.min(self.state.picks.len() - 1);
        let removed = self.state.picks.remove(idx);
        if self.chip.as_ref().is_some_and(|c| c.pick.id == removed.id) {
            self.chip = None;
            self.fade_bg_to(PAGE, 0.25, now);
        }
        self.hist_sel = self.hist_sel.min(self.state.picks.len().saturating_sub(1));
        self.flash(format!("Removed #{:04}", removed.id), now);
        self.sounds.tick();
        self.save();
    }

    fn history_move(&mut self, delta: i32, _now: Instant) {
        let count = self.state.picks.len();
        if count == 0 {
            return;
        }
        let deck = deck_n_for_width(self.screen_width);
        let start = count.saturating_sub(deck);
        let mut idx = self.hist_sel.clamp(start, count - 1) as i32;
        idx = (idx + delta).clamp(start as i32, count as i32 - 1);
        if idx as usize != self.hist_sel {
            self.hist_sel = idx as usize;
            self.sounds.tick();
        }
    }

    fn apply_action(&mut self, action: Action, ctx: &Context, now: Instant) {
        match action {
            Action::HomeEscape => {
                if self.pending_calibration {
                    self.pending_calibration = false;
                    self.flash("Calibration cancelled", now);
                } else {
                    // Esc hides to the tray so the global shortcut keeps working.
                    // Ctrl+Q or the tray menu really quits.
                    self.hide_to_tray(ctx, now);
                }
            }
            Action::Quit => {
                self.quit_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::Measure => self.start_or_prime_reading(ctx, now),
            Action::CaptureNow => self.start_scan_from_aim(now),
            Action::CancelReading => self.cancel_reading(now),
            Action::ToggleHistory => {
                if self.view == View::History {
                    self.close_overlay(now);
                } else if self.phase == Phase::Idle && self.picker.is_none() {
                    self.open_history(now);
                }
            }
            Action::ToggleHow => {
                if self.phase != Phase::Idle || self.picker.is_some() {
                    return;
                }
                if self.view == View::How {
                    self.close_overlay(now);
                } else {
                    if self.chip.is_none() {
                        self.fade_bg_to(PAGE, 0.25, now);
                    }
                    self.view = View::How;
                    self.sounds.tick();
                }
            }
            Action::ToggleModes => {
                if self.phase != Phase::Idle || self.picker.is_some() {
                    return;
                }
                if self.view == View::Modes {
                    self.close_overlay(now);
                } else {
                    self.view = View::Modes;
                    self.sounds.tick();
                }
            }
            Action::ToggleSound => self.toggle_sound(now),
            Action::Format => self.cycle_format(now),
            Action::SetWhite => self.set_white(now),
            Action::CopyCurrent => self.copy_current(ctx, now),
            Action::Back => self.close_overlay(now),
            Action::HistPrev => self.history_move(-1, now),
            Action::HistNext => self.history_move(1, now),
            Action::HistCopy => self.history_click_copy(now),
            Action::HistDelete => self.history_delete(now),
            Action::RetryHardware => self.retry_hardware(now),
            Action::SelectMode(mode) => self.select_mode(mode, now),
        }
    }

    // ---------------------------------------------------------------------
    // Keyboard
    // ---------------------------------------------------------------------

    fn collect_home_keys(&mut self, ctx: &Context, _now: Instant, actions: &mut Vec<Action>) {
        let (plain, esc, space, enter, d, h, qmark, m, w, c, tab) = ctx.input(|i| {
            let plain = !(i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command);
            (
                plain,
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Space),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::D),
                i.key_pressed(Key::H),
                i.key_pressed(Key::Questionmark),
                i.key_pressed(Key::M),
                i.key_pressed(Key::W),
                i.key_pressed(Key::C),
                i.key_pressed(Key::Tab),
            )
        });
        if !plain {
            return;
        }
        match self.phase {
            Phase::Warmup | Phase::Hold | Phase::Scan => {
                if esc {
                    actions.push(Action::CancelReading);
                }
                return;
            }
            Phase::Aiming => {
                if esc {
                    actions.push(Action::CancelReading);
                } else if space || enter {
                    actions.push(Action::CaptureNow);
                }
                return;
            }
            Phase::Pour => return,
            Phase::Idle => {}
        }
        if esc {
            actions.push(Action::HomeEscape);
        }
        if space || (enter && self.chip.is_none()) {
            actions.push(Action::Measure);
        }
        if enter && self.chip.is_some() {
            actions.push(Action::CopyCurrent);
        }
        if d {
            actions.push(Action::ToggleHistory);
        }
        if h || qmark {
            actions.push(Action::ToggleHow);
        }
        if tab {
            actions.push(Action::ToggleModes);
        }
        if m {
            actions.push(Action::ToggleSound);
        }
        if w {
            actions.push(Action::SetWhite);
        }
        if c {
            actions.push(Action::Format);
        }
    }

    fn collect_history_keys(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let (plain, esc, left, right, enter, del, backspace, c, f, m) = ctx.input(|i| {
            let plain = !(i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command);
            (
                plain,
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Delete),
                i.key_pressed(Key::Backspace),
                i.key_pressed(Key::C),
                i.key_pressed(Key::F),
                i.key_pressed(Key::M),
            )
        });
        if !plain {
            return;
        }
        if esc {
            actions.push(Action::Back);
        } else if left {
            actions.push(Action::HistPrev);
        } else if right {
            actions.push(Action::HistNext);
        } else if enter {
            actions.push(Action::HistCopy);
        } else if del || backspace {
            actions.push(Action::HistDelete);
        } else if c || f {
            actions.push(Action::Format);
        } else if m {
            actions.push(Action::ToggleSound);
        }
    }

    fn collect_how_keys(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let plain = ctx.input(|i| {
            !(i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command)
                && (i.key_pressed(Key::Escape)
                    || i.key_pressed(Key::H)
                    || i.key_pressed(Key::Questionmark))
        });
        if plain {
            actions.push(Action::Back);
        }
    }

    fn collect_modes_keys(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let (plain, esc, one, two, three, four, r, d, h) = ctx.input(|i| {
            let plain = !(i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command);
            (
                plain,
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Num1),
                i.key_pressed(Key::Num2),
                i.key_pressed(Key::Num3),
                i.key_pressed(Key::Num4),
                i.key_pressed(Key::R),
                i.key_pressed(Key::D),
                i.key_pressed(Key::H),
            )
        });
        if !plain {
            return;
        }
        if esc || d || h {
            actions.push(Action::Back);
        } else if one {
            actions.push(Action::SelectMode(PreferredMode::Auto));
        } else if two {
            actions.push(Action::SelectMode(PreferredMode::Camera));
        } else if three {
            actions.push(Action::SelectMode(PreferredMode::Sensor));
        } else if four {
            actions.push(Action::SelectMode(PreferredMode::Screen));
        } else if r {
            actions.push(Action::RetryHardware);
        }
    }

    // ---------------------------------------------------------------------
    // Shared UI
    // ---------------------------------------------------------------------

    fn draw_brand(&self, painter: &Painter, rect: Rect, ink: Color32) {
        let x = margin_x(rect.width());
        let y = rect.bottom() - 31.0;
        painter.circle_filled(Pos2::new(x + 6.0, y), 5.0, ui::rgba(ink, 0.95));
        for (dx, dy) in [(0.0, -10.0), (0.0, 10.0), (-10.0, 0.0), (10.0, 0.0)] {
            painter.line_segment(
                [
                    Pos2::new(x + 6.0 + dx * 0.72, y + dy * 0.72),
                    Pos2::new(x + 6.0 + dx, y + dy),
                ],
                Stroke::new(1.7_f32, ui::rgba(ink, 0.9)),
            );
        }
        ui::draw_text(
            painter,
            Pos2::new(x + 24.0, y - 1.0),
            Align2::LEFT_CENTER,
            "swatchlight",
            18.0,
            Weight::SemiBold,
            ui::rgba(ink, 0.94),
        );
    }

    fn draw_live_line(&self, painter: &Painter, rect: Rect, ink: Color32) {
        if rect.width() < 1050.0 {
            return;
        }
        let text = self.live_status_text();
        ui::draw_text(
            painter,
            Pos2::new(rect.right() - margin_x(rect.width()), rect.bottom() - 58.0),
            Align2::RIGHT_CENTER,
            &text,
            10.5,
            Weight::Mono,
            ui::rgba(ink, 0.54),
        );
    }

    fn draw_top_pill(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        rect: Rect,
        ink: Color32,
        actions: &mut Vec<Action>,
    ) {
        let label = self.mode_pill_text();
        let tw = ui::text_width(painter, &label, 11.0, Weight::SemiBold);
        let w = tw + 56.0;
        let h = 32.0;
        let top_right = Pos2::new(rect.right() - margin_x(rect.width()), rect.top() + 28.0);
        let pill_rect =
            Rect::from_min_size(Pos2::new(top_right.x - w, top_right.y), Vec2::new(w, h));
        let resp = ui
            .interact(pill_rect, ui.id().with("mode_pill"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let bg = ui::rgba(ink, if resp.hovered() { 0.14 } else { 0.075 });
        painter.rect_filled(pill_rect, 16.0, bg);
        painter.rect_stroke(
            pill_rect,
            16.0,
            Stroke::new(1.0_f32, ui::rgba(ink, 0.08)),
            StrokeKind::Inside,
        );
        painter.circle_filled(
            Pos2::new(pill_rect.left() + 18.0, pill_rect.center().y),
            3.2,
            ui::rgba(ink, 0.82),
        );
        ui::draw_text(
            painter,
            Pos2::new(pill_rect.left() + 29.0, pill_rect.center().y),
            Align2::LEFT_CENTER,
            &label,
            11.0,
            Weight::SemiBold,
            ui::rgba(ink, 0.82),
        );
        if resp.clicked() {
            actions.push(Action::ToggleModes);
        }
    }

    fn draw_flash(&self, painter: &Painter, rect: Rect, now: Instant, ink: Color32, center_y: f32) {
        let Some(flash) = &self.flash else {
            return;
        };
        let age = now.saturating_duration_since(flash.born).as_secs_f32();
        if age > flash.dur {
            return;
        }
        let a = (age / 0.16)
            .clamp(0.0, 1.0)
            .min(((flash.dur - age) / 0.55).clamp(0.0, 1.0));
        if a <= 0.0 {
            return;
        }
        let tw = ui::text_width(painter, &flash.text, 13.5, Weight::SemiBold);
        let pw = (tw + 36.0).min(rect.width() - 36.0);
        let ph = 32.0;
        let center = Pos2::new(rect.center().x, center_y);
        let r = Rect::from_center_size(center, Vec2::new(pw, ph));
        let bg = ui::rgba(ink, (if ink.r() > 140 { 0.16 } else { 0.075 }) * a);
        painter.rect_filled(r, 16.0, bg);
        painter.rect_stroke(
            r,
            16.0,
            Stroke::new(1.0_f32, ui::rgba(ink, 0.15 * a)),
            StrokeKind::Inside,
        );
        ui::draw_text(
            painter,
            center,
            Align2::CENTER_CENTER,
            &flash.text,
            13.5,
            Weight::SemiBold,
            ui::rgba(ink, 0.92 * a),
        );
    }

    /// Draw a row of keyboard hints. Returns whatever a click asked for.
    fn draw_hints(
        &self,
        ui: &Ui,
        painter: &Painter,
        rect: Rect,
        ink: Color32,
        mut hints: Vec<Hint>,
        center_y: f32,
    ) -> Option<Action> {
        let margin = margin_x(rect.width());
        let brand_room = 138.0;
        let widths_for = |hints: &Vec<Hint>| -> Vec<f32> {
            hints
                .iter()
                .map(|h| {
                    ui::text_width(painter, h.key, 11.0, Weight::MonoBold)
                        + 8.0
                        + ui::text_width(painter, &h.label, 13.0, Weight::Regular)
                })
                .collect()
        };
        let mut widths = widths_for(&hints);
        let gap = 20.0;
        let left_bound = margin + brand_room + 16.0;
        let right_bound = rect.right() - margin;
        let available = (right_bound - left_bound).max(100.0);
        loop {
            let total: f32 =
                widths.iter().sum::<f32>() + gap * (hints.len().saturating_sub(1)) as f32;
            if total <= available || hints.len() <= 2 {
                break;
            }
            let Some(pos) = hints.iter().rposition(|h| h.optional) else {
                break;
            };
            hints.remove(pos);
            widths.remove(pos);
        }
        let total: f32 = widths.iter().sum::<f32>() + gap * (hints.len().saturating_sub(1)) as f32;
        let half = total / 2.0;
        let min_center = left_bound + half;
        let max_center = (right_bound - half).max(min_center);
        let center_x = rect.center().x.clamp(min_center, max_center);
        let mut x = center_x - total / 2.0;
        let mut clicked = None;
        for (i, hint) in hints.iter().enumerate() {
            let kw = ui::text_width(painter, hint.key, 11.0, Weight::MonoBold);
            let hrect = Rect::from_min_size(
                Pos2::new(x - 4.0, center_y - 15.0),
                Vec2::new(widths[i] + 8.0, 30.0),
            );
            let mut hovered = false;
            if let Some(action) = hint.action {
                let resp = ui
                    .interact(
                        hrect,
                        Id::new(("hint", hint.key, &hint.label)),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                hovered = resp.hovered();
                if resp.clicked() {
                    clicked = Some(action);
                }
            }
            let boost = if hovered { 0.22 } else { 0.0 };
            ui::draw_text(
                painter,
                Pos2::new(x, center_y),
                Align2::LEFT_CENTER,
                hint.key,
                11.0,
                Weight::MonoBold,
                ui::rgba(ink, 0.72 + boost),
            );
            ui::draw_text(
                painter,
                Pos2::new(x + kw + 8.0, center_y),
                Align2::LEFT_CENTER,
                &hint.label,
                13.0,
                Weight::Regular,
                ui::rgba(ink, 0.64 + boost),
            );
            x += widths[i] + gap;
        }
        clicked
    }

    fn draw_home_hints(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        rect: Rect,
        ink: Color32,
        actions: &mut Vec<Action>,
    ) {
        let space_label = if self.chip.is_some() {
            "Next color"
        } else if self.pending_calibration
            || (self.active_backend() == Backend::Sensor && !self.sensor_calibrated())
        {
            "Calibrate"
        } else if self.active_backend() == Backend::Screen {
            "Pick a color"
        } else {
            "Measure"
        };
        let esc_label = if self.pending_calibration {
            "Cancel"
        } else {
            "Hide"
        };
        let hints = vec![
            Hint::new("ESC", esc_label, Some(Action::HomeEscape), false),
            Hint::new("SPACE", space_label, Some(Action::Measure), false),
            Hint::new("D", "Colors", Some(Action::ToggleHistory), false),
            Hint::new("?", "How it works", Some(Action::ToggleHow), true),
            Hint::new("TAB", "Capture mode", Some(Action::ToggleModes), false),
            Hint::new(
                "M",
                if self.state.sound {
                    "Sound on"
                } else {
                    "Sound off"
                },
                Some(Action::ToggleSound),
                true,
            ),
            Hint::new("W", "Set white", Some(Action::SetWhite), true),
            Hint::new(
                "C",
                format!("Format: {}", self.state.format.name()),
                Some(Action::Format),
                true,
            ),
            Hint::new("CTRL+Q", "Quit", Some(Action::Quit), true),
        ];
        if let Some(a) = self.draw_hints(ui, painter, rect, ink, hints, rect.bottom() - 31.0) {
            actions.push(a);
        }
    }

    fn action_button(
        ui: &Ui,
        painter: &Painter,
        center: Pos2,
        label: &str,
        key: Option<&str>,
        filled: bool,
        ink: Color32,
        id_salt: &str,
    ) -> bool {
        let lw = ui::text_width(painter, label, 14.5, Weight::SemiBold);
        let kw = key
            .map(|k| ui::text_width(painter, k, 11.0, Weight::MonoBold) + 12.0)
            .unwrap_or(0.0);
        let w = lw + kw + 42.0;
        let h = 42.0;
        let rect = Rect::from_center_size(center, Vec2::new(w, h));
        let resp = ui
            .interact(rect, ui.id().with(("button", id_salt)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if filled {
            let bg = if resp.hovered() {
                ui::mix_color(ink, Color32::WHITE, 0.12)
            } else {
                ink
            };
            painter.rect_filled(rect, h / 2.0, bg);
            let fg = if ink.r() < 130 {
                Color32::from_rgb(250, 250, 248)
            } else {
                INK
            };
            let label_x = rect.center().x - (lw + kw) / 2.0;
            ui::draw_text(
                painter,
                Pos2::new(label_x, center.y),
                Align2::LEFT_CENTER,
                label,
                14.5,
                Weight::SemiBold,
                fg,
            );
            if let Some(k) = key {
                ui::draw_text(
                    painter,
                    Pos2::new(label_x + lw + 12.0, center.y),
                    Align2::LEFT_CENTER,
                    k,
                    11.0,
                    Weight::MonoBold,
                    ui::rgba(fg, 0.62),
                );
            }
        } else {
            let bg = if resp.hovered() {
                ui::rgba(ink, 0.09)
            } else {
                ui::rgba(ink, 0.025)
            };
            painter.rect_filled(rect, h / 2.0, bg);
            painter.rect_stroke(
                rect,
                h / 2.0,
                Stroke::new(1.0_f32, ui::rgba(ink, 0.18)),
                StrokeKind::Inside,
            );
            let label_x = rect.center().x - (lw + kw) / 2.0;
            ui::draw_text(
                painter,
                Pos2::new(label_x, center.y),
                Align2::LEFT_CENTER,
                label,
                14.5,
                Weight::Medium,
                ink,
            );
            if let Some(k) = key {
                ui::draw_text(
                    painter,
                    Pos2::new(label_x + lw + 12.0, center.y),
                    Align2::LEFT_CENTER,
                    k,
                    11.0,
                    Weight::MonoBold,
                    ui::rgba(ink, 0.55),
                );
            }
        }
        resp.clicked()
    }

    fn draw_up_arrow(painter: &Painter, x: f32, tip_y: f32, ink: Color32) {
        let stroke = Stroke::new(2.0_f32, ui::rgba(ink, 0.58));
        painter.line_segment([Pos2::new(x, tip_y), Pos2::new(x, tip_y + 25.0)], stroke);
        painter.line_segment(
            [Pos2::new(x, tip_y), Pos2::new(x - 8.0, tip_y + 9.0)],
            stroke,
        );
        painter.line_segment(
            [Pos2::new(x, tip_y), Pos2::new(x + 8.0, tip_y + 9.0)],
            stroke,
        );
    }

    // ---------------------------------------------------------------------
    // Home
    // ---------------------------------------------------------------------

    fn ui_home(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        rect: Rect,
        _ctx: &Context,
        now: Instant,
        actions: &mut Vec<Action>,
    ) {
        let w = rect.width();
        let h = rect.height();
        let cx = rect.center().x;
        let prompt_y = h * 0.56;
        let active_y = h * 0.37;
        let background_ink;
        let mut scan_step = None;

        match self.phase {
            Phase::Idle => {
                let bg = self.current_bg(now);
                painter.rect_filled(rect, 0.0, bg);
                if self.chip.is_none() {
                    let t = self.started.elapsed().as_secs_f32();
                    let breath = 0.5 + 0.5 * (t * 1.25).sin();
                    let halo_r = 232.0 + 10.0 * breath;
                    let cy = -0.10 * halo_r;
                    // Soft, wide lamp above the prompt; the second layer gives
                    // the core a little more presence on dim displays.
                    ui::paint_glow(
                        painter,
                        &self.glow_tex,
                        Pos2::new(cx, cy),
                        halo_r,
                        0.88 + 0.05 * breath,
                        WARM,
                    );
                    ui::paint_glow(
                        painter,
                        &self.glow_tex,
                        Pos2::new(cx, cy + 14.0),
                        halo_r * 0.55,
                        0.27 + 0.03 * breath,
                        WARM,
                    );
                }
                background_ink = match &self.chip {
                    Some(chip) => ink_for(chip.rgb).to_color32(),
                    None => INK,
                };
            }
            Phase::Warmup | Phase::Aiming | Phase::Hold => {
                painter.rect_filled(rect, 0.0, Color32::WHITE);
                background_ink = INK;
            }
            Phase::Scan => {
                let (step, _) = self.current_scan_phase(now).unwrap_or((0, 0.0));
                scan_step = Some(step);
                let bg = if step == 1 {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                };
                painter.rect_filled(rect, 0.0, bg);
                background_ink = if step == 1 { OFFWHITE } else { INK };
            }
            Phase::Pour => {
                painter.rect_filled(rect, 0.0, Color32::WHITE);
                let q = (now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32()
                    / POUR_TIME)
                    .clamp(0.0, 1.0);
                ui::paint_pour(painter, rect, self.pour_color.to_color32(), q);
                background_ink = INK;
            }
        }

        // Chrome (brand, mode pill, hints) is hidden while the lamp is busy,
        // leaving the lower half calm for the progress copy.
        if self.phase == Phase::Idle {
            self.draw_top_pill(ui, painter, rect, background_ink, actions);
            self.draw_brand(painter, rect, background_ink);
            self.draw_live_line(painter, rect, background_ink);
            self.draw_home_hints(ui, painter, rect, background_ink, actions);
        }

        let ink = background_ink;
        let glow_mode = self.active_backend() != Backend::Screen;

        match self.phase {
            Phase::Idle => {
                if self.auto_starting() && self.chip.is_none() && !self.pending_calibration {
                    let title = "Getting things ready";
                    let sub = "Swatchlight is looking for a color light sensor and a webcam.\nThis takes a moment on the first launch.";
                    self.draw_prompt_text(painter, rect, prompt_y, title, sub, ink);
                } else if let Some(note) = &self.note {
                    let title = note.title.clone();
                    let sub = note.sub.clone();
                    self.draw_prompt_text(painter, rect, prompt_y, &title, &sub, ink);
                } else if let Some(chip) = self.chip.clone() {
                    self.draw_result(painter, rect, &chip);
                } else if self.pending_calibration {
                    if glow_mode {
                        Self::draw_up_arrow(painter, cx, prompt_y - 92.0, ink);
                    }
                    let title = "Hold something white against the top of the screen";
                    let sub = "Paper, a white shirt, a napkin. Every color is then measured against it.\nPress Space to start the calibration.";
                    self.draw_prompt_text(painter, rect, prompt_y, title, sub, ink);
                    if Self::action_button(
                        ui,
                        painter,
                        Pos2::new(cx, prompt_y + 149.0),
                        "Calibrate white",
                        Some("SPACE"),
                        true,
                        ink,
                        "calibrate_pending",
                    ) {
                        actions.push(Action::Measure);
                    }
                } else if !self.backend_ready(self.active_backend()) {
                    let b = self.active_backend();
                    let title = match b {
                        Backend::Camera => {
                            if matches!(self.camera_status(), CameraStatus::Starting) {
                                "Starting your webcam…"
                            } else {
                                "Camera glow isn’t available"
                            }
                        }
                        Backend::Sensor => "The light sensor isn’t available",
                        Backend::Screen => "Screen eyedropper",
                    };
                    let reason = self.backend_reason(b);
                    let paragraph = if reason.is_empty() {
                        "This should only take a moment.".to_string()
                    } else {
                        format!("{reason}\n\nChoose another capture mode if this PC doesn’t have the hardware.")
                    };
                    let title_size = fit_size(
                        painter,
                        title,
                        25.0,
                        19.0,
                        w - 2.0 * margin_x(w),
                        Weight::SemiBold,
                    );
                    ui::draw_text(
                        painter,
                        Pos2::new(cx, prompt_y),
                        Align2::CENTER_CENTER,
                        title,
                        title_size,
                        Weight::SemiBold,
                        ink,
                    );
                    ui::paragraph(
                        painter,
                        Pos2::new(cx, prompt_y + 82.0),
                        &paragraph,
                        14.5,
                        Weight::Regular,
                        ui::rgba(ink, 0.64),
                        (w - 2.0 * margin_x(w)).min(650.0),
                    );
                    if Self::action_button(
                        ui,
                        painter,
                        Pos2::new(cx, prompt_y + 186.0),
                        "Choose a capture mode",
                        Some("TAB"),
                        true,
                        ink,
                        "choose_mode",
                    ) {
                        actions.push(Action::ToggleModes);
                    }
                } else {
                    let backend = self.active_backend();
                    let (title, sub, label) = self.idle_prompt_for(backend);
                    if glow_mode {
                        Self::draw_up_arrow(painter, cx, prompt_y - 92.0, ink);
                    }
                    self.draw_prompt_text(painter, rect, prompt_y, title, sub, ink);
                    if Self::action_button(
                        ui,
                        painter,
                        Pos2::new(cx, prompt_y + 149.0),
                        label,
                        Some("SPACE"),
                        true,
                        ink,
                        "measure_now",
                    ) {
                        actions.push(Action::Measure);
                    }
                }
                self.draw_flash(painter, rect, now, ink, 92.0);
            }
            Phase::Warmup => {
                let age = now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32();
                ui::draw_text(
                    painter,
                    Pos2::new(cx, active_y),
                    Align2::CENTER_CENTER,
                    "Starting the camera…",
                    25.0,
                    Weight::SemiBold,
                    INK,
                );
                ui::paragraph(
                    painter,
                    Pos2::new(cx, active_y + 54.0),
                    "Opening the webcam for this measurement only.",
                    14.5,
                    Weight::Regular,
                    ui::rgba(INK, 0.64),
                    (w - 2.0 * margin_x(w)).min(680.0),
                );
                self.draw_aim_viewfinder(painter, rect, active_y, None, None, age * 1.4, true);
                self.draw_aim_hints(painter, rect, "ESC  Cancel");
            }
            Phase::Aiming => {
                let (progress, title, sub) = match self.aim.as_ref() {
                    Some(aim) => {
                        let progress = aim
                            .stable_since
                            .map(|s| now.saturating_duration_since(s).as_secs_f32() / AIM_DWELL)
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0);
                        let title = if aim.after_move {
                            "Almost — hold still"
                        } else if aim.calibrating {
                            "Hold plain white paper in the target"
                        } else if aim.stable_since.is_some() {
                            "Hold still — locking on"
                        } else if aim.motion_rgb > 0.55 || aim.motion_ir > 0.9 {
                            "Keep it steady in the target"
                        } else {
                            "Line it up in the target"
                        };
                        let sub = if aim.calibrating {
                            "This teaches Swatchlight this PC’s white. Keep it flat and steady — the ring fills when you’re locked on."
                        } else {
                            "Hold it flat where it glows. The scan starts when the ring fills — or press Space now."
                        };
                        (progress, title, sub)
                    }
                    None => (
                        0.0,
                        "Line it up in the target",
                        "Hold it flat where it glows.",
                    ),
                };
                ui::draw_text(
                    painter,
                    Pos2::new(cx, active_y),
                    Align2::CENTER_CENTER,
                    title,
                    25.0,
                    Weight::SemiBold,
                    INK,
                );
                ui::paragraph(
                    painter,
                    Pos2::new(cx, active_y + 54.0),
                    sub,
                    14.5,
                    Weight::Regular,
                    ui::rgba(INK, 0.64),
                    (w - 2.0 * margin_x(w)).min(680.0),
                );
                let pulse = now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32();
                self.draw_aim_viewfinder(
                    painter,
                    rect,
                    active_y,
                    self.aim.as_ref(),
                    Some(progress),
                    pulse,
                    false,
                );
                self.draw_aim_hints(painter, rect, "SPACE  Capture now   ·   ESC  Cancel");
            }
            Phase::Hold => {
                let age = now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32();
                let title = if self.scan.as_ref().is_some_and(|s| s.calibrating) {
                    "Hold the white thing still"
                } else {
                    "Hold still"
                };
                ui::draw_text(
                    painter,
                    Pos2::new(cx, active_y),
                    Align2::CENTER_CENTER,
                    title,
                    25.0,
                    Weight::SemiBold,
                    INK,
                );
                ui::paragraph(
                    painter,
                    Pos2::new(cx, active_y + 54.0),
                    "The ring is full — reading in a moment.",
                    14.5,
                    Weight::Regular,
                    ui::rgba(INK, 0.64),
                    (w - 2.0 * margin_x(w)).min(680.0),
                );
                let _ = age;
                self.draw_aim_viewfinder(
                    painter,
                    rect,
                    active_y,
                    self.aim.as_ref(),
                    Some(1.0),
                    age,
                    false,
                );
                self.draw_aim_hints(painter, rect, "ESC  Cancel");
            }
            Phase::Scan => {
                let step = scan_step.unwrap_or(0);
                let e = now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32();
                let total = self.scan.as_ref().map(|s| s.total).unwrap_or(1.95);
                let progress = ((HOLD_TIME + e) / (HOLD_TIME + total)).clamp(0.0, 1.0);
                let calibrating = self.scan.as_ref().is_some_and(|s| s.calibrating);
                let title = if step == 1 {
                    "Reading the room"
                } else {
                    "Reading its color"
                };
                ui::draw_text(
                    painter,
                    Pos2::new(cx, active_y),
                    Align2::CENTER_CENTER,
                    title,
                    25.0,
                    Weight::SemiBold,
                    ink,
                );
                let estimate = if calibrating {
                    None
                } else {
                    self.estimate_progress_color()
                };
                self.draw_progress(
                    painter,
                    rect,
                    active_y + 42.0,
                    progress,
                    estimate,
                    step == 1,
                );
            }
            Phase::Pour => {
                let age = now
                    .saturating_duration_since(self.phase_started)
                    .as_secs_f32();
                if age < 0.62 {
                    let a = 1.0 - ((age - 0.22) / 0.40).clamp(0.0, 1.0);
                    ui::draw_text(
                        painter,
                        Pos2::new(cx, prompt_y - 8.0),
                        Align2::CENTER_CENTER,
                        "Got it",
                        25.0,
                        Weight::SemiBold,
                        ui::rgba(INK, a),
                    );
                }
            }
        }
    }

    fn idle_prompt_for(&self, backend: Backend) -> (&'static str, &'static str, &'static str) {
        match backend {
            Backend::Camera => {
                if self.camera_calibrated() {
                    (
                        "Hold something against the top of the screen",
                        "Press Space, then line it up in the live target.\nThe scan starts on its own once you’re steady — the webcam closes afterward.",
                        "Measure now",
                    )
                } else {
                    (
                        "Hold something against the top of the screen",
                        "Press Space, then line it up in the live target; the scan starts once you’re steady.\nFirst time? Press W and hold plain white paper in the target to set white.",
                        "Measure now",
                    )
                }
            }
            Backend::Sensor => {
                if !self.sensor_calibrated() {
                    (
                        "Hold something white against the top of the screen",
                        "This PC’s light sensor needs one white reference first.\nPress Space to calibrate — every color is then measured against it.",
                        "Calibrate white",
                    )
                } else {
                    (
                        "Hold something against the top of the screen",
                        "Hold it flat right where it glows, then press Space.\nThe light sensor reads the bounce; the camera stays off.",
                        "Measure now",
                    )
                }
            }
            Backend::Screen => (
                "Pick any color on your screen",
                "Press Space to freeze the screen and inspect the pixels.\nClick, or use the arrow keys and Enter, to keep a color.",
                "Pick a color",
            ),
        }
    }

    fn draw_prompt_text(
        &self,
        painter: &Painter,
        rect: Rect,
        prompt_y: f32,
        title: &str,
        sub: &str,
        ink: Color32,
    ) {
        let w = rect.width();
        let title_size = fit_size(
            painter,
            title,
            25.0,
            19.0,
            w - 2.0 * margin_x(w),
            Weight::SemiBold,
        );
        ui::draw_text(
            painter,
            Pos2::new(rect.center().x, prompt_y),
            Align2::CENTER_CENTER,
            title,
            title_size,
            Weight::SemiBold,
            ink,
        );
        if !sub.is_empty() {
            ui::paragraph(
                painter,
                Pos2::new(rect.center().x, prompt_y + 64.0),
                sub,
                14.5,
                Weight::Regular,
                ui::rgba(ink, 0.65),
                (w - 2.0 * margin_x(w)).min(680.0),
            );
        }
    }

    fn draw_aim_hints(&self, painter: &Painter, rect: Rect, text: &str) {
        ui::draw_text(
            painter,
            Pos2::new(rect.center().x, rect.bottom() - 33.0),
            Align2::CENTER_CENTER,
            text,
            11.5,
            Weight::Mono,
            ui::rgba(INK, 0.56),
        );
    }

    /// Live targeting view for Camera glow. The RGB frame comes straight from
    /// the camera worker; a small IR picture-in-picture and frame-to-frame
    /// motion come from the Windows Hello sensor-camera stream. The reticle
    /// brackets match the exact ROI average used by the color measurement.
    fn draw_aim_viewfinder(
        &self,
        painter: &Painter,
        rect: Rect,
        active_y: f32,
        aim: Option<&AimCtx>,
        progress: Option<f32>,
        phase_time: f32,
        _warmup: bool,
    ) {
        let top = active_y + 104.0;
        let avail_h = (rect.bottom() - top - 64.0).max(120.0);
        let card_w = ((avail_h - 16.0) * 4.0 / 3.0)
            .clamp(165.0, 480.0)
            .min(rect.width() * 0.44);
        let card_h = (card_w - 16.0) * 0.75 + 16.0;
        let card = Rect::from_min_size(
            Pos2::new(rect.center().x - card_w / 2.0, top),
            Vec2::new(card_w, card_h),
        );
        ui::drop_shadow(painter, card, 25.0, 0.31, 12.0);
        painter.rect_filled(card, 25.0, Color32::from_rgb(252, 252, 249));
        painter.rect_stroke(
            card,
            25.0,
            Stroke::new(1.0_f32, ui::rgba(INK, 0.08)),
            StrokeKind::Inside,
        );
        let image = card.shrink(8.0);
        painter.rect_filled(image, 18.0, Color32::from_rgb(28, 28, 32));

        let preview = aim.and_then(|a| a.preview.as_ref());
        if let Some(tex) = preview {
            // Mirror front-camera preview so moving the object left on the
            // glass moves it left in the view. The target ROI is symmetric.
            painter.image(
                tex.id(),
                image,
                Rect::from_min_max(egui::pos2(1.0, 0.0), egui::pos2(0.0, 1.0)),
                Color32::WHITE,
            );
            // Soft vignette bands to keep white chrome legible over any frame.
            for i in 0..10 {
                let a = (30.0 - i as f32 * 2.5) as u8;
                let band = Rect::from_min_size(image.min, Vec2::new(image.width(), 14.0));
                painter.rect_filled(
                    band.translate(Vec2::new(0.0, i as f32 * 4.0)),
                    0.0,
                    Color32::from_black_alpha(a),
                );
            }
        } else {
            // A restrained placeholder + spinner while the camera warms up.
            let center = image.center();
            ui::draw_text(
                painter,
                center + Vec2::new(0.0, 46.0),
                Align2::CENTER_CENTER,
                "Opening the viewfinder…",
                14.0,
                Weight::Medium,
                Color32::from_rgba_unmultiplied(250, 250, 247, 190),
            );
            let radius = 21.0;
            painter.circle_stroke(
                center,
                radius,
                Stroke::new(2.4_f32, Color32::from_white_alpha(45)),
            );
            let start = phase_time.rem_euclid(std::f32::consts::TAU);
            let mut prev: Option<Pos2> = None;
            for i in 0..=14 {
                let a = start + i as f32 / 14.0 * 1.55;
                let p = center + Vec2::new(a.cos() * radius, a.sin() * radius);
                if let Some(q) = prev {
                    painter
                        .line_segment([q, p], Stroke::new(3.4_f32, Color32::from_white_alpha(235)));
                }
                prev = Some(p);
            }
        }

        if let Some(aim) = aim {
            if preview.is_some() {
                let roi = Rect::from_min_max(
                    Pos2::new(
                        image.left() + image.width() * 0.28,
                        image.top() + image.height() * 0.28,
                    ),
                    Pos2::new(
                        image.left() + image.width() * 0.72,
                        image.top() + image.height() * 0.78,
                    ),
                );
                let arm = (roi.width().min(roi.height()) * 0.20).clamp(12.0, 30.0);
                let bracket = |color: Color32, width: f32| {
                    for (corner, sx, sy) in [
                        (roi.left_top(), 1.0, 1.0),
                        (roi.right_top(), -1.0, 1.0),
                        (roi.left_bottom(), 1.0, -1.0),
                        (roi.right_bottom(), -1.0, -1.0),
                    ] {
                        let h_end = corner + Vec2::new(sx * arm, 0.0);
                        let v_end = corner + Vec2::new(0.0, sy * arm);
                        painter.line_segment([corner, h_end], Stroke::new(width, color));
                        painter.line_segment([corner, v_end], Stroke::new(width, color));
                    }
                };
                bracket(Color32::from_black_alpha(95), 7.0);
                bracket(Color32::from_rgba_unmultiplied(255, 255, 252, 245), 3.2);

                let center = Pos2::new(image.center().x, image.top() + image.height() * 0.53);
                let radius = (image.height() * 0.105).clamp(18.0, 39.0);
                painter.circle_stroke(
                    center,
                    radius,
                    Stroke::new(5.6_f32, Color32::from_black_alpha(70)),
                );
                painter.circle_stroke(
                    center,
                    radius,
                    Stroke::new(2.4_f32, Color32::from_white_alpha(78)),
                );
                let segments = 56usize;
                if let Some(p) = progress {
                    let p = p.clamp(0.0, 1.0);
                    let color = Color32::from_white_alpha(245);
                    let shadow = Stroke::new(6.6_f32, Color32::from_black_alpha(75));
                    let bright = Stroke::new(4.0_f32, color);
                    for pass in 0..2 {
                        let stroke = if pass == 0 { shadow } else { bright };
                        let count = ((p * segments as f32).round() as usize).min(segments);
                        for i in 0..count {
                            let a0 = -std::f32::consts::FRAC_PI_2
                                + std::f32::consts::TAU * i as f32 / segments as f32;
                            let a1 = -std::f32::consts::FRAC_PI_2
                                + std::f32::consts::TAU * (i as f32 + 1.0) / segments as f32;
                            painter.line_segment(
                                [
                                    center + Vec2::new(a0.cos() * radius, a0.sin() * radius),
                                    center + Vec2::new(a1.cos() * radius, a1.sin() * radius),
                                ],
                                stroke,
                            );
                        }
                    }
                }
                painter.circle_filled(center, 3.2, Color32::from_white_alpha(245));
                painter.circle_stroke(
                    center,
                    3.8,
                    Stroke::new(1.4_f32, Color32::from_black_alpha(95)),
                );

                // Live RGB chip, top-left.
                let rgb_label = "RGB · LIVE";
                let chip_w = ui::text_width(painter, rgb_label, 9.5, Weight::MonoBold) + 28.0;
                let chip =
                    Rect::from_min_size(image.min + Vec2::new(11.0, 11.0), Vec2::new(chip_w, 23.0));
                painter.rect_filled(chip, 11.5, Color32::from_rgba_unmultiplied(19, 19, 23, 188));
                painter.circle_filled(
                    Pos2::new(chip.left() + 12.0, chip.center().y),
                    2.8,
                    Color32::from_rgb(132, 225, 166),
                );
                ui::draw_text(
                    painter,
                    Pos2::new(chip.left() + 19.0, chip.center().y),
                    Align2::LEFT_CENTER,
                    rgb_label,
                    9.5,
                    Weight::MonoBold,
                    Color32::from_white_alpha(232),
                );

                // IR picture-in-picture, bottom-right.
                if let Some(ir_tex) = aim.ir_preview.as_ref() {
                    let ih = (image.height() * 0.24).clamp(42.0, 64.0);
                    let iw = ih * 16.0 / 9.0;
                    let ir_rect = Rect::from_min_size(
                        Pos2::new(image.right() - iw - 10.0, image.bottom() - ih - 10.0),
                        Vec2::new(iw, ih),
                    );
                    painter.rect_filled(
                        ir_rect.expand(3.0),
                        9.0,
                        Color32::from_rgba_unmultiplied(20, 20, 24, 228),
                    );
                    painter.image(
                        ir_tex.id(),
                        ir_rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painter.rect_stroke(
                        ir_rect,
                        6.0,
                        Stroke::new(1.0_f32, Color32::from_white_alpha(90)),
                        StrokeKind::Inside,
                    );
                    let ir_label = Rect::from_min_size(
                        ir_rect.min + Vec2::new(4.0, 4.0),
                        Vec2::new(25.0, 16.0),
                    );
                    painter.rect_filled(
                        ir_label,
                        5.0,
                        Color32::from_rgba_unmultiplied(15, 15, 18, 210),
                    );
                    ui::draw_text(
                        painter,
                        ir_label.center(),
                        Align2::CENTER_CENTER,
                        "IR",
                        8.5,
                        Weight::MonoBold,
                        Color32::from_white_alpha(235),
                    );
                } else {
                    let label = "IR warming up…";
                    let lw = ui::text_width(painter, label, 9.0, Weight::Mono) + 18.0;
                    let chip = Rect::from_min_size(
                        Pos2::new(image.right() - lw - 10.0, image.bottom() - 31.0),
                        Vec2::new(lw, 21.0),
                    );
                    painter.rect_filled(
                        chip,
                        10.5,
                        Color32::from_rgba_unmultiplied(19, 19, 23, 170),
                    );
                    ui::draw_text(
                        painter,
                        chip.center(),
                        Align2::CENTER_CENTER,
                        label,
                        9.0,
                        Weight::Mono,
                        Color32::from_white_alpha(205),
                    );
                }
            }
        }
    }

    fn draw_progress(
        &self,
        painter: &Painter,
        rect: Rect,
        y: f32,
        progress: f32,
        estimate: Option<Rgb>,
        on_black: bool,
    ) {
        let width = (rect.width() * 0.42).clamp(280.0, 560.0);
        let track = Rect::from_center_size(Pos2::new(rect.center().x, y), Vec2::new(width, 5.0));
        let ink = if on_black { OFFWHITE } else { INK };
        painter.rect_filled(track, 2.5, ui::rgba(ink, 0.22));
        let w = (width * progress.clamp(0.0, 1.0)).max(3.0);
        let fill = Rect::from_min_size(
            Pos2::new(track.left(), track.top()),
            Vec2::new(w, track.height()),
        );
        let color = estimate
            .map(|c| c.to_color32())
            .unwrap_or_else(|| ui::rgba(ink, 0.62));
        painter.rect_filled(fill, 2.5, color);
    }

    fn draw_result(&self, painter: &Painter, rect: Rect, chip: &ChipView) {
        let w = rect.width();
        let h = rect.height();
        let margin = margin_x(w);
        let ink = ink_for(chip.rgb).to_color32();
        let text = chip.rgb.format(self.state.format);
        let base = if self.state.format == ColorFormat::Hex {
            56.0
        } else {
            39.0
        };
        let mut size = base;
        while size > 22.0
            && ui::text_width(painter, &text, size, Weight::SemiBold) > w - 2.0 * margin
        {
            size -= 2.0;
        }
        ui::draw_text(
            painter,
            Pos2::new(margin, h - 162.0),
            Align2::LEFT_BOTTOM,
            &text,
            size,
            Weight::SemiBold,
            ink,
        );
        let meta = format!(
            "{:04}  ·  {}  ·  {}",
            chip.pick.id,
            ui::format_local_time(chip.pick.at),
            chip.pick.mode
        );
        ui::draw_text(
            painter,
            Pos2::new(margin, h - 146.0),
            Align2::LEFT_TOP,
            &meta,
            12.0,
            Weight::Mono,
            ui::rgba(ink, 0.72),
        );
    }

    fn current_scan_phase(&self, now: Instant) -> Option<(usize, f32)> {
        let scan = self.scan.as_ref()?;
        if self.phase != Phase::Scan {
            return None;
        }
        let e = now
            .saturating_duration_since(self.phase_started)
            .as_secs_f32();
        Some(scan_phase_at(e, scan.steps))
    }

    fn estimate_progress_color(&self) -> Option<Rgb> {
        let scan = self.scan.as_ref()?;
        let bounce = scan.data.estimate_bounce()?;
        match scan.kind {
            ScanKind::Camera => Some(camera_bounce_to_rgb(
                bounce,
                self.state.camera_ref_linear.unwrap_or(DEFAULT_CAMERA_REF),
            )),
            ScanKind::Sensor => self
                .state
                .sensor_ref_xyz
                .map(|reference| xyz_bounce_to_rgb(bounce, reference)),
        }
    }

    // ---------------------------------------------------------------------
    // Screen eyedropper
    // ---------------------------------------------------------------------

    fn begin_screen_picker(&mut self, ctx: &Context, now: Instant) {
        if self.picker.is_some() {
            return;
        }
        let Some(hwnd) = platform::find_main_window() else {
            self.flash(
                "Couldn’t find the Swatchlight window for the screen eyedropper.",
                now,
            );
            return;
        };
        let Some(rect) = platform::monitor_for_window(hwnd) else {
            self.flash(
                "Couldn’t locate the display for the screen eyedropper.",
                now,
            );
            return;
        };
        // Documentation/test hook: use a supplied RGB image instead of reading
        // the live desktop. Real use always takes the GDI screen capture path.
        let pattern = std::env::var_os("SWATCHLIGHT_PICKER_PATTERN")
            .and_then(|p| image::open(p).ok())
            .map(|img| {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                platform::CapturedScreen {
                    width: w as usize,
                    height: h as usize,
                    rgba: rgba.into_raw(),
                }
            });
        let used_pattern = pattern.is_some();
        let shot = match pattern {
            Some(s) => s,
            None => match platform::hide_capture_show(hwnd, rect) {
                Ok(s) => s,
                Err(e) => {
                    self.flash(format!("Couldn’t read the screen — {e}"), now);
                    self.sounds.fail();
                    return;
                }
            },
        };
        let image = egui::ColorImage::from_rgba_unmultiplied([shot.width, shot.height], &shot.rgba);
        let texture =
            ctx.load_texture("swatchlight-screen-capture", image, TextureOptions::NEAREST);
        let (px, py) = if used_pattern {
            (shot.width / 2, shot.height / 2)
        } else {
            let (sx, sy) = platform::cursor_xy()
                .unwrap_or((rect.left + rect.width / 2, rect.top + rect.height / 2));
            (
                (sx - rect.left).clamp(0, shot.width as i32 - 1) as usize,
                (sy - rect.top).clamp(0, shot.height as i32 - 1) as usize,
            )
        };
        self.picker = Some(PickerState {
            rgba: shot.rgba,
            width: shot.width,
            height: shot.height,
            texture,
            px,
            py,
            loupe: None,
            loupe_px: usize::MAX,
            loupe_py: usize::MAX,
        });
        self.dev_virtual_picker = false;
        self.pending_calibration = false;
        self.chip = None;
        self.note = None;
        self.flash = None;
        self.phase = Phase::Idle;
        self.view = View::Home;
        self.fade_bg_to(PAGE, 0.2, now);
        self.sounds.tick();
    }

    fn ui_picker(&mut self, _ui: &Ui, painter: &Painter, rect: Rect, ctx: &Context, now: Instant) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        painter.image(
            picker.texture.id(),
            rect,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        painter.rect_filled(rect, 0.0, Color32::from_black_alpha(36));

        let pointer = ctx.input(|i| i.pointer.hover_pos());
        if !self.dev_virtual_picker {
            if let Some(p) = pointer {
                let nx =
                    (((p.x - rect.left()) / rect.width()) * picker.width as f32).floor() as i64;
                let ny =
                    (((p.y - rect.top()) / rect.height()) * picker.height as f32).floor() as i64;
                picker.px = nx.clamp(0, picker.width as i64 - 1) as usize;
                picker.py = ny.clamp(0, picker.height as i64 - 1) as usize;
            }
        }

        let (left, right, up, down, enter, esc, lmb, rmb, shift) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::Enter) || i.key_pressed(Key::Space),
                i.key_pressed(Key::Escape),
                i.pointer.primary_clicked(),
                i.pointer.secondary_clicked(),
                i.modifiers.shift,
            )
        });
        let nudge = if shift { 10 } else { 1 };
        if left {
            picker.px = picker.px.saturating_sub(nudge);
        }
        if right {
            picker.px = (picker.px + nudge).min(picker.width.saturating_sub(1));
        }
        if up {
            picker.py = picker.py.saturating_sub(nudge);
        }
        if down {
            picker.py = (picker.py + nudge).min(picker.height.saturating_sub(1));
        }
        let chosen = (lmb || enter) && !rmb;
        if esc || rmb {
            self.picker = None;
            self.dev_virtual_picker = false;
            ctx.set_cursor_icon(CursorIcon::Default);
            self.fade_bg_to(PAGE, 0.2, now);
            self.flash("Screen picker cancelled", now);
            return;
        }
        let sample = ui::sample_pixel(
            &picker.rgba,
            picker.width,
            picker.height,
            picker.px,
            picker.py,
        )
        .to_color32();
        if chosen {
            let rgb = Rgb::from_u8(sample.r(), sample.g(), sample.b());
            self.picker = None;
            self.dev_virtual_picker = false;
            ctx.set_cursor_icon(CursorIcon::Default);
            self.begin_pour_for_screen(rgb, now);
            return;
        }
        if picker.loupe.is_none() || picker.loupe_px != picker.px || picker.loupe_py != picker.py {
            let image = ui::make_loupe(
                &picker.rgba,
                picker.width,
                picker.height,
                picker.px,
                picker.py,
            );
            picker.loupe =
                Some(ctx.load_texture("swatchlight-loupe", image, TextureOptions::NEAREST));
            picker.loupe_px = picker.px;
            picker.loupe_py = picker.py;
        }
        let (px, py, lw, lh) = (picker.px, picker.py, picker.width, picker.height);

        let virtual_pointer = Pos2::new(
            rect.left() + (px as f32 + 0.5) / lw as f32 * rect.width(),
            rect.top() + (py as f32 + 0.5) / lh as f32 * rect.height(),
        );
        let pointer_local = if self.dev_virtual_picker {
            virtual_pointer
        } else {
            pointer.unwrap_or(virtual_pointer)
        };
        // Crosshair ring at the sample point.
        let ring = 10.0;
        painter.circle_stroke(
            pointer_local,
            ring + 1.5,
            Stroke::new(3.0_f32, Color32::from_black_alpha(100)),
        );
        painter.circle_stroke(pointer_local, ring, Stroke::new(2.0_f32, Color32::WHITE));
        for (dx, dy) in [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
            let a = pointer_local + Vec2::new(dx * (ring - 2.0), dy * (ring - 2.0));
            let b = pointer_local + Vec2::new(dx * (ring + 6.0), dy * (ring + 6.0));
            painter.line_segment([a, b], Stroke::new(2.0_f32, Color32::WHITE));
        }

        let loupe_size = 220.0;
        let mut lx = pointer_local.x + 30.0;
        let mut ly = pointer_local.y + 26.0;
        if lx + loupe_size + 16.0 > rect.right() {
            lx = pointer_local.x - 30.0 - loupe_size;
        }
        if ly + loupe_size + 16.0 > rect.bottom() {
            ly = pointer_local.y - 26.0 - loupe_size;
        }
        lx = lx.clamp(rect.left() + 12.0, rect.right() - loupe_size - 12.0);
        ly = ly.clamp(rect.top() + 12.0, rect.bottom() - loupe_size - 12.0);
        let loupe_rect = Rect::from_min_size(Pos2::new(lx, ly), Vec2::splat(loupe_size));
        // Round, soft shadow under the lens.
        let lc = loupe_rect.center();
        for i in (1..=9).rev() {
            let t = i as f32 / 9.0;
            let r = 106.0 + t * 15.0;
            painter.circle_filled(
                lc + Vec2::new(0.0, 7.0),
                r,
                Color32::from_black_alpha((22.0 * (1.0 - t * 0.8)) as u8),
            );
        }
        if let Some(tex) = &picker.loupe {
            painter.image(
                tex.id(),
                loupe_rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.circle_stroke(
            lc,
            106.0,
            Stroke::new(2.5_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 240)),
        );
        painter.circle_stroke(
            lc,
            106.0,
            Stroke::new(1.0_f32, Color32::from_black_alpha(45)),
        );

        // Instruction pill at the top.
        let instr = "Click to keep this color   ·   arrow keys nudge   ·   Esc cancels";
        let iw =
            (ui::text_width(painter, instr, 13.0, Weight::Medium) + 40.0).min(rect.width() - 40.0);
        let irect = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.top() + 38.0),
            Vec2::new(iw, 36.0),
        );
        painter.rect_filled(
            irect,
            18.0,
            Color32::from_rgba_unmultiplied(250, 250, 247, 235),
        );
        painter.rect_stroke(
            irect,
            18.0,
            Stroke::new(1.0_f32, Color32::from_black_alpha(18)),
            StrokeKind::Inside,
        );
        ui::draw_text(
            painter,
            irect.center(),
            Align2::CENTER_CENTER,
            instr,
            13.0,
            Weight::Medium,
            INK,
        );

        // Bottom readout: swatch, hex, rgb, coordinates.
        let hex = format!("#{:02X}{:02X}{:02X}", sample.r(), sample.g(), sample.b());
        let rgb = format!("rgb({}, {}, {})", sample.r(), sample.g(), sample.b());
        let coords = format!("X {}  Y {}", px, py);
        let hw = ui::text_width(painter, &hex, 19.0, Weight::SemiBold);
        let rw = ui::text_width(painter, &rgb, 12.0, Weight::Mono);
        let cw = ui::text_width(painter, &coords, 11.0, Weight::Mono);
        let full_w =
            20.0 + 24.0 + 12.0 + hw + 18.0 + 1.0 + 18.0 + rw + 18.0 + 1.0 + 18.0 + cw + 20.0;
        let card = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.bottom() - 54.0),
            Vec2::new(full_w.min(rect.width() - 40.0), 54.0),
        );
        for i in (1..=8).rev() {
            let t = i as f32 / 8.0;
            painter.rect_filled(
                card.translate(Vec2::new(0.0, 6.0)).expand(1.0 + t * 12.0),
                27.0 + t * 12.0,
                Color32::from_black_alpha((16.0 * (1.0 - t * 0.8)) as u8),
            );
        }
        painter.rect_filled(card, 27.0, Color32::from_rgba_unmultiplied(24, 24, 27, 241));
        let mut x = card.left() + 20.0;
        painter.circle_filled(Pos2::new(x + 12.0, card.center().y), 12.0, sample);
        painter.circle_stroke(
            Pos2::new(x + 12.0, card.center().y),
            12.0,
            Stroke::new(1.0_f32, Color32::from_white_alpha(70)),
        );
        x += 24.0 + 12.0;
        ui::draw_text(
            painter,
            Pos2::new(x, card.center().y),
            Align2::LEFT_CENTER,
            &hex,
            19.0,
            Weight::SemiBold,
            Color32::from_rgb(250, 250, 247),
        );
        x += hw + 18.0;
        painter.line_segment(
            [
                Pos2::new(x, card.center().y - 11.0),
                Pos2::new(x, card.center().y + 11.0),
            ],
            Stroke::new(1.0_f32, Color32::from_white_alpha(38)),
        );
        x += 18.0;
        ui::draw_text(
            painter,
            Pos2::new(x, card.center().y),
            Align2::LEFT_CENTER,
            &rgb,
            12.0,
            Weight::Mono,
            Color32::from_rgba_unmultiplied(255, 255, 255, 176),
        );
        x += rw + 18.0;
        painter.line_segment(
            [
                Pos2::new(x, card.center().y - 11.0),
                Pos2::new(x, card.center().y + 11.0),
            ],
            Stroke::new(1.0_f32, Color32::from_white_alpha(38)),
        );
        x += 18.0;
        ui::draw_text(
            painter,
            Pos2::new(x, card.center().y),
            Align2::LEFT_CENTER,
            &coords,
            11.0,
            Weight::Mono,
            Color32::from_rgba_unmultiplied(255, 255, 255, 132),
        );
        ctx.set_cursor_icon(CursorIcon::Crosshair);
    }

    // ---------------------------------------------------------------------
    // History ("Your colors")
    // ---------------------------------------------------------------------

    fn ui_history(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        rect: Rect,
        now: Instant,
        actions: &mut Vec<Action>,
    ) {
        let w = rect.width();
        let h = rect.height();
        let margin = margin_x(w);
        let deck_n = deck_n_for_width(w);
        let gap = 22.0;
        let card_w = 168.0;
        let card_h = 218.0;
        let step = card_w + gap;
        let count = self.state.picks.len();
        let start = count.saturating_sub(deck_n);
        let shown: Vec<Pick> = self.state.picks[start..].to_vec();
        let snap_sel = if count == 0 {
            0
        } else {
            self.hist_sel.clamp(start, count - 1)
        };
        self.hist_sel = snap_sel;
        let fmt = self.state.format;

        painter.rect_filled(rect, 0.0, PAGE);
        let t = self.started.elapsed().as_secs_f32();
        ui::paint_glow(
            painter,
            &self.glow_tex,
            Pos2::new(rect.center().x, -48.0),
            190.0 + 8.0 * (t * 1.2).sin(),
            0.70,
            WARM,
        );

        ui::draw_text(
            painter,
            Pos2::new(margin, 44.0),
            Align2::LEFT_TOP,
            "Your colors",
            34.0,
            Weight::SemiBold,
            INK,
        );
        let subtitle = if count == 0 {
            "Nothing measured yet. Colors you keep stay here, on this PC.".to_string()
        } else if count > deck_n {
            format!("Showing the latest {deck_n} of {count} colors. Everything is stored only on this PC.")
        } else {
            format!(
                "{} {} kept on this PC.",
                count,
                if count == 1 { "color" } else { "colors" }
            )
        };
        ui::draw_text(
            painter,
            Pos2::new(margin, 96.0),
            Align2::LEFT_TOP,
            &subtitle,
            14.0,
            Weight::Regular,
            ui::rgba(INK, 0.62),
        );

        if shown.is_empty() {
            let center = Pos2::new(rect.center().x, h * 0.46);
            ui::draw_text(
                painter,
                center,
                Align2::CENTER_CENTER,
                "No colors yet",
                30.0,
                Weight::SemiBold,
                INK,
            );
            ui::paragraph(
                painter,
                Pos2::new(rect.center().x, h * 0.46 + 66.0),
                "Go back, hold something against the top of the screen (or use the screen eyedropper), and press Space. The colors you keep will appear here.",
                14.5,
                Weight::Regular,
                ui::rgba(INK, 0.62),
                (w - 2.0 * margin).min(600.0),
            );
            if Self::action_button(
                ui,
                painter,
                Pos2::new(rect.center().x, h * 0.46 + 174.0),
                "Back to measuring",
                Some("ESC"),
                true,
                INK,
                "history_empty_back",
            ) {
                actions.push(Action::Back);
            }
            let hints = vec![Hint::new("ESC", "Back", Some(Action::Back), false)];
            if let Some(a) = self.draw_hints(ui, painter, rect, INK, hints, rect.bottom() - 31.0) {
                actions.push(a);
            }
            self.draw_brand(painter, rect, INK);
            self.draw_flash(painter, rect, now, INK, 26.0);
            return;
        }

        let x0 = rect.center().x
            - (shown.len() as f32 * card_w + (shown.len().saturating_sub(1)) as f32 * gap) / 2.0;
        let row_top = h * 0.485 - card_h / 2.0;
        for (j, pick) in shown.iter().enumerate() {
            let global_idx = start + j;
            let selected = global_idx == snap_sel;
            let base_rect = Rect::from_min_size(
                Pos2::new(x0 + j as f32 * step, row_top),
                Vec2::new(card_w, card_h),
            );
            let resp = ui
                .interact(
                    base_rect.expand(10.0),
                    ui.id().with(("history_card", pick.id)),
                    Sense::click(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            let double = resp.double_clicked();
            if resp.clicked() || double {
                self.hist_sel = global_idx;
                if double {
                    actions.push(Action::HistCopy);
                } else {
                    self.sounds.tick();
                }
            }
            let lift = if selected {
                12.0
            } else if resp.hovered() {
                4.0
            } else {
                0.0
            };
            let card = base_rect.translate(Vec2::new(0.0, -lift));
            ui::drop_shadow(
                painter,
                card,
                19.0,
                if selected { 0.44 } else { 0.26 },
                11.0,
            );
            painter.rect_filled(card, 19.0, Color32::from_rgb(253, 253, 251));
            painter.rect_stroke(
                card,
                19.0,
                Stroke::new(1.0_f32, ui::rgba(INK, 0.055)),
                StrokeKind::Inside,
            );
            let tile = Rect::from_min_size(
                card.min + Vec2::new(8.0, 8.0),
                Vec2::new(card_w - 16.0, 150.0),
            );
            let rgb = Rgb::from_array(pick.rgb);
            painter.rect_filled(tile, 13.0, rgb.to_color32());
            painter.rect_stroke(
                tile,
                13.0,
                Stroke::new(1.0_f32, ui::rgba(INK, 0.07)),
                StrokeKind::Inside,
            );
            let value = rgb.format(fmt);
            let mut vsize = if fmt == ColorFormat::Hex { 17.0 } else { 13.0 };
            while vsize > 9.0
                && ui::text_width(painter, &value, vsize, Weight::SemiBold) > card_w - 26.0
            {
                vsize -= 0.5;
            }
            ui::draw_text(
                painter,
                Pos2::new(card.left() + 13.0, tile.bottom() + 11.0),
                Align2::LEFT_TOP,
                &value,
                vsize,
                Weight::SemiBold,
                INK,
            );
            let meta = format!("{:04}  ·  {}", pick.id, ui::format_local_time(pick.at));
            let mut msize = 9.5;
            while msize > 7.5 && ui::text_width(painter, &meta, msize, Weight::Mono) > card_w - 22.0
            {
                msize -= 0.25;
            }
            ui::draw_text(
                painter,
                Pos2::new(card.left() + 13.0, tile.bottom() + 36.0),
                Align2::LEFT_TOP,
                &meta,
                msize,
                Weight::Mono,
                ui::rgba(INK, 0.54),
            );
        }

        let hints = vec![
            Hint::new("ESC", "Back", Some(Action::Back), false),
            Hint::new("← →", "Choose", None, false),
            Hint::new("ENTER", "Copy", Some(Action::HistCopy), false),
            Hint::new("DELETE", "Remove", Some(Action::HistDelete), false),
            Hint::new(
                "C",
                format!("Format: {}", fmt.name()),
                Some(Action::Format),
                true,
            ),
            Hint::new(
                "M",
                if self.state.sound {
                    "Sound on"
                } else {
                    "Sound off"
                },
                Some(Action::ToggleSound),
                true,
            ),
        ];
        if let Some(a) = self.draw_hints(ui, painter, rect, INK, hints, rect.bottom() - 31.0) {
            actions.push(a);
        }
        self.draw_brand(painter, rect, INK);
        self.draw_flash(painter, rect, now, INK, 26.0);
    }

    // ---------------------------------------------------------------------
    // How it works
    // ---------------------------------------------------------------------

    fn ui_how(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        rect: Rect,
        _now: Instant,
        actions: &mut Vec<Action>,
    ) {
        let w = rect.width();
        let h = rect.height();
        let cx = rect.center().x;
        painter.rect_filled(rect, 0.0, PAGE);
        let t = self.started.elapsed().as_secs_f32();
        ui::paint_glow(
            painter,
            &self.glow_tex,
            Pos2::new(cx, -56.0),
            196.0 + 8.0 * (t * 1.2).sin(),
            0.74,
            WARM,
        );

        let backend = self.active_backend();
        let live = self.live_status_text();
        ui::draw_text(
            painter,
            Pos2::new(cx, 44.0),
            Align2::CENTER_CENTER,
            &live,
            11.5,
            Weight::Mono,
            ui::rgba(INK, 0.54),
        );
        ui::draw_text(
            painter,
            Pos2::new(cx, h * 0.18),
            Align2::CENTER_CENTER,
            "How it sees color",
            34.0,
            Weight::SemiBold,
            INK,
        );

        let tile = (h * 0.22).clamp(124.0, 176.0);
        let gap = (w * 0.04).clamp(28.0, 50.0);
        let three = 3.0 * tile + 2.0 * gap;
        let x0 = cx - three / 2.0;
        let top = h * 0.465 - tile / 2.0;
        let tile_rect = |i: usize| {
            Rect::from_min_size(
                Pos2::new(x0 + i as f32 * (tile + gap), top),
                Vec2::splat(tile),
            )
        };

        let last_color = self
            .chip
            .as_ref()
            .map(|c| c.rgb)
            .unwrap_or_else(|| Rgb::from_u8(209, 38, 57));
        let numbers = match backend {
            Backend::Camera | Backend::Screen => [
                last_color.r * 255.0,
                last_color.g * 255.0,
                last_color.b * 255.0,
            ],
            Backend::Sensor => {
                let b = self
                    .last_bounce
                    .as_ref()
                    .filter(|b| b.kind == ScanKind::Sensor)
                    .map(|b| b.bounce)
                    .unwrap_or([57.2, 33.0, 13.2]);
                b
            }
        };
        let (labels, captions, explanation) = match backend {
            Backend::Camera => (
                ["R", "G", "B"],
                [
                    "The screen shines white light on the object.",
                    "It bounces back its own color.",
                    "Your webcam reads that light; a black frame takes the room out.",
                ],
                "A webcam opens only while a measurement runs, then closes again. A Windows Hello IR camera, when present, joins the live targeting view. Auto exposure and white balance vary by camera, so press W and hold up plain white paper in the target to teach Swatchlight this PC’s white. Inspired by nocamera by Cody Collier · a90.com/nocamera.",
            ),
            Backend::Sensor => (
                ["X", "Y", "Z"],
                [
                    "The screen shines white light on the object.",
                    "It bounces back its own color.",
                    "The light sensor beside the camera reads that light.",
                ],
                "The camera stays off. Swatchlight uses Windows’ colour ambient-light sensor: white and black frames make XYZ readings, the room’s light is subtracted, and the result is calibrated against white paper (W). Most PCs expose brightness only, so Auto falls back. Inspired by nocamera by Cody Collier · a90.com/nocamera.",
            ),
            Backend::Screen => (
                ["R", "G", "B"],
                [
                    "Swatchlight freezes the display for a moment.",
                    "You hover, nudge or zoom over its pixels.",
                    "The exact sRGB value is copied when you choose it.",
                ],
                "The screen eyedropper works on every Windows PC. It reads pixels already on the display — the color the display is outputting in sRGB. Hover over a color and click, or use the arrow keys for single-pixel precision (Shift moves ten pixels). Inspired by nocamera by Cody Collier · a90.com/nocamera.",
            ),
        };

        // Tile 1: the lamp.
        {
            let r = tile_rect(0);
            let c = r.center();
            ui::paint_glow(painter, &self.glow_tex, c, tile * 0.43, 0.95, WARM);
            ui::drop_shadow(painter, r, 18.0, 0.22, 8.0);
            painter.rect_filled(r, 18.0, Color32::from_rgb(255, 255, 253));
            painter.rect_stroke(
                r,
                18.0,
                Stroke::new(1.0_f32, ui::rgba(INK, 0.08)),
                StrokeKind::Inside,
            );
        }
        // Tile 2: the bounced color.
        {
            let r = tile_rect(1);
            let p = last_color.to_color32();
            for i in (1..=6).rev() {
                let t = i as f32 / 6.0;
                painter.rect_filled(
                    r.expand(t * 18.0),
                    18.0 + t * 18.0,
                    ui::rgba(p, 0.055 * (1.0 - t)),
                );
            }
            ui::drop_shadow(painter, r, 18.0, 0.30, 10.0);
            painter.rect_filled(r, 18.0, p);
            painter.rect_stroke(
                r,
                18.0,
                Stroke::new(1.0_f32, ui::rgba(INK, 0.08)),
                StrokeKind::Inside,
            );
        }
        // Tile 3: what the backend read.
        {
            let r = tile_rect(2);
            ui::drop_shadow(painter, r, 18.0, 0.16, 6.0);
            painter.rect_filled(r, 18.0, Color32::from_rgb(239, 239, 235));
            painter.rect_stroke(
                r,
                18.0,
                Stroke::new(1.0_f32, ui::rgba(INK, 0.08)),
                StrokeKind::Inside,
            );
            let c = r.center();
            let pitch = 28.0;
            for (i, (label, value)) in labels.iter().zip(numbers).enumerate() {
                let y = c.y + (i as f32 - 1.0) * pitch;
                ui::draw_text(
                    painter,
                    Pos2::new(c.x - 36.0, y),
                    Align2::LEFT_CENTER,
                    label,
                    15.0,
                    Weight::MonoBold,
                    ui::rgba(INK, 0.72),
                );
                ui::draw_text(
                    painter,
                    Pos2::new(c.x - 2.0, y),
                    Align2::LEFT_CENTER,
                    &format!("{value:5.1}"),
                    15.0,
                    Weight::Mono,
                    ui::rgba(INK, 0.82),
                );
            }
        }

        for i in 0..3 {
            let r = tile_rect(i);
            ui::draw_text(
                painter,
                Pos2::new(r.left(), r.top() - 38.0),
                Align2::LEFT_CENTER,
                &format!("0{}", i + 1),
                11.5,
                Weight::Mono,
                ui::rgba(INK, 0.48),
            );
            let cap_color = ui::rgba(INK, if i == 1 { 0.82 } else { 0.66 });
            ui::paragraph(
                painter,
                Pos2::new(r.center().x, r.bottom() + 41.0),
                captions[i],
                15.0,
                Weight::Regular,
                cap_color,
                tile + 14.0,
            );
        }
        ui::paragraph(
            painter,
            Pos2::new(cx, top + tile + 121.0),
            explanation,
            13.5,
            Weight::Regular,
            ui::rgba(INK, 0.58),
            (w - 2.0 * margin_x(w)).min(640.0),
        );

        let back_y = h - if h < 650.0 { 49.0 } else { 64.0 };
        if Self::action_button(
            ui,
            painter,
            Pos2::new(cx, back_y),
            "Back to measuring",
            Some("ESC"),
            false,
            INK,
            "how_back",
        ) {
            actions.push(Action::Back);
        }
        self.draw_brand(painter, rect, INK);
    }

    // ---------------------------------------------------------------------
    // Capture modes
    // ---------------------------------------------------------------------

    fn ui_modes(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        rect: Rect,
        now: Instant,
        actions: &mut Vec<Action>,
    ) {
        let w = rect.width();
        let h = rect.height();
        let cx = rect.center().x;
        let margin = margin_x(w);
        painter.rect_filled(rect, 0.0, PAGE);
        let t = self.started.elapsed().as_secs_f32();
        ui::paint_glow(
            painter,
            &self.glow_tex,
            Pos2::new(cx, -56.0),
            190.0 + 8.0 * (t * 1.2).sin(),
            0.72,
            WARM,
        );

        ui::draw_text(
            painter,
            Pos2::new(margin, 44.0),
            Align2::LEFT_TOP,
            "Capture mode",
            34.0,
            Weight::SemiBold,
            INK,
        );
        ui::draw_text(
            painter,
            Pos2::new(margin, 96.0),
            Align2::LEFT_TOP,
            "Choose where the color comes from. Auto uses the best thing this PC offers.",
            14.0,
            Weight::Regular,
            ui::rgba(INK, 0.62),
        );

        let selected = self.state.preferred_mode;
        let active = self.active_backend();
        let auto_starting = self.auto_starting();
        let cam_handle_status = self.camera.as_ref().map(|c| c.status());
        let sensor_status = self.sensor.status();
        let cam_cal = self.camera_calibrated();
        let sensor_cal = self.sensor_calibrated();
        let auto_status = if auto_starting {
            "Checking…".to_string()
        } else {
            format!("Using {}", active.label())
        };
        let cam_status_text = match &cam_handle_status {
            None if self.camera_present => "Ready · opens on Measure".to_string(),
            None => "Unavailable".to_string(),
            Some(CameraStatus::Starting) => "Starting…".to_string(),
            Some(CameraStatus::Ready { .. }) => {
                if cam_cal {
                    "Ready · white set".into()
                } else {
                    "Ready · default white".into()
                }
            }
            Some(CameraStatus::Unavailable(_)) => "Unavailable".to_string(),
        };
        let sensor_status_text = match &sensor_status {
            SensorStatus::Ready => {
                if sensor_cal {
                    "Ready · white set".into()
                } else {
                    "Ready · calibrate first".into()
                }
            }
            SensorStatus::Unavailable(_) => "Unavailable".to_string(),
        };
        let rows: [(PreferredMode, &str, String, String); 4] = [
            (
                PreferredMode::Auto,
                "Auto",
                "Pick the best option this PC offers. A color light sensor beats a webcam; a webcam beats the screen eyedropper.".into(),
                auto_status,
            ),
            (
                PreferredMode::Camera,
                "Camera glow",
                "Use the webcam as a light sensor while the screen shines white. Windows Hello IR cameras add a live targeting view. Both open only during a measurement.".into(),
                cam_status_text,
            ),
            (
                PreferredMode::Sensor,
                "Light sensor · camera off",
                "Use this PC’s color ambient-light sensor. No camera, no video — only works on hardware that reports color.".into(),
                sensor_status_text,
            ),
            (
                PreferredMode::Screen,
                "Screen eyedropper",
                "Freeze the display and pick any pixel with a 15 × 15 magnifier. Exact sRGB, and it works on every Windows PC.".into(),
                "Always ready".into(),
            ),
        ];

        let row_w = (w - 2.0 * 48.0).min(780.0);
        let row_h = 82.0;
        let gap = 10.0;
        let total_h = 4.0 * row_h + 3.0 * gap;
        let start_y = ((h - total_h) / 2.0 + 20.0).max(136.0);
        for (i, (mode, title, desc, status)) in rows.iter().enumerate() {
            let row = Rect::from_min_size(
                Pos2::new(cx - row_w / 2.0, start_y + i as f32 * (row_h + gap)),
                Vec2::new(row_w, row_h),
            );
            let resp = ui
                .interact(row, ui.id().with(("mode_row", i)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let is_sel = selected == *mode;
            let hover = resp.hovered();
            if is_sel {
                ui::drop_shadow(painter, row, 21.0, 0.30, 8.0);
            }
            let fill = if is_sel {
                Color32::from_rgb(254, 254, 251)
            } else if hover {
                Color32::from_rgb(250, 250, 247)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 252, 150)
            };
            painter.rect_filled(row, 21.0, fill);
            painter.rect_stroke(
                row,
                21.0,
                Stroke::new(
                    if is_sel { 1.8 } else { 1.0_f32 },
                    ui::rgba(
                        INK,
                        if is_sel {
                            0.82
                        } else if hover {
                            0.20
                        } else {
                            0.09
                        },
                    ),
                ),
                StrokeKind::Inside,
            );
            // Radio mark.
            let radio_c = Pos2::new(row.left() + 32.0, row.center().y);
            painter.circle_stroke(
                radio_c,
                9.0,
                Stroke::new(1.6_f32, ui::rgba(INK, if is_sel { 0.82 } else { 0.30 })),
            );
            if is_sel {
                painter.circle_filled(radio_c, 5.0, INK);
            }
            let tx = row.left() + 58.0;
            ui::draw_text(
                painter,
                Pos2::new(tx, row.top() + 16.0),
                Align2::LEFT_TOP,
                &format!("{}", i + 1),
                11.0,
                Weight::MonoBold,
                ui::rgba(INK, 0.40),
            );
            ui::draw_text(
                painter,
                Pos2::new(tx + 24.0, row.top() + 15.0),
                Align2::LEFT_TOP,
                title,
                18.0,
                Weight::SemiBold,
                INK,
            );
            let status_w = 214.0;
            let desc_w = (row.width() - 58.0 - status_w - 48.0).max(170.0);
            let desc_galley = painter.layout(
                desc.clone(),
                ui::fid(12.5, Weight::Regular),
                ui::rgba(INK, 0.62),
                desc_w,
            );
            painter.galley(
                Pos2::new(tx, row.top() + 45.0),
                desc_galley,
                ui::rgba(INK, 0.62),
            );
            let ready = match mode {
                PreferredMode::Auto => !auto_starting,
                PreferredMode::Camera => {
                    matches!(cam_handle_status, Some(CameraStatus::Ready { .. }))
                }
                PreferredMode::Sensor => matches!(sensor_status, SensorStatus::Ready),
                PreferredMode::Screen => true,
            };
            let status_color = if ready { ui::rgba(INK, 0.58) } else { DANGER };
            ui::draw_text(
                painter,
                Pos2::new(row.right() - 24.0, row.top() + 27.0),
                Align2::RIGHT_CENTER,
                status,
                11.5,
                Weight::Mono,
                status_color,
            );
            if resp.clicked() {
                actions.push(Action::SelectMode(*mode));
            }
        }

        let hints = vec![
            Hint::new("ESC", "Back", Some(Action::Back), false),
            Hint::new("1-4", "Choose", None, false),
            Hint::new("R", "Retry hardware", Some(Action::RetryHardware), true),
        ];
        if let Some(a) = self.draw_hints(ui, painter, rect, INK, hints, rect.bottom() - 31.0) {
            actions.push(a);
        }
        if w >= 1180.0 {
            let info = self.hotkey_info();
            let (line, color) = if info.registered {
                (
                    format!(
                        "Global shortcut  {HOTKEY_LABEL}  ·  {}",
                        if info.tray_added {
                            "tray ready"
                        } else {
                            "tray icon unavailable"
                        }
                    ),
                    ui::rgba(INK, 0.50),
                )
            } else {
                (info.detail, DANGER)
            };
            ui::draw_text(
                painter,
                Pos2::new(rect.right() - margin, rect.bottom() - 31.0),
                Align2::RIGHT_CENTER,
                &line,
                10.5,
                Weight::Mono,
                color,
            );
        }
        self.draw_brand(painter, rect, INK);
        self.draw_flash(painter, rect, now, INK, 26.0);
    }
}

// -------------------------------------------------------------------------
// Small free helpers
// -------------------------------------------------------------------------

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn normalize_thumb(mut v: Vec<f32>, floor: f32) -> Vec<f32> {
    if v.is_empty() {
        return v;
    }
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    for x in &mut v {
        *x -= mean;
    }
    let var = v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32;
    let scale = var.sqrt().max(floor);
    for x in &mut v {
        *x /= scale;
    }
    v
}

fn mean_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len() as f32
}

/// Normalized luma thumbnail of the camera's measurement rectangle. Subtracting
/// the mean and dividing by contrast makes motion detection insensitive to
/// webcam auto-exposure drift.
fn roi_luma_thumb(rgba: &[u8], width: usize, height: usize, n: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(n * n);
    if width == 0 || height == 0 || n == 0 || rgba.len() < width * height * 4 {
        return out;
    }
    let x0 = width * 28 / 100;
    let x1 = (width * 72 / 100).max(x0 + 1).min(width);
    let y0 = height * 28 / 100;
    let y1 = (height * 78 / 100).max(y0 + 1).min(height);
    for gy in 0..n {
        for gx in 0..n {
            let x = (x0 + (x1 - x0) * (2 * gx + 1) / (2 * n)).min(width - 1);
            let y = (y0 + (y1 - y0) * (2 * gy + 1) / (2 * n)).min(height - 1);
            let i = (y * width + x) * 4;
            out.push(
                0.2126 * rgba[i] as f32 + 0.7152 * rgba[i + 1] as f32 + 0.0722 * rgba[i + 2] as f32,
            );
        }
    }
    normalize_thumb(out, 8.0)
}

fn ir_luma_thumb(frame: &IrFrame, n: usize) -> Vec<f32> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut out = Vec::with_capacity(n * n);
    if w == 0 || h == 0 || n == 0 || frame.data.len() < w * h {
        return out;
    }
    let x0 = w * 28 / 100;
    let x1 = (w * 72 / 100).max(x0 + 1).min(w);
    let y0 = h * 28 / 100;
    let y1 = (h * 78 / 100).max(y0 + 1).min(h);
    for gy in 0..n {
        for gx in 0..n {
            let x = (x0 + (x1 - x0) * (2 * gx + 1) / (2 * n)).min(w - 1);
            let y = (y0 + (y1 - y0) * (2 * gy + 1) / (2 * n)).min(h - 1);
            out.push(frame.data[y * w + x] as f32);
        }
    }
    normalize_thumb(out, 0.75)
}

/// The webcam bit. Auto only wakes the camera when there is no colour-capable
/// ambient-light sensor; Sensor and Screen modes never touch it.
fn needs_camera(mode: PreferredMode, sensor_ready: bool) -> bool {
    match mode {
        PreferredMode::Camera => true,
        PreferredMode::Auto => !sensor_ready,
        PreferredMode::Sensor | PreferredMode::Screen => false,
    }
}

fn margin_x(w: f32) -> f32 {
    (w * 0.04).clamp(26.0, 64.0)
}

fn fit_size(painter: &Painter, text: &str, base: f32, min: f32, max_w: f32, weight: Weight) -> f32 {
    let mut size = base;
    while size > min && ui::text_width(painter, text, size, weight) > max_w {
        size -= 0.5;
    }
    size
}

/// Where are we in the white → black → white sequence?
fn scan_phase_at(e: f32, steps: [f32; 3]) -> (usize, f32) {
    let mut acc = 0.0;
    for (i, dur) in steps.iter().enumerate() {
        if e < acc + dur {
            return (i, (e - acc).max(0.0));
        }
        acc += dur;
    }
    (2, steps[2])
}

fn deck_n_for_width(w: f32) -> usize {
    let gap = 22.0;
    let card_w = 168.0;
    (((w - 96.0 + gap) / (card_w + gap)).floor() as usize).clamp(1, 7)
}

impl eframe::App for SwatchlightApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        if self.main_hwnd.is_none() {
            if let Some(hwnd) = platform::find_main_window() {
                let raw = hwnd.0 as isize;
                self.main_hwnd = Some(raw);
                if let Some(resident) = &self.resident {
                    resident.set_main_window(raw);
                }
            }
        }
        ctx.request_repaint_after(if self.hidden && self.dev.is_none() {
            Duration::from_secs(3600)
        } else {
            Duration::from_millis(16)
        });
        self.screen_width = ctx.input(|i| i.screen_rect.width()).max(1.0);

        // A title-bar/Alt+F4 close hides to the tray instead of killing the
        // resident hotkey. Only Ctrl+Q, the tray's Quit item, or an explicit
        // close after setting quit_requested actually exits.
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested && !self.quit_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_to_tray(ctx, now);
        }
        self.handle_resident_commands(ctx, now);
        let ctrl_q = ctx.input(|i| !i.modifiers.alt && i.modifiers.ctrl && i.key_pressed(Key::Q));
        if ctrl_q && !self.hidden {
            self.quit_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if !self.hidden || self.dev.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.sync(now);
        self.process_dev_screenshots(ctx);
        if self.picker.is_none() {
            self.advance(ctx, now);
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::TRANSPARENT))
            .show(ctx, |ui| {
                let painter = ui.painter().clone();
                let rect = ui.max_rect();
                if self.picker.is_some() {
                    self.ui_picker(ui, &painter, rect, ctx, now);
                    return;
                }
                let mut actions: Vec<Action> = Vec::new();
                match self.view {
                    View::Home => {
                        self.collect_home_keys(ctx, now, &mut actions);
                        self.ui_home(ui, &painter, rect, ctx, now, &mut actions);
                    }
                    View::History => {
                        self.collect_history_keys(ctx, &mut actions);
                        self.ui_history(ui, &painter, rect, now, &mut actions);
                    }
                    View::How => {
                        self.collect_how_keys(ctx, &mut actions);
                        self.ui_how(ui, &painter, rect, now, &mut actions);
                    }
                    View::Modes => {
                        self.collect_modes_keys(ctx, &mut actions);
                        self.ui_modes(ui, &painter, rect, now, &mut actions);
                    }
                }
                for action in actions {
                    self.apply_action(action, ctx, now);
                }
            });
        self.dev_tick(ctx, now);
        // Installer-created startup shortcuts pass --tray: let the first frame
        // finish, then retreat to the notification area.
        if self.start_hidden
            && !self.hidden_once
            && now.saturating_duration_since(self.started) >= Duration::from_millis(500)
        {
            self.hidden_once = true;
            self.hide_to_tray(ctx, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn camera_is_only_used_when_the_chosen_mode_needs_it() {
        assert!(needs_camera(PreferredMode::Camera, false));
        assert!(needs_camera(PreferredMode::Camera, true));
        assert!(!needs_camera(PreferredMode::Screen, false));
        assert!(!needs_camera(PreferredMode::Screen, true));
        assert!(!needs_camera(PreferredMode::Sensor, false));
        assert!(!needs_camera(PreferredMode::Sensor, true));
        assert!(needs_camera(PreferredMode::Auto, false));
        // A colour light sensor wins Auto, and the camera stays completely off.
        assert!(!needs_camera(PreferredMode::Auto, true));
    }

    #[test]
    fn scan_phase_boundaries_are_exact() {
        let steps = [0.55f32, 0.45, 0.45];
        assert_eq!(scan_phase_at(0.0, steps).0, 0);
        assert_eq!(scan_phase_at(0.549, steps).0, 0);
        assert_eq!(scan_phase_at(0.55, steps).0, 1);
        assert_eq!(scan_phase_at(0.999, steps).0, 1);
        assert_eq!(scan_phase_at(1.0, steps).0, 2);
        assert_eq!(scan_phase_at(1.44, steps).0, 2);
        assert_eq!(scan_phase_at(99.0, steps), (2, 0.45));
    }

    fn synthetic_rgba(block_x: usize, gain: u8) -> Vec<u8> {
        let (w, h) = (640usize, 480usize);
        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let mut v = (90 + (x % 64) + (y % 48)) as u8 + gain;
                if x >= block_x && x < block_x + 56 && y >= 170 && y < 290 {
                    v = 225 + gain;
                }
                let i = (y * w + x) * 4;
                out[i] = v;
                out[i + 1] = v;
                out[i + 2] = v;
                out[i + 3] = 255;
            }
        }
        out
    }

    #[test]
    fn targeting_motion_ignores_global_exposure_shifts() {
        let a = roi_luma_thumb(&synthetic_rgba(200, 0), 640, 480, AIM_GRID);
        let b = roi_luma_thumb(&synthetic_rgba(200, 12), 640, 480, AIM_GRID);
        assert!(
            mean_abs_diff(&a, &b) < 1e-4,
            "a brightness shift is not motion"
        );
    }

    #[test]
    fn targeting_motion_sees_a_moving_object() {
        let a = roi_luma_thumb(&synthetic_rgba(200, 0), 640, 480, AIM_GRID);
        let b = roi_luma_thumb(&synthetic_rgba(250, 0), 640, 480, AIM_GRID);
        let motion = mean_abs_diff(&a, &b);
        assert!(
            motion > AIM_RGB_STABLE,
            "movement score {motion} should exceed the lock threshold"
        );
    }

    #[test]
    fn ir_thumbnail_is_normalized_for_motion_tracking() {
        let frame_a = IrFrame {
            seq: 1,
            width: 640,
            height: 360,
            data: Arc::new(vec![12u8; 640 * 360]),
            min: 12,
            max: 12,
        };
        let mut lit = vec![12u8; 640 * 360];
        for y in 110..250 {
            for x in 200..380 {
                lit[y * 640 + x] = 80;
            }
        }
        let frame_b = IrFrame {
            seq: 2,
            width: 640,
            height: 360,
            data: Arc::new(lit.clone()),
            min: 12,
            max: 80,
        };
        let mut shifted = lit;
        for y in 110..250 {
            for x in 360..540 {
                shifted[y * 640 + x] = 80;
            }
        }
        let frame_c = IrFrame {
            seq: 3,
            width: 640,
            height: 360,
            data: Arc::new(shifted),
            min: 12,
            max: 80,
        };
        let ta = ir_luma_thumb(&frame_a, AIM_GRID);
        let tb = ir_luma_thumb(&frame_b, AIM_GRID);
        let tc = ir_luma_thumb(&frame_c, AIM_GRID);
        assert_eq!(ta.len(), AIM_GRID * AIM_GRID);
        assert!(mean_abs_diff(&tb, &tc) > 0.2);
    }
}
