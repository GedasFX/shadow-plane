import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { HistoryRow } from "./api";
import History from "./History.svelte";
import { store as shares } from "./shares.svelte";
import { mockVideoFrames } from "./test-paint";
import { store } from "./videos.svelte";

beforeEach(() => {
  mockConvertFileSrc("windows");
  mockVideoFrames();
});
afterEach(async () => {
  cleanup();
  await new Promise((done) => setTimeout(done));
  clearMocks();
  store.videos = [];
  Object.assign(shares, { uploads: [], youtube: { available: true, signed_in: false }, error: "" });
});

const today = (hour: number, minute = 0) => {
  const at = new Date();
  at.setHours(hour, minute, 0, 0);

  return at.toISOString();
};

const row = (id: number, extra: Partial<HistoryRow> = {}): HistoryRow => ({
  id,
  status: "done",
  key: "Make Way/Make Way 2026.12.07 - 20.41.55.DVR.mp4",
  title: `clip ${id}`,
  game: "Make Way",
  file_name: `clip ${id}.mp4`,
  kept_s: 25,
  output: `_Processed/Make Way/clip ${id}.mp4`,
  error: null,
  grade: "green",
  can_reencode: false,
  deleted: false,
  finished_at: today(1, 5),
  original_size: 1.1e9,
  binned: true,
  size: 96e6,
  encoder: "svt-av1",
  setting: 46,
  vmaf_mean: 90.4,
  vmaf_p1: 80.2,
  band: { lo: 89, hi: 92, p1_floor: 76 },
  reencoding: false,
  ...extra,
});

const yesterday = () => {
  const at = new Date();
  at.setDate(at.getDate() - 1);
  at.setHours(12, 0, 0, 0);

  return at.toISOString();
};

const rows = [
  row(1, { title: "Photo finish" }),
  row(2, {
    title: "Its Charizard",
    game: "Monster Hunter",
    status: "failed",
    grade: null,
    error: "The output didn't decode",
    size: null,
  }),
  row(3, {
    title: "I Dodged the roll",
    game: "Monster Hunter",
    grade: "low",
    can_reencode: true,
    binned: false,
    finished_at: yesterday(),
  }),
  row(4, { title: "Lost one", size: null, finished_at: yesterday() }),
];

function app(list: () => HistoryRow[] = () => rows) {
  const calls: [string, unknown][] = [];
  mockIPC(
    (cmd, args) => {
      // Each picked clip asks for its links, which only `Shared`'s own tests are about.
      if (cmd === "clip_links") return [];
      calls.push([cmd, args]);
      if (cmd === "history") return list();
    },
    { shouldMockEvents: true },
  );

  return calls;
}

const gone = row(6, { title: "Binned it", deleted: true, size: null, finished_at: yesterday() });

const titles = () => screen.getAllByRole("button", { name: /^Details: / }).map((b) => b.getAttribute("aria-label"));
const pick = async (title: string) => fireEvent.click(await screen.findByRole("button", { name: `Details: ${title}` }));

test("rows list by day, newest first, with day heads", async () => {
  app();
  render(History);

  await screen.findByRole("button", { name: "Details: Photo finish" });

  expect(titles()).toEqual([
    "Details: Photo finish",
    "Details: Its Charizard",
    "Details: I Dodged the roll",
    "Details: Lost one",
  ]);
  expect(screen.getByText("Today")).toBeTruthy();
  expect(screen.getByText("Yesterday")).toBeTruthy();
});

test("a row tells the sizes, the saving and the grade, and a lost file says so", async () => {
  app();
  render(History);
  const first = (await screen.findByRole("button", { name: "Details: Photo finish" })).closest("li") as HTMLElement;
  const kept = screen.getByRole("button", { name: "Details: I Dodged the roll" }).closest("li") as HTMLElement;
  const lost = screen.getByRole("button", { name: "Details: Lost one" }).closest("li") as HTMLElement;

  expect(within(first).getByText("1.1 GB → 96 MB")).toBeTruthy();
  expect(within(first).getByText("−91%")).toBeTruthy();
  expect(within(first).getByText("Saved")).toBeTruthy();
  expect(within(kept).getByText("Original kept")).toBeTruthy();
  expect(within(kept).getByText("Lower quality")).toBeTruthy();
  expect(within(lost).getByText("File not found")).toBeTruthy();
});

