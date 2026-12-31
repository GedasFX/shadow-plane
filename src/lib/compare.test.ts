import { expect, test } from "vitest";
import { clipFrame, clipLength, drifted, fractionAt, joins, originalTime, seekTime, stepFrame } from "./compare";

// At 60 fps, a piece of 10 to 15 s (clip frames 0 to 299) and one of 30 to 33 s (from frame 300).
const pieces = [
  { start_s: 10, end_s: 15, first: 0, edge: 10.0175 },
  { start_s: 30, end_s: 33, first: 300, edge: 30.0125 },
];

test("inside a piece the original is sought on the piece's grid", () => {
  // 10.0175 + 150/60 - 0.000005
  expect(originalTime(pieces, 60, 150)).toBeCloseTo(12.517495, 6);
});

test("either side of the join the time lands in its own piece", () => {
  // Frame 299 is the last of the first piece: 10.0175 + 299/60 - 0.000005
  expect(originalTime(pieces, 60, 299)).toBeCloseTo(15.000828, 6);
  // Frame 300 is the second piece's first: 30.0125 - 0.000005
  expect(originalTime(pieces, 60, 300)).toBeCloseTo(30.012495, 6);
  // Frame 390 is 90 frames into it: 30.0125 + 1.5 - 0.000005
  expect(originalTime(pieces, 60, 390)).toBeCloseTo(31.512495, 6);
});

test("a seek stays 5 µs before the boundary, so a frame exactly on it is not shown", () => {
  expect(originalTime(pieces, 60, 0)).toBeCloseTo(10.017495, 9);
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
