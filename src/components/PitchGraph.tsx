import { useEffect, useRef } from "react";
import { inScale, mod12, noteName } from "../lib/music";
import { pitchTrail, songTime, useStore } from "../lib/store";

const LAB_WINDOW = 6; // seconds of history in Voice Lab
const HALF_WINDOW = 3.5; // seconds of past (left) and future (right) on Stage
const READOUT = 128; // px reserved for the note readout

function roundRectPath(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  const rr = Math.min(r, w * 0.5, h * 0.5);
  ctx.beginPath();
  ctx.moveTo(x + rr, y);
  ctx.lineTo(x + w - rr, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + rr);
  ctx.lineTo(x + w, y + h - rr);
  ctx.quadraticCurveTo(x + w, y + h, x + w - rr, y + h);
  ctx.lineTo(x + rr, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - rr);
  ctx.lineTo(x, y + rr);
  ctx.quadraticCurveTo(x, y, x + rr, y);
  ctx.closePath();
}

export function PitchGraph({ mode = "stage" }: { mode?: "stage" | "lab" }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const noteEl = useRef<HTMLDivElement>(null);
  const centsEl = useRef<HTMLDivElement>(null);
  const needle = useRef<HTMLElement>(null);
  const hasMelody = useStore((s) => !!s.song?.melody?.notes.length);

  useEffect(() => {
    let raf = 0;
    let center = 60;
    let centerInit = false;

    const draw = () => {
      raf = requestAnimationFrame(draw);
      const c = canvas.current;
      if (!c) return;
      const dpr = window.devicePixelRatio || 1;
      const w = c.clientWidth;
      const h = c.clientHeight;
      if (c.width !== Math.round(w * dpr) || c.height !== Math.round(h * dpr)) {
        c.width = Math.round(w * dpr);
        c.height = Math.round(h * dpr);
      }
      const ctx = c.getContext("2d")!;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, w, h);

      const state = useStore.getState();
      const { params, song, playing } = state;
      const tonic = Math.round(params.tune_key ?? 0);
      const scale = Math.round(params.tune_scale ?? 1);
      const plotW = Math.max(1, w - READOUT);

      const isStage = mode === "stage";
      const playheadX = isStage ? Math.round(plotW * 0.5) : plotW;
      const nowWall = performance.now() / 1000 - 0.035;
      const nowSong = songTime();
      const melody = isStage ? song?.melody ?? null : null;
      const semis = song?.info?.semitones ?? 0;
      const tempo = song?.info?.tempo && song.info.tempo > 0 ? song.info.tempo : 1;

      const xSong = (t: number) => playheadX + ((t - nowSong) / HALF_WINDOW) * playheadX;
      const xWall = (t: number) =>
        isStage
          ? playheadX - ((nowWall - t) / HALF_WINDOW) * playheadX
          : plotW - ((nowWall - t) / LAB_WINDOW) * plotW;

      // Determine the current reference pitch at playhead (if any).
      let refNowMidi: number | null = null;
      if (melody && melody.hopSec > 0 && melody.contour.length > 0) {
        const idx = Math.round((nowSong * tempo) / melody.hopSec);
        const m = melody.contour[idx];
        if (m && m > 0) refNowMidi = m + semis;
      }

      // Compute recent voiced singer median + upcoming reference median for vertical framing.
      const recentVoice = pitchTrail.slice(-120).filter((p) => p[4] && nowWall - p[0] < 2.5);
      let voiceMed: number | null = null;
      if (recentVoice.length > 8) {
        const s = recentVoice.map((p) => p[2]).sort((a, b) => a - b);
        voiceMed = s[s.length >> 1];
      }

      let refMed: number | null = null;
      if (melody && melody.notes.length > 0) {
        const origLo = Math.max(0, (nowSong - 0.5) * tempo);
        const origHi = (nowSong + HALF_WINDOW + 1.0) * tempo;
        const winNotes = melody.notes.filter((n) => n.end >= origLo && n.start <= origHi);
        if (winNotes.length > 0) {
          const s = winNotes.map((n) => n.midi + semis).sort((a, b) => a - b);
          refMed = s[s.length >> 1];
        }
      }

      // Detect if the singer is intentionally singing an octave above/below the original.
      let octaveShift = 0;
      if (voiceMed !== null && refMed !== null) {
        const diff = voiceMed - refMed;
        if (Math.abs(diff) > 7.5) {
          octaveShift = Math.round(diff / 12) * 12;
        }
      }

      const targetCenter =
        voiceMed !== null && refMed !== null
          ? (voiceMed + (refMed + octaveShift)) * 0.5
          : refMed !== null
            ? refMed
            : voiceMed !== null
              ? voiceMed
              : center;

      if (!centerInit && (refMed !== null || voiceMed !== null)) {
        center = targetCenter;
        centerInit = true;
      } else {
        center += (targetCenter - center) * 0.05;
      }

      const span = 11.5;
      const lo = center - span;
      const hi = center + span;
      const y = (m: number) => h - ((m - lo) / (hi - lo)) * h;
      const laneH = Math.abs(y(center + 0.5) - y(center - 0.5));

      // Subtle tint on the future half (right of the center playhead) in stage mode.
      if (isStage) {
        ctx.fillStyle = "rgba(255, 255, 255, 0.018)";
        ctx.fillRect(playheadX, 0, plotW - playheadX, h);
      }

      // Note lanes: scale notes visible, tonic emphasised.
      ctx.font = "600 10px Inter Variable, system-ui";
      ctx.textBaseline = "middle";
      for (let n = Math.floor(lo); n <= Math.ceil(hi); n++) {
        const yy = Math.round(y(n)) + 0.5;
        const isTonic = mod12(n - tonic) === 0;
        if (inScale(n, tonic, scale)) {
          ctx.fillStyle = isTonic ? "rgba(255,61,127,0.08)" : "rgba(255,255,255,0.024)";
          ctx.fillRect(0, yy - laneH / 2, plotW, laneH);
          ctx.strokeStyle = isTonic ? "rgba(255,61,127,0.32)" : "rgba(255,255,255,0.065)";
          ctx.beginPath();
          ctx.moveTo(0, yy);
          ctx.lineTo(plotW, yy);
          ctx.stroke();
          const fifth = mod12(n - tonic) === 7;
          if (laneH >= 10.5 || isTonic || fifth) {
            ctx.fillStyle = isTonic ? "rgba(255,120,170,0.9)" : "rgba(255,255,255,0.28)";
            ctx.fillText(noteName(n), 12, yy);
          }
        }
      }

      // Live singer point (within last 200 ms) for hit highlighting & playhead dot.
      const last = pitchTrail[pitchTrail.length - 1];
      const live = !!(last && last[4] && performance.now() / 1000 - last[0] < 0.2);

      // Draw ground-truth original singer reference notes across past + future.
      if (isStage && melody && melody.notes.length > 0) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(0, 0, plotW, h);
        ctx.clip();

        const origMin = Math.max(0, (nowSong - HALF_WINDOW - 0.5) * tempo);
        const origMax = (nowSong + HALF_WINDOW + 0.5) * tempo;
        const barH = Math.max(5, Math.min(13, laneH * 0.82));

        const drawBars = (shift: number, ghost: boolean) => {
          for (const note of melody.notes) {
            if (note.end < origMin) continue;
            if (note.start > origMax) break;
            const x1 = xSong(note.start / tempo);
            const x2 = xSong(note.end / tempo);
            const bw = Math.max(4, x2 - x1);
            const midi = note.midi + semis + shift;
            const cy = y(midi);
            if (cy < -barH || cy > h + barH) continue;

            const active = x1 <= playheadX && x2 >= playheadX;
            const past = x2 < playheadX;
            let onPitch = false;
            if (active && live) {
              const d = last[1] - (note.midi + semis);
              const octDev = Math.abs(d - Math.round(d / 12) * 12);
              onPitch = octDev <= 0.65;
            }

            roundRectPath(ctx, x1, cy - barH / 2, bw, barH, barH / 2);
            if (ghost) {
              ctx.fillStyle = active && onPitch ? "rgba(52,211,153,0.18)" : "rgba(251,191,36,0.08)";
              ctx.fill();
              ctx.setLineDash([4, 3]);
              ctx.strokeStyle = active && onPitch ? "rgba(52,211,153,0.65)" : "rgba(251,191,36,0.38)";
              ctx.lineWidth = 1;
              ctx.stroke();
              ctx.setLineDash([]);
            } else if (active) {
              ctx.fillStyle = onPitch ? "rgba(52,211,153,0.38)" : "rgba(251,191,36,0.38)";
              ctx.shadowColor = onPitch ? "rgba(52,211,153,0.65)" : "rgba(251,191,36,0.55)";
              ctx.shadowBlur = 10;
              ctx.fill();
              ctx.shadowBlur = 0;
              ctx.strokeStyle = onPitch ? "#34d399" : "#fbbf24";
              ctx.lineWidth = 1.5;
              ctx.stroke();
            } else if (past) {
              ctx.fillStyle = "rgba(251,191,36,0.13)";
              ctx.fill();
              ctx.strokeStyle = "rgba(251,191,36,0.3)";
              ctx.lineWidth = 1;
              ctx.stroke();
            } else {
              // Upcoming future note bar
              ctx.fillStyle = "rgba(251,191,36,0.23)";
              ctx.fill();
              ctx.strokeStyle = "rgba(251,191,36,0.72)";
              ctx.lineWidth = 1.25;
              ctx.stroke();
            }
          }
        };

        // Main reference bars; if singer is an octave away, also draw a subtle octave guide in their register.
        drawBars(0, false);
        if (octaveShift !== 0) {
          drawBars(octaveShift, true);
        }

        // Subtle continuous vocal contour hairline showing slides & vibrato.
        if (melody.hopSec > 0 && melody.contour.length > 0) {
          const i0 = Math.max(0, Math.floor(origMin / melody.hopSec));
          const i1 = Math.min(melody.contour.length - 1, Math.ceil(origMax / melody.hopSec));
          ctx.beginPath();
          let prevI = -99;
          let prevM = 0;
          for (let i = i0; i <= i1; i++) {
            const m = melody.contour[i];
            if (m <= 0) {
              prevI = -99;
              continue;
            }
            const px = xSong((i * melody.hopSec) / tempo);
            const py = y(m + semis);
            if (i - prevI > 2 || Math.abs(m - prevM) > 4) ctx.moveTo(px, py);
            else ctx.lineTo(px, py);
            prevI = i;
            prevM = m;
          }
          ctx.strokeStyle = "rgba(254, 240, 138, 0.45)";
          ctx.lineWidth = 1.1;
          ctx.lineJoin = "round";
          ctx.stroke();
        }
        ctx.restore();
      }

      // Singer's past pitch trail (locked to song time when playing on Stage, wall time otherwise).
      const lockToSong = isStage && playing;
      const visible = lockToSong
        ? pitchTrail.filter((p) => p[5] >= nowSong - HALF_WINDOW - 0.15 && p[5] <= nowSong + 0.08)
        : pitchTrail.filter((p) => p[0] > nowWall - (isStage ? HALF_WINDOW : LAB_WINDOW) - 0.1);

      const drawTrail = (idx: 1 | 2) => {
        ctx.beginPath();
        let prevT: number | null = null;
        for (const p of visible) {
          if (!p[4]) {
            prevT = null;
            continue;
          }
          const t = lockToSong ? p[5] : p[0];
          const px = lockToSong ? xSong(t) : xWall(t);
          if (px > playheadX + 1) continue;
          const py = y(p[idx]);
          if (prevT === null || Math.abs(t - prevT) > 0.08) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
          prevT = t;
        }
      };

      ctx.save();
      ctx.beginPath();
      ctx.rect(0, 0, playheadX + 2, h);
      ctx.clip();

      // Raw voice underneath, tuned voice on top with a glow.
      ctx.lineJoin = "round";
      ctx.lineCap = "round";
      ctx.strokeStyle = "rgba(47,216,238,0.55)";
      ctx.lineWidth = 1.6;
      drawTrail(1);
      ctx.stroke();

      const grad = ctx.createLinearGradient(0, 0, playheadX, 0);
      grad.addColorStop(0, "rgba(139,92,246,0.22)");
      grad.addColorStop(0.65, "#c13cf0");
      grad.addColorStop(1, "#ff3d7f");
      ctx.strokeStyle = grad;
      ctx.lineWidth = 3.5;
      ctx.shadowColor = "rgba(255,61,127,0.7)";
      ctx.shadowBlur = 12;
      drawTrail(2);
      ctx.stroke();
      ctx.shadowBlur = 0;
      ctx.restore();

      // "Now" playhead cursor (center in Stage mode, right edge in Voice Lab).
      const cursorX = playheadX - 0.5;
      const curGrad = ctx.createLinearGradient(0, 0, 0, h);
      curGrad.addColorStop(0, "rgba(255,255,255,0.08)");
      curGrad.addColorStop(0.5, isStage ? "rgba(255,61,127,0.65)" : "rgba(255,255,255,0.25)");
      curGrad.addColorStop(1, "rgba(255,255,255,0.08)");
      ctx.strokeStyle = curGrad;
      ctx.lineWidth = isStage ? 1.5 : 1;
      ctx.beginPath();
      ctx.moveTo(cursorX, 0);
      ctx.lineTo(cursorX, h);
      ctx.stroke();

      // Live pitch dot right on the playhead.
      if (live) {
        const dotY = y(last[2]);
        ctx.beginPath();
        ctx.arc(cursorX, dotY, 4.5, 0, Math.PI * 2);
        ctx.fillStyle = "#fff";
        ctx.shadowColor = "rgba(255,61,127,0.95)";
        ctx.shadowBlur = 12;
        ctx.fill();
        ctx.shadowBlur = 0;
      }

      // Readout: prefer reference target note when available while singing, else scale note.
      if (noteEl.current && centsEl.current && needle.current) {
        if (live) {
          let targetNote = last[3];
          let diffSt = last[1] - targetNote;
          if (isStage && refNowMidi !== null) {
            const rawDiff = last[1] - refNowMidi;
            diffSt = rawDiff - Math.round(rawDiff / 12) * 12;
            targetNote = Math.round(refNowMidi);
          }
          const n = noteName(targetNote, false);
          const oct = Math.floor(targetNote / 12) - 1;
          noteEl.current.innerHTML = `${n}<small>${oct}</small>`;
          const cents = Math.round(diffSt * 100);
          centsEl.current.textContent = `${cents > 0 ? "+" : ""}${cents}¢ ${isStage && refNowMidi !== null ? "vs ref" : "sung"}`;
          needle.current.style.left = `${Math.max(0, Math.min(100, 50 + cents))}%`;
          needle.current.style.opacity = "1";
        } else if (isStage && refNowMidi !== null) {
          const targetNote = Math.round(refNowMidi);
          const n = noteName(targetNote, false);
          const oct = Math.floor(targetNote / 12) - 1;
          noteEl.current.innerHTML = `${n}<small>${oct}</small>`;
          centsEl.current.textContent = "original pitch";
          needle.current.style.opacity = "0";
        } else {
          noteEl.current.innerHTML = "–";
          centsEl.current.textContent = "sing to begin";
          needle.current.style.opacity = "0";
        }
      }
    };
    raf = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(raf);
  }, [mode]);

  return (
    <div className="pitch">
      <canvas ref={canvas} />
      <div className="legend">
        {mode === "stage" && hasMelody && (
          <span>
            <i style={{ background: "#fbbf24" }} />
            Original
          </span>
        )}
        <span>
          <i style={{ background: "rgba(47,216,238,0.85)" }} />
          Your voice
        </span>
        <span>
          <i style={{ background: "linear-gradient(90deg,#c13cf0,#ff3d7f)" }} />
          Tuned
        </span>
      </div>
      <div className="readout">
        <div className="nn" ref={noteEl}>
          –
        </div>
        <div className="tuner">
          <i ref={needle} style={{ left: "50%", opacity: 0 }} />
        </div>
        <div className="cents" ref={centsEl}>
          sing to begin
        </div>
      </div>
    </div>
  );
}
