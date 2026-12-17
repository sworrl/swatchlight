//! Windows Hello IR camera capture through Media Foundation.
//!
//! The IR sensor is not in the normal webcam list: it is a KSCATEGORY_SENSOR_CAMERA
//! device, which Media Foundation exposes when MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_CATEGORY
//! is set. No Windows Hello biometric data or driver-private ioctl is used here:
//! this is the same public sensor-camera stream used by browsers for IR cameras.

use std::slice::from_raw_parts;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{GUID, PWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

const KSCATEGORY_SENSOR_CAMERA: GUID = GUID::from_u128(0x24e552d7_6523_47f7_a647_d3465bf1f5ca);

#[derive(Clone, Debug, PartialEq)]
pub enum IrStatus {
    Starting,
    Ready { name: String },
    Unavailable(String),
}

#[derive(Clone)]
pub struct IrFrame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    /// L8 luminance, top-down, width*height bytes.
    pub data: Arc<Vec<u8>>,
    pub min: u8,
    pub max: u8,
}

pub struct IrHandle {
    latest: Arc<Mutex<Option<IrFrame>>>,
    status: Arc<Mutex<IrStatus>>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl IrHandle {
    pub fn spawn() -> Self {
        let latest = Arc::new(Mutex::new(None));
        let status = Arc::new(Mutex::new(IrStatus::Starting));
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let latest_t = Arc::clone(&latest);
        let status_t = Arc::clone(&status);
        let stop_t = Arc::clone(&stop);
        let done_t = Arc::clone(&done);
        let join = thread::Builder::new()
            .name("swatchlight-ir".into())
            .spawn(move || {
                ir_worker(latest_t, status_t, stop_t);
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

    pub fn status(&self) -> IrStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| IrStatus::Unavailable("IR worker stopped".into()))
    }

    pub fn latest(&self) -> Option<IrFrame> {
        self.latest.lock().ok().and_then(|s| s.clone())
    }
}

impl Drop for IrHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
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

fn set_status(status: &Arc<Mutex<IrStatus>>, value: IrStatus) {
    if let Ok(mut s) = status.lock() {
        *s = value;
    }
}

unsafe fn allocated_string(base: *mut u16) -> String {
    if base.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *base.add(len) != 0 {
        len += 1;
    }
    let s = String::from_utf16_lossy(from_raw_parts(base, len));
    CoTaskMemFree(Some(base as *const core::ffi::c_void));
    s
}

fn ir_worker(
    latest: Arc<Mutex<Option<IrFrame>>>,
    status: Arc<Mutex<IrStatus>>,
    stop: Arc<AtomicBool>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            set_status(
                &status,
                IrStatus::Unavailable(format!("Media Foundation would not start: {e}")),
            );
            return;
        }
        let result = ir_worker_inner(&latest, &status, &stop);
        if let Err(reason) = result {
            set_status(&status, IrStatus::Unavailable(reason));
        }
        let _ = MFShutdown();
    }
}

unsafe fn ir_worker_inner(
    latest: &Arc<Mutex<Option<IrFrame>>>,
    status: &Arc<Mutex<IrStatus>>,
    stop: &Arc<AtomicBool>,
) -> Result<(), String> {
    let mut attrs: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attrs, 4).map_err(|e| format!("IR attributes: {e}"))?;
    let attrs = attrs.ok_or("IR attributes missing")?;
    attrs
        .SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
        .map_err(|e| format!("IR source type: {e}"))?;
    attrs
        .SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_CATEGORY,
            &KSCATEGORY_SENSOR_CAMERA,
        )
        .map_err(|e| format!("IR sensor-camera category: {e}"))?;
    let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    MFEnumDeviceSources(&attrs, &mut ptr, &mut count)
        .map_err(|e| format!("Could not enumerate the Windows Hello IR camera: {e}"))?;
    if count == 0 || ptr.is_null() {
        return Err("No Windows Hello IR camera was found in the sensor-camera class.".into());
    }
    let acts = from_raw_parts(ptr, count as usize);
    let mut chosen: Option<(IMFActivate, String)> = None;
    for a in acts.iter().flatten() {
        let mut name = PWSTR::null();
        let mut n = 0u32;
        let _ = a.GetAllocatedString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut name, &mut n);
        let s = allocated_string(name.0);
        if chosen.is_none() || s.to_lowercase().contains("ir") {
            chosen = Some((a.clone(), s));
        }
    }
    let Some((activate, name)) = chosen else {
        return Err("No usable Windows Hello IR camera was found.".into());
    };
    let source: IMFMediaSource = activate
        .ActivateObject()
        .map_err(|e| format!("Could not activate the IR camera: {e}"))?;
    let reader = MFCreateSourceReaderFromMediaSource(&source, None)
        .map_err(|e| format!("Could not create the IR reader: {e}"))?;
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    // The sensor-camera stream on this machine offers L8 directly. Keep the
    // native media type so no color-processing transform is needed.
    let native = reader
        .GetNativeMediaType(stream, 0)
        .map_err(|e| format!("Could not query the IR media type: {e}"))?;
    let subtype = native.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();
    if subtype != MFVideoFormat_L8 {
        return Err(format!(
            "This IR camera's native format is not L8 ({subtype:?}); not opening it as RGB."
        ));
    }
    let size = native.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
    let width = (size >> 32) as u32;
    let height = size as u32;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err("The IR camera reported an invalid frame size.".into());
    }
    reader
        .SetCurrentMediaType(stream, None, &native)
        .map_err(|e| format!("Could not start the IR stream: {e}"))?;
    let mut seq = 0u64;
    let mut first_ready = false;
    while !stop.load(Ordering::SeqCst) {
        let mut flags = 0u32;
        let mut ts = 0i64;
        let mut sample: Option<IMFSample> = None;
        reader
            .ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut ts),
                Some(&mut sample),
            )
            .map_err(|e| format!("The IR camera stopped: {e}"))?;
        if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            break;
        }
        let Some(sample) = sample else {
            continue;
        };
        let buffer = sample
            .ConvertToContiguousBuffer()
            .map_err(|e| format!("IR buffer: {e}"))?;
        let mut data_ptr = std::ptr::null_mut::<u8>();
        let mut len = 0u32;
        buffer
            .Lock(&mut data_ptr, None, Some(&mut len))
            .map_err(|e| format!("IR buffer lock: {e}"))?;
        let expected = (width as usize) * (height as usize);
        let bytes = if len as usize >= expected {
            from_raw_parts(data_ptr, expected).to_vec()
        } else {
            Vec::new()
        };
        let _ = buffer.Unlock();
        if bytes.len() != expected {
            continue;
        }
        let min = *bytes.iter().min().unwrap_or(&0);
        let max = *bytes.iter().max().unwrap_or(&0);
        seq = seq.wrapping_add(1);
        if let Ok(mut slot) = latest.lock() {
            *slot = Some(IrFrame {
                seq,
                width,
                height,
                data: Arc::new(bytes),
                min,
                max,
            });
        }
        if !first_ready {
            first_ready = true;
            set_status(status, IrStatus::Ready { name: name.clone() });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensor_camera_category_is_the_public_windows_hello_guid() {
        assert_eq!(
            KSCATEGORY_SENSOR_CAMERA.to_u128(),
            0x24e552d7_6523_47f7_a647_d3465bf1f5ca
        );
    }
}
