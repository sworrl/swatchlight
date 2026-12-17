use crate::color::ColorFormat;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferredMode {
    #[default]
    Auto,
    Camera,
    Sensor,
    Screen,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pick {
    pub rgb: [u8; 3],
    pub at: u64,
    pub mode: String,
    pub id: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub version: u32,
    pub preferred_mode: PreferredMode,
    /// White paper measured with the camera path, in linear-light sRGB.
    pub camera_ref_linear: Option<[f64; 3]>,
    /// White paper measured with the Windows light sensor, in relative XYZ.
    pub sensor_ref_xyz: Option<[f64; 3]>,
    pub picks: Vec<Pick>,
    pub format: ColorFormat,
    pub sound: bool,
    pub next_id: u32,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            version: 1,
            preferred_mode: PreferredMode::Auto,
            camera_ref_linear: None,
            sensor_ref_xyz: None,
            picks: Vec::new(),
            format: ColorFormat::Hex,
            sound: true,
            next_id: 1,
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("SWATCHLIGHT_STATE_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Swatchlight");
    }
    PathBuf::from(".swatchlight")
}

pub fn state_path() -> PathBuf {
    state_dir().join("state.json")
}

impl AppState {
    pub fn load() -> Self {
        let path = state_path();
        let Ok(text) = fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut s) => {
                // Keep the file bounded even if it was edited by hand.
                if s.picks.len() > 400 {
                    let keep = s.picks.len() - 400;
                    s.picks.drain(..keep);
                }
                if s.next_id == 0 {
                    s.next_id = s.picks.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                }
                s
            }
            Err(e) => {
                eprintln!(
                    "Swatchlight: ignoring unreadable state file {}: {e}",
                    path.display()
                );
                Self::default()
            }
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let dir = state_dir();
        fs::create_dir_all(&dir)?;
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = dir.join("state.json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(tmp, dir.join("state.json"))
    }

    pub fn record_pick(&mut self, rgb: [u8; 3], mode: &str) -> Pick {
        let id = self.next_id.max(1);
        self.next_id = id.saturating_add(1);
        let pick = Pick {
            rgb,
            at: unix_now(),
            mode: mode.to_string(),
            id,
        };
        self.picks.push(pick.clone());
        if self.picks.len() > 400 {
            let keep = self.picks.len() - 400;
            self.picks.drain(..keep);
        }
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sensible() {
        let s = AppState::default();
        assert_eq!(s.preferred_mode, PreferredMode::Auto);
        assert_eq!(s.format, ColorFormat::Hex);
        assert!(s.sound);
        assert!(s.picks.is_empty());
    }

    #[test]
    fn state_roundtrips_and_keeps_old_fields() {
        let mut s = AppState::default();
        s.preferred_mode = PreferredMode::Camera;
        s.camera_ref_linear = Some([0.4, 0.41, 0.42]);
        s.format = ColorFormat::Oklch;
        s.record_pick([209, 38, 57], "Camera glow");
        let json = serde_json::to_string(&s).unwrap();
        let back: AppState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.preferred_mode, PreferredMode::Camera);
        assert_eq!(back.format, ColorFormat::Oklch);
        assert_eq!(back.picks.len(), 1);
        assert_eq!(back.picks[0].rgb, [209, 38, 57]);
        // An older/minimal state with missing fields still loads.
        let old: AppState = serde_json::from_str("{\"version\":1}").unwrap();
        assert_eq!(old.preferred_mode, PreferredMode::Auto);
    }

    #[test]
    fn pick_ids_are_stable_and_increasing() {
        let mut s = AppState::default();
        let a = s.record_pick([1, 2, 3], "Camera glow");
        let b = s.record_pick([4, 5, 6], "Camera glow");
        assert_eq!(a.id, 1);
        assert_eq!(b.id, 2);
        assert_eq!(s.next_id, 3);
    }
}
