import type { Band, HistoryRow } from "./api";
import { doneState } from "./jobs";
import { formatSize, MONTHS } from "./library";

export type HistoryFilter = "all" | "saved" | "failed";

export const historyFilters: { id: HistoryFilter; name: string }[] = [
  { id: "all", name: "All" },
  { id: "saved", name: "Saved" },
  { id: "failed", name: "Failed" },
];

export type HistoryView = { filter: HistoryFilter; search: string; games: string[] };

const failed = (row: HistoryRow) => row.status === "failed";

// Saved takes every clip that is neither failed nor deleted; All lists the deleted too.
const inFilter = (row: HistoryRow, filter: HistoryFilter) =>
  filter === "all" || (filter === "failed" ? failed(row) : !failed(row) && !row.deleted);

// The status filter and the search, without the games filter: the games popover counts with these.
function matching(rows: HistoryRow[], filter: HistoryFilter, search: string) {
  const needle = search.trim().toLowerCase();

  return rows.filter(
    (r) => inFilter(r, filter) && (r.title.toLowerCase().includes(needle) || r.game.toLowerCase().includes(needle)),
  );
}

export function historyGameCounts(rows: HistoryRow[], filter: HistoryFilter, search: string) {
  const counts = new Map<string, number>();
  for (const r of rows) counts.set(r.game, 0);
  for (const r of matching(rows, filter, search)) counts.set(r.game, (counts.get(r.game) ?? 0) + 1);

  return [...counts].map(([name, count]) => ({ name, count })).sort((a, b) => a.name.localeCompare(b.name));
}

export function filterHistory(rows: HistoryRow[], view: HistoryView) {
  const shown = matching(rows, view.filter, view.search);

  return view.games.length ? shown.filter((r) => view.games.includes(r.game)) : shown;
}

const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString();

// Local day: Today, Yesterday, then "5 Dec".
export function dayLabel(finished: string, now: Date) {
  const day = new Date(finished);
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (sameDay(day, now)) return "Today";
  if (sameDay(day, yesterday)) return "Yesterday";

  return `${day.getDate()} ${MONTHS[day.getMonth()]}`;
}

// The rows' own order, split where the day changes.
export function groupByDay(rows: HistoryRow[], now: Date) {
  const groups: { day: string; rows: HistoryRow[] }[] = [];
  for (const r of rows) {
    const day = dayLabel(r.finished_at, now);
    if (groups.at(-1)?.day === day) groups.at(-1)?.rows.push(r);
    else groups.push({ day, rows: [r] });
  }

  return groups;
}

// "21:40", local.
export function clockTime(finished: string) {
  const at = new Date(finished);

  return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
}

export const whenText = (finished: string, now: Date) => `${dayLabel(finished, now)} ${clockTime(finished)}`;

// A failed or deleted clip has none; one whose file is gone says so.
export function sizesText(row: HistoryRow) {
  if (failed(row) || row.deleted) return "";
  if (row.size === null) return "File not found";

  return row.original_size === null
    ? formatSize(row.size)
    : `${formatSize(row.original_size)} → ${formatSize(row.size)}`;
}

// Against the whole original, which counts as saved only once it is binned.
export function saving(row: HistoryRow): { text: string; tone: "green" | "dim" } | null {
  if (failed(row) || row.deleted || row.size === null || row.original_size === null) return null;
  if (!row.binned) return { text: "Original kept", tone: "dim" };
  const percent = Math.round((1 - row.size / row.original_size) * 100);

  return percent > 0 ? { text: `−${percent}%`, tone: "green" } : { text: `+${-percent}%`, tone: "dim" };
}

// A Done row's state; a clip encoded again can't be sent twice.
export function gradeOf(row: HistoryRow) {
  const state = doneState(row);

  return row.reencoding ? { ...state, tip: "Being encoded again", again: null } : state;
}

// A clip in the Library's list: a job not encoded yet reads Waiting or Encoding, else its Done state.
export function clipState(row: HistoryRow) {
  if (!row.output && (row.status === "pending" || row.status === "running")) {
    return { words: row.status === "pending" ? "Waiting" : "Encoding", tone: "dim" as const };
  }
  const { words, tone } = gradeOf(row);

  return { words, tone };
}

const ENCODERS: Record<string, { name: string; scale: string }> = {
  "svt-av1": { name: "SVT-AV1", scale: "CRF" },
  "nvenc-av1": { name: "NVENC AV1", scale: "CQ" },
};

export function settingText(row: HistoryRow) {
  if (row.setting === null) return null;

  return `${ENCODERS[row.encoder ?? ""]?.scale ?? "Setting"} ${row.setting}`;
}

export function encodedText(row: HistoryRow) {
  const setting = settingText(row);
  if (!row.encoder || !setting) return null;

  return `${ENCODERS[row.encoder]?.name ?? row.encoder} · ${setting}`;
}

export function scoresText(row: HistoryRow) {
  if (row.vmaf_mean === null || row.vmaf_p1 === null) return null;

  return `VMAF ${row.vmaf_mean.toFixed(1)} · 1% ${row.vmaf_p1.toFixed(1)}`;
}

export const bandText = (band: Band) => `${band.lo}–${band.hi} · floor ${band.p1_floor}`;

export const canPlay = (row: HistoryRow) => !failed(row) && !row.deleted && row.size !== null;

// A wipe needs the clip's file and an original still in the index; a clip being encoded again waits.
export const canCompare = (row: HistoryRow) => canPlay(row) && row.status === "done" && row.original_size !== null;
