import { expect, test } from "vitest";
import type { HistoryRow } from "./api";
import {
  bandText,
  canCompare,
  canPlay,
  clipState,
  dayLabel,
  encodedText,
  filterHistory,
  gradeOf,
  groupByDay,
  historyGameCounts,
  saving,
  scoresText,
  settingText,
  sizesText,
  whenText,
} from "./history";

const at = (month: number, day: number, hour = 12, minute = 0) => new Date(2026, month - 1, day, hour, minute);
const now = at(12, 7, 12);

const row = (id: number, extra: Partial<HistoryRow> = {}): HistoryRow => ({
  id,
  status: "done",
  key: "PEAK/a.mp4",
  title: `clip ${id}`,
  game: "PEAK",
  file_name: `clip ${id}.mp4`,
  kept_s: 25,
  output: `_Processed/PEAK/clip ${id}.mp4`,
  error: null,
  grade: "green",
  can_reencode: false,
  deleted: false,
  finished_at: at(12, 7, 9).toISOString(),
  original_size: 1.1e9,
  binned: true,
  size: 96e6,
  encoder: "svt-av1",
  setting: 46,
  vmaf_mean: 90.46,
  vmaf_p1: 80,
  band: { lo: 89, hi: 92, p1_floor: 76 },
  reencoding: false,
  ...extra,
});

const ids = (rows: HistoryRow[]) => rows.map((r) => r.id);

const rows = [
  row(1, { title: "Photo finish", game: "Make Way" }),
  row(2, { title: "Its Charizard", game: "Monster Hunter", status: "failed", grade: null, error: "no decode" }),
  row(3, { title: "Ace on Mirage", game: "Counter-Strike 2" }),
  row(4, { title: "Charizard again", game: "Make Way", reencoding: true, status: "pending" }),
];

test("a filter keeps saved or failed clips, and a re-encoding one counts as saved", () => {
  const view = { filter: "all" as const, search: "", games: [] };

  expect(ids(filterHistory(rows, view))).toEqual([1, 2, 3, 4]);
  expect(ids(filterHistory(rows, { ...view, filter: "saved" }))).toEqual([1, 3, 4]);
  expect(ids(filterHistory(rows, { ...view, filter: "failed" }))).toEqual([2]);
});

test("search matches the title and the game, ignoring case", () => {
  const view = { filter: "all" as const, search: "  charizard ", games: [] };

  expect(ids(filterHistory(rows, view))).toEqual([2, 4]);
  expect(ids(filterHistory(rows, { ...view, search: "make" }))).toEqual([1, 4]);
});

test("the games filter narrows to the picked games", () => {
  const view = { filter: "all" as const, search: "", games: ["Make Way", "Counter-Strike 2"] };

  expect(ids(filterHistory(rows, view))).toEqual([1, 3, 4]);
});

test("the games' counts follow the status filter and search, not the games filter, and keep every game", () => {
  expect(historyGameCounts(rows, "failed", "")).toEqual([
    { name: "Counter-Strike 2", count: 0 },
    { name: "Make Way", count: 0 },
    { name: "Monster Hunter", count: 1 },
  ]);
  expect(historyGameCounts(rows, "all", "charizard")).toEqual([
    { name: "Counter-Strike 2", count: 0 },
    { name: "Make Way", count: 1 },
    { name: "Monster Hunter", count: 1 },
  ]);
});

test("rows group by local day, across midnight, keeping their order", () => {
  const late = row(1, { finished_at: at(12, 7, 0, 5).toISOString() });
  const before = row(2, { finished_at: at(12, 6, 23, 55).toISOString() });
  const earlier = row(3, { finished_at: at(12, 5, 10).toISOString() });
  const same = row(4, { finished_at: at(12, 5, 9).toISOString() });

  const groups = groupByDay([late, before, earlier, same], now);

  expect(groups.map((g) => [g.day, ids(g.rows)])).toEqual([
    ["Today", [1]],
    ["Yesterday", [2]],
    ["5 Dec", [3, 4]],
  ]);
});

test("a day reads Today, Yesterday, then its date; a month back too", () => {
  expect(dayLabel(at(12, 7, 0, 1).toISOString(), now)).toBe("Today");
  expect(dayLabel(at(12, 6, 23, 59).toISOString(), now)).toBe("Yesterday");
  expect(dayLabel(at(11, 30).toISOString(), now)).toBe("30 Nov");
  expect(dayLabel(at(12, 1).toISOString(), at(12, 1, 8))).toBe("Today");
  expect(dayLabel(at(11, 30).toISOString(), at(12, 1, 8))).toBe("Yesterday");
});

test("the panel's time is the day and the clock", () => {
  expect(whenText(at(12, 7, 20, 58).toISOString(), now)).toBe("Today 20:58");
  expect(whenText(at(12, 5, 7, 5).toISOString(), now)).toBe("5 Dec 07:05");
});

test("sizes read the original then the clip; a failed or missing one has none", () => {
  expect(sizesText(row(1))).toBe("1.1 GB → 96 MB");
  expect(sizesText(row(1, { original_size: null }))).toBe("96 MB");
  expect(sizesText(row(1, { size: null }))).toBe("File not found");
  expect(sizesText(row(1, { status: "failed", size: null }))).toBe("");
  expect(sizesText(row(1, { status: "failed" }))).toBe("");
});

