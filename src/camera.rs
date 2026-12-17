//! Webcam-as-color-sensor worker.
//!
//! The UI thread only reads the newest sample. A dedicated thread owns the
//! Media Foundation camera, decodes frames, and averages a central region of
//! the picture: the place an object pressed against the top of the screen ends
//! up in the camera's view. The camera indicator is on in this mode.

use nokhwa::pixel_format::RgbAFormat;
use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType,
};
use nokhwa::{query, Camera};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum CameraStatus {
    Starting,
    Ready { name: String },
    Unavailable(String),
}

#[derive(Clone, Debug)]
pub struct CameraSample {
    pub seq: u64,
    /// Region average in display-encoded sRGB, each channel in 0..1.
    pub rgb_encoded: [f64; 3],
    /// Full RGBA frame for the live targeting view. The frame is a normal
    /// camera picture and is only kept in memory while a measurement session
    /// has the camera open.
    pub preview: Arc<CameraPreview>,
}

#[derive(Debug)]
pub struct CameraPreview {
    pub width: usize,
    pub height: usize,
    pub rgba: Arc<Vec<u8>>,
}

pub struct CameraHandle {
    latest: Arc<Mutex<Option<CameraSample>>>,
    status: Arc<Mutex<CameraStatus>>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl CameraHandle {
    pub fn spawn() -> Self {
        let latest = Arc::new(Mutex::new(None));
        let status = Arc::new(Mutex::new(CameraStatus::Starting));
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let latest_t = Arc::clone(&latest);
        let status_t = Arc::clone(&status);
        let stop_t = Arc::clone(&stop);
        let done_t = Arc::clone(&done);

        let join = thread::Builder::new()
            .name("swatchlight-camera".into())
            .spawn(move || {
                camera_worker(latest_t, status_t, stop_t);
                done_t.store(true, Ordering::SeqCst);
            })
            .ok();

        Self {
            latest,
            status,
            stop,
            done,
            join,
        }
    }

    pub fn status(&self) -> CameraStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| CameraStatus::Unavailable("Camera thread stopped".into()))
    }

    pub fn latest(&self) -> Option<CameraSample> {
        self.latest.lock().ok().and_then(|s| s.clone())
    }
}

impl Drop for CameraHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Never let a wedged camera driver freeze the UI. Normally the worker
        // notices `stop` within one frame (33 ms) and closes the device; after
        // a short bounded wait the JoinHandle is detached so the thread can
        // finish on its own.
        let deadline = Instant::now() + Duration::from_millis(350);
        while !self.done.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        if self.done.load(Ordering::SeqCst) {
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

/// Enumerate cameras without opening one. `Ok(Some(name))` means Camera glow
/// has hardware available; the device itself stays dark until a measurement is
/// requested.
pub fn probe_camera() -> Result<Option<String>, String> {
    let cameras = query(ApiBackend::Auto).map_err(|e| format!("Could not list cameras: {e}"))?;
    Ok(choose_camera_index(&cameras).map(|i| cameras[i].human_name()))
}

fn set_status(status: &Arc<Mutex<CameraStatus>>, value: CameraStatus) {
    if let Ok(mut guard) = status.lock() {
        *guard = value;
    }
}

fn is_virtual_camera(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "virtual",
        "obs ",
        "obs-camera",
        "droidcam",
        "manycam",
        "snap camera",
        "xsplit",
        "nvidia broadcast",
        "iriun",
        "epoccam",
    ]
    .iter()
    .any(|needle| n.contains(needle))
}

pub fn choose_camera_index(cameras: &[nokhwa::utils::CameraInfo]) -> Option<usize> {
    // An explicit index is useful for development and for choosing between a
    // built-in and an external camera.
    if let Ok(raw) = std::env::var("SWATCHLIGHT_CAMERA_INDEX") {
        if let Ok(index) = raw.parse::<usize>() {
            if index < cameras.len() {
                return Some(index);
            }
        }
    }
    // Prefer a real webcam over virtual cameras such as OBS or phone-as-cam apps.
    cameras
        .iter()
        .enumerate()
        .find(|(_, c)| !is_virtual_camera(&c.human_name()))
        .map(|(i, _)| i)
        .or_else(|| (!cameras.is_empty()).then_some(0))
}

