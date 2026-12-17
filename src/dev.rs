//! Scripted UI smoke-test harness, enabled only by environment variables.
//!
//! Example:
//!   SWATCHLIGHT_DEV_SCRIPT="wait:600; shot:home; act:modes; wait:300; shot:modes"
//!   SWATCHLIGHT_SHOT_DIR=".cache/shots"
//!
//! It drives the same state actions the keyboard and buttons use and asks egui
//! for a framebuffer screenshot. It is not a normal user-facing feature.

use eframe::egui::ColorImage;
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum DevStep {
    Wait(u64),
    Shot(String),
    Act(String),
    PickerAt(f32, f32),
    PickerChoose,
    PickerCancel,
    Exit,
    Stay,
}

pub struct DevHarness {
    pub steps: VecDeque<DevStep>,
    pub next_at: Instant,
    pub shot_dir: PathBuf,
    pub exit_when_done: bool,
    pub done_since: Option<Instant>,
}

impl DevHarness {
    pub fn from_env(now: Instant) -> Option<Self> {
        let script = std::env::var("SWATCHLIGHT_DEV_SCRIPT").ok()?;
        let shot_dir = std::env::var_os("SWATCHLIGHT_SHOT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(".cache/shots"));
        let mut steps = VecDeque::new();
        for part in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let step = match part.split_once(':') {
                Some(("wait", arg)) => DevStep::Wait(arg.parse().unwrap_or(200)),
                Some(("shot", arg)) => DevStep::Shot(arg.to_string()),
                Some(("act", arg)) => DevStep::Act(arg.to_string()),
                Some(("picker_at", arg)) => {
                    let mut it = arg
                        .split(',')
                        .map(|v| v.trim().parse::<f32>().unwrap_or(0.5));
                    DevStep::PickerAt(it.next().unwrap_or(0.5), it.next().unwrap_or(0.5))
                }
                Some(("picker_choose", _)) => DevStep::PickerChoose,
                Some(("picker_cancel", _)) => DevStep::PickerCancel,
                Some(("stay", _)) => DevStep::Stay,
                _ if part == "exit" => DevStep::Exit,
                _ if part == "picker_choose" => DevStep::PickerChoose,
                _ if part == "picker_cancel" => DevStep::PickerCancel,
                _ => {
                    eprintln!("Swatchlight dev: ignoring unknown step {part:?}");
                    continue;
                }
            };
            steps.push_back(step);
        }
        eprintln!(
            "Swatchlight dev: {} steps; shots -> {}",
            steps.len(),
            shot_dir.display()
        );
        Some(Self {
            steps,
            next_at: now + Duration::from_millis(150),
            shot_dir,
            exit_when_done: true,
            done_since: None,
        })
    }
}

pub fn save_color_image(image: &ColorImage, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let [w, h] = image.size;
    let mut bytes = Vec::with_capacity(w * h * 4);
    for p in &image.pixels {
        bytes.extend_from_slice(&[p.r(), p.g(), p.b(), 255]);
    }
    image::save_buffer(
        path,
        &bytes,
        w as u32,
        h as u32,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(io::Error::other)
}
