import { convertFileSrc, invoke } from "@tauri-apps/api/core";

export type Status = "review" | "saved" | "discarded";

export type Video = {
  key: string;
  game: string;
  // Local time, "2024-02-20T23:46:01".
  date: string;
  duration_s: number;
  size: number;
  status: Status;
  saved_clips: number;
  // Its clips' jobs but a cancelled one; the ✓ opens the clips list only with some.
  jobs: number;
};

export type Piece = { start_s: number; end_s: number };

export type SavedClip = {
  title: string;
  game: string;
  great: boolean;
  best: boolean;
  pieces: Piece[];
  file_name: string;
};

export type VideoDetail = Video & { width: number; height: number; fps: number; clips: SavedClip[] };

export type ClipInput = { title: string; game: string; great: boolean; best: boolean; pieces: Piece[] };

export type JobStatus = "pending" | "running" | "done" | "failed" | "cancelled";

export type Grade = "green" | "low" | "high";

export type Job = {
  id: number;
  status: JobStatus;
  // The video the clip is cut from.
  key: string;
  title: string;
  game: string;
  file_name: string;
  kept_s: number;
  // The finished file below the library folder.
  output: string | null;
  error: string | null;
  // Against the clip's quality band; null until measured, or when it couldn't be.
  grade: Grade | null;
  // A done job off its band with a setting to try next.
  can_reencode: boolean;
  // Its file was deleted; the job and its scores stay.
  deleted: boolean;
};

// `done` holds the last 5 finished or failed, newest first.
export type Queue = { running: Job | null; pending: Job[]; done: Job[]; paused: boolean; reason: string | null };

export type JobPhase = "encode" | "check";

// Events the page listens to: `queue-changed` has no payload (call `queue()`); `job-progress` comes at
// most 4 a second while a job runs. `left_s` is null until there is a rate.
export type Band = { lo: number; hi: number; p1_floor: number };

// A History row: a job (`status` is also pending or running while it is encoded again) with what its
// file and its original are now.
export type HistoryRow = Job & {
  // UTC, RFC 3339.
  finished_at: string;
  // Null once the original has left the index.
  original_size: number | null;
  binned: boolean;
  // Read from the file; null when it isn't there.
  size: number | null;
  encoder: string | null;
  setting: number | null;
  vmaf_mean: number | null;
  vmaf_p1: number | null;
  band: Band;
  // Waiting or running again: the row still describes the old file.
  reencoding: boolean;
};

export type JobProgress = { id: number; phase: JobPhase; done_s: number; kept_s: number; left_s: number | null };
export const QUEUE_CHANGED = "queue-changed";
export const JOB_PROGRESS = "job-progress";

// A piece of the clip as the encode cut it: the clip frame it starts on, and the grid ffmpeg laid over
// it (clip frame `k` shows the original's latest frame before `edge + (k - first) / fps`).
export type Aligned = { start_s: number; end_s: number; first: number; edge: number };

// What a wipe needs: the original's key, the frame rate the encode wrote, the pieces.
export type Compare = { key: string; fps: number; pieces: Aligned[] };

export type Scan = { sources: number; unreadable: number };

// The Zipline server (null before the first sign-in) and whether its upload token is stored.
export type Zipline = { server: string | null; signed_in: boolean };

export type Host = "zipline" | "youtube";

// A clip's upload, by its job; `sent` and `total` are bytes, 0 until the file to send is ready.
// `sent` steps back when YouTube kept less; `sent == total`: making the link. `error`: a house code or
// the host's message.
export type Upload = {
  id: number;
  host: Host;
  state: "waiting" | "uploading" | "failed";
  error: string | null;
  sent: number;
  total: number;
  left_s: number | null;
};

export type UploadProgress = { id: number; sent: number; total: number; left_s: number | null };

// `uploads-changed` has no payload (call `uploads()`, and `clipLinks()` again: a finished upload leaves
// the list with its link stored); `upload-progress` comes at most 4 a second.
export const UPLOADS_CHANGED = "uploads-changed";
export const UPLOAD_PROGRESS = "upload-progress";
// An upload finished or failed; a cancelled one says nothing. `name` is the clip's title or file name.
export const UPLOAD_ENDED = "upload-ended";
export type Ended = { name: string; host: Host; failed: boolean };

export type Link = { host: Host; url: string; created_at: string };

// `available` is false in a build without Google's client secret; `signed_in`: a sign-in is stored here.
export type Youtube = { available: boolean; signed_in: boolean };

export type Privacy = "public" | "unlisted" | "private";