/// Prefer a modest, smooth format. The probe showed some webcams otherwise
/// pick a 1 fps, 2880 × 1800 YUYV mode, which is far too slow for a scan.
pub fn choose_format(formats: &[CameraFormat]) -> Option<CameraFormat> {
    let smooth = |f: &&CameraFormat| f.frame_rate() >= 24 && f.resolution().width_x <= 1920;
    if let Some(f) = formats.iter().filter(smooth).find(|f| {
        f.resolution().width_x == 640
            && f.resolution().height_y == 480
            && f.format() == FrameFormat::YUYV
    }) {
        return Some(*f);
    }
    if let Some(f) = formats
        .iter()
        .filter(smooth)
        .find(|f| f.resolution().width_x == 640 && f.resolution().height_y == 480)
    {
        return Some(*f);
    }
    if let Some(f) = formats
        .iter()
        .filter(smooth)
        .find(|f| f.resolution().width_x == 1280 && f.resolution().height_y == 720)
    {
        return Some(*f);
    }
    formats
        .iter()
        .filter(smooth)
        .filter(|f| f.resolution().width_x >= 320 && f.resolution().height_y >= 240)
        .min_by_key(|f| {
            let w = f.resolution().width_x as i64;
            let h = f.resolution().height_y as i64;
            (w - 640).abs() + (h - 480).abs() - (f.frame_rate().min(30) as i64)
        })
        .copied()
        .or_else(|| formats.first().copied())
}

/// Mean sRGB value of the middle of a camera frame. The region is generous
/// enough for an object held a few centimetres from a laptop webcam but ignores
/// the edges of the room.
pub fn roi_mean_rgba(rgba: &[u8], width: usize, height: usize) -> [f64; 3] {
    if width == 0 || height == 0 || rgba.len() < width.saturating_mul(height).saturating_mul(4) {
        return [0.0; 3];
    }
    let x0 = width * 28 / 100;
    let x1 = (width * 72 / 100).max(x0 + 1).min(width);
    let y0 = height * 28 / 100;
    let y1 = (height * 78 / 100).max(y0 + 1).min(height);
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for y in y0..y1 {
        let row = y * width * 4;
        for x in x0..x1 {
            let i = row + x * 4;
            sum[0] += rgba[i] as u64;
            sum[1] += rgba[i + 1] as u64;
            sum[2] += rgba[i + 2] as u64;
            n += 1;
        }
    }
    if n == 0 {
        return [0.0; 3];
    }
    [
        sum[0] as f64 / (n as f64 * 255.0),
        sum[1] as f64 / (n as f64 * 255.0),
        sum[2] as f64 / (n as f64 * 255.0),
    ]
}

