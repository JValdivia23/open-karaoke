//! Offline song analysis: musical key detection and a basic centre-channel
//! vocal remover (the fallback when AI separation can't run).

use super::fx::{Biquad, Shape};
use super::pitch::PitchDetector;
use realfft::RealFftPlanner;
use serde::{Deserialize, Serialize};

pub fn mono(stereo: &[f32]) -> Vec<f32> {
    stereo.chunks_exact(2).map(|f| (f[0] + f[1]) * 0.5).collect()
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct KeyEstimate {
    /// Pitch class of the tonic, 0 = C.
    pub tonic: u8,
    pub minor: bool,
    /// 0..1, gap between the best and runner-up correlation.
    pub confidence: f32,
}

/// Krumhansl–Kessler key-finding over a whole-song chromagram.
pub fn detect_key(mono: &[f32], fs: u32) -> KeyEstimate {
    const MAJOR: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
    let n = 8192;
    let mut planner = RealFftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(n);
    let mut frame = fft.make_input_vec();
    let mut spec = fft.make_output_vec();
    let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect();
    // Precompute the pitch class of each useful bin (≈ 55 Hz – 2 kHz).
    let bin_pc: Vec<Option<usize>> = (0..n / 2 + 1)
        .map(|k| {
            let f = k as f32 * fs as f32 / n as f32;
            if (55.0..2000.0).contains(&f) {
                Some(((12.0 * (f / 440.0).log2() + 69.0).round() as i32).rem_euclid(12) as usize)
            } else {
                None
            }
        })
        .collect();

    let mut chroma = [0f32; 12];
    let mut start = 0;
    while start + n <= mono.len() {
        for i in 0..n {
            frame[i] = mono[start + i] * window[i];
        }
        if fft.process(&mut frame, &mut spec).is_ok() {
            let mut local = [0f32; 12];
            for (k, c) in spec.iter().enumerate() {
                if let Some(pc) = bin_pc[k] {
                    local[pc] += c.norm();
                }
            }
            // Normalise per frame so loud sections don't dominate.
            let sum: f32 = local.iter().sum();
            if sum > 1e-6 {
                for (a, b) in chroma.iter_mut().zip(local) {
                    *a += b / sum;
                }
            }
        }
        start += n;
    }

    fn corr(a: &[f32; 12], b: &[f32; 12], rot: usize) -> f32 {
        let ma = a.iter().sum::<f32>() / 12.0;
        let mb = b.iter().sum::<f32>() / 12.0;
        let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let x = a[(i + rot) % 12] - ma;
            let y = b[i] - mb;
            num += x * y;
            da += x * x;
            db += y * y;
        }
        num / (da * db).sqrt().max(1e-9)
    }

    let mut scores: Vec<(f32, u8, bool)> = Vec::with_capacity(24);
    for tonic in 0..12 {
        scores.push((corr(&chroma, &MAJOR, tonic), tonic as u8, false));
        scores.push((corr(&chroma, &MINOR, tonic), tonic as u8, true));
    }
    scores.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let (best, tonic, minor) = scores[0];
    KeyEstimate { tonic, minor, confidence: ((best - scores[1].0) * 4.0).clamp(0.0, 1.0) }
}

/// Basic karaoke effect: removes centre-panned content (usually the lead
/// vocal) while keeping the bass and kick, which are also centred.
pub fn remove_center(stereo: &[f32], fs: u32) -> Vec<f32> {
    let mut lp1 = Biquad::default();
    let mut lp2 = Biquad::default();
    lp1.set(Shape::LowPass, 140.0, 0.707, fs as f32);
    lp2.set(Shape::LowPass, 140.0, 0.707, fs as f32);
    let mut out = Vec::with_capacity(stereo.len());
    for f in stereo.chunks_exact(2) {
        let mid = (f[0] + f[1]) * 0.5;
        let side = (f[0] - f[1]) * 0.5;
        let bass = lp2.run(lp1.run(mid));
        out.push(bass + side * 1.4);
        out.push(bass - side * 1.4);
    }
    out
}

/// A segmented note bar from the original singer's isolated vocal track.
#[derive(Clone, Copy, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct MelodyNote {
    /// Start time in original song seconds.
    pub start: f32,
    /// End time in original song seconds.
    pub end: f32,
    /// Median pitch of the note in fractional MIDI (e.g. 69.0 = A4).
    pub midi: f32,
}

/// Ground-truth pitch reference extracted from the isolated vocal stem.
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceMelody {
    /// Time step between consecutive `contour` entries (seconds, typically 0.02).
    pub hop_sec: f32,
    /// Smoothed pitch contour in fractional MIDI (`0.0` when unvoiced/silent).
    pub contour: Vec<f32>,
    /// Quantised note bars for piano-roll display.
    pub notes: Vec<MelodyNote>,
}

