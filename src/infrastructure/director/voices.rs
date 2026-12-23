//! Hears who speaks in short windows of a recording, with two models of
//! pyannote's "community-1": one that tells when up to three people speak
//! (segmentation 3.0), and one that describes a voice (WeSpeaker ResNet34).

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor;

use super::tones::RATE;
use crate::domain::director::voices::{
    first_frame, Heard, VoiceSpace, AT_ONCE, FRAMES, VOICE, WINDOW,
};

/// Seconds from one window to the next. The reference uses one; with two an
/// hour takes half the time.
pub const EVERY: f64 = 2.0;
const SAMPLES: usize = WINDOW as usize * RATE;
/// A voice heard in fewer frames can't be described.
const LEAST: usize = 2;

pub struct Listener {
    pub speaks: Session,
    pub pitches: Session,
    pub describes: Session,
}

impl Listener {
    /// What is heard in the window that starts at so many seconds.
    pub fn listen(&mut self, samples: &[i16], start: f64) -> ort::Result<Heard> {
        let first = (start * RATE as f64) as usize;
        let sound: Vec<f32> = (first..first + SAMPLES)
            .map(|at| f32::from(samples.get(at).copied().unwrap_or(0)) / 32_768.0)
            .collect();
        let sound = Tensor::from_array(([1usize, 1, SAMPLES], sound))?;
        let found = self.speaks.run(ort::inputs!["input" => &sound])?;
        let likely = found["output"].try_extract_tensor::<f32>()?.1;
        let speaking: Vec<[bool; AT_ONCE]> = likely
            .as_chunks::<7>()
            .0
            .iter()
            .take(FRAMES)
            .map(|likely| {
                // Nobody, one of the three, or two of them.
                const WHO: [[bool; AT_ONCE]; 7] = [
                    [false, false, false],
                    [true, false, false],
                    [false, true, false],
                    [false, false, true],
                    [true, true, false],
                    [true, false, true],
                    [false, true, true],
                ];
                let best = (0..7).max_by(|a, b| likely[*a].total_cmp(&likely[*b]));
                WHO[best.unwrap_or(0)]
            })
            .collect();
        drop(found);
        let mut heard = Heard {
            from: first_frame(start),
            voices: [None, None, None],
            speaking,
        };
        let frames = |who: usize, alone: bool| {
            let counts = move |frame: &[bool; AT_ONCE]| {
                frame[who] && (!alone || frame.iter().filter(|s| **s).count() == 1)
            };
            heard.speaking.iter().map(counts).collect::<Vec<_>>()
        };
        let count = |frames: &[bool]| frames.iter().filter(|s| **s).count();
        let mut masks = Vec::with_capacity(AT_ONCE * FRAMES);
        let mut there = [false; AT_ONCE];
        for (who, there) in there.iter_mut().enumerate() {
            let mut best = frames(who, true);
            if count(&best) <= LEAST {
                best = frames(who, false);
            }
            *there = count(&best) > 0;
            best.resize(FRAMES, false);
            masks.extend(best.into_iter().map(|s| if s { 1.0f32 } else { 0.0 }));
        }
        if there == [false; AT_ONCE] {
            return Ok(heard);
        }
        let pitches = self.pitches.run(ort::inputs!["waveform" => &sound])?;
        let masks = Tensor::from_array(([AT_ONCE, FRAMES], masks))?;
        let described = self
            .describes
            .run(ort::inputs!["fbank" => &pitches["fbank"], "masks" => masks])?;
        let voices = described["output"].try_extract_tensor::<f32>()?.1;
        for (who, voice) in voices
            .as_chunks::<VOICE>()
            .0
            .iter()
            .take(AT_ONCE)
            .enumerate()
        {
            if there[who] && voice.iter().all(|v| v.is_finite()) {
                heard.voices[who] = Some(voice.to_vec());
            }
        }
        Ok(heard)
    }
}

/// Where the windows of a recording of so many samples start, in seconds.
pub fn starts(samples: usize) -> Vec<f64> {
    let length = samples as f64 / RATE as f64;
    let more = ((length - WINDOW) / EVERY).ceil().max(0.0) as usize;
    (0..=more).map(|number| number as f64 * EVERY).collect()
}

/// The numbers in a NumPy file.
fn numbers(path: &Path) -> Result<Vec<f64>, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let broken = || format!("{name} can't be read");
    let file = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    if file.get(..8) != Some(b"\x93NUMPY\x01\x00") {
        return Err(broken());
    }
    let length = usize::from(u16::from_le_bytes([file[8], file[9]]));
    let header = file.get(10..10 + length).ok_or_else(broken)?;
    let header = String::from_utf8_lossy(header);
    let data = &file[10 + length..];
    if header.contains("'fortran_order': True") {
        return Err(broken());
    }
    if header.contains("'<f8'") {
        let values = data.as_chunks::<8>().0.iter();
        Ok(values.map(|v| f64::from_le_bytes(*v)).collect())
    } else if header.contains("'<f4'") {
        let values = data.as_chunks::<4>().0.iter();
        Ok(values.map(|v| f64::from(f32::from_le_bytes(*v))).collect())
    } else {
        Err(broken())
    }
}

/// How voices differ, from the files in a folder.
pub fn space(folder: &Path) -> Result<VoiceSpace, String> {
    let read = |name: &str| numbers(&folder.join(name));
    let space = VoiceSpace {
        mean: read("plda_mean1.npy")?,
        across: read("plda_lda.npy")?,
        mean_across: read("plda_mean2.npy")?,
        middle: read("plda_mu.npy")?,
        turned: read("plda_tr.npy")?,
        differ: read("plda_psi.npy")?,
    };
    match space.fits() {
        true => Ok(space),
        false => Err("the model of voices is incomplete".into()),
    }
}
