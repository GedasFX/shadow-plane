import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { HistoryRow, Video } from "./api";
import Library from "./Library.svelte";
import { store } from "./videos.svelte";

beforeEach(() => mockConvertFileSrc("windows"));
afterEach(() => {
  vi.useRealTimers();
  clearMocks();
  store.videos = [];
});

const video = (key: string, game: string, status: Video["status"], saved_clips = 0, jobs = saved_clips): Video => ({
  key,
  game,
  date: "2025-10-25T23:31:09",
  duration_s: 379,
  size: 9e8,
  status,
  saved_clips,
  jobs,
});

const all = [
  video("Make Way/a.mp4", "Make Way", "review"),
  video("Make Way/b.mp4", "Make Way", "saved", 2),
  video("PEAK/Climb.mp4", "PEAK", "review"),
  video("PEAK/d.mp4", "PEAK", "discarded"),
];

type Handlers = {
  saved?: string | null;
  picked?: string | null;
  scan?: () => unknown;
  videos?: () => Video[];
  clips?: HistoryRow[];
  onclip?: (id: number) => void;
};

function app(
  onopen = vi.fn(),
  { saved = "Z:\\Shadowplays", picked = null, scan, videos = () => all, clips = [], onclip = vi.fn() }: Handlers = {},
) {
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    calls.push(cmd === "play" || cmd === "show_in_folder" || cmd === "video_clips" ? [cmd, args] : cmd);
    switch (cmd) {
      case "library":
        return saved;
      case "choose_library":
        return picked;
      case "scan":
        return scan ? scan() : { sources: all.length, unreadable: 0 };
      case "videos":
        return videos();
      case "video_clips":
        return clips;
    }
  });
  render(Library, { onopen, onclip });

  return calls;
}

test("with no folder chosen, shows only a choose-folder button", async () => {
  app(vi.fn(), { saved: null });
  expect(await screen.findByRole("button", { name: "Choose folder" })).toBeTruthy();
  expect(screen.queryByLabelText("Find a video")).toBeNull();
});

test("choosing a folder scans it and lists its videos", async () => {
  const calls = app(vi.fn(), { saved: null, picked: "Z:\\Clips" });
  await fireEvent.click(await screen.findByRole("button", { name: "Choose folder" }));
  expect(await screen.findByTitle("a.mp4")).toBeTruthy();
  expect(calls).toContain("scan");
  expect(screen.getByRole("button", { name: "Library folder" }).title).toBe("Z:\\Clips");
});

test("scans at launch when a folder is set, starting on To review", async () => {
  const calls = app();
  expect(await screen.findByTitle("a.mp4")).toBeTruthy();
  expect(calls).toContain("scan");
  expect(screen.getByRole("button", { name: "To review" }).getAttribute("aria-pressed")).toBe("true");
  expect(screen.getByTitle("Climb.mp4")).toBeTruthy();
  expect(screen.queryByTitle("b.mp4")).toBeNull();
});

test("the status filters switch what the grid shows", async () => {
  app();
  await screen.findByTitle("a.mp4");
  await fireEvent.click(screen.getByRole("button", { name: "Discarded" }));
  expect(screen.getByTitle("d.mp4")).toBeTruthy();
  expect(screen.getByRole("img", { name: "Discarded" })).toBeTruthy();
  expect(screen.queryByTitle("a.mp4")).toBeNull();
  await fireEvent.click(screen.getByRole("button", { name: "Saved" }));
  expect(screen.getByTitle("b.mp4").textContent).toContain("2");
});

test("search narrows by file name or game", async () => {
  app();
  await screen.findByTitle("a.mp4");
  await fireEvent.input(screen.getByLabelText("Find a video"), { target: { value: "climb" } });
  expect(screen.getByTitle("Climb.mp4")).toBeTruthy();
  expect(screen.queryByTitle("a.mp4")).toBeNull();
});