impl ReferenceMelody {
    /// Look up the original singer's pitch at `orig_sec` (original song time).
    pub fn pitch_at(&self, orig_sec: f64) -> Option<f32> {
        if self.hop_sec <= 0.0 || self.contour.is_empty() || orig_sec < 0.0 {
            return None;
        }
        let idx = (orig_sec / self.hop_sec as f64).round() as usize;
        let m = *self.contour.get(idx)?;
        (m > 0.0).then_some(m)
    }
}

/// Incremental pitch tracker for extracting the original singer's melody
/// either in one pass or chunk-by-chunk during streaming AI separation.
pub struct MelodyExtractor {
    hp: Biquad,
    detector: PitchDetector,
    hop_sec: f32,
    raw: Vec<(f32, f32, f32)>, // (midi_or_0, rms, clarity)
}

impl MelodyExtractor {
    pub fn new(fs: u32) -> Self {
        let mut hp = Biquad::default();
        hp.set(Shape::HighPass, 75.0, 0.707, fs as f32);
        let hop = ((fs as f32 * 0.02).round() as usize).max(64);
        let mut detector = PitchDetector::with_hop(fs as f32, hop);
        detector.cutoff = 0.86;
        Self { hp, detector, hop_sec: hop as f32 / fs as f32, raw: Vec::new() }
    }

    /// Feed interleaved stereo samples from the isolated vocal stem.
    pub fn push_stereo(&mut self, stereo: &[f32]) {
        for f in stereo.chunks_exact(2) {
            let m = self.hp.run((f[0] + f[1]) * 0.5);
            if let Some(est) = self.detector.push(m) {
                let midi = if est.freq > 0.0 { 69.0 + 12.0 * (est.freq / 440.0).log2() } else { 0.0 };
                self.raw.push((midi, est.rms, est.clarity));
            }
        }
    }

    /// Produce a cleaned contour and note bars from all samples pushed so far.
    pub fn snapshot(&self) -> ReferenceMelody {
        let n = self.raw.len();
        if n == 0 {
            return ReferenceMelody { hop_sec: self.hop_sec, contour: Vec::new(), notes: Vec::new() };
        }

        // Adaptive vocal RMS gate: reject faint instrumental bleed.
        let mut rms_vals: Vec<f32> = self.raw.iter().map(|r| r.1).filter(|&v| v > 1e-4).collect();
        let rms_floor = if rms_vals.is_empty() {
            0.015
        } else {
            rms_vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p95 = rms_vals[(rms_vals.len() * 95 / 100).min(rms_vals.len() - 1)];
            (p95 * 0.10).max(0.008)
        };

        let mut voiced: Vec<f32> = self
            .raw
            .iter()
            .map(|&(midi, rms, clarity)| {
                // Keep vocal range ~E2 (40) .. E6 (88) with strong periodicity.
                if midi >= 40.0 && midi <= 88.0 && rms >= rms_floor && clarity >= 0.72 {
                    midi
                } else {
                    0.0
                }
            })
            .collect();

        // 5-frame (100 ms) median filter over voiced frames to eliminate octave slips.
        let mut smooth = vec![0.0f32; n];
        let mut win = [0.0f32; 5];
        for i in 0..n {
            if voiced[i] <= 0.0 {
                continue;
            }
            let mut k = 0;
            let lo = i.saturating_sub(2);
            let hi = (i + 2).min(n - 1);
            for v in &voiced[lo..=hi] {
                if *v > 0.0 {
                    win[k] = *v;
                    k += 1;
                }
            }
            if k >= 3 {
                win[..k].sort_by(|a, b| a.partial_cmp(b).unwrap());
                smooth[i] = win[k / 2];
            }
        }

        // Drop isolated voiced blips shorter than 3 frames (60 ms).
        let mut i = 0;
        while i < n {
            if smooth[i] > 0.0 {
                let start = i;
                while i < n && smooth[i] > 0.0 {
                    i += 1;
                }
                if i - start < 3 {
                    for v in &mut smooth[start..i] {
                        *v = 0.0;
                    }
                }
            } else {
                i += 1;
            }
        }
        // Shift left by 1 frame (~16 ms window half-width) so timestamps align with audio onset.
        if n > 1 {
            voiced.clear();
            voiced.extend_from_slice(&smooth[1..]);
            voiced.push(0.0);
        } else {
            voiced = smooth;
        }

        // Segment into clean piano-roll note bars.
        let hop = self.hop_sec;
        let mut notes: Vec<MelodyNote> = Vec::new();
        let mut cur_start = 0usize;
        let mut cur_vals: Vec<f32> = Vec::new();
        let mut gap = 0usize;

        let flush = |notes: &mut Vec<MelodyNote>, start: usize, end: usize, vals: &mut Vec<f32>| {
            if vals.len() >= 4 {
                vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let med = vals[vals.len() / 2];
                // Round lightly toward semitone when within 25 cents, otherwise keep natural center.
                let nearest = med.round();
                let midi = if (med - nearest).abs() < 0.28 { nearest } else { (med * 2.0).round() * 0.5 };
                let s = start as f32 * hop;
                let e = end as f32 * hop;
                if e - s >= 0.075 {
                    notes.push(MelodyNote { start: s, end: e, midi });
                }
            }
            vals.clear();
        };

        let mut last_voiced = 0usize;
        for (idx, &m) in voiced.iter().enumerate() {
            if m <= 0.0 {
                if !cur_vals.is_empty() {
                    gap += 1;
                    // Bridge tiny <= 2-frame (40 ms) consonant dips; otherwise close the note.
                    if gap > 2 {
                        flush(&mut notes, cur_start, last_voiced + 1, &mut cur_vals);
                        gap = 0;
                    }
                }
                continue;
            }
            if cur_vals.is_empty() {
                cur_start = idx;
                cur_vals.push(m);
                last_voiced = idx;
                gap = 0;
                continue;
            }
            // Compare against running median of current note.
            let ref_m = {
                let mut tmp = cur_vals.clone();
                tmp.sort_by(|a, b| a.partial_cmp(b).unwrap());
                tmp[tmp.len() / 2]
            };
            if (m - ref_m).abs() <= 0.72 {
                cur_vals.push(m);
                last_voiced = idx;
                gap = 0;
            } else {
                flush(&mut notes, cur_start, last_voiced + 1, &mut cur_vals);
                cur_start = idx;
                cur_vals.push(m);
                last_voiced = idx;
                gap = 0;
            }
        }
        if !cur_vals.is_empty() {
            flush(&mut notes, cur_start, last_voiced + 1, &mut cur_vals);
        }

        // Round contour entries to 0.01 semitone for compact JSON serialization.
        let contour = voiced.into_iter().map(|v| if v > 0.0 { (v * 100.0).round() * 0.01 } else { 0.0 }).collect();
        ReferenceMelody { hop_sec: hop, contour, notes }
    }
}

