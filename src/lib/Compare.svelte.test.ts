import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Compare as CompareData, HistoryRow } from "./api";
import Compare from "./Compare.svelte";
import { mockVideoFrames, paint } from "./test-paint";

beforeEach(() => {
  mockConvertFileSrc("windows");
  mockVideoFrames();
});
afterEach(async () => {
  cleanup();
  await new Promise((done) => setTimeout(done));
  clearMocks();
});

const row = {
  id: 3,
  status: "done",
  key: "Make Way/Make Way 2026.12.07 - 20.41.55.DVR.mp4",
  title: "Photo finish",
  game: "Make Way",
  file_name: "Photo finish.mp4",
  kept_s: 8,
  output: "_Processed/Make Way/Photo finish.mp4",
  error: null,
  grade: "low",
  can_reencode: false,
  deleted: false,
  finished_at: new Date().toISOString(),
  original_size: 1.1e9,
  binned: true,
  size: 96e6,
  encoder: "svt-av1",
  setting: 46,
  vmaf_mean: 88.14,
  vmaf_p1: 71.6,
  band: { lo: 89, hi: 92, p1_floor: 76 },
  reencoding: false,
} satisfies HistoryRow;

// 60 fps, 5 s from 10 and 3 s from 30: 8 s, the first frames 9 ms and 4 ms into the originals.
const data: CompareData = {
  key: row.key,
  fps: 60,
  source_fps: 60,
  pieces: [
    { start_s: 10, end_s: 15, t0: 10.009 },
    { start_s: 30, end_s: 33, t0: 30.004 },
  ],
};

// The clip's first painted frame is 15.6 ms in, as a single piece's file starts; frame k paints at START + k/60.
const START = 0.0156;
const frameAt = (k: number) => START + k / 60;

function open(compared = false, extra: Partial<HistoryRow> = {}) {
  const calls: string[] = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    if (cmd === "compare") return data;
  });
  const onclose = vi.fn();
  const { container } = render(Compare, { row: { ...row, ...extra }, compared, onclose });
  const videos = () => container.querySelectorAll("video");
  const toggle = () => screen.getByRole("button", { name: "Compare with the original" });

  return { container, onclose, videos, calls, toggle };
}

async function opened(compared = true) {
  const view = open(compared);
  if (compared) await screen.findByRole("slider");
  await fireEvent(view.videos()[0], new Event("loadeddata"));
  await paint(view.videos()[0], START);

  return view;
}

test("the clip opens alone but asks at once, and the toggle brings in the original at the middle", async () => {
  const { videos, calls, toggle } = open();

  expect(videos().length).toBe(1);
  expect(toggle().getAttribute("aria-pressed")).toBe("false");
  await vi.waitFor(() => expect(calls).toContain("compare"));
  expect(videos().length).toBe(1);

  await fireEvent.click(toggle());
  const divider = await screen.findByRole("slider", { name: "Move the divider" });

  expect(toggle().getAttribute("aria-pressed")).toBe("true");
  expect(videos().length).toBe(2);
  expect(divider.getAttribute("aria-valuenow")).toBe("50");
  expect(videos()[1].muted).toBe(true);
  expect(screen.getByText("VMAF 88.1 · 1% 71.6")).toBeTruthy();
  expect(screen.getByText("Lower quality")).toBeTruthy();

  await fireEvent.click(toggle());
  expect(videos().length).toBe(1);
  await fireEvent.click(toggle());
  expect(videos().length).toBe(2);
  expect(calls.filter((cmd) => cmd === "compare")).toHaveLength(1);
});

test("opened toggled on, it asks at once and shows the original", async () => {
  const { videos, calls, toggle } = open(true);

  await screen.findByRole("slider");

  expect(toggle().getAttribute("aria-pressed")).toBe("true");
  expect(videos().length).toBe(2);
  expect(calls).toContain("compare");
});

test("a clip that can't be compared has no toggle and never asks", async () => {
  const { calls } = open(false, { original_size: null });
  await new Promise((done) => setTimeout(done));

  expect(calls).not.toContain("compare");
  expect(screen.queryByRole("button", { name: "Compare with the original" })).toBeNull();
});

test("a step seeks the middle of the next frame and the original follows the painted one", async () => {
  const { videos } = await opened();

  await fireEvent.click(screen.getByRole("button", { name: "Forward a frame" }));
  // The clip is asked for frame 1's middle: 0.0156 + 1.5 / 60
  expect(videos()[0].currentTime).toBeCloseTo(0.0406, 4);

  await paint(videos()[0], frameAt(1));
  expect(screen.getByLabelText("Time").textContent).toBe("0:00.01 / 0:08.00");
  // Frame 1: 10.009 + 1/60 + half a frame (1/120)
  expect(videos()[1].currentTime).toBeCloseTo(10.034, 3);

  await fireEvent.keyDown(window, { key: "ArrowLeft" });
  await paint(videos()[0], frameAt(0));
  expect(screen.getByLabelText("Time").textContent).toBe("0:00.00 / 0:08.00");
  expect(videos()[1].currentTime).toBeCloseTo(10.017333, 4);
});

test("frames count from the first painted frame, not from 0", async () => {
  const { videos } = await opened();

  // Frame 150 paints at 0.0156 + 2.5 = 2.5156; counted from 0 it would be frame 151
  await paint(videos()[0], frameAt(150));

  expect(screen.getByLabelText("Time").textContent).toBe("0:02.30 / 0:08.00");
  // 10.009 + 150/60 + 1/120
  expect(videos()[1].currentTime).toBeCloseTo(12.517333, 4);
});

