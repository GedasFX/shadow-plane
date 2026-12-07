import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Compare as CompareData, HistoryRow } from "./api";
import Compare from "./Compare.svelte";

beforeEach(() => mockConvertFileSrc("windows"));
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

function open(answer: () => CompareData = () => data) {
  mockIPC((cmd) => {
    if (cmd === "compare") return answer();
  });
  const onclose = vi.fn();
  const { container } = render(Compare, { row, onclose });
  const videos = () => container.querySelectorAll("video");

  return { container, onclose, videos };
}

test("the clip shows alone until compare answers, then the original joins at the middle", async () => {
  let answer: (d: CompareData) => void = () => {};
  const waiting = new Promise<CompareData>((done) => (answer = done));
  const { videos } = open(() => waiting as unknown as CompareData);

  expect(videos().length).toBe(1);
  expect(screen.queryByRole("slider")).toBeNull();

  answer(data);
  const divider = await screen.findByRole("slider", { name: "Move the divider" });

  expect(videos().length).toBe(2);
  expect(divider.getAttribute("aria-valuenow")).toBe("50");
  expect(videos()[1].muted).toBe(true);
  expect(screen.getByText("VMAF 88.1 · 1% 71.6")).toBeTruthy();
  expect(screen.getByText("Lower quality")).toBeTruthy();
});

test("a step moves the clip and the original by one frame on the encode's grid", async () => {
  const { videos } = open();
  await screen.findByRole("slider");

  await fireEvent.click(screen.getByRole("button", { name: "Forward a frame" }));

  expect(screen.getByLabelText("Time").textContent).toBe("0:00.01 / 0:08.00");
  // Frame 1 of 60 fps: 10.009 + 1/60 + half a frame (1/120)
  expect(videos()[1].currentTime).toBeCloseTo(10.034, 3);
  expect(videos()[0].currentTime).toBeCloseTo(1.5 / 60, 4);

  await fireEvent.keyDown(window, { key: "ArrowLeft" });
  expect(screen.getByLabelText("Time").textContent).toBe("0:00.00 / 0:08.00");
  expect(videos()[1].currentTime).toBeCloseTo(10.017333, 4);
});

test("dragging anywhere on the picture moves the divider, inside the picture", async () => {
  const { container } = open();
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

test("clicking the bar seeks the clip, and Esc or Close ends the wipe", async () => {
  const { container, onclose, videos } = open();
  await screen.findByRole("slider");
  const bar = container.querySelector(".bar") as HTMLElement;
  bar.getBoundingClientRect = () => ({ left: 0, width: 800 }) as DOMRect;

  // 500 of 800 px is 5 s: frame 300, the first of the second piece: 30.004 + 1/120
  await fireEvent.pointerDown(bar, { clientX: 500 });
  expect(videos()[1].currentTime).toBeCloseTo(30.012333, 4);
  expect(screen.getByLabelText("Time").textContent).toBe("0:05.00 / 0:08.00");

  await fireEvent.keyDown(window, { key: "Escape" });
  await fireEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(onclose).toHaveBeenCalledTimes(2);
});
