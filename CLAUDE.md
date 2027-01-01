# shadow-plane — working brief

A Windows desktop app for game clips: review a capture, trim it, re-encode it to a measured quality,
share it. Tauri 2: a Rust backend and a Svelte page in WebView2; installs per user, updates itself.

Keep this file current. No changelog — git log is the history.

## Where things live

| Path | Job |
|---|---|
| `src/routes/` | the page: SvelteKit as a single-page app (adapter-static, no SSR); `+page.svelte` is the shell (tabs, update check at launch) |
| `src/app.css` | the design's tokens as CSS custom properties, the font stacks, base button and focus styles |
| `src/lib/api.ts` | the page's contract with Rust: one typed wrapper per command, the types they return, the `media` URL helpers; read this, not `main.rs` |
| `src/lib/library.ts` | the Library's pure logic: filters, search, counts, grouping, formatting |
| `src/lib/videos.svelte.ts` | the videos index shared by the Library and the Review header: `store.videos`, `refresh()` after a scan, a Save and a Discard |
| `src/lib/jobs.svelte.ts` | the job queue shared by the header: `store.queue` and the latest `store.progress`, loaded and kept current by `follow()` (the page starts it) |
| `src/lib/jobs.ts` | the chip's logic: its phase, percentage, time left, words, the failure count, a Done row's state (Deleted too) and re-encode tooltip; pure |
| `src/lib/history.ts` | the History screen's logic: search, All/Saved/Failed and the games filter, rows by day, sizes and the saving, the grade word, the setting text; pure |
| `src/lib/shares.svelte.ts` | the uploads and the hosts' sign-ins, kept current by `follow()` (the page starts it); tells the page of ended uploads once the window has the focus; `store.error` shows on History's error line |
| `src/lib/share.ts` | an upload's line, the ended uploads' toast, a failure's words and which actions it has, the host's name, the server's host; pure |
| `src/lib/compare.ts` | the viewer's logic: a painted time to its frame (counted from the first painted frame), a frame's seek time, a frame to the original's seek time (on its piece's grid, 5 µs short of the boundary), frame steps, the drift rule, the pieces' joins, a pointer's place across a box; pure |
| `src/lib/clip.ts` | the Review's clip: its pieces, the selected one, set an end, split, remove, reorder, the kept length and the play-the-kept-part order; pure |
| `src/lib/timeline.ts` | the timeline's maths: zoom window, pan, ruler marks, time and frame; pure |
| `src/lib/` | components (`Header`, `JobChip` (the chip and its popover: Done states, re-encode), `Library`, `GamesFilter`, `GamePicker` (the Review's game: known games from `games`, or a new name), `VideoClips` (a saved video's clips popover from the card's ✓, a line opens the clip in History; loads `video_clips` when it mounts), `History` (the screen, its side panel with compare, delete and its confirm; plays in the viewer, takes `shown` and `reveal` from the page; loads `history`, reloads on `queue-changed` and when `store.videos` is refreshed), `ShareMenu` (the panel's Share button: the hosts, the address form, YouTube's browser note and upload form, the `⋯` entries), `Shared` (the panel's upload and links; loads `clip_links` on each change of the uploads), `Compare` (the viewer over History: the clip from `clip/<id>`, and with its toggle on the original from `video/<key>` and the pieces from the `compare` command), `VideoCard`, `Review` with its `Player`, `Timeline` and `ClipColumn`, the right column); each tested beside it (`*.test.ts`) in happy-dom, Tauri mocked with `mockIPC` (`test-paint.ts` stands in for `requestVideoFrameCallback`) |
| `src-tauri/` | the Rust app: `src/main.rs`; `capabilities/` (what the page may call) |
| `src-tauri/src/db.rs`, `src-tauri/migrations/` | SQLite in the app's data folder; numbered migrations applied at start |
| `src-tauri/src/settings.rs` | the `setting` table: the library folder, the Zipline server's address |
| `src-tauri/src/library.rs` | the scan: the library's `.mp4` files into the `source` index, probing only new and changed files and storing each as it is probed; a video's game folder (`Misc` outside any); `_Bin`'s files are indexed too, flagged `binned`, under the key they had before the move |
| `src-tauri/src/jobs.rs` | the `job` table: one job per saved clip, queued by `review::save`; the queue for the popover, remove (pending becomes cancelled), a done job's file path (for `play`), `reencode` (a done job back in line), `delete` (a done job's file removed, the job marked deleted) and the worker's claim and finish |
| `src-tauri/src/history.rs` | the History data: `list` one row per done or failed job and a re-encode in the queue (its job, the original's size and whether it is binned, the clip's size read from the file, scores, the band it was graded against), `of_video` a video's clips for the Library (any job but a cancelled one, in clip order; the `video_clips` command) and `show_args` for `show_in_folder` (Explorer's `/select,` arguments, the file checked below the library folder) |
| `src-tauri/src/compare.rs` | `compare`: what the page needs to wipe a done clip against its original: the original's key, the fps the encode wrote, and the pieces as the encode cut them (`normalise`), each with the clip frame it starts on and ffmpeg's grid over it (`align`, pure, from `ffmpeg::frame_times`; test captures' times in `src-tauri/testdata/`); refused for a clip not done or deleted, or whose original has left the index or can't be read |
| `src-tauri/src/bin.rs` | `bin`: moves a video to `_Bin/<key>` and flags its row; discard calls it before recording the decision |
| `src-tauri/src/files.rs` | `move_file` (rename, else copy + SHA-1 compare + delete) and `copy_verified`; neither overwrites |
| `src-tauri/src/ffmpeg.rs` | FFmpeg's tools, found on `PATH`, run without a console window; FFmpeg 9 or newer is required (`version`, checked by the worker): a video's length, size, frame rate and video bit rate, its video packets' times around some spans and its start time (`frame_times`); its audio track count and colour tags |
| `src-tauri/src/encode_args.rs` | `normalise` a clip's pieces and `args`, the ffmpeg arguments for one encode (pure); the recipe lives here, and `fps`, `cut` and `join` are shared with the VMAF reference |
| `src-tauri/src/quality.rs` | the quality setting an encode uses: the profile key (encoder, game, output tier, bits-per-pixel band), the VMAF band (the video's, its game's, the default target's, built-in), `record` a job's measurement, `predict` from the key's measurements (a fit, else the latest point shifted, else the band's default), `grade` a measurement against its band and `next_setting` for a re-encode; the legacy's slopes and defaults are constants here |
| `src-tauri/src/encoder.rs` | `Encoder`, a kill-on-close job for ffmpeg (the worker's, and one per trim); `start` runs ffmpeg below-normal in it, in a given folder, with progress, and `Running::wait` ends it and its `Control` (cloneable) pauses, resumes, kills; dropping the `Encoder` kills what runs in it |
| `src-tauri/src/verify.rs` | the output checks: `probes` (video stream, size, length within 2%) and `decode_args` (a full decode, run through the `Encoder`; any stderr text fails it) |
| `src-tauri/src/vmaf.rs` | the VMAF pass: `args` scores an output against its source cut by the encode's pieces (same `fps`, frames paired by index; libvmaf on the logical processors, at most 16; the log is a bare file name, ffmpeg runs in the stage folder), `parse` the log into mean, 1% low and frame count, `suspect` the misalignment guards |
| `src-tauri/src/worker.rs` | the queue's worker thread, started at launch: claims pending jobs in position order, one at a time (encode, probe, decode check, VMAF pass and its measurement, copy into `_Processed`, then `bin` when all the video's jobs are done; a re-encode takes its next setting and replaces its file at the same path); pause, resume, cancel; the `queue-changed` and `job-progress` events. Reaches ffmpeg through the `Tools` trait, so tests use a fake |
| `src-tauri/src/media.rs` | the `media` protocol: a library video in byte ranges (only below the library folder; a binned video is found in `_Bin`) and its thumbnail, made by ffmpeg and cached by key, size and modified time; the page's URLs are `convertFileSrc("video/" + key, "media")` and `"thumb/" + key`; `clip/<job id>` is a done job's file in byte ranges and `clip-thumb/<job id>` the same as a thumbnail, cached by the id (404 with no file, or for a deleted job) |
| `src-tauri/src/zipline.rs` | the Zipline sign-in: the server's own login in the `signin` window, its cookies exchanged for the account's upload token |
| `src-tauri/src/zipline_upload.rs` | one file's upload to Zipline until its link opens: one request up to 95 MB, 25 MB parts above; async, so dropping it cancels |
| `src-tauri/src/youtube.rs` | the YouTube account: Google's sign-in in the user's browser (PKCE, answered on a loopback port), the access token an upload starts with; the client ID, and the secret read at build |
| `src-tauri/src/youtube_upload.rs` | one file's upload to YouTube: a session, one streamed request, continued after a lost connection; the title's limits |
| `src-tauri/src/trim.rs` | what YouTube gets for a clip of one piece: `original` decides, `trim` copies the original's stretch without re-encoding into a temporary file |
| `src-tauri/src/source.rs` | the file an upload sends, as a request body: opened per block, never held, refused once changed or gone |
| `src-tauri/src/tokens.rs` | each host's stored sign-in, in Windows Credential Manager (`Tokens`, a fake in tests) |
| `src-tauri/src/share.rs` | the uploads: an in-memory list, one at a time on a thread of its own, the `uploads-changed`, `upload-progress` and `upload-ended` events; the `share_link` table, each link with its host |
| `src-tauri/tauri.conf.json` | the window; the per-user NSIS installer; the updater (public key, GitHub's `latest.json`) |
| `.github/workflows/release.yml` | a `v*` tag publishes the release; a manual run builds without publishing |
| `scripts/win.sh` | from WSL, the Rust side with the Windows toolchain: `fmt`, `check`, `test`, `build` |
| `docs/design.md` | the look (colours, type, buttons) and each screen's layout and behaviour; read before UI work |

## How to run and test

`bun run check && bun run lint && bun run test && bun run build` (in WSL), `scripts/win.sh check`
(`cargo fmt --check`, `clippy -D warnings`) and `scripts/win.sh test` must pass before a commit. Biome
formats everything but `.svelte`; Prettier formats `.svelte`, in the same style. `scripts/win.sh build`
makes the release .exe.
Sharing to YouTube needs `YOUTUBE_CLIENT_SECRET` set when the app is built (the release workflow takes it from
the Actions secret of that name).

To release: set `version` in `src-tauri/Cargo.toml`, commit, then tag `v<version>` and push the tag.
The workflow refuses a tag that differs from that version. Installed copies check for the latest
release at launch and update themselves.

## Invariants

- The page reaches Rust only through Tauri commands, events and the `media` protocol: no local
  server, no port. The one exception: a loopback port takes Google's answer while a sign-in waits.
- `capabilities/default.json` names `main` alone: the `signin` window shows a remote page, which must
  reach no command. The `media` protocol answers `main` alone too.
- The updater signing key (Actions secrets `TAURI_SIGNING_PRIVATE_KEY` and its password) never
  changes: installed copies refuse a release signed with any other key. A backup is kept outside the
  repo.
- A migration never changes once released: each runs once (`PRAGMA user_version` counts them), so a
  schema change is a new numbered file.
- The scan skips folders whose names start with `_`: the app's output lives inside the library, and
  scanning it lists finished clips as new sources. `_Bin` alone is walked, apart, its files flagged
  binned under the key they had (their path below `_Bin`).
- A source's key is its path below the library folder with `/` between parts, the same key a decision
  has, so decisions survive a library move.
- A quality profile is keyed by encoder as well as game, output tier and bits-per-pixel band: each
  encoder's quality setting is its own scale, so their measurements never mix.

## Traps

- The frontend's `node_modules` is Linux's (bun in WSL): Windows runs only cargo, on an already built
  `build/`.
- libvmaf before FFmpeg 9 queues frames without limit (a cheap source ran to 42 GB), which is why 9 is required.
- A single-piece clip's file starts at `t0 - start`, not 0 (`-ss` survives the `fps` filter; an MP4 edit list):
  count its frames from the first painted frame (`requestVideoFrameCallback`'s `mediaTime`), never as `k / fps`.
  The original's frame for a clip frame is ffmpeg's grid (laid from the cut, or from the concat's segment
  ends, audio counted), computed in `compare` from the original's frame times; never from `t0 + k / fps` or
  the pieces' lengths.
