import type { Aligned } from "./api";

// The clip's frames the original is paired with, five frames of slack while playing.
const SLACK_FRAMES = 5;

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

// The frame a time falls in; a browser shows the frame containing the time it was sent to.
export const clipFrame = (t: number, fps: number) => Math.floor(t * fps + 1e-6);

export const clipLength = (pieces: Aligned[]) => pieces.reduce((sum, p) => sum + p.end_s - p.start_s, 0);

// Where to seek the original so it shows the frame the clip shows at `t`: the piece's first frame in the
// original (its start, until that is known), the frames into the piece (counted on the encode's grid), and half a source frame so the seek
// lands inside the wanted frame rather than on its edge.
export function originalTime(pieces: Aligned[], fps: number, sourceFps: number, t: number) {
  const frame = Math.max(0, clipFrame(t, fps));
  let before = 0;
  for (const [i, p] of pieces.entries()) {
    const length = Math.round((p.end_s - p.start_s) * fps);
    if (frame < before + length || i === pieces.length - 1) {
      return (p.t0 ?? p.start_s) + Math.max(0, frame - before) / fps + 0.5 / sourceFps;
    }
    before += length;
  }

  return t;
}

// Where the pieces join, as fractions of the clip's length.
export function joins(pieces: Aligned[]) {
  const total = clipLength(pieces);
  let before = 0;
  const marks: number[] = [];
  for (const p of pieces.slice(0, -1)) {
    before += p.end_s - p.start_s;
    marks.push(before / total);
  }

  return marks;
}

// The frame one step away from the one at `t`, kept inside the clip.
export function stepFrame(t: number, dir: number, fps: number, length: number) {
  const last = Math.max(0, Math.round(length * fps) - 1);

  return clamp(clipFrame(t, fps) + dir, 0, last);
}

// Resync the original while playing only past the slack; a seek, step or pause always resyncs.
export const drifted = (have: number, want: number, fps: number) => Math.abs(have - want) > SLACK_FRAMES / fps;

// A pointer's place across a box, 0 to 1: the divider on the picture, the playhead on the bar.
export const fractionAt = (x: number, box: { left: number; width: number }) => clamp((x - box.left) / box.width, 0, 1);