test("the games filter ticks games, partly ticks All games and names the choice", async () => {
  app();
  await screen.findByTitle("a.mp4");
  const trigger = screen.getByRole("button", { name: "All games" });
  await fireEvent.click(trigger);
  expect(screen.getByRole("option", { name: "Make Way 1" })).toBeTruthy();
  await fireEvent.click(screen.getByRole("option", { name: "PEAK 1" }));
  expect(trigger.textContent).toContain("PEAK");
  expect(screen.queryByTitle("a.mp4")).toBeNull();
  expect(screen.getByRole("option", { name: "All games" }).getAttribute("aria-selected")).toBe("false");
  await fireEvent.click(screen.getByRole("option", { name: "Make Way 1" }));
  expect(trigger.textContent).toContain("2 games");
  await fireEvent.click(screen.getByRole("option", { name: "All games" }));
  expect(trigger.textContent).toContain("All games");
});

test("the games popover has its own search", async () => {
  app();
  await screen.findByTitle("a.mp4");
  await fireEvent.click(screen.getByRole("button", { name: "All games" }));
  await fireEvent.input(screen.getByLabelText("Find a game"), { target: { value: "pea" } });
  expect(screen.queryByRole("option", { name: "Make Way 1" })).toBeNull();
  expect(screen.getByRole("option", { name: "PEAK 1" })).toBeTruthy();
  expect(screen.getByRole("option", { name: "All games" })).toBeTruthy();
});

test("clicking a video hands its key over", async () => {
  const onopen = vi.fn();
  app(onopen);
  await fireEvent.click(await screen.findByTitle("Climb.mp4"));
  expect(onopen).toHaveBeenCalledWith("PEAK/Climb.mp4");
});

test("the rescan button scans again", async () => {
  const calls = app();
  const rescan = await screen.findByRole("button", { name: "Rescan" });
  await vi.waitFor(() => expect(rescan.hasAttribute("disabled")).toBe(false));
  await fireEvent.click(rescan);
  await vi.waitFor(() => expect(calls.filter((c) => c === "scan")).toHaveLength(2));
});

test("lists the stored videos before the scan ends", async () => {
  app(vi.fn(), { scan: () => new Promise(() => {}) });
  expect(await screen.findByTitle("a.mp4")).toBeTruthy();
});

test("re-reads the list every 2 s while the scan runs, and stops after", async () => {
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  let finish = () => {};
  const listed = [all[0]];
  const calls = app(vi.fn(), {
    scan: () => new Promise<void>((resolve) => (finish = resolve)),
    videos: () => [...listed],
  });
  await screen.findByTitle("a.mp4");

  listed.push(all[2]);
  await vi.advanceTimersByTimeAsync(2000);
  expect(await screen.findByTitle("Climb.mp4")).toBeTruthy();

  finish();
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Rescan" }).hasAttribute("disabled")).toBe(false));
  const reads = calls.filter((c) => c === "videos").length;
  await vi.advanceTimersByTimeAsync(6000);
  expect(calls.filter((c) => c === "videos")).toHaveLength(reads);
});

test("says why a scan failed", async () => {
  app(vi.fn(), {
    scan: () => {
      throw "no ffprobe";
    },
  });
  expect(await screen.findByText("Couldn't scan: no ffprobe")).toBeTruthy();
});

const clip = (id: number, extra: Partial<HistoryRow> = {}): HistoryRow => ({
  id,
  status: "done",
  key: "Make Way/b.mp4",
  title: `clip ${id}`,
  game: "Make Way",
  file_name: `clip ${id}.mp4`,
  kept_s: 12,
  output: `_Processed/Make Way/clip ${id}.mp4`,
  error: null,
  grade: "green",
  can_reencode: false,
  deleted: false,
  finished_at: "2026-12-07T10:00:00Z",
  original_size: 9e8,
  binned: true,
  size: 9e7,
  encoder: "svt-av1",
  setting: 46,
  vmaf_mean: 90,
  vmaf_p1: 80,
  band: { lo: 89, hi: 92, p1_floor: 76 },
  reencoding: false,
  ...extra,
});

async function show(name: string) {
  await fireEvent.click(await screen.findByRole("button", { name }));
}

async function saved(name = "2 clips") {
  await show("Saved");

  return screen.findByRole("button", { name });
}