// Errors reject with a string: a house code (<entity>.<property>.<rule>) or a message.
export const update = () => invoke<void>("update");
export const library = () => invoke<string | null>("library");
// The native folder dialog; null when cancelled.
export const chooseLibrary = () => invoke<string | null>("choose_library");
export const scan = () => invoke<Scan>("scan");
export const videos = () => invoke<Video[]>("videos");
// Every game a clip can be filed under, A-Z: the library's folders and the names given to saved clips.
export const games = () => invoke<string[]>("games");
// null when the key is not in the index.
export const video = (key: string) => invoke<VideoDetail | null>("video", { key });
export const clipFileName = (key: string, clip: ClipInput) => invoke<string>("clip_file_name", { key, clip });
export const save = (key: string, clip: ClipInput) => invoke<void>("save", { key, clip });
export const discard = (key: string) => invoke<void>("discard", { key });
export const queue = () => invoke<Queue>("queue");
// Cancels a pending job.
export const removeJob = (id: number) => invoke<void>("remove_job", { id });
// Queues a done job again, last in line; its file is replaced when the new encode is checked. Only
// where `can_reencode`.
export const reencode = (id: number) => invoke<void>("reencode", { id });
// Pause freezes the running encode and holds the queue; resume lets both go on. Neither is remembered across a restart.
export const pause = () => invoke<void>("pause");
export const resume = () => invoke<void>("resume");
// Kills the running job, or removes a pending one.
export const cancelJob = (id: number) => invoke<void>("cancel_job", { id });
// Opens a done job's file in the default video player.
export const play = (id: number) => invoke<void>("play", { id });
// Deletes a done clip's file and marks its job deleted; refused while a re-encode waits or runs.
export const deleteClip = (id: number) => invoke<void>("delete_clip", { id });
// Every finished clip, newest first; reload on `queue-changed`.
export const history = () => invoke<HistoryRow[]>("history");
// A video's clips in clip order, any status but cancelled; one not yet encoded has no file or scores.
export const videoClips = (key: string) => invoke<HistoryRow[]>("video_clips", { key });
// A done clip's pieces, fps and original for a wipe; rejects for a clip not done or deleted, or whose
// original has left the index.
export const compare = (id: number) => invoke<Compare>("compare", { id });
// Explorer, with the job's file selected.
export const showInFolder = (id: number) => invoke<void>("show_in_folder", { id });

export const zipline = () => invoke<Zipline>("zipline");
// Opens the server's own login in a window; true once signed in, false when the user closes it. Rejects
// with zipline.server.invalid, or zipline.sign_in.open while that window is open.
export const ziplineSignIn = (server: string) => invoke<boolean>("zipline_sign_in", { server });
// Forgets the token; the address stays.
export const ziplineSignOut = () => invoke<void>("zipline_sign_out");

export const youtube = () => invoke<Youtube>("youtube");
// Google's sign-in in the user's browser; true once signed in, false when cancelled here or there.
// Rejects with youtube.secret.missing, or youtube.sign_in.open while one waits.
export const youtubeSignIn = () => invoke<boolean>("youtube_sign_in");
export const youtubeCancelSignIn = () => invoke<void>("youtube_cancel_sign_in");
// Forgets the sign-in on this PC.
export const youtubeSignOut = () => invoke<void>("youtube_sign_out");

// Uploads a done clip to Zipline, after those already waiting; rejects with upload.clip.active while it
// waits or uploads, to either host.
export const share = (id: number) => invoke<void>("share", { id });
// Whether a YouTube upload of the clip sends its original, trimmed, and not the finished clip.
export const sendsOriginal = (id: number) => invoke<boolean>("sends_original", { id });
// The same to YouTube; also rejects with youtube.title.length (1 to 100) or youtube.title.characters
// (`<`, `>`).
export const shareYoutube = (id: number, title: string, privacy: Privacy) =>
  invoke<void>("share_youtube", { id, title, privacy });
// Waiting, uploading and failed ones, in turn order; closing the app drops them.
export const uploads = () => invoke<Upload[]>("uploads");
// Newest first.
export const clipLinks = (id: number) => invoke<Link[]>("clip_links", { id });
// Ends a running upload, takes a waiting or failed one away.
export const cancelUpload = (id: number) => invoke<void>("cancel_upload", { id });
// A failed upload goes to the end of the line.
export const retryUpload = (id: number) => invoke<void>("retry_upload", { id });

// The `media` protocol. The thumbnail is a 320 px JPEG made on first request, one ffmpeg at a time:
// load grids lazily.
export const videoUrl = (key: string) => convertFileSrc(`video/${key}`, "media");
export const thumbUrl = (key: string) => convertFileSrc(`thumb/${key}`, "media");
// A done job's file as a thumbnail; 404 when it has no file.
// A done job's file in byte ranges; 404 when it has no file.
export const clipUrl = (id: number) => convertFileSrc(`clip/${id}`, "media");
export const clipThumbUrl = (id: number) => convertFileSrc(`clip-thumb/${id}`, "media");