/// Extract the original singer's pitch contour and note bars from an isolated stereo vocal stem.
pub fn extract_melody(stereo_vox: &[f32], fs: u32) -> ReferenceMelody {
    let mut ex = MelodyExtractor::new(fs);
    ex.push_stereo(stereo_vox);
    ex.snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freqs: &[f32], secs: f32, fs: u32) -> Vec<f32> {
        (0..(secs * fs as f32) as usize)
            .map(|i| {
                let t = i as f32 / fs as f32;
                freqs.iter().map(|f| (std::f32::consts::TAU * f * t).sin()).sum::<f32>() * 0.1
            })
            .collect()
    }

    #[test]
    fn finds_a_minor_from_triads() {
        let fs = 22_050;
        // i – iv – v – i in A minor.
        let mut sig = tone(&[220.0, 261.63, 329.63], 2.0, fs);
        sig.extend(tone(&[293.66, 349.23, 440.0], 2.0, fs));
        sig.extend(tone(&[329.63, 392.0, 493.88], 2.0, fs));
        sig.extend(tone(&[220.0, 261.63, 329.63], 2.0, fs));
        let k = detect_key(&sig, fs);
        assert_eq!((k.tonic, k.minor), (9, true), "{k:?}");
    }

    #[test]
    fn extracts_reference_melody_notes() {
        let fs = 44_100u32;
        let synth = |freq: f32, secs: f32| -> Vec<f32> {
            (0..(secs * fs as f32) as usize)
                .flat_map(|i| {
                    let t = i as f32 / fs as f32;
                    let v = (1..6)
                        .map(|h| (std::f32::consts::TAU * freq * h as f32 * t).sin() / h as f32)
                        .sum::<f32>()
                        * 0.25;
                    [v, v]
                })
                .collect()
        };
        // A4 (69) for 0.4 s, silence 0.15 s, C5 (72) for 0.4 s.
        let mut vox = synth(440.0, 0.4);
        vox.extend(vec![0.0; (0.15 * fs as f32) as usize * 2]);
        vox.extend(synth(523.25, 0.4));

        let mel = extract_melody(&vox, fs);
        assert_eq!(mel.notes.len(), 2, "{:?}", mel.notes);
        assert!((mel.notes[0].midi - 69.0).abs() < 0.2, "{:?}", mel.notes[0]);
        assert!((mel.notes[1].midi - 72.0).abs() < 0.2, "{:?}", mel.notes[1]);
        assert!((mel.pitch_at(0.2).unwrap() - 69.0).abs() < 0.2);
        assert!((mel.pitch_at(0.75).unwrap() - 72.0).abs() < 0.2);
    }
}