test("the saved badge opens the video's clips without opening Review", async () => {
  const onopen = vi.fn();
  const calls = app(onopen, { clips: [clip(1, { title: "Photo finish" }), clip(2, { grade: "high" })] });

  await fireEvent.click(await saved());

  const list = await screen.findByRole("dialog", { name: "Clips from this video" });
  expect(within(list).getByText("Photo finish")).toBeTruthy();
  expect(within(list).getByText("Saved")).toBeTruthy();
  expect(within(list).getByText("Larger than needed")).toBeTruthy();
  expect(within(list).getAllByText("0:12")).toHaveLength(2);
  expect(calls).toContainEqual(["video_clips", { key: "Make Way/b.mp4" }]);
  expect(onopen).not.toHaveBeenCalled();
});

test("a clip's line opens it in History, and show in folder acts on its job", async () => {
  const onclip = vi.fn();
  const calls = app(vi.fn(), { clips: [clip(7, { title: "Photo finish" })], onclip });
  await fireEvent.click(await saved());
  const list = await screen.findByRole("dialog");

  expect(within(list).queryByRole("button", { name: /^Play/ })).toBeNull();
  await fireEvent.click(within(list).getByRole("button", { name: "Open in History: Photo finish" }));
  await fireEvent.click(within(list).getByRole("button", { name: "Show in folder" }));

  expect(onclip).toHaveBeenCalledWith(7);
  expect(calls).toContainEqual(["show_in_folder", { id: 7 }]);
});

test("a clip not encoded yet reads Waiting with nothing to play or show", async () => {
  app(vi.fn(), { clips: [clip(1, { status: "pending", output: null, grade: null, size: null })] });
  await fireEvent.click(await saved());
  const list = await screen.findByRole("dialog");

  expect(within(list).getByText("Waiting")).toBeTruthy();
  expect(within(list).queryByRole("button", { name: "Show in folder" })).toBeNull();
});

test("a clip History doesn't list yet is plain text, not a button", async () => {
  app(vi.fn(), {
    clips: [clip(1, { title: "Waiting one", status: "pending", output: null, grade: null, size: null })],
  });
  await fireEvent.click(await saved());
  const list = await screen.findByRole("dialog");

  expect(within(list).getByText("Waiting one")).toBeTruthy();
  expect(within(list).queryByRole("button", { name: /^Open in History/ })).toBeNull();
});

test("a deleted clip reads Deleted with nothing to play or show", async () => {
  app(vi.fn(), { clips: [clip(1, { deleted: true, size: null })] });
  await fireEvent.click(await saved());
  const list = await screen.findByRole("dialog");

  expect(within(list).getByText("Deleted")).toBeTruthy();
  expect(within(list).queryByRole("button", { name: "Show in folder" })).toBeNull();
});

test("Esc or a click outside closes the list, and the badge again too", async () => {
  app(vi.fn(), { clips: [clip(1)] });
  const badge = await saved();

  await fireEvent.click(badge);
  await screen.findByRole("dialog");
  await fireEvent.keyDown(document.body, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  await fireEvent.click(badge);
  await screen.findByRole("dialog");
  await fireEvent.pointerDown(document.body);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  await fireEvent.click(badge);
  await screen.findByRole("dialog");
  await fireEvent.click(badge);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("only one list is open at a time", async () => {
  const two = [video("Make Way/b.mp4", "Make Way", "saved", 2), video("PEAK/e.mp4", "PEAK", "saved", 1)];
  app(vi.fn(), { videos: () => two, clips: [clip(1)] });

  await fireEvent.click(await saved());
  await screen.findByRole("dialog");
  await fireEvent.click(screen.getByRole("button", { name: "1 clip" }));

  await waitFor(() => expect(screen.getAllByRole("dialog")).toHaveLength(1));
});

test("a saved video with no jobs shows its ✓ as a plain badge", async () => {
  app(vi.fn(), { videos: () => [video("Make Way/old.mp4", "Make Way", "saved", 2, 0)] });
  await show("Saved");

  await screen.findByTitle("old.mp4");

  expect(screen.queryByRole("button", { name: /^\d clips?$/ })).toBeNull();
  expect(screen.getByText("2")).toBeTruthy();
});

test("a video to review or discarded has no clips button", async () => {
  app();
  await show("All");

  expect(await screen.findAllByRole("button", { name: /^\d clips?$/ })).toHaveLength(1);
});
