# Design

The look and the screens, as settled on the design canvas on 2026-11-06. A change to a screen starts
as a new direction on the canvas, not in code.

## Look

Dark only: the mascot is a dark shadow with wiggly green outlines (its art is still to come; a
placeholder holds its place in the header).

| Token | Value | For |
|---|---|---|
| `bg` | `#0c0e13` | the window; field backgrounds |
| `panel` | `#141822` | header, columns, timeline |
| `raised` | `#1c212b` | rows, cards, popovers, secondary buttons |
| `raised-2` | `#262c38` | hover, selected, pressed |
| `line` | `#2f3542` | borders and dividers |
| `text` | `#e6e9ee` | text |
| `dim` | `#8a93a3` | secondary text, idle icons |
| `faint` | `#5d6574` | placeholders, drag handles |
| `green` | `#52c23f` | the one accent: Save, kept ranges, progress, selection |
| `green-light` | `#86d977` | green text on dark |
| `green-dark` | `#13301a` | green fills behind ranges and badges |
| `green-line` | `#3a8f2c` | unselected ranges, dividers on green |
| `red` | `#ff5b67` (text `#ff8a93`) | Discard and failures only |
| `amber` | `#f0b429` | "which game is this?"; a clip below its quality |
| `blue` | `#7ab8ff` | a clip above its quality |

- One accent. No other hue marks state, except a clip's grade (Saved green, Lower quality amber, Larger than needed blue, Failed red); a second clip is told apart by its number, not a colour.
- Type: `Segoe UI Variable` (system UI); `Cascadia Code` for times, lengths and sizes, so digits keep
  one width.
- Buttons are icons with a tooltip; Save is the only button with a word. Player buttons are 34 px,
  the decision row 44 px.
- Text stays short: no hint sentences, no keys on screen (keys go in tooltips, chosen during the
  build; the legacy keymap is not carried over).

## Header

- The mascot, then the tabs **Library · Review · History**.
- On Review: `‹ ›` between videos, the game and the video's date, length and size; "3 of 40 to
  review" on the right. Moving on without saving is how a video is left for later.
  `‹ ›` walk the to-review videos in the Library's order (games A–Z, then path), whatever its
  filters, and dim at the ends; from a video that isn't to review the right side reads "M to review".
- The job chip, right-aligned and hugging its content, with fixed-width boxes so nothing moves within a state: a progress ring, the phase
  as an icon (encode ▶, check quality, paused, all saved, idle), the percentage and the time left in
  fixed-width boxes, `+N` waiting, a red count when a job failed. With nothing running there is no
  ring or numbers: the icon and **All saved** or **No jobs** (paused keeps the ring). Idle is the
  icon and label only; processing (encode, check, paused) is one width, the `+N` and red boxes
  adding theirs when shown. A 2 px green
  line along the header's bottom edge shows the same progress.
- The red count is the failures since the popover was last opened; opening it clears it. Times
  read `m:ss` (`h:mm:ss` past an hour), percentages are whole numbers.
- Clicking the chip opens a popover: **Now** (pause, cancel), **Up next** (remove), **Done** (the
  last 5, each with play), and "Show all history".
- A Done row's state reads **Saved** (green), **Lower quality** (amber), **Larger than needed** (blue) or
  **Failed** (red); a clip whose quality couldn't be measured reads Saved, dim. A clip off its band
  with a next setting has a re-encode icon at the row's end (tooltip: "Encode again at higher quality"
  or "Encode again, smaller"); without one the words' tooltip says "Already at the best setting" or
  "Already at the smallest setting". A deleted clip reads **Deleted** (dim), with no play and no
  re-encode. Up next shows a re-encode with the same arrow before its name.
- Paused with nothing running (a cancel while paused), **Now** shows only "Paused" and Resume. Paused
  because FFmpeg is missing or older than 9 (checked at launch and on Resume), **Now** gives the reason, dim, under "Paused". A done
  job's play opens its file in the default video player; a failed one has no file to play.
- A removed job is cancelled and shows nowhere; Done lists only finished and failed jobs. Discarding a video drops its jobs.
- One job runs at a time: one encode already uses the whole machine.
- A job encodes (phase **encode**), then checks its output (**check**): a full decode, then a VMAF
  score against the source cut the same way, one percentage across both (the decode is the first
  tenth). A failed or suspect score leaves the clip published with no scores and records nothing; a good
  one is kept on the job and as a measurement of its profile, which outlives the clip. Then it lands in
  `_Processed/<game>/<file name>` (` (2)`, ` (3)` when taken; never overwritten). The original goes
  to `_Bin` once every job of its video is done; a failed, cancelled or pending one keeps it.