test("until the first frame is known, nothing moves, and only the load's own seek sets it", async () => {
  const { videos } = open(true);
  await screen.findByRole("slider");
  const clip = videos()[0];
  const play = vi.spyOn(clip, "play");

  // A paint before the load's seek, then a step, Space and the bar: none counts or moves
  await paint(clip, 5);
  await fireEvent.click(screen.getByRole("button", { name: "Forward a frame" }));
  await fireEvent.keyDown(window, { key: "ArrowRight" });
  await fireEvent.keyDown(window, { key: " " });
  expect(clip.currentTime).toBe(0);
  expect(play).not.toHaveBeenCalled();
  expect(screen.getByLabelText("Time").textContent).toBe("0:00.00 / 0:08.00");

  // The load's seek paints frame 0 at 0.016: that is the start
  await fireEvent(clip, new Event("loadeddata"));
  expect(clip.currentTime).toBe(0);
  await paint(clip, 0.016);
  await fireEvent.keyDown(window, { key: "ArrowRight" });
  // Frame 1's middle: 0.016 + 1.5 / 60
  expect(clip.currentTime).toBeCloseTo(0.041, 4);

  // A paint from that user seek is frame 1, not a new start
  await paint(clip, 0.016 + 1 / 60);
  expect(screen.getByLabelText("Time").textContent).toBe("0:00.01 / 0:08.00");
});

test("a frame painted while the seek is still settling moves the original", async () => {
  const { videos } = await opened();
  Object.defineProperty(videos()[0], "seeking", { value: true });

  await fireEvent.click(screen.getByRole("button", { name: "Forward a frame" }));
  await paint(videos()[0], frameAt(1));

  expect(screen.getByLabelText("Time").textContent).toBe("0:00.01 / 0:08.00");
  // Frame 1: 10.009 + 1/60 + half a frame
  expect(videos()[1].currentTime).toBeCloseTo(10.034, 3);
});

test("pausing puts the original on the last painted frame, not the clip's currentTime", async () => {
  const { videos } = await opened();
  const [clip, original] = videos();
  const paused = vi.spyOn(original, "pause");

  await fireEvent(clip, new Event("play"));
  await paint(clip, frameAt(10));
  await paint(clip, frameAt(12));
  // The drift rule let the original lag, and a paused clip's currentTime trails the frame on screen
  original.currentTime = 10.1;
  clip.currentTime = frameAt(11);
  await fireEvent(clip, new Event("pause"));

  expect(paused).toHaveBeenCalled();
  // Frame 12: 10.009 + 12/60 + half a frame
  expect(original.currentTime).toBeCloseTo(10.217333, 4);
  expect(screen.getByLabelText("Time").textContent).toBe("0:00.12 / 0:08.00");
});

test("held steps go on from the frame asked for, before the picture catches up", async () => {
  const { videos } = await opened();

  await fireEvent.keyDown(window, { key: "ArrowRight" });
  await fireEvent.keyDown(window, { key: "ArrowRight" });

  // Frame 2's middle: 0.0156 + 2.5 / 60
  expect(videos()[0].currentTime).toBeCloseTo(0.0573, 4);
});

test("dragging anywhere on the picture moves the divider, inside the picture", async () => {
  const { container } = open(true);
  const divider = await screen.findByRole("slider");
  const picture = container.querySelector(".picture") as HTMLElement;
  picture.getBoundingClientRect = () => ({ left: 100, width: 400 }) as DOMRect;

  await fireEvent.pointerDown(picture, { clientX: 400 });
  expect(divider.getAttribute("aria-valuenow")).toBe("75");

  await fireEvent.pointerMove(picture, { clientX: 900 });
  expect(divider.getAttribute("aria-valuenow")).toBe("100");

  await fireEvent.pointerUp(picture);
  await fireEvent.pointerMove(picture, { clientX: 200 });
  expect(divider.getAttribute("aria-valuenow")).toBe("100");
});

test("clicking the bar seeks the clip, and Esc or Close ends the viewer", async () => {
  const { container, onclose, videos } = await opened();
  const bar = container.querySelector(".bar") as HTMLElement;
  bar.getBoundingClientRect = () => ({ left: 0, width: 800 }) as DOMRect;

  // 500 of 800 px is 5 s: frame 300, the first of the second piece
  await fireEvent.pointerDown(bar, { clientX: 500 });
  expect(videos()[0].currentTime).toBeCloseTo(START + 300.5 / 60, 4);
  await paint(videos()[0], frameAt(300));
  // 30.004 + 1/120
  expect(videos()[1].currentTime).toBeCloseTo(30.012333, 4);
  expect(screen.getByLabelText("Time").textContent).toBe("0:05.00 / 0:08.00");

  await fireEvent.keyDown(window, { key: "Escape" });
  await fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(onclose).toHaveBeenCalledTimes(2);
});

test("Space typed in a text field leaves the viewer alone", async () => {
  const { videos } = await opened();
  const play = vi.spyOn(videos()[0], "play");
  const field = document.body.appendChild(document.createElement("input"));

  await fireEvent.keyDown(field, { key: " " });
  await fireEvent.keyDown(field, { key: "ArrowRight" });
  expect(play).not.toHaveBeenCalled();
  expect(videos()[0].currentTime).toBe(0);

  await fireEvent.keyDown(document.body, { key: " " });
  expect(play).toHaveBeenCalledOnce();
  field.remove();
});