test("a filter and the search narrow the rows", async () => {
  app();
  render(History);
  await screen.findByRole("button", { name: "Details: Photo finish" });

  await fireEvent.click(screen.getByRole("button", { name: "Failed" }));
  expect(titles()).toEqual(["Details: Its Charizard"]);

  await fireEvent.click(screen.getByRole("button", { name: "All" }));
  await fireEvent.input(screen.getByLabelText("Find a clip"), { target: { value: "dodged" } });
  expect(titles()).toEqual(["Details: I Dodged the roll"]);
});

test("the games filter narrows to a game", async () => {
  app();
  render(History);
  await screen.findByRole("button", { name: "Details: Photo finish" });

  await fireEvent.click(screen.getByRole("button", { name: /All games/ }));
  await fireEvent.click(screen.getByRole("option", { name: /Monster Hunter/ }));

  expect(titles()).toEqual(["Details: Its Charizard", "Details: I Dodged the roll"]);
});

test("picking a row opens its panel, and picking it again closes it", async () => {
  app();
  render(History);

  await pick("Photo finish");
  const panel = screen.getByRole("complementary", { name: "Photo finish" });

  expect(within(panel).getByText("VMAF 90.4 · 1% 80.2")).toBeTruthy();
  expect(within(panel).getByText("89–92 · floor 76")).toBeTruthy();
  expect(within(panel).getByText("SVT-AV1 · CRF 46")).toBeTruthy();
  expect(within(panel).getByText("1.1 GB → 96 MB")).toBeTruthy();
  expect(within(panel).getByText("Make Way 2026.12.07 - 20.41.55.DVR.mp4")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Details: Photo finish" }).getAttribute("aria-pressed")).toBe("true");

  await pick("Photo finish");
  expect(screen.queryByRole("complementary")).toBeNull();
});

test("a failed clip's panel shows its error in red and has nothing to play", async () => {
  app();
  render(History);

  await pick("Its Charizard");
  const panel = screen.getByRole("complementary", { name: "Its Charizard" });

  expect(within(panel).getByText("The output didn't decode")).toBeTruthy();
  expect(within(panel).queryByText(/VMAF/)).toBeNull();
  expect((within(panel).getByRole("button", { name: /^Play|No file/ }) as HTMLButtonElement).disabled).toBe(true);
  expect(within(panel).queryByRole("button", { name: "Show in folder" })).toBeNull();
});

test("a clip whose file is gone has nothing to play or show", async () => {
  app();
  render(History);

  await pick("Lost one");
  const panel = screen.getByRole("complementary", { name: "Lost one" });

  expect(within(panel).getByText("File not found")).toBeTruthy();
  expect((within(panel).getByRole("button", { name: /^Play|No file/ }) as HTMLButtonElement).disabled).toBe(true);
  expect(within(panel).queryByRole("button", { name: "Show in folder" })).toBeNull();
});

test("the panel's play opens the viewer on the clip alone, and show in folder acts on the job", async () => {
  const calls = app();
  render(History);

  await pick("Photo finish");
  const panel = screen.getByRole("complementary", { name: "Photo finish" });
  await fireEvent.click(within(panel).getByRole("button", { name: "Play" }));
  const viewer = screen.getByRole("region", { name: "Clip viewer" });
  expect(viewer.querySelectorAll("video")).toHaveLength(1);
  await fireEvent.keyDown(window, { key: "Escape" });

  await fireEvent.click(within(panel).getByRole("button", { name: "Show in folder" }));

  expect(calls.map(([cmd]) => cmd)).toEqual(["history", "compare", "show_in_folder"]);
});

test("a click on a row's title picks it, and on its show in folder button doesn't", async () => {
  app();
  render(History);
  const li = (await screen.findByRole("button", { name: "Details: Photo finish" })).closest("li") as HTMLElement;

  await fireEvent.click(within(li).getByText("Photo finish"));
  expect(screen.getByRole("complementary", { name: "Photo finish" })).toBeTruthy();
  await fireEvent.click(within(li).getByText("Photo finish"));
  expect(screen.queryByRole("complementary")).toBeNull();

  await fireEvent.click(within(li).getByRole("button", { name: "Show in folder" }));
  expect(screen.queryByRole("complementary")).toBeNull();
});

test("a row's thumbnail plays it without picking it", async () => {
  app();
  render(History);
  const li = (await screen.findByRole("button", { name: "Details: Photo finish" })).closest("li") as HTMLElement;

  await fireEvent.click(within(li).getByRole("button", { name: "Play" }));

  expect(screen.getByRole("region", { name: "Clip viewer" })).toBeTruthy();
  expect(screen.queryByRole("complementary")).toBeNull();
  expect(screen.getByRole("region", { name: "Clip viewer" }).querySelectorAll("video")).toHaveLength(1);
});

test("encode again is only there with a next setting, and queues the job", async () => {
  const calls = app();
  render(History);

  await pick("Photo finish");
  expect(screen.queryByRole("button", { name: /^Encode again/ })).toBeNull();

  await pick("I Dodged the roll");
  await fireEvent.click(screen.getByRole("button", { name: "Encode again at higher quality" }));

  expect(calls.at(-1)).toEqual(["reencode", { id: 3 }]);
});

test("a clip encoded again has the arrow before its title and no encode-again button", async () => {
  app(() => [row(5, { title: "Again", status: "pending", reencoding: true, grade: "low" })]);
  render(History);

  await pick("Again");

  expect(screen.getAllByRole("img", { name: "Encoding again" }).length).toBeGreaterThan(0);
  expect(screen.queryByRole("button", { name: /^Encode again/ })).toBeNull();
});

test("the list reloads on queue-changed and the picked clip stays picked", async () => {
  let list = rows;
  app(() => list);
  render(History);
  await pick("I Dodged the roll");

  list = [row(9, { title: "Brand new" }), ...rows];
  await emit("queue-changed");

  await screen.findByRole("button", { name: "Details: Brand new" });
  expect(screen.getByRole("complementary", { name: "I Dodged the roll" })).toBeTruthy();
});

test("a scan that brings an original back brings back the compare button", async () => {
  let original: number | null = null;
  app(() => [row(1, { title: "Photo finish", original_size: original })]);
  render(History);
  await fireEvent.click(await screen.findByRole("button", { name: /Photo finish/ }));
  expect(screen.queryByRole("button", { name: "Compare with the original" })).toBeNull();

  original = 1.1e9;
  store.videos = [];

  expect(await screen.findByRole("button", { name: "Compare with the original" })).toBeTruthy();
});

test("with no clips it says so", async () => {
  app(() => []);
  render(History);

  expect(await screen.findByText("Nothing here")).toBeTruthy();
});

test("a failed command shows its error", async () => {
  const log = vi.spyOn(console, "error").mockImplementation(() => {});
  mockIPC(
    (cmd) => {
      if (cmd === "history") throw "No library folder chosen yet";
    },
    { shouldMockEvents: true },
  );
  render(History);

  expect(await screen.findByText(/No library folder chosen yet/)).toBeTruthy();
  log.mockRestore();
});

test("a deleted row is dim and struck through, reads Deleted and has nothing to play or show", async () => {
  app(() => [gone]);
  render(History);
  const li = (await screen.findByRole("button", { name: "Details: Binned it" })).closest("li") as HTMLElement;

  expect(li.classList.contains("gone")).toBe(true);
  expect(within(li).getByText("Deleted")).toBeTruthy();
  expect(within(li).queryByText("File not found")).toBeNull();
  expect(within(li).queryByRole("button", { name: "Show in folder" })).toBeNull();
  expect((within(li).getByRole("button", { name: /^Play|No file/ }) as HTMLButtonElement).disabled).toBe(true);
});

test("a deleted clip's panel keeps its details and has no actions", async () => {
  app(() => [gone]);
  render(History);

  await pick("Binned it");
  const panel = screen.getByRole("complementary", { name: "Binned it" });

  expect(within(panel).getByText("VMAF 90.4 · 1% 80.2")).toBeTruthy();
  expect(within(panel).getByText("Deleted")).toBeTruthy();
  expect(within(panel).queryByRole("button", { name: "Delete this clip" })).toBeNull();
  expect(within(panel).queryByRole("button", { name: "Show in folder" })).toBeNull();
});

test("a deleted clip is under All only", async () => {
  app(() => [...rows, gone]);
  render(History);
  await screen.findByRole("button", { name: "Details: Binned it" });

  await fireEvent.click(screen.getByRole("button", { name: "Saved" }));
  expect(titles()).not.toContain("Details: Binned it");
  await fireEvent.click(screen.getByRole("button", { name: "Failed" }));
  expect(titles()).toEqual(["Details: Its Charizard"]);
});

test("delete asks first; Cancel closes it with nothing called, Delete calls the command", async () => {
  const calls = app();
  render(History);
  await pick("Photo finish");
  const panel = screen.getByRole("complementary", { name: "Photo finish" });

  await fireEvent.click(within(panel).getByRole("button", { name: "Delete this clip" }));
  const ask = within(panel).getByRole("alertdialog", { name: "Delete this clip" });
  expect(within(ask).getByText("Delete this clip?")).toBeTruthy();
  expect(within(ask).getByText("Its file is deleted; its scores stay.")).toBeTruthy();
  await fireEvent.click(within(ask).getByRole("button", { name: "Cancel" }));
  expect(within(panel).queryByRole("alertdialog")).toBeNull();
  expect(calls.map(([cmd]) => cmd)).toEqual(["history"]);

  await fireEvent.click(within(panel).getByRole("button", { name: "Delete this clip" }));
  await fireEvent.click(within(panel).getByRole("button", { name: "Delete" }));

  expect(within(panel).queryByRole("alertdialog")).toBeNull();
  expect(calls.at(-1)).toEqual(["delete_clip", { id: 1 }]);
});

test("a failed clip's panel has no delete", async () => {
  app();
  render(History);

  await pick("Its Charizard");

  expect(screen.queryByRole("button", { name: "Delete this clip" })).toBeNull();
});

test("the panel's compare opens the viewer toggled on, and Esc closes it", async () => {
  const calls = app();
  render(History);

  await pick("Photo finish");
  const panel = screen.getByRole("complementary", { name: "Photo finish" });
  await fireEvent.click(within(panel).getByRole("button", { name: "Compare with the original" }));
  const viewer = screen.getByRole("region", { name: "Clip viewer" });

  expect(within(viewer).getByRole("button", { name: "Compare with the original" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  expect(calls).toContainEqual(["compare", { id: 1 }]);

  await fireEvent.keyDown(window, { key: "Escape" });
  expect(screen.queryByRole("region", { name: "Clip viewer" })).toBeNull();
});

test("Space typed in the search leaves the viewer alone", async () => {
  app();
  render(History);
  await screen.findByRole("button", { name: "Details: Photo finish" });
  await fireEvent.click(screen.getAllByRole("button", { name: "Play" })[0]);
  const play = vi.spyOn(
    screen.getByRole("region", { name: "Clip viewer" }).querySelector("video") as HTMLVideoElement,
    "play",
  );

  await fireEvent.keyDown(screen.getByLabelText("Find a clip"), { key: " " });

  expect(play).not.toHaveBeenCalled();
});

test("leaving the tab closes the viewer", async () => {
  app();
  const { rerender } = render(History, { shown: true });
  await screen.findByRole("button", { name: "Details: Photo finish" });
  await fireEvent.click(screen.getAllByRole("button", { name: "Play" })[0]);
  expect(screen.getByRole("region", { name: "Clip viewer" })).toBeTruthy();

  await rerender({ shown: false });

  expect(screen.queryByRole("region", { name: "Clip viewer" })).toBeNull();
});

test("a revealed clip is picked after the search, filter and games that hid it are cleared", async () => {
  app();
  const { rerender } = render(History, { shown: true, reveal: null });
  await screen.findByRole("button", { name: "Details: Photo finish" });
  await fireEvent.input(screen.getByLabelText("Find a clip"), { target: { value: "dodged" } });
  await fireEvent.click(screen.getByRole("button", { name: "Failed" }));
  expect(screen.queryAllByRole("button", { name: /^Details: / })).toEqual([]);

  await rerender({ shown: true, reveal: { id: 1 } });

  expect(titles()).toHaveLength(4);
  expect((screen.getByLabelText("Find a clip") as HTMLInputElement).value).toBe("");
  expect(screen.getByRole("complementary", { name: "Photo finish" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Details: Photo finish" }).getAttribute("aria-pressed")).toBe("true");
});

test("a deleted clip, a lost file or a gone original has no compare button", async () => {
  app(() => [...rows, gone, row(7, { title: "No original", original_size: null, finished_at: yesterday() })]);
  render(History);

  for (const title of ["Binned it", "Lost one", "No original", "Its Charizard"]) {
    await pick(title);
    const panel = screen.getByRole("complementary", { name: title });
    expect(within(panel).queryByRole("button", { name: "Compare with the original" }), title).toBeNull();
    await pick(title);
  }
});

test("share is first at the panel's foot, only for a clip with a file, and shows the uploads", async () => {
  app(() => [...rows, gone]);
  render(History);

  for (const title of ["Binned it", "Lost one", "Its Charizard"]) {
    await pick(title);
    expect(screen.queryByRole("button", { name: "Share" }), title).toBeNull();
  }

  await pick("Photo finish");
  const panel = screen.getByRole("complementary", { name: "Photo finish" });
  const share = within(panel).getByRole("button", { name: "Share" });
  expect(share.parentElement?.parentElement?.querySelector("button")).toBe(share);

  shares.uploads = [{ id: 1, host: "zipline", state: "waiting", error: null, sent: 0, total: 0, left_s: null }];
  expect(await within(panel).findByRole("region", { name: "Shared" })).toBeTruthy();
});

test("YouTube's title starts as the clip's, or its file's name without one", async () => {
  app(() => [row(1, { title: "Photo finish" }), row(2, { title: "", file_name: "Big jump.mp4" })]);
  shares.youtube = { available: true, signed_in: true };
  render(History);

  for (const [clip, title] of [
    ["Photo finish", "Photo finish"],
    ["Big jump.mp4", "Big jump"],
  ]) {
    await pick(clip);
    await fireEvent.click(screen.getByRole("button", { name: "Share" }));
    await fireEvent.click(screen.getByRole("button", { name: "YouTube Signed in" }));
    expect((screen.getByLabelText("Title") as HTMLInputElement).value).toBe(title);
  }
});

test("signing in again from the Shared section shows the browser note at the foot", async () => {
  let finish: (done: boolean) => void = () => {};
  mockIPC(
    (cmd) => {
      if (cmd === "history") return rows;
      if (cmd === "clip_links") return [];
      if (cmd === "youtube_sign_in") return new Promise((done) => (finish = done));
    },
    { shouldMockEvents: true },
  );
  const failed = { state: "failed", error: "youtube.sign_in.refused", sent: 0, total: 0, left_s: null } as const;
  shares.uploads = [{ id: 1, host: "youtube", ...failed }];
  render(History);
  await pick("Photo finish");

  await fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));

  expect(screen.getByRole("group", { name: "Sign in to YouTube" })).toBeTruthy();
  finish(false);
});

test("opening Share closes the delete question, and picking another clip closes Share", async () => {
  app();
  render(History);
  await pick("Photo finish");

  await fireEvent.click(screen.getByRole("button", { name: "Delete this clip" }));
  await fireEvent.click(screen.getByRole("button", { name: "Share" }));
  expect(screen.queryByRole("alertdialog")).toBeNull();

  await pick("I Dodged the roll");
  expect(screen.queryByRole("group", { name: "Share to" })).toBeNull();
});

test("a clip revealed from the Library closes Share", async () => {
  app();
  const { rerender } = render(History, { shown: true, reveal: null });
  await pick("Photo finish");
  await fireEvent.click(screen.getByRole("button", { name: "Share" }));

  await rerender({ shown: true, reveal: { id: 3 } });

  expect(screen.getByRole("complementary", { name: "I Dodged the roll" })).toBeTruthy();
  expect(screen.queryByRole("group", { name: "Share to" })).toBeNull();
});

test("a refused share action shows on History's error line, in the upload line's words", async () => {
  app();
  render(History);
  await screen.findByRole("button", { name: "Details: Photo finish" });

  shares.error = "zipline.server.unreachable";

  expect((await screen.findByRole("alert")).textContent).toBe("The server can't be reached");
});