- A measured clip is graded against its quality band: low (the mean under it, or the 1% low under its
  floor), high (the mean over it) or green; the floor is one-sided. Off its band it also gets the setting
  to try next: low steps down by the larger of what the mean and the 1% low need, high up by what the
  mean allows, 1 to 14 steps within 20 to 58 by the profile's fitted slopes (the bpp band's defaults
  without a fit); none at a range end or on a setting the job already measured.
- A done clip off its band can be encoded again, one click, never on its own: its job goes to the end of
  the queue and encodes at its next setting (no prediction); once checked and measured the new file
  replaces the old at the same path (copied in beside it, compared, renamed over it; with the old gone it
  lands there as a new file). A job's encoder, setting, scores, grade and next setting describe its file:
  they are written together when the job is done, with none when it couldn't be measured, so a cancelled
  or failed re-encode leaves them as they were. Removed from Up next or cancelled, it is done again with its old file and scores; failed, it is
  failed with its error and the old file stays its output. Its original is not binned again.
- Pause freezes the running encode and holds the queue; it isn't remembered across a restart.
  Cancel kills the running job. Discarding a video being encoded is refused.

## Library

Search, **To review · Saved · Discarded · All**, and a games filter: multi-select with its own
search, "All games" first, a video count per game; the button reads All games, the game, or
"2 games". Below, a grid of thumbnails grouped by game: the length, a green ✓ with the number of
saved clips, or a bin icon (dimmed) for a discarded video.
Binned videos (in `_Bin/<Game>/`) stay listed, with thumbnails, playable and clippable; nothing deletes from `_Bin`.
A saved video's ✓ shows the clip count; it is a button of its own beside the card (tooltip "Its clips") only when the
video has jobs (clips saved before the app had jobs have none: a plain badge); the card itself still opens Review. It opens a popover under it, loaded on each open and not following the queue: a line per clip
in clip order, every job but a cancelled one: the title, the
length, the state in its colour (the grade as a Done row; **Waiting** or **Encoding**, dim, for a job not yet
encoded; **Failed**; **Deleted**), show in folder (only with a file). Clicking a clip's line opens History with
that clip picked, its panel open and its row scrolled into view; History's search, filter and games reset first, so
the clip is shown. The line has no play button; a clip History doesn't list yet (a job never encoded) is plain text, not a button. Esc, a click outside or the ✓ again closes
it; one is open at a time.

- Starts on To review. Search matches the file name and the game; a game's count follows the status
  filter and search, not the games filter.
- With no folder chosen only a choose-folder button shows; otherwise a folder icon (tooltip: the path;
  click: choose again) and a rescan icon sit in the toolbar. The scan runs at launch and after choosing; the list shows what is indexed at once and grows every 2 s while the scan runs.

## Review

- **Picture**, then the **controls**: back a frame, play/pause, forward a frame (holding a frame
  button repeats), the time with frames, Start here, End here (the selected piece's ends at the
  playhead), play the kept part, Fit (shown when zoomed, with the zoom level), speed, mute, volume.
- **Timeline**, always shown: dragging anywhere moves the playhead; a green end drags that end;
  Ctrl + scroll zooms around the mouse, scroll pans when zoomed, and an overview strip below shows
  and drags the visible window. The wheel listener isn't passive and WebView2's own zoom is off, or
  the page zooms instead.
- A fresh video's clip is the whole video, green end to end.
- Pieces: numbered when there are several, a grip at each end; ends snap to whole frames, a piece
  is at least 0.5 s, and an end can't pass the next piece in time. Saved clips of the video show
  hatched grey.