test("the saving is against the whole original, green once it is binned", () => {
  expect(saving(row(1))).toEqual({ text: "−91%", tone: "green" });
  expect(saving(row(1, { binned: false }))).toEqual({ text: "Original kept", tone: "dim" });
});

test("a clip bigger than its original shows the growth, dim; with no sizes there is no saving", () => {
  expect(saving(row(1, { original_size: 50e6 }))).toEqual({ text: "+92%", tone: "dim" });
  expect(saving(row(1, { original_size: null }))).toBeNull();
  expect(saving(row(1, { size: null }))).toBeNull();
  expect(saving(row(1, { status: "failed" }))).toBeNull();
});

test("the grade word is a Done row's, with its colour and tooltip", () => {
  expect(gradeOf(row(1))).toMatchObject({ words: "Saved", tone: "ok" });
  expect(gradeOf(row(1, { grade: "low", can_reencode: true }))).toMatchObject({
    words: "Lower quality",
    tone: "amber",
    again: "Encode again at higher quality",
  });
  expect(gradeOf(row(1, { grade: "high" }))).toMatchObject({ words: "Larger than needed", tone: "blue", again: null });
  expect(gradeOf(row(1, { grade: null }))).toMatchObject({ words: "Saved", tone: "dim" });
  expect(gradeOf(row(1, { status: "failed", error: "boom" }))).toMatchObject({ words: "Failed", tip: "boom" });
});

test("a clip encoded again keeps its grade but offers no second encode", () => {
  const again = gradeOf(row(1, { grade: "low", status: "pending", reencoding: true }));

  expect(again).toMatchObject({ words: "Lower quality", tone: "amber", tip: "Being encoded again", again: null });
});

test("a setting reads with its encoder's scale, a whole number without decimals", () => {
  expect(settingText(row(1))).toBe("CRF 46");
  expect(settingText(row(1, { setting: 46.5 }))).toBe("CRF 46.5");
  expect(settingText(row(1, { encoder: "nvenc-av1", setting: 30 }))).toBe("CQ 30");
  expect(settingText(row(1, { encoder: null, setting: null }))).toBeNull();
  expect(encodedText(row(1))).toBe("SVT-AV1 · CRF 46");
  expect(encodedText(row(1, { encoder: "nvenc-av1", setting: 30 }))).toBe("NVENC AV1 · CQ 30");
  expect(encodedText(row(1, { encoder: null, setting: null }))).toBeNull();
});

test("the scores and the band read as the panel shows them", () => {
  expect(scoresText(row(1, { vmaf_mean: 88.14, vmaf_p1: 71.6 }))).toBe("VMAF 88.1 · 1% 71.6");
  expect(scoresText(row(1, { vmaf_mean: null, vmaf_p1: null }))).toBeNull();
  expect(bandText({ lo: 89, hi: 92, p1_floor: 76 })).toBe("89–92 · floor 76");
  expect(bandText({ lo: 88.5, hi: 92, p1_floor: 75.25 })).toBe("88.5–92 · floor 75.25");
});

test("only a clip that isn't failed and has its file can be played", () => {
  expect(canPlay(row(1))).toBe(true);
  expect(canPlay(row(1, { size: null }))).toBe(false);
  expect(canPlay(row(1, { status: "failed" }))).toBe(false);
});

test("a deleted clip is listed under All only, with no sizes, saving or play", () => {
  const gone = row(9, { deleted: true });
  const view = { filter: "all" as const, search: "", games: [] };

  expect(ids(filterHistory([gone], view))).toEqual([9]);
  expect(ids(filterHistory([gone], { ...view, filter: "saved" }))).toEqual([]);
  expect(ids(filterHistory([gone], { ...view, filter: "failed" }))).toEqual([]);
  expect(gradeOf(gone)).toMatchObject({ words: "Deleted", tone: "faint" });
  expect(sizesText(gone)).toBe("");
  expect(saving(gone)).toBeNull();
  expect(canPlay(gone)).toBe(false);
});

test("only a done clip with its file and an indexed original can be compared", () => {
  expect(canCompare(row(1))).toBe(true);
  expect(canCompare(row(1, { deleted: true }))).toBe(false);
  expect(canCompare(row(1, { size: null }))).toBe(false);
  expect(canCompare(row(1, { original_size: null }))).toBe(false);
  expect(canCompare(row(1, { status: "failed" }))).toBe(false);
  expect(canCompare(row(1, { status: "pending", reencoding: true }))).toBe(false);
});

test("a clip not encoded yet reads Waiting or Encoding, dim; any other reads its Done state", () => {
  const fresh = { output: null, grade: null };

  expect(clipState(row(1, { ...fresh, status: "pending" }))).toEqual({ words: "Waiting", tone: "dim" });
  expect(clipState(row(1, { ...fresh, status: "running" }))).toEqual({ words: "Encoding", tone: "dim" });
  expect(clipState(row(1, { status: "pending", reencoding: true, grade: "low" })).words).toBe("Lower quality");
  expect(clipState(row(1, { status: "failed", grade: null, output: null }))).toEqual({ words: "Failed", tone: "fail" });
  expect(clipState(row(1, { deleted: true }))).toEqual({ words: "Deleted", tone: "faint" });
});