fn camera_worker(
    latest: Arc<Mutex<Option<CameraSample>>>,
    status: Arc<Mutex<CameraStatus>>,
    stop: Arc<AtomicBool>,
) {
    let cameras = match query(ApiBackend::Auto) {
        Ok(c) => c,
        Err(e) => {
            set_status(
                &status,
                CameraStatus::Unavailable(format!("Could not list cameras: {e}")),
            );
            return;
        }
    };
    let Some(choice) = choose_camera_index(&cameras) else {
        set_status(
            &status,
            CameraStatus::Unavailable("No webcam was found on this PC.".to_string()),
        );
        return;
    };
    let name = cameras[choice].human_name();
    let index = CameraIndex::Index(choice as u32);
    let requested =
        RequestedFormat::new::<RgbAFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
    let mut camera = match Camera::new(index, requested) {
        Ok(c) => c,
        Err(e) => {
            set_status(
                &status,
                CameraStatus::Unavailable(format!("Could not open {name}: {e}")),
            );
            return;
        }
    };
    if let Ok(formats) = camera.compatible_camera_formats() {
        if let Some(format) = choose_format(&formats) {
            // If a camera refuses the preferred format it keeps its existing
            // one, which is fine; the scan works at any reasonable resolution.
            let wanted = [format.format()];
            let request =
                RequestedFormat::with_formats(RequestedFormatType::Exact(format), &wanted);
            let _ = camera.set_camera_requset(request);
        }
    }
    if let Err(e) = camera.open_stream() {
        set_status(
            &status,
            CameraStatus::Unavailable(format!("Could not start {name}: {e}")),
        );
        return;
    }

    let mut seq = 0u64;
    let mut first_frame: Option<Instant> = None;
    let mut black_since: Option<Instant> = None;
    let mut ready = false;
    let mut decode_failures = 0u32;

    while !stop.load(Ordering::SeqCst) {
        let frame = match camera.frame() {
            Ok(f) => f,
            Err(e) => {
                set_status(
                    &status,
                    CameraStatus::Unavailable(format!("{name} stopped: {e}")),
                );
                break;
            }
        };
        let decoded = match frame.decode_image::<RgbAFormat>() {
            Ok(d) => d,
            Err(e) => {
                decode_failures += 1;
                if decode_failures >= 8 {
                    set_status(
                        &status,
                        CameraStatus::Unavailable(format!("Could not decode {name}'s frames: {e}")),
                    );
                    break;
                }
                continue;
            }
        };
        decode_failures = 0;
        let (w, h) = (decoded.width() as usize, decoded.height() as usize);
        let raw = decoded.into_raw();
        let rgb_encoded = roi_mean_rgba(&raw, w, h);
        let preview = Arc::new(CameraPreview {
            width: w,
            height: h,
            rgba: Arc::new(raw),
        });
        let peak = rgb_encoded[0].max(rgb_encoded[1]).max(rgb_encoded[2]);
        let now = Instant::now();
        let first = *first_frame.get_or_insert(now);

        if peak < 0.012 {
            let since = *black_since.get_or_insert(now);
            // A real camera in a dark room still returns sensor noise; exact
            // zeroes almost always mean a privacy shutter, blocked permission,
            // or another app holding the device.
            if now.duration_since(since) > Duration::from_millis(2200)
                || (!ready && now.duration_since(first) > Duration::from_millis(3000))
            {
                let reason = if ready {
                    format!("{name} stopped returning a picture.")
                } else {
                    format!("{name} returned only black frames. Check its privacy shutter, Windows camera privacy, or whether another app is using it.")
                };
                set_status(&status, CameraStatus::Unavailable(reason));
                break;
            }
            continue;
        }

        black_since = None;
        seq = seq.wrapping_add(1);
        if !ready {
            ready = true;
            set_status(&status, CameraStatus::Ready { name: name.clone() });
        }
        if let Ok(mut slot) = latest.lock() {
            *slot = Some(CameraSample {
                seq,
                rgb_encoded,
                preview,
            });
        }
    }

    let _ = camera.stop_stream();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roi_ignores_edges_and_reports_mean() {
        // 100x100. Fill with blue at the edges and a red square in the middle.
        let (w, h) = (100usize, 100usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let center = (28..72).contains(&x) && (28..78).contains(&y);
                if center {
                    rgba[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
                } else {
                    rgba[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
        let mean = roi_mean_rgba(&rgba, w, h);
        assert!((mean[0] - 1.0).abs() < 1e-9);
        assert_eq!(mean[1], 0.0);
        assert_eq!(mean[2], 0.0);
    }

    #[test]
    fn roi_of_black_frame_is_zero() {
        let rgba = vec![0u8; 640 * 480 * 4];
        assert_eq!(roi_mean_rgba(&rgba, 640, 480), [0.0, 0.0, 0.0]);
        assert_eq!(roi_mean_rgba(&[], 0, 0), [0.0, 0.0, 0.0]);
    }

    #[test]
    fn format_preference_is_a_smooth_vga_mode() {
        use nokhwa::utils::Resolution;
        let f = |w, h, fps| CameraFormat::new_from(w, h, FrameFormat::YUYV, fps);
        let formats = vec![
            f(2880, 1800, 1),
            f(1280, 720, 30),
            f(640, 480, 30),
            f(640, 480, 15),
        ];
        assert_eq!(choose_format(&formats).unwrap().resolution().width_x, 640);
        assert_eq!(choose_format(&formats).unwrap().frame_rate(), 30);
        let formats = vec![f(1280, 720, 30), f(640, 480, 15)];
        assert_eq!(choose_format(&formats).unwrap().resolution().width_x, 1280);
        assert!(choose_format(&[]).is_none());
    }

    #[test]
    fn virtual_cameras_are_not_preferred() {
        let f = |name: &str| -> bool { is_virtual_camera(name) };
        assert!(f("OBS Virtual Camera"));
        assert!(f("DroidCam Source 3"));
        assert!(f("HawtDawg (Windows Virtual Camera)"));
        assert!(!f("Chicony USB2.0 Camera"));
        assert!(!f("Integrated Webcam"));
    }
}
