//! Offline word-level lyrics auto-sync using local Whisper (`whisper-rs`)
//! over the isolated vocal stem + Needleman–Wunsch fuzzy sequence alignment.
//!
//! Outputs Enhanced LRC (`[mm:ss.xx] <mm:ss.xx>Word ...`) that handles
//! version mismatches, longer/shorter instrumental bridges, plain-text
//! lyrics, or songs with no lyrics at all.

use crate::meta::Lyrics;
use rubato::{FftFixedIn, Resampler};
use std::path::Path;
use whisper_rs::{DtwMode, DtwModelPreset, DtwParameters, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub const WHISPER_RATE: u32 = 16_000;

#[derive(Clone, Debug)]
pub struct AsrWord {
    pub text: String,
    pub norm: String,
    pub start: f64,
    pub end: f64,
    pub segment: usize,
}

#[derive(Clone, Debug)]
struct RefWord {
    text: String,
    norm: String,
    line: usize,
}

/// Normalize a word for fuzzy matching: lowercase alphanumeric Unicode chars only.
pub fn norm_word(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Strip LRC timestamps (`[mm:ss.xx]`, `<mm:ss.xx>`) and metadata headers (`[ti:...]`)
/// into clean lyric lines while preserving original spelling and line breaks.
pub fn strip_lrc_to_lines(raw: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip LRC metadata tags like [ti:...], [ar:...], [al:...], [by:...], [offset:...], [length:...]
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let inner = &trimmed[1..trimmed.len() - 1];
            if let Some((tag, _)) = inner.split_once(':') {
                if !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphabetic()) {
                    continue;
                }
            }
        }
        // Remove all [mm:ss...] and <mm:ss...> timestamp tags.
        let mut out = String::with_capacity(trimmed.len());
        let bytes = trimmed.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'[' || b == b'<' {
                let close = if b == b'[' { b']' } else { b'>' };
                if let Some(rel) = bytes[i + 1..].iter().position(|&c| c == close) {
                    let inner = &trimmed[i + 1..i + 1 + rel];
                    let is_ts = inner.len() >= 4
                        && inner.as_bytes()[0].is_ascii_digit()
                        && inner.contains(':');
                    if is_ts {
                        i += rel + 2;
                        continue;
                    }
                }
            }
            if let Some(ch) = trimmed[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        let cleaned: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
        if !cleaned.is_empty() {
            lines.push(cleaned);
        }
    }
    lines
}

fn format_ts(sec: f64) -> String {
    let sec = sec.max(0.0);
    let total_cs = (sec * 100.0).round() as u64;
    let mins = total_cs / 6000;
    let secs = (total_cs % 6000) / 100;
    let cs = total_cs % 100;
    format!("{mins:02}:{secs:02}.{cs:02}")
}

