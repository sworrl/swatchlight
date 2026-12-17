//! Windows ambient-light sensor backend (camera off).
//!
//! Windows 11 24H2 added CIE xy chromaticity to `LightSensorReading`. That is
//! what makes a camera-free glow reading possible on Windows: the same
//! white → black → white scan used for the webcam is performed on XYZ values
//! built from lux and chromaticity. Sensors that only report brightness cannot
//! see color, and plenty of PCs have no ambient light sensor at all — in both
//! cases the UI falls back to another capture mode.

use crate::color::xyz_from_lux_chromaticity;
use windows::Devices::Sensors::LightSensor;

#[derive(Clone, Debug, PartialEq)]
pub enum SensorStatus {
    Ready,
    Unavailable(String),
}

#[derive(Clone, Copy, Debug)]
pub struct SensorReading {
    pub xyz: [f64; 3],
}

pub struct LightSensorBackend {
    sensor: Option<LightSensor>,
    status: SensorStatus,
}

impl LightSensorBackend {
    pub fn probe() -> Self {
        let sensor = match LightSensor::GetDefault() {
            Ok(s) => s,
            Err(_) => {
                return Self {
                    sensor: None,
                    status: SensorStatus::Unavailable(
                        "No ambient light sensor was found (or it only reports brightness, not color)."
                            .into(),
                    ),
                };
            }
        };
        let (status, ok) = match sensor.GetCurrentReading() {
            Ok(reading) => match reading.Chromaticity() {
                Ok(chroma) => {
                    if chroma.Y > 0.0 && chroma.X > 0.0 && chroma.X + chroma.Y < 1.05 {
                        (SensorStatus::Ready, true)
                    } else {
                        (
                            SensorStatus::Unavailable(
                                "The light sensor reports no color chromaticity (this PC only exposes brightness)."
                                    .into(),
                            ),
                            false,
                        )
                    }
                }
                Err(_) => (
                    SensorStatus::Unavailable(
                        "The light sensor reports brightness only, not color, on this PC.".into(),
                    ),
                    false,
                ),
            },
            Err(e) => (
                SensorStatus::Unavailable(format!("The light sensor could not be read: {e}")),
                false,
            ),
        };
        Self {
            sensor: if ok { Some(sensor) } else { None },
            status,
        }
    }

    pub fn status(&self) -> SensorStatus {
        self.status.clone()
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.status, SensorStatus::Ready)
    }

    pub fn read(&self) -> Option<SensorReading> {
        let sensor = self.sensor.as_ref()?;
        let reading = sensor.GetCurrentReading().ok()?;
        let lux = reading.IlluminanceInLux().ok()?;
        let chroma = reading.Chromaticity().ok()?;
        let x = chroma.X;
        let y = chroma.Y;
        let xyz = xyz_from_lux_chromaticity(lux as f64, x, y)?;
        Some(SensorReading { xyz })
    }
}
