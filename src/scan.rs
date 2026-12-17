//! Pure scan math shared by the camera and light-sensor backends.
//!
//! A glow reading is three light levels: white, black, white. White is the
//! screen lit; black is the room alone. Subtracting black from the two white
//! readings leaves only screen light bounced off the object. Comparing the two
//! white readings catches movement. The actual units differ per backend (linear
//! sRGB for the camera, CIE XYZ for the sensor), so everything here is generic
//! over `[f64; 3]`.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanKind {
    Camera,
    Sensor,
}

impl ScanKind {
    fn luminance(self, v: [f64; 3]) -> f64 {
        match self {
            Self::Camera => 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2],
            Self::Sensor => v[1],
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScanData {
    kind: ScanKind,
    phases: [Vec<[f64; 3]>; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScanSummary {
    pub white1: [f64; 3],
    pub black: [f64; 3],
    pub white2: [f64; 3],
    pub bounce: [f64; 3],
    pub bounce_lum: f64,
    pub drift: f64,
    pub counts: [usize; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScanProblem {
    Incomplete,
    TooDark,
    Moved { drift: f64 },
}

fn mean(values: &[[f64; 3]]) -> Option<[f64; 3]> {
    if values.is_empty() {
        return None;
    }
    let mut sum = [0.0; 3];
    for v in values {
        for i in 0..3 {
            sum[i] += v[i];
        }
    }
    let n = values.len() as f64;
    Some([sum[0] / n, sum[1] / n, sum[2] / n])
}

impl ScanData {
    pub fn new(kind: ScanKind) -> Self {
        Self {
            kind,
            phases: [Vec::new(), Vec::new(), Vec::new()],
        }
    }

    pub fn add(&mut self, phase: usize, value: [f64; 3]) {
        if phase < 3 && value.iter().all(|v| v.is_finite()) {
            self.phases[phase].push(value);
        }
    }

    pub fn counts(&self) -> [usize; 3] {
        [
            self.phases[0].len(),
            self.phases[1].len(),
            self.phases[2].len(),
        ]
    }

    /// The current best estimate while the scan is still running, used to tint
    /// the progress line. Returns None before the first white sample.
    pub fn estimate_bounce(&self) -> Option<[f64; 3]> {
        let w1 = mean(&self.phases[0])?;
        let w2 = mean(&self.phases[2]);
        let whites = match w2 {
            Some(w2) => [
                (w1[0] + w2[0]) / 2.0,
                (w1[1] + w2[1]) / 2.0,
                (w1[2] + w2[2]) / 2.0,
            ],
            None => w1,
        };
        let black = mean(&self.phases[1]).unwrap_or([0.0; 3]);
        Some([
            (whites[0] - black[0]).max(0.0),
            (whites[1] - black[1]).max(0.0),
            (whites[2] - black[2]).max(0.0),
        ])
    }

    pub fn summary(&self) -> Option<ScanSummary> {
        let w1 = mean(&self.phases[0])?;
        let b = mean(&self.phases[1])?;
        let w2 = mean(&self.phases[2])?;
        let w = [
            (w1[0] + w2[0]) / 2.0,
            (w1[1] + w2[1]) / 2.0,
            (w1[2] + w2[2]) / 2.0,
        ];
        let bounce = [
            (w[0] - b[0]).max(0.0),
            (w[1] - b[1]).max(0.0),
            (w[2] - b[2]).max(0.0),
        ];
        let bounce_lum = self.kind.luminance(bounce).max(0.0);
        let drift = (self.kind.luminance(w1) - self.kind.luminance(w2)).abs()
            / self.kind.luminance(bounce).max(1e-9);
        Some(ScanSummary {
            white1: w1,
            black: b,
            white2: w2,
            bounce,
            bounce_lum,
            drift,
            counts: self.counts(),
        })
    }

    /// Validate a finished scan. `min_bounce` is in backend units; the caller
    /// passes the reference-scaled threshold (or a small absolute floor when
    /// there is no calibration yet).
    pub fn finish(&self, min_bounce: f64, max_drift: f64) -> Result<ScanSummary, ScanProblem> {
        let Some(s) = self.summary() else {
            return Err(ScanProblem::Incomplete);
        };
        if s.bounce_lum < min_bounce {
            return Err(ScanProblem::TooDark);
        }
        if !s.drift.is_finite() || s.drift > max_drift + 1e-9 {
            return Err(ScanProblem::Moved { drift: s.drift });
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(kind: ScanKind, w1: [f64; 3], b: [f64; 3], w2: [f64; 3], n: usize) -> ScanData {
        let mut d = ScanData::new(kind);
        for _ in 0..n {
            d.add(0, w1);
            d.add(1, b);
            d.add(2, w2);
        }
        d
    }

    #[test]
    fn black_frame_is_subtracted() {
        let d = feed(
            ScanKind::Camera,
            [0.50, 0.30, 0.12],
            [0.08, 0.08, 0.08],
            [0.52, 0.32, 0.14],
            4,
        );
        let s = d.finish(0.01, 0.35).unwrap();
        assert!((s.bounce[0] - 0.43).abs() < 1e-9);
        assert!((s.bounce[1] - 0.23).abs() < 1e-9);
        assert!((s.bounce[2] - 0.05).abs() < 1e-9);
        assert_eq!(s.counts, [4, 4, 4]);
    }

    #[test]
    fn camera_luminance_weights_channels() {
        let d = feed(
            ScanKind::Camera,
            [0.4, 0.0, 0.0],
            [0.0; 3],
            [0.4, 0.0, 0.0],
            1,
        );
        let s = d.summary().unwrap();
        assert!((s.bounce_lum - 0.2126 * 0.4).abs() < 1e-12);
    }

    #[test]
    fn sensor_luminance_is_y() {
        let d = feed(
            ScanKind::Sensor,
            [10.0, 20.0, 30.0],
            [1.0, 2.0, 3.0],
            [10.0, 20.0, 30.0],
            1,
        );
        let s = d.summary().unwrap();
        assert!((s.bounce_lum - 18.0).abs() < 1e-12);
    }

    #[test]
    fn rejecting_a_dark_result() {
        let d = feed(
            ScanKind::Camera,
            [0.02, 0.02, 0.02],
            [0.02, 0.02, 0.02],
            [0.02, 0.02, 0.02],
            2,
        );
        assert_eq!(d.finish(0.01, 0.35), Err(ScanProblem::TooDark));
    }

    #[test]
    fn rejecting_movement_between_whites() {
        let d = feed(
            ScanKind::Camera,
            [0.5, 0.5, 0.5],
            [0.0; 3],
            [0.2, 0.2, 0.2],
            2,
        );
        match d.finish(0.01, 0.35) {
            Err(ScanProblem::Moved { drift }) => assert!((drift - 0.3 / 0.35).abs() < 1e-9),
            other => panic!("expected moved, got {other:?}"),
        }
        // Exactly at the threshold is still accepted.
        // |w1 - w2| / ((w1 + w2) / 2) == 0.35 when w2 = 0.5 * (1 - 0.35/2) / (1 + 0.35/2).
        let w2 = 0.5 * (1.0 - 0.175) / (1.0 + 0.175);
        let d = feed(ScanKind::Camera, [0.5, 0.5, 0.5], [0.0; 3], [w2, w2, w2], 1);
        assert!(d.finish(0.01, 0.35).is_ok());
    }

    #[test]
    fn missing_phase_is_incomplete() {
        let mut d = ScanData::new(ScanKind::Camera);
        d.add(0, [0.5; 3]);
        d.add(1, [0.1; 3]);
        assert_eq!(d.finish(0.01, 0.35), Err(ScanProblem::Incomplete));
        assert!(d.summary().is_none());
    }

    #[test]
    fn estimate_uses_available_whites() {
        let mut d = ScanData::new(ScanKind::Camera);
        assert!(d.estimate_bounce().is_none());
        d.add(0, [0.6, 0.4, 0.2]);
        let e = d.estimate_bounce().unwrap();
        assert_eq!(e, [0.6, 0.4, 0.2]);
        d.add(1, [0.1, 0.1, 0.1]);
        let e = d.estimate_bounce().unwrap();
        assert!((e[0] - 0.5).abs() < 1e-12);
        d.add(2, [0.4, 0.4, 0.4]);
        let e = d.estimate_bounce().unwrap();
        assert!((e[0] - 0.4).abs() < 1e-12);
    }
}