fn levenshtein(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    let (m, n) = (av.len(), bv.len());
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut cur = vec![0usize; n + 1];
    for i in 1..=m {
        cur[0] = i;
        for j in 1..=n {
            let cost = usize::from(av[i - 1] != bv[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[n]
}

/// Similarity in `0.0..=1.0`, returning `0.0` below the fuzzy acceptance threshold.
fn word_similarity(a: &str, b: &str) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let max_len = a.chars().count().max(b.chars().count());
    // Short words (1-2 chars like "I", "a", "to") must match exactly to prevent false anchors.
    if max_len <= 2 {
        return 0.0;
    }
    let dist = levenshtein(a, b);
    let sim = 1.0 - dist as f32 / max_len as f32;
    if sim >= 0.62 {
        sim
    } else {
        0.0
    }
}

/// Align known lyric lines against Whisper word timestamps using global
/// Needleman–Wunsch DP + bridge-aware interpolation, returning Enhanced LRC.
pub fn align_lyrics_to_words(lines: &[String], asr: &[AsrWord], duration: f64) -> Result<String, String> {
    let mut refs: Vec<RefWord> = Vec::new();
    for (line_idx, line) in lines.iter().enumerate() {
        for tok in line.split_whitespace() {
            refs.push(RefWord { text: tok.to_string(), norm: norm_word(tok), line: line_idx });
        }
    }
    if refs.is_empty() {
        return Err("No lyric words to align".into());
    }
    if asr.is_empty() {
        return Err("Whisper did not detect any vocals in this track".into());
    }

    let m = refs.len();
    let n = asr.len();

    // DP scoring table (flattened (m+1) x (n+1)) and direction backpointers:
    // 1 = diag (match/sub), 2 = up (skip ref word), 3 = left (skip asr word)
    let cols = n + 1;
    let mut dp = vec![0.0f32; (m + 1) * cols];
    let mut bt = vec![0u8; (m + 1) * cols];

    const GAP_REF: f32 = -0.85; // lyric word missed by Whisper
    const GAP_ASR: f32 = -0.45; // extra ASR word / backing vocal / hallucination

    for i in 1..=m {
        dp[i * cols] = i as f32 * GAP_REF;
        bt[i * cols] = 2;
    }
    for j in 1..=n {
        dp[j] = j as f32 * GAP_ASR;
        bt[j] = 3;
    }

    for i in 1..=m {
        let rn = &refs[i - 1].norm;
        let row = i * cols;
        let prev_row = (i - 1) * cols;
        for j in 1..=n {
            let sim = word_similarity(rn, &asr[j - 1].norm);
            let sub = if sim >= 0.999 {
                if rn.chars().count() <= 2 { 2.2 } else { 3.2 }
            } else if sim > 0.0 {
                2.6 * sim
            } else {
                -1.6
            };

            let d_score = dp[prev_row + j - 1] + sub;
            let u_score = dp[prev_row + j] + GAP_REF;
            let l_score = dp[row + j - 1] + GAP_ASR;

            if d_score >= u_score && d_score >= l_score {
                dp[row + j] = d_score;
                bt[row + j] = 1;
            } else if u_score >= l_score {
                dp[row + j] = u_score;
                bt[row + j] = 2;
            } else {
                dp[row + j] = l_score;
                bt[row + j] = 3;
            }
        }
    }

    // Backtrack to collect matched anchor pairs: (ref_idx, asr_idx, similarity).
    let mut anchors: Vec<(usize, usize, f32)> = Vec::new();
    let (mut i, mut j) = (m, n);
    while i > 0 || j > 0 {
        let dir = bt[i * cols + j];
        if dir == 1 && i > 0 && j > 0 {
            let sim = word_similarity(&refs[i - 1].norm, &asr[j - 1].norm);
            if sim > 0.0 {
                anchors.push((i - 1, j - 1, sim));
            }
            i -= 1;
            j -= 1;
        } else if dir == 2 && i > 0 {
            i -= 1;
        } else if j > 0 {
            j -= 1;
        } else {
            break;
        }
    }
    anchors.reverse();

    if anchors.is_empty() {
        return Err("Could not match the lyrics to the vocals in this recording".into());
    }

    // Filter obvious single-word false anchors (e.g. a lone short word pulled far across an instrumental break).
    let mut filtered: Vec<(usize, f64, f64)> = Vec::with_capacity(anchors.len());
    for (k, &(ri, ai, sim)) in anchors.iter().enumerate() {
        let t = asr[ai].start;
        let is_weak = refs[ri].norm.chars().count() <= 2 || sim < 0.8;
        if is_weak && k > 0 && k + 1 < anchors.len() {
            let (prev_ri, prev_ai, _) = anchors[k - 1];
            let (next_ri, next_ai, _) = anchors[k + 1];
            let t_prev = asr[prev_ai].start;
            let t_next = asr[next_ai].start;
            let span_words = (next_ri - prev_ri) as f64;
            let span_t = (t_next - t_prev).max(0.01);
            if span_t > 8.0 && span_words <= 6.0 {
                let frac_w = (ri - prev_ri) as f64 / span_words;
                let frac_t = (t - t_prev) / span_t;
                // Keep only if it sits close to one side of the bridge cleanly; drop mid-bridge stray matches.
                if (frac_w - frac_t).abs() > 0.45 && (t - t_prev) > 3.0 && (t_next - t) > 3.0 {
                    continue;
                }
            }
        }
        filtered.push((ri, t, asr[ai].end.max(t + 0.05)));
    }
    if filtered.is_empty() {
        filtered = anchors.iter().map(|&(ri, ai, _)| (ri, asr[ai].start, asr[ai].end)).collect();
    }

    // Assign timestamps to every reference word, interpolating unmatched gaps cleanly
    // without smearing words across instrumental bridges.
    let mut times: Vec<Option<f64>> = vec![None; m];
    for &(ri, start, _) in &filtered {
        times[ri] = Some(start);
    }

    let word_dur = |idx: usize| -> f64 { (refs[idx].text.chars().count().max(2) as f64 * 0.075).clamp(0.14, 0.75) };

    // Leading words before first anchor.
    let (first_ri, first_t, _) = filtered[0];
    if first_ri > 0 {
        let mut cursor = first_t;
        for idx in (0..first_ri).rev() {
            let line_gap = if refs[idx].line != refs[idx + 1].line { 0.35 } else { 0.0 };
            cursor = (cursor - word_dur(idx) - line_gap).max(0.0);
            times[idx] = Some(cursor);
        }
    }

    // Interior gaps between consecutive anchors.
    for pair in filtered.windows(2) {
        let (a_ri, a_start, a_end) = pair[0];
        let (b_ri, b_start, _) = pair[1];
        if b_ri <= a_ri + 1 {
            continue;
        }
        let gap_words = (a_ri + 1)..b_ri;
        let natural: f64 = gap_words
            .clone()
            .map(|idx| {
                let lb = if refs[idx].line != refs[idx - 1].line { 0.35 } else { 0.0 };
                word_dur(idx) + lb
            })
            .sum();
        let avail = (b_start - a_end).max(0.05);

        if avail <= natural * 2.2 {
            // Continuous singing: distribute proportionally by word weight + line breaks.
            let weights: Vec<f64> = gap_words
                .clone()
                .map(|idx| {
                    let lb = if refs[idx].line != refs[idx - 1].line { 0.35 } else { 0.0 };
                    word_dur(idx) + lb
                })
                .collect();
            let total_w: f64 = weights.iter().sum::<f64>().max(1e-6);
            let mut acc = 0.0;
            for (k, idx) in gap_words.enumerate() {
                let lb = if refs[idx].line != refs[idx - 1].line { 0.35 } else { 0.0 };
                let frac = (acc + lb) / total_w;
                times[idx] = Some(a_end + frac * avail);
                acc += weights[k];
            }
        } else {
            // Instrumental bridge between anchor `a` and anchor `b`:
            // attach words belonging to anchor `a`'s line right after `a`,
            // and pull words belonging to later line(s) right up before `b`.
            let a_line = refs[a_ri].line;
            let split = gap_words
                .clone()
                .find(|&idx| refs[idx].line != a_line)
                .unwrap_or(b_ri);

            let mut cur = a_end.max(a_start + 0.1);
            for idx in (a_ri + 1)..split {
                times[idx] = Some(cur);
                cur += word_dur(idx);
            }
            let mut back = b_start;
            for idx in (split..b_ri).rev() {
                let lb = if idx + 1 < m && refs[idx].line != refs[idx + 1].line { 0.35 } else { 0.0 };
                back = (back - word_dur(idx) - lb).max(cur);
                times[idx] = Some(back);
            }
        }
    }

    // Trailing words after last anchor.
    let (last_ri, _, last_end) = *filtered.last().unwrap();
    if last_ri + 1 < m {
        let mut cur = last_end;
        for idx in (last_ri + 1)..m {
            if refs[idx].line != refs[idx - 1].line {
                cur += 0.35;
            }
            let t = if duration > 0.0 { cur.min((duration - 0.1).max(0.0)) } else { cur };
            times[idx] = Some(t);
            cur = t + word_dur(idx);
        }
    }

    // Enforce monotonic timestamps and emit Enhanced LRC.
    let mut prev = 0.0f64;
    let mut final_t = Vec::with_capacity(m);
    for t in times {
        let v = t.unwrap_or(prev).max(prev);
        final_t.push(v);
        prev = v;
    }

    Ok(format_enhanced_lrc(&refs, &final_t, lines.len()))
}

fn format_enhanced_lrc(refs: &[RefWord], times: &[f64], num_lines: usize) -> String {
    let mut by_line: Vec<Vec<(f64, &str)>> = vec![Vec::new(); num_lines];
    for (w, &t) in refs.iter().zip(times) {
        if w.line < num_lines {
            by_line[w.line].push((t, w.text.as_str()));
        }
    }
    let mut out = String::new();
    for words in by_line {
        if words.is_empty() {
            continue;
        }
        let line_start = words[0].0;
        out.push('[');
        out.push_str(&format_ts(line_start));
        out.push_str("] ");
        for (k, (t, text)) in words.iter().enumerate() {
            if k > 0 {
                out.push(' ');
            }
            out.push('<');
            out.push_str(&format_ts(*t));
            out.push('>');
            out.push_str(text);
        }
        out.push('\n');
    }
    out
}

/// Format raw Whisper words directly into Enhanced LRC when no lyrics text was provided.
pub fn asr_words_to_lrc(asr: &[AsrWord]) -> Result<(String, String), String> {
    if asr.is_empty() {
        return Err("Whisper did not detect any vocals in this track".into());
    }
    let mut lrc = String::new();
    let mut plain = String::new();
    let mut line: Vec<&AsrWord> = Vec::new();

    let flush = |lrc: &mut String, plain: &mut String, words: &mut Vec<&AsrWord>| {
        if words.is_empty() {
            return;
        }
        lrc.push('[');
        lrc.push_str(&format_ts(words[0].start));
        lrc.push_str("] ");
        for (k, w) in words.iter().enumerate() {
            if k > 0 {
                lrc.push(' ');
                plain.push(' ');
            }
            lrc.push('<');
            lrc.push_str(&format_ts(w.start));
            lrc.push('>');
            lrc.push_str(&w.text);
            plain.push_str(&w.text);
        }
        lrc.push('\n');
        plain.push('\n');
        words.clear();
    };

    for w in asr {
        if let Some(prev) = line.last() {
            let new_seg = w.segment != prev.segment;
            let pause = w.start - prev.end > 0.9;
            let too_long = line.len() >= 10;
            if new_seg || pause || too_long {
                flush(&mut lrc, &mut plain, &mut line);
            }
        }
        line.push(w);
    }
    flush(&mut lrc, &mut plain, &mut line);
    Ok((lrc, plain.trim().to_string()))
}

/// Mix stereo vocals to normalized 16 kHz mono for Whisper.
fn prepare_whisper_audio(stereo_vox: &[f32], sr: u32) -> Result<Vec<f32>, String> {
    let mut mono: Vec<f32> = stereo_vox.chunks_exact(2).map(|f| (f[0] + f[1]) * 0.5).collect();
    if mono.is_empty() {
        return Err("Vocal stem is empty".into());
    }
    let peak = mono.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
    if peak > 1e-4 {
        let g = 0.9 / peak;
        for x in &mut mono {
            *x *= g;
        }
    }
    if sr == WHISPER_RATE {
        return Ok(mono);
    }
    let chunk = 2048;
    let mut rs = FftFixedIn::<f32>::new(sr as usize, WHISPER_RATE as usize, chunk, 2, 1).map_err(|e| e.to_string())?;
    let expected = (mono.len() as f64 * WHISPER_RATE as f64 / sr as f64).round() as usize;
    let delay = rs.output_delay();
    let mut out = Vec::with_capacity(expected + chunk);
    let mut pad = vec![0.0f32; chunk];
    let mut i = 0;
    while out.len() < expected + delay {
        let block = if i + chunk <= mono.len() {
            rs.process(&[&mono[i..i + chunk]], None)
        } else {
            pad.fill(0.0);
            if i < mono.len() {
                pad[..mono.len() - i].copy_from_slice(&mono[i..]);
            }
            rs.process(&[&pad[..]], None)
        }
        .map_err(|e| e.to_string())?;
        out.extend_from_slice(&block[0]);
        i += chunk;
    }
    out.drain(..delay.min(out.len()));
    out.truncate(expected);
    Ok(out)
}

/// Transcribe isolated vocals with local Whisper and extract DTW word timestamps.
pub fn transcribe_vocals(
    model_path: &Path,
    stereo_vox: &[f32],
    sr: u32,
    prompt_hint: Option<&str>,
    on_progress: impl FnMut(f64) + Send + 'static,
) -> Result<Vec<AsrWord>, String> {
    let audio_16k = prepare_whisper_audio(stereo_vox, sr)?;
    let mut ctx_params = WhisperContextParameters::default();
    ctx_params.use_gpu(false);
    ctx_params.flash_attn(false);
    ctx_params.dtw_parameters = DtwParameters {
        mode: DtwMode::ModelPreset { model_preset: DtwModelPreset::Small },
        dtw_mem_size: 1024 * 1024 * 128,
    };

    let model_str = model_path.to_str().ok_or("Invalid Whisper model path")?;
    let ctx = WhisperContext::new_with_params(model_str, ctx_params)
        .map_err(|e| format!("Could not load Whisper model: {e}"))?;
    let mut state = ctx.create_state().map_err(|e| format!("Whisper state error: {e}"))?;

    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 8) as i32)
        .unwrap_or(4);
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(threads);
    params.set_language(None);
    params.set_translate(false);
    params.set_token_timestamps(true);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    if let Some(prompt) = prompt_hint.filter(|p| !p.trim().is_empty()) {
        params.set_initial_prompt(prompt);
    }

    let mut cb = on_progress;
    params.set_progress_callback_safe(move |pct: i32| {
        cb((pct.clamp(0, 100) as f64) / 100.0);
    });

    state.full(params, &audio_16k).map_err(|e| format!("Whisper transcription failed: {e}"))?;

    let eot = ctx.token_eot();
    let n_segs = state.full_n_segments();
    let mut words: Vec<AsrWord> = Vec::new();

    for seg_i in 0..n_segs {
        let Some(seg) = state.get_segment(seg_i) else { continue };
        if seg.no_speech_probability() > 0.85 {
            continue;
        }
        let seg_start = seg.start_timestamp() as f64 * 0.01;
        let seg_end = seg.end_timestamp() as f64 * 0.01;

        let mut cur_text = String::new();
        let mut cur_start: Option<f64> = None;
        let mut cur_end: f64 = seg_start;

        let flush_word = |words: &mut Vec<AsrWord>, text: &mut String, start: &mut Option<f64>, end: f64| {
            let trimmed = text.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('[') && !trimmed.starts_with('(') {
                let norm = norm_word(trimmed);
                if !norm.is_empty() {
                    let s = start.unwrap_or(end).max(0.0);
                    let e = end.max(s + 0.05);
                    words.push(AsrWord {
                        text: trimmed.to_string(),
                        norm,
                        start: s,
                        end: e,
                        segment: seg_i as usize,
                    });
                }
            }
            text.clear();
            *start = None;
        };

        for tok_i in 0..seg.n_tokens() {
            let Some(tok) = seg.get_token(tok_i) else { continue };
            if tok.token_id() >= eot {
                continue;
            }
            let Ok(piece_cow) = tok.to_str_lossy() else { continue };
            let piece = piece_cow.as_ref();
            if piece.is_empty() || piece.contains('♪') || piece.starts_with("[_") {
                continue;
            }
            let td = tok.token_data();
            let t_dtw = if td.t_dtw >= 0 { Some(td.t_dtw as f64 * 0.01) } else { None };
            let t0 = t_dtw
                .unwrap_or_else(|| (td.t0 as f64 * 0.01).clamp(seg_start, seg_end))
                .clamp(0.0, seg_end.max(seg_start + 0.1));
            let t1 = (td.t1 as f64 * 0.01).max(t0 + 0.04).min(seg_end.max(t0 + 0.04));

            let starts_new = piece.starts_with(char::is_whitespace);
            if starts_new && !cur_text.is_empty() {
                flush_word(&mut words, &mut cur_text, &mut cur_start, cur_end);
            }
            if cur_start.is_none() {
                cur_start = Some(t0);
            }
            cur_end = t1;
            cur_text.push_str(piece);
        }
        flush_word(&mut words, &mut cur_text, &mut cur_start, cur_end);
    }

    Ok(words)
}

/// High-level entry point: run local Whisper over the isolated vocal stem and
/// align existing lyrics (or transcribe fresh synced lyrics if none exist).
pub fn auto_sync_lyrics(
    model_path: &Path,
    stereo_vox: &[f32],
    sr: u32,
    lyrics_text: Option<&str>,
    on_progress: impl FnMut(f64) + Send + 'static,
) -> Result<Lyrics, String> {
    let lines = lyrics_text.map(strip_lrc_to_lines).unwrap_or_default();
    let prompt_hint: Option<String> = if lines.is_empty() {
        None
    } else {
        let joined = lines.join(" ");
        Some(joined.chars().take(180).collect())
    };

    let asr = transcribe_vocals(model_path, stereo_vox, sr, prompt_hint.as_deref(), on_progress)?;
    let duration = (stereo_vox.len() / 2) as f64 / sr.max(1) as f64;

    if lines.is_empty() {
        let (synced, plain) = asr_words_to_lrc(&asr)?;
        Ok(Lyrics { synced: Some(synced), plain: Some(plain), instrumental: false })
    } else {
        let synced = align_lyrics_to_words(&lines, &asr, duration)?;
        let plain = lines.join("\n");
        Ok(Lyrics { synced: Some(synced), plain: Some(plain), instrumental: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_asr(items: &[(&str, f64, f64)]) -> Vec<AsrWord> {
        items
            .iter()
            .enumerate()
            .map(|(i, &(t, s, e))| AsrWord { text: t.into(), norm: norm_word(t), start: s, end: e, segment: i / 4 })
            .collect()
    }

    #[test]
    fn aligns_lyrics_across_longer_instrumental_bridge_and_fuzzy_words() {
        // Original lyrics (e.g. from LRCLIB with wrong bridge timing stripped)
        let raw = "\
[00:10.00] Show me how you do that trick
[00:13.00] The one that makes me scream she said
[00:25.00] Spinning on that dizzy edge
[00:28.00] I kissed her face and kissed her head";
        let lines = strip_lrc_to_lines(raw);
        assert_eq!(lines.len(), 4);

        // Simulated Whisper output on a version with a MUCH longer bridge (Verse 2 at 42s instead of 25s)
        // plus a fuzzy mishearing ("spinnin" vs "spinning", "dizzy" missed) and an extra ad-lib ("yeah").
        let asr = mk_asr(&[
            ("Show", 10.2, 10.5),
            ("me", 10.6, 10.8),
            ("how", 10.9, 11.1),
            ("you", 11.2, 11.4),
            ("do", 11.5, 11.7),
            ("that", 11.8, 12.0),
            ("trick", 12.1, 12.6),
            ("The", 13.1, 13.3),
            ("one", 13.4, 13.7),
            ("that", 13.8, 14.0),
            ("makes", 14.1, 14.5),
            ("me", 14.6, 14.8),
            ("scream", 14.9, 15.5),
            ("she", 15.6, 15.8),
            ("said", 15.9, 16.4),
            ("yeah", 28.0, 28.4), // stray ad-lib in the bridge
            ("Spinnin", 42.0, 42.6),
            ("on", 42.7, 42.9),
            ("that", 43.0, 43.2),
            ("edge", 43.8, 44.3), // "dizzy" missed by ASR
            ("I", 45.0, 45.2),
            ("kissed", 45.3, 45.7),
            ("her", 45.8, 46.0),
            ("face", 46.1, 46.6),
            ("and", 46.7, 46.9),
            ("kissed", 47.0, 47.4),
            ("her", 47.5, 47.7),
            ("head", 47.8, 48.4),
        ]);

        let lrc = align_lyrics_to_words(&lines, &asr, 60.0).unwrap();
        let out_lines: Vec<&str> = lrc.lines().collect();
        assert_eq!(out_lines.len(), 4);
        assert!(out_lines[0].starts_with("[00:10.20]"), "line 0: {}", out_lines[0]);
        assert!(out_lines[1].starts_with("[00:13.10]"), "line 1: {}", out_lines[1]);
        // Verse 2 must snap to 42.00 after the longer bridge!
        assert!(out_lines[2].starts_with("[00:42.00]"), "line 2: {}", out_lines[2]);
        assert!(out_lines[2].contains("dizzy"), "original spelling kept: {}", out_lines[2]);
        assert!(out_lines[3].starts_with("[00:45.00]"), "line 3: {}", out_lines[3]);
    }
}
