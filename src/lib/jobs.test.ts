import { expect, test } from "vitest";
import type { Job, JobProgress, Queue } from "./api";
import {
  chipText,
  doneState,
  encodingAgain,
  failures,
  newestFailure,
  nowText,
  percent,
  phase,
  timeLeft,
  waiting,
} from "./jobs";

const job = (id: number, status: Job["status"] = "pending"): Job => ({
  id,
  status,
  key: "PEAK/a.mp4",
  title: `clip ${id}`,
  game: "PEAK",
  file_name: `clip ${id}.mp4`,
  kept_s: 60,
  output: null,
  error: null,
  grade: null,
  can_reencode: false,
  deleted: false,
});

const queue = (q: Partial<Queue> = {}): Queue => ({
  running: null,
  pending: [],
  done: [],
  paused: false,
  reason: null,
  ...q,
});
const progress = (p: Partial<JobProgress> = {}): JobProgress => ({
  id: 1,
  phase: "encode",
  done_s: 25,
  kept_s: 60,
  left_s: 72,
  ...p,
});
const running = queue({ running: job(1, "running"), pending: [job(2), job(3)] });

test("the phase follows what runs, and paused wins", () => {
  expect(phase(running, progress())).toBe("encode");
  expect(phase(running, progress({ phase: "check" }))).toBe("check");
  expect(phase(running, null)).toBe("encode");
  expect(phase({ ...running, paused: true }, progress())).toBe("paused");
  expect(phase(queue({ done: [job(4, "done")] }), null)).toBe("saved");
  expect(phase(queue({ done: [job(4, "failed")] }), null)).toBe("idle");
  expect(phase(queue(), null)).toBe("idle");
});

test("progress from another job is ignored", () => {
  expect(phase(running, progress({ id: 9, phase: "check" }))).toBe("encode");
  expect(percent(running, progress({ id: 9 }))).toBe(0);
  expect(timeLeft(running, progress({ id: 9 }))).toBeNull();
});

test("the percentage is a whole number, none when nothing runs", () => {
  expect(percent(running, progress())).toBe(42);
  expect(percent(running, progress({ done_s: 99 }))).toBe(100);
  expect(percent(queue({ pending: [job(2)] }), progress())).toBeNull();
});

test("the time left is m:ss, h:mm:ss past an hour, none without a rate", () => {
  expect(timeLeft(running, progress())).toBe("1:12");
  expect(timeLeft(running, progress({ left_s: 3725 }))).toBe("1:02:05");
  expect(timeLeft(running, progress({ left_s: null }))).toBeNull();
});

test("the waiting count is the pending jobs", () => {
  expect(waiting(running)).toBe(2);
});

test("failures count the failed jobs newer than the last one shown", () => {
  const done = [job(8, "failed"), job(7, "done"), job(5, "failed")];

  expect(failures(done, 0)).toBe(2);
  expect(failures(done, 5)).toBe(1);
  expect(failures(done, newestFailure(done))).toBe(0);
  expect(newestFailure([job(7, "done")])).toBe(0);
});

test("the chip says the same in words", () => {
  expect(chipText(running, progress(), 1)).toEqual({
    title: "Encoding · 1:12 left",
    label: "Jobs: encoding, 42%, 1:12 left, 2 waiting, 1 failed",
  });
  expect(chipText({ ...running, paused: true }, progress(), 0).title).toBe("Paused");
  expect(chipText(queue({ done: [job(4, "done")] }), null, 0)).toEqual({
    title: "All saved",
    label: "Jobs: all saved",
  });
  expect(chipText(queue(), null, 0).title).toBe("No jobs");
});

test("the popover's line names the phase and the time left", () => {
  expect(nowText(running, progress({ phase: "check" }))).toBe("Checking · 1:12 left");
  expect(nowText(running, progress({ left_s: null }))).toBe("Encoding");
  expect(nowText({ ...running, paused: true }, progress())).toBe("Paused");
});

const done = (extra: Partial<Job>): Job => ({ ...job(1, "done"), ...extra });

test("a green clip reads Saved in green, a low one amber with its way to go again", () => {
  expect(doneState(done({ grade: "green" }))).toEqual({ words: "Saved", tone: "ok", tip: "", again: null });
  expect(doneState(done({ grade: "low", can_reencode: true }))).toEqual({
    words: "Lower quality",
    tone: "amber",
    tip: "It came out below its quality",
    again: "Encode again at higher quality",
  });
});

test("a high clip reads Larger than needed in blue and goes again smaller", () => {
  expect(doneState(done({ grade: "high", can_reencode: true }))).toEqual({
    words: "Larger than needed",
    tone: "blue",
    tip: "It came out above its quality",
    again: "Encode again, smaller",
  });
});

test("a clip off its band with no next setting keeps the words and offers nothing", () => {
  expect(doneState(done({ grade: "low" }))).toMatchObject({ tip: "Already at the best setting", again: null });
  expect(doneState(done({ grade: "high" }))).toMatchObject({ tip: "Already at the smallest setting", again: null });
});

test("a clip with no grade reads Saved in dim and a failed one Failed with its error", () => {
  expect(doneState(done({}))).toEqual({
    words: "Saved",
    tone: "dim",
    tip: "Its quality couldn't be measured",
    again: null,
  });
  const failed = { ...job(2, "failed"), error: "disk full", grade: "low" as const, can_reencode: true };
  expect(doneState(failed)).toEqual({ words: "Failed", tone: "fail", tip: "disk full", again: null });
});

test("only a pending job with its file is encoding again, and its grade says which way", () => {
  const output = "_Processed/PEAK/x.mp4";

  expect(encodingAgain(job(1))).toBeNull();
  expect(encodingAgain({ ...job(1), output, grade: "low" })).toBe("Encoding again at higher quality");
  expect(encodingAgain({ ...job(1), output, grade: "high" })).toBe("Encoding again, smaller");
  expect(encodingAgain({ ...job(1, "running"), output, grade: "low" })).toBe("Encoding again at higher quality");
  expect(encodingAgain({ ...job(1, "done"), output })).toBeNull();
});

test("a deleted clip reads Deleted in faint, whatever its grade, with no way to go again", () => {
  expect(doneState(done({ grade: "low", can_reencode: true, deleted: true }))).toEqual({
    words: "Deleted",
    tone: "faint",
    tip: "Its file was deleted",
    again: null,
  });
});
