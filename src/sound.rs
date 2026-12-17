//! Tiny synthesized cues, played through winmm without any audio files.

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

pub struct SoundBank {
    pub enabled: bool,
    done: Vec<u8>,
    tick: Vec<u8>,
    fail: Vec<u8>,
}

impl SoundBank {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            done: make_sound(
                &[
                    (523.25, 0.00, 0.40, 0.15),
                    (659.25, 0.10, 0.40, 0.14),
                    (783.99, 0.20, 0.42, 0.14),
                    (1046.50, 0.33, 0.62, 0.17),
                ],
                1.05,
            ),
            tick: make_sound(&[(1480.0, 0.0, 0.035, 0.08)], 0.055),
            fail: make_sound(
                &[(392.0, 0.0, 0.13, 0.10), (311.13, 0.10, 0.22, 0.10)],
                0.36,
            ),
        }
    }

    fn play(&self, bytes: &[u8]) {
        if !self.enabled {
            return;
        }
        // SND_ASYNC returns immediately and winmm copies the memory before the
        // next call; a new cue interrupts the previous one.
        unsafe {
            let _ = PlaySoundW(
                PCWSTR(bytes.as_ptr() as *const u16),
                None,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }

    pub fn done(&self) {
        self.play(&self.done);
    }

    pub fn tick(&self) {
        self.play(&self.tick);
    }

    pub fn fail(&self) {
        self.play(&self.fail);
    }
}

/// Build a 16-bit mono PCM WAV completely in memory.
fn make_sound(notes: &[(f64, f64, f64, f64)], total: f64) -> Vec<u8> {
    let rate = 44_100u32;
    let frames = (total * rate as f64).ceil() as usize;
    let mut samples = vec![0.0f64; frames];

    for &(freq, start, dur, gain) in notes {
        let first = (start * rate as f64) as usize;
        let count = (dur * rate as f64) as usize;
        for i in 0..count {
            let t = i as f64 / rate as f64;
            let attack = (t / 0.012).min(1.0);
            let decay = (-t / (dur * 0.33)).exp();
            let tone = (2.0 * std::f64::consts::PI * freq * t).sin()
                + 0.14 * (2.0 * std::f64::consts::PI * freq * 2.0 * t).sin();
            if let Some(slot) = samples.get_mut(first + i) {
                *slot += gain * attack * decay * tone;
            }
        }
    }

    let mut pcm = Vec::with_capacity(frames * 2);
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32_767.0) as i16;
        pcm.extend_from_slice(&v.to_le_bytes());
    }

    let mut wav = Vec::with_capacity(44 + pcm.len());
    let data_len = pcm.len() as u32;
    let riff_len = 36 + data_len;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_wav_has_valid_header() {
        let wav = make_sound(&[(440.0, 0.0, 0.1, 0.2)], 0.15);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert_eq!(wav.len(), 44 + data_len);
        assert!(data_len > 0);
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize,
            wav.len() - 8
        );
    }
}
