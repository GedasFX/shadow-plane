import type { Aligned } from "./api";

// The clip's frames the original is paired with, five frames of slack while playing.
const SLACK_FRAMES = 5;

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

const REFUSALS: Record<string, string> = {
  "ffmpeg.path.missing": "FFmpeg isn't installed or isn't on PATH",
  "job.original.gone": "the original video is missing",
  "job.original.unreadable": "the original video can't be read",
};

// Why a clip can't be compared, in words; an error without any shows as it is.
export const refusal = (error: string) => REFUSALS[error] ?? error;

// The frame a painted time belongs to, counting from the clip's first painted frame (`start`): a single
// piece's file starts a little after 0, so frames are not k / fps.
export const clipFrame = (t: number, fps: number, start: number) => Math.round((t - start) * fps);

// Where to seek the clip so it paints frame `frame`: the middle of that frame.
export const seekTime = (frame: number, fps: number, start: number) => start + (frame + 0.5) / fps;

export const clipLength = (pieces: Aligned[]) => pieces.reduce((sum, p) => sum + p.end_s - p.start_s, 0);

// A seek shows the latest frame at or before it, so it stays this short of a boundary.
const NUDGE_S = 5e-6;

// Where to seek the original so it shows the frame the clip shows: on the grid of the frame's piece.
export function originalTime(pieces: Aligned[], fps: number, frame: number) {
  const piece = pieces.findLast((p) => p.first <= frame) ?? pieces[0];

  return piece.edge + (frame - piece.first) / fps - NUDGE_S;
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

// The frame one step away from `frame`, kept inside the clip.
export function stepFrame(frame: number, dir: number, fps: number, length: number) {
  const last = Math.max(0, Math.round(length * fps) - 1);

  return clamp(frame + dir, 0, last);
}

// Resync the original while playing only past the slack; a seek, step or pause always resyncs.
export const drifted = (have: number, want: number, fps: number) => Math.abs(have - want) > SLACK_FRAMES / fps;

// A pointer's place across a box, 0 to 1: the divider on the picture, the playhead on the bar.
export const fractionAt = (x: number, box: { left: number; width: number }) => clamp((x - box.left) / box.width, 0, 1);
