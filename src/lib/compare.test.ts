import { expect, test } from "vitest";
import { clipFrame, clipLength, drifted, fractionAt, joins, originalTime, seekTime, stepFrame } from "./compare";

// At 60 fps, a piece of 10 to 15 s (300 frames, its first frame at 10.009) and one of 30 to 33 s (180
// frames, first frame at 30.004). Half a frame is 1/120 = 0.008333 s.
const pieces = [
  { start_s: 10, end_s: 15, t0: 10.009 },
  { start_s: 30, end_s: 33, t0: 30.004 },
];

test("the clip's frame maps to the original's first frame of the piece plus the frame's offset and half a source frame", () => {
  expect(originalTime(pieces, 60, 60, 0)).toBeCloseTo(10.017333, 6);
  // Frame 150: 10.009 + 150/60 + 0.008333
  expect(originalTime(pieces, 60, 60, 150)).toBeCloseTo(12.517333, 6);
  // A single piece maps the same way
  expect(originalTime(pieces.slice(0, 1), 60, 60, 150)).toBeCloseTo(12.517333, 6);
});

test("either side of the join the time lands in its own piece", () => {
  // Frame 299 is the last of the first piece: 10.009 + 299/60 + 0.008333
  expect(originalTime(pieces, 60, 60, 299)).toBeCloseTo(15.000667, 6);
  // Frame 300 is the second piece's first: 30.004 + 0.008333
  expect(originalTime(pieces, 60, 60, 300)).toBeCloseTo(30.012333, 6);
  // Frame 390 is 90 frames into it: 30.004 + 1.5 + 0.008333
  expect(originalTime(pieces, 60, 60, 390)).toBeCloseTo(31.512333, 6);
});

test("a piece with no first frame counts from its start", () => {
  const unknown = [{ start_s: 10, end_s: 15, t0: null }];

  // 10 + half a source frame
  expect(originalTime(unknown, 60, 60, 0)).toBeCloseTo(10.008333, 6);
});

test("the clip is as long as its pieces, and the joins sit where a piece ends", () => {
  // 5 s and 3 s
  expect(clipLength(pieces)).toBe(8);
  expect(joins(pieces)).toEqual([5 / 8]);
  expect(joins(pieces.slice(0, 1))).toEqual([]);
});

test("a step moves one frame from the painted one and stops at the clip's ends", () => {
  expect(stepFrame(150, 1, 60, 8)).toBe(151);
  expect(stepFrame(150, -1, 60, 8)).toBe(149);
  expect(stepFrame(0, -1, 60, 8)).toBe(0);
  // 8 s is 480 frames, the last is 479
  expect(stepFrame(479, 1, 60, 8)).toBe(479);
});

// A single piece's file starts 15.6 ms in: its frame k is painted at start + k/60.
const start = 0.0156;

test("a painted time is the frame counted from the clip's first painted frame", () => {
  for (const k of [0, 7, 150, 479]) {
    expect(clipFrame(start + k / 60, 60, start)).toBe(k);
  }
  // A little jitter either side stays in the frame
  expect(clipFrame(start + 7 / 60 + 0.004, 60, start)).toBe(7);
  expect(clipFrame(start + 7 / 60 - 0.004, 60, start)).toBe(7);
});

test("with start 0 a frame is k / fps as before", () => {
  expect(clipFrame(2.5, 60, 0)).toBe(150);
  expect(seekTime(150, 60, 0)).toBeCloseTo(2.508333, 6);
});

test("a frame's seek target is inside that frame, past the start offset", () => {
  for (const k of [0, 7, 150]) {
    const at = seekTime(k, 60, start);

    expect(at).toBeGreaterThan(start + k / 60);
    expect(at).toBeLessThan(start + (k + 1) / 60);
  }
  // Frame 7: 0.0156 + 7.5 / 60
  expect(seekTime(7, 60, start)).toBeCloseTo(0.1406, 6);
});

test("the original is resynced past five frames of drift, not within them", () => {
  // Five frames at 60 fps are 0.0833 s
  expect(drifted(12.5, 12.58, 60)).toBe(false);
  expect(drifted(12.5, 12.42, 60)).toBe(false);
  expect(drifted(12.5, 12.6, 60)).toBe(true);
  expect(drifted(12.5, 12.4, 60)).toBe(true);
});

test("a pointer maps to a place across a box and stays inside it", () => {
  const picture = { left: 100, width: 800 };

  expect(fractionAt(500, picture)).toBe(0.5);
  expect(fractionAt(50, picture)).toBe(0);
  expect(fractionAt(1000, picture)).toBe(1);
});

test("on a 120 fps source output frame k lands inside source frame 2k, not 2k + 1", () => {
  const capture = [{ start_s: 10, end_s: 15, t0: 10.004 }];

  // Output frame 150 (2.5 s at 60 fps) is source frame 300: it spans 10.004 + 300/120 = 12.504 up to
  // 12.5123; half a source frame in is 12.504 + 1/240 = 12.508167, where 0.5/60 would give 12.5123
  expect(originalTime(capture, 60, 120, 150)).toBeCloseTo(12.508167, 6);
});