- Keys, in tooltips only: Space play/pause, Left and Right a frame, I Start here, O End here.
- **Right column**, always shown, top to bottom:
  1. the clip's length, Great, Best;
  2. title (required: Save without one marks it red), game, picked from the known ones or
     added by typing a new name (amber when it is Base Profile);
  3. the pieces, one row each (start → end, length); `⋯` on hover: Split (halves the piece; adjust
     the ends by hand) and Remove (two pieces or more); drag to reorder;
  4. between two pieces a `+`: Crossfade, Fade to black (with a length), or insert a clip; nothing
     picked is a cut, and clicking the picked one again unpicks it;
  5. a dashed `+` at the end: insert a clip, picked from the clips already saved;
  6. the file name it will be saved as;
  7. **Discard** (asks first: "It moves to the _Bin folder.") and **Save**, a split button: the click
     saves and opens the next video; its menu's one item, Save & clip this video again, stays and
     starts a new whole-video clip, the saved range hatched grey; title, game and labels start over. With no video
     left to review, the Library shows. A toast says what happened.

## History

Search, **All · Saved · Failed**, games; rows grouped by day, newest first: the thumbnail plays the
clip in the app (the viewer, below); title, game and time; the original's size → the clip's; the saving
against the whole original ("Original kept" while the original isn't binned); the grade in its colour,
as on a Done row; on hover, show in folder. A deleted clip stays listed, dim and struck through,
reading Deleted, with nothing to play.

- The pointer stays a pointer over the whole row. Clicking anywhere on a row but its thumbnail and show in folder picks it (a button under the row serves the keyboard) (the selection's green) and opens a side panel; clicking it again, or a
  filter hiding it, closes it.
  The panel: a larger thumbnail that plays (in the viewer), title, game and time, the grade and the saving, then
  Quality (VMAF and 1% low), Band (its range and floor), Encoded (encoder and setting), Size, From
  (the original's file name); at its foot, always in view while the rest scrolls, show in folder, compare, encode again
  (as on a Done row: only with a next setting, the same tooltips) and delete. Details added later go in the panel.
- A row is one clip: a video with three clips has three rows. Saved takes every clip not failed.
- A failed clip has no thumbnail or play; its panel shows the error, in red, in place of Quality and Band.
- A clip being encoded again keeps its row as it was (file, scores, grade), the re-encode arrow before its
  title, and no encode again.
- A clip whose file is gone reads "File not found" in place of its sizes, with nothing to play or show.
- A clip bigger than its original reads `+12%`, dim, not a saving. The list reloads as jobs change; the
  picked clip stays picked.
- Delete asks first, as Discard does: "Delete this clip?", "Its file is deleted; its scores stay.",
  Cancel and a red Delete. Refused while the clip's job waits or runs. The job stays, marked deleted,
  with its measurement; a file already gone still marks it. No undo; the original stays as it was.
- A deleted clip's row is dim, its title struck through, its grade reads Deleted (`faint`); its panel
  keeps its details with no actions. Only All lists it; Saved and Failed don't.
- Play opens the viewer over the screen, showing the clip alone: the video at full size, back a frame, play,
  forward a frame, the time, and the clip's bar with its pieces' joins. Esc closes it, and so does leaving the
  History tab. Its keys (Space, the arrows, Esc) do nothing while a text field has focus. The top bar's toggle,
  "Compare with the original" (the two-halves icon, pressed while on), brings in the wipe, and shows only for a clip
  that can be compared: a done clip with its file and an original still in the index. The panel's compare button
  opens the viewer with the toggle on. `compare` is asked when the viewer opens, for a clip that can be compared, so stepping uses the encode's fps; the toggle then shows the original at once. A clip that can't be compared steps on 60 fps.
- The wipe is one picture with the clip left of a divider and the original right of it, at the same moment (clip
  frames mapped back through its pieces); dragging anywhere on the picture moves the divider, and only then has it the drag cursor. No side by side, no
  zoom. The clip is the master and plays its sound; the original, muted, follows the frame the clip has painted:
  exact when paused or on pause (it goes to the frame where playback stopped), resynced past five frames of drift while playing. A frame counts as soon as it is painted, even while its seek is still settling. The original's frame is the one the encode took,
  on ffmpeg's own grid (laid from the cut; a join starts where the pieces before it end, their audio counted),
  computed from the original's frame times; an original whose times can't be read isn't compared, and
  the viewer says why: FFmpeg isn't found, or the original is missing or can't be read.
- The clip's frames are counted from its first painted frame (`mediaTime` of the first frame the load paints, with no seek;
  the controls and keys wait for it): frame `k` paints at
  `start + k / fps` and is sought at its middle. A single piece's file starts a little after 0.
  The popover's Done rows keep their play, opening the default video player.

## Share

From History's side panel, for a done clip with its file, its old one while it is encoded again (canvas rows Q and R).
Share is the first button at the panel's foot. It opens a list of hosts, one height a row: Zipline (the server's name,
or "Your own server" before the first sign-in) and YouTube ("Signed in" or "Sign in with Google").

- Zipline without a sign-in asks for the server's address; Sign in opens the server's own login in a window of the app,
  which closes by itself once the account's upload token is fetched. The upload then starts. The token is
  kept in Windows Credential Manager; a sign-in given up or failed leaves the last one working. `⋯` on the Zipline row:
  Change server (signs in, uploads nothing), Sign out. `⋯` is as tall as its row.
- YouTube's sign-in is Google's page in the user's browser (Google refuses a window inside the app), answered on a
  loopback port. It always asks for the account: without that, signing in again can pick the one with no channel. The
  panel says "Finish in your browser", with Cancel; closing it leaves the sign-in waiting.
- Only the upload permission, so the channel's name and the processing state can't be read or shown.
- YouTube's `⋯` has Sign out. It deletes the token here and doesn't revoke it: Google's page says that ends the
  project's other sign-ins too.
- The client secret is built in and needed also to refresh; a build without it says so when YouTube is picked.
- Each YouTube upload asks for a title, filled from the clip, and who can watch, which starts on Public every time.
- Its description is the clip's game (no line for `Misc`), then "Originally recorded at 2026-12-30": the day in the original's
  file name, else its modified time; no line once the original has left the index. YouTube's own game setting is in Studio
  only: its API has no field for it.
- YouTube gets the original recording, trimmed without re-encoding, for a clip of one piece whose original is in the
  library or `_Bin`; any other sends the finished clip, as Zipline always does. No setting. The form says which; the
  upload's turn decides again.
- The cut starts at the keyframe before the piece (at most 0.5 s early on the captures). A trim that fails fails the
  upload, never falls back to the finished clip. No full decode check: the encode already decoded that stretch.
- A **Shared** section, above the foot and only when it holds something: the upload, then the clip's links, newest first.
- Uploading: the host, percent (of the file sent) and time left, a thin green bar, cancel; "Getting the clip ready"
  until the file's size is known. At 100% it reads "Getting the link ready" until the link opens, since Zipline answers
  before it has joined a file sent in parts. YouTube's link is there once the last byte is in; it may still be
  processing.
- A lost YouTube connection continues where it stopped, so the percent can step back; after 10 minutes with nothing new
  arriving, the upload fails.
- A link is copied on a click only: an upload can take hours, and the clipboard must not change under the user. The
  copy icon turns into a green check, which stays on the last link copied; a copy that fails says so on History's
  error line, as a failed sign-in to YouTube does.
- A click on a link opens it in the user's default browser: the opener plugin does it for any `target="_blank"` link, if the
  page may call its `open_url`.
- A shared clip can be shared again: a second link.
- An upload that ends, finished or failed, shows the page's toast on any tab: "“Photo finish” uploaded to Zipline", or
  "Couldn't upload …" with no reason, since the clip has it. A cancelled one says nothing. Without the focus the taskbar
  button flashes instead, and one toast tells of all that ended when the focus comes back, red only when all failed.
- A copied link shows "Link copied". An error toast has a warning sign; the trash can is Discard's.
- One upload at a time, beside the encodes; the next clip's reads "Waiting". Closing the app drops them; a new try starts
  from zero.
- Failed: the reason in red, Try again and Remove. Signed out, or no channel on the account: Sign in again and Remove,
  never Try again. After signing in, the upload goes
  again with its title and audience.
- A Zipline link is stored once it opens; after 10 minutes without, the upload fails. An upload of the finished clip
  fails too when the clip is encoded again or deleted under it, and holds up neither; a trimmed original's goes on.
- A link stays when its clip is encoded again or deleted: the host keeps the old file (a deleted clip's failed upload
  can only be removed).

## Which stage builds what

| Stage | Adds |
|---|---|
| 3 Review | the Review screen with one or more pieces from one video, Discard and Save; the tabs, Library screen and `‹ ›` |
| 4 Encode | the job chip, its popover, the progress line |
| 6 History | the History screen, its panel and actions, compare; a saved video's clips in the Library |
| 7 Share | the Share menu and the panel's Shared section |
| 8 Joins | transitions, inserting a saved clip, pieces from other videos (a migration: transitions per join) |
