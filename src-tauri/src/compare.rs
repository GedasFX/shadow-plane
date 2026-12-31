use crate::encode_args::{fps, length, normalise, seek};
use crate::ffmpeg::FrameTimes;
use crate::jobs;
use crate::media;
use crate::review::{Error, Piece};
use rusqlite::Connection;
use serde::Serialize;
use std::io;
use std::path::Path;

// Float error allowed around a boundary; a frame exactly on one goes to the later side, as in ffmpeg.
const EPS: f64 = 1e-6;

// One piece of the clip as the encode cut it, placed on the grid ffmpeg laid over it: clip frame `k`
// shows the original's latest frame before `edge + (k - first) / fps`.
#[derive(Debug, PartialEq, Serialize)]
pub struct Aligned {
    pub start_s: f64,
    pub end_s: f64,
    // The clip frame the piece starts on.
    pub first: i64,
    pub edge: f64,
}

// What the page needs to put the original on the frame the clip shows.
#[derive(Debug, PartialEq, Serialize)]
pub struct Compare {
    // The original's key, for its `video` URL.
    pub key: String,
    // The frame rate the encode wrote: the grid the clip's frames are counted on.
    pub fps: f64,
    pub pieces: Vec<Aligned>,
}

// A done clip's compare data; refused when the clip is deleted or not done, or its original has left
// the index or can't be read. `read` gives a file's frame times over these spans, and whether it has
// audio; NotFound is FFmpeg's absence, not the file's.
pub fn compare<F>(conn: &Connection, root: &Path, id: i64, read: F) -> Result<Compare, Error>
where
    F: Fn(&Path, &[(f64, f64)]) -> io::Result<(FrameTimes, bool)>,
{
    let job = jobs::get(conn, id)?.ok_or(Error::Invalid("job.id.unknown"))?;
    if job.deleted {
        return Err(Error::Invalid("job.clip.deleted"));
    }
    if job.status != "done" {
        return Err(Error::Invalid("job.status.not_done"));
    }
    let source = jobs::source(conn, &job.key)?.ok_or(Error::Invalid("job.original.gone"))?;

    // Get the pieces as the encode cut them, and its rate.
    let pieces = jobs::pieces(conn, id)?;
    let pieces = normalise(&pieces, source.duration_s);
    let spans: Vec<_> = pieces.iter().map(|p| (p.start_s, p.end_s)).collect();
    let fps = fps(source.fps);

    let file = media::below(root, &job.key).ok_or(Error::Invalid("job.original.gone"))?;
    let file = media::in_bin_if_gone(root, &job.key, file);
    let (frames, audio) = read(&file, &spans).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Error::Invalid("ffmpeg.path.missing"),
        _ if !file.exists() => Error::Invalid("job.original.gone"),
        _ => Error::Invalid("job.original.unreadable"),
    })?;

    let pieces = align(&frames, &pieces, source.duration_s, fps, audio)
        .ok_or(Error::Invalid("job.original.unreadable"))?;

    Ok(Compare {
        key: job.key,
        fps,
        pieces,
    })
}

// Where each piece starts in the clip and the grid the encode's `fps` filter used; None when a piece
// has no frame to start on.
fn align(
    frames: &FrameTimes,
    pieces: &[Piece],
    duration_s: f64,
    fps: f64,
    audio: bool,
) -> Option<Vec<Aligned>> {
    let times = &frames.times;
    // The first frame at or after `at`, and every one after it.
    let from = |at: f64| &times[times.partition_point(|t| *t < at - EPS)..];

    if let [piece] = pieces {
        // The grid is laid from where ffmpeg starts reading, not from the first frame it keeps.
        let origin = frames.start_s + seek(piece, duration_s).unwrap_or(0.0);
        let t0 = *from(origin).first()?;
        let slot = ((t0 - origin) * fps + 0.5 + 1e-9).floor();

        return Some(vec![Aligned {
            start_s: piece.start_s,
            end_s: piece.end_s,
            first: 0,
            edge: origin + (slot + 0.5) / fps,
        }]);
    }

    // Where the concat filter puts the next piece, in seconds of the clip.
    let mut joined = 0.0;
    pieces
        .iter()
        .map(|piece| {
            // Get the frames the piece's input keeps.
            let rest = from(frames.start_s + piece.start_s);
            let t0 = *rest.first()?;
            let length = length(piece);
            // `-t` counts from the first frame kept.
            let kept = &rest[..rest.partition_point(|t| *t < t0 + length - EPS)];

            let first = (joined * fps - 0.5 + 1e-9).floor() + 1.0;
            let edge = t0 - joined + (first + 0.5) / fps;
            joined += segment(kept, length, audio);

            Some(Aligned {
                start_s: piece.start_s,
                end_s: piece.end_s,
                first: first as i64,
                edge,
            })
        })
        .collect()
}

// How long concat takes one piece to be: its video ends a mean frame after the last one, and audio,
// cut to `length`, can end later.
fn segment(kept: &[f64], length: f64, audio: bool) -> f64 {
    let video = match kept {
        [first, .., last] => (last - first) * kept.len() as f64 / (kept.len() - 1) as f64,
        _ => 0.0,
    };

    if audio { video.max(length) } else { video }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::ffmpeg;
    use crate::review::{self, ClipInput};
    use std::cell::RefCell;

    const KEY: &str = "PEAK/PEAK 2024.02.20 - 23.46.01.02.DVR.mp4";
    // The user's original from 10.0 to 60.3 s: an uneven capture with dropped frames.
    const DROPPED: &str = include_str!("../testdata/dropped-frames.pts");
    // The test capture's first 16 s, a steady 60 fps.
    const STEADY: &str = include_str!("../testdata/steady-60.pts");

    // A done job 1 cut from a 60 s, 59.94 fps source, from these pieces.
    fn done(pieces: &[(f64, f64)]) -> Connection {
        let mut conn = db::memory();
        conn.execute_batch(&format!(
            "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES ('{KEY}', 500, 1, 60, 2560, 1440, 59.94, 20000000);"
        ))
        .unwrap();
        let clip = ClipInput {
            title: "a".into(),
            game: "PEAK".into(),
            great: false,
            best: false,
            pieces: pieces
                .iter()
                .map(|&(start_s, end_s)| Piece { start_s, end_s })
                .collect(),
        };
        review::save(&mut conn, KEY, &clip, "2026-11-06T10:00:00Z").unwrap();
        conn.execute(
            "UPDATE job SET status = 'done', output = 'out/a.mp4' WHERE id = 1",
            [],
        )
        .unwrap();

        conn
    }

    fn code(result: Result<Compare, Error>) -> &'static str {
        match result {
            Err(Error::Invalid(code)) => code,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn frames(start_s: f64, times: impl IntoIterator<Item = f64>) -> FrameTimes {
        FrameTimes {
            start_s,
            times: times.into_iter().collect(),
        }
    }

    fn capture(text: &str) -> FrameTimes {
        frames(0.0, text.lines().map(|line| line.parse().unwrap()))
    }

    // Pieces of a 120 s video encoded at 60 fps.
    fn aligned(frames: &FrameTimes, spans: &[(f64, f64)], audio: bool) -> Vec<Aligned> {
        let pieces: Vec<_> = spans
            .iter()
            .map(|&(start_s, end_s)| Piece { start_s, end_s })
            .collect();

        align(frames, &pieces, 120.0, 60.0, audio).unwrap()
    }

    // The original's frame clip frame `k` shows: the latest before its piece's edge, moved on to `k`.
    fn shown(frames: &FrameTimes, pieces: &[Aligned], k: i64) -> f64 {
        let piece = pieces.iter().rfind(|p| p.first <= k).unwrap();
        let boundary = piece.edge + (k - piece.first) as f64 / 60.0;

        *frames.times.iter().rfind(|t| **t < boundary - EPS).unwrap()
    }

    fn close(have: &[f64], want: &[f64]) {
        assert_eq!(have.len(), want.len(), "{have:?}");
        for (have, want) in have.iter().zip(want) {
            assert!((have - want).abs() <= 1e-6, "{have} is not {want}");
        }
    }

    fn edges(pieces: &[Aligned]) -> Vec<f64> {
        pieces.iter().map(|p| p.edge).collect()
    }

    fn firsts(pieces: &[Aligned]) -> Vec<i64> {
        pieces.iter().map(|p| p.first).collect()
    }

    #[test]
    fn one_piece_of_an_uneven_capture_shows_the_frames_on_the_grid_laid_from_the_cut() {
        let original = capture(DROPPED);

        let found = aligned(&original, &[(10.62, 60.22)], true);

        // O = 10.62, t0 = 10.630089: n0 = floor(0.010089 * 60 + 0.5) = 1, edge = 10.62 + 1.5 / 60
        assert_eq!(firsts(&found), [0]);
        close(&edges(&found), &[10.645]);
        // Latest frame before 10.645 + k / 60: 10.645, 17.895, 20.645, 52.028333, 52.078333
        let seen = [0, 435, 600, 2483, 2486].map(|k| shown(&original, &found, k));
        close(&seen, &[10.630089, 17.889322, 20.641967, 52.022022, 52.072]);
    }

    const FOUR: [(f64, f64); 4] = [
        (12.345, 19.871),
        (30.2, 36.017),
        (41.013, 48.5),
        (52.6, 58.123),
    ];

    #[test]
    fn joined_pieces_start_where_concats_segments_end_the_audio_counted() {
        let original = capture(DROPPED);

        let found = aligned(&original, &FOUR, true);

        // Segment ends max(video, L): 7.526, 5.821450, 7.489693; E = 0, 7.526, 13.347450, 20.837143
        // first = floor(E * 60 - 0.5) + 1; edge = t0 - E + (first + 0.5) / 60, with t0 12.3484,
        // 30.200989, 41.028689, 52.605878
        assert_eq!(firsts(&found), [0, 452, 801, 1250]);
        close(
            &edges(&found),
            &[12.356733, 30.216656, 41.039572, 52.610401],
        );
        // Frames 8 and 13 of the second piece: before 30.349989 and 30.433322
        let seen = [460, 465].map(|k| shown(&original, &found, k));
        close(&seen, &[30.3333, 30.4166]);
    }

    #[test]
    fn without_audio_a_segment_ends_with_its_video() {
        let original = capture(DROPPED);

        let found = aligned(&original, &FOUR, false);

        // Video ends alone: 7.525475, 5.821450, 7.489693; E = 0, 7.525475, 13.346926, 20.836619
        assert_eq!(firsts(&found), [0, 452, 801, 1250]);
        close(&edges(&found), &[12.356733, 30.21718, 41.040097, 52.610926]);
        // Before 30.350513: one frame on from the audio's answer
        close(&[shown(&original, &found, 460)], &[30.35]);
    }

    #[test]
    fn joins_on_a_steady_capture_land_where_the_encode_put_them() {
        let pieces = [
            (1.5, 2.75),
            (3.1, 4.9),
            (6.02, 7.333),
            (9.999, 11.5),
            (13.2, 14.05),
        ];

        let found = aligned(&capture(STEADY), &pieces, true);

        // E = 0, 1.25, 3.066532, 4.383796, 5.900552 (segment ends 1.25, 1.816532, 1.317263, 1.516757)
        // with t0 1.500044, 3.115844, 6.032433, 9.9999, 13.200078
        assert_eq!(firsts(&found), [0, 75, 184, 263, 354]);
        close(
            &edges(&found),
            &[1.508377, 3.124177, 6.040901, 10.007771, 13.207859],
        );
    }

    #[test]
    fn a_piece_read_from_the_start_lays_its_grid_from_the_files_start_time() {
        // A 60 fps file whose first frame is at 2.001 and whose start time is 2.0.
        let late = frames(2.0, (0..600).map(|i| 2.001 + f64::from(i) / 60.0));

        // The whole video, no `-ss`: O = 2.0, t0 = 2.001, n0 = 0, edge = 2.0 + 0.5 / 60
        close(
            &edges(&aligned(&late, &[(0.005, 120.0)], true)),
            &[2.008333],
        );
        // With `-ss 1`: O = 3.0, t0 = 3.001, n0 = 0
        close(&edges(&aligned(&late, &[(1.0, 5.0)], true)), &[3.008333]);
    }

    #[test]
    fn a_frame_exactly_on_a_boundary_belongs_to_the_next_slot() {
        let original = frames(0.0, (0..240).map(|i| f64::from(i) / 120.0));

        let found = aligned(&original, &[(0.0, 2.0)], true);

        // n0 = 0, edge = 0.5 / 60 = frame 1's own time
        close(&edges(&found), &[1.0 / 120.0]);
        close(&[shown(&original, &found, 0)], &[0.0]);
    }

    // Frames every 100th of a second over 60 s.
    fn even(_: &Path, _: &[(f64, f64)]) -> io::Result<(FrameTimes, bool)> {
        Ok((frames(0.0, (0..6000).map(|i| f64::from(i) / 100.0)), false))
    }

    #[test]
    fn a_done_clip_carries_its_originals_key_the_fps_it_wrote_and_its_piece() {
        let conn = done(&[(10.0, 35.0)]);

        let found = compare(&conn, Path::new("lib"), 1, even).unwrap();

        assert_eq!(found.key, KEY);
        assert_eq!(found.fps, 60.0);
        // O = t0 = 10, edge = 10 + 0.5 / 60
        assert_eq!(found.pieces[0].first, 0);
        close(&edges(&found.pieces), &[10.008333]);
    }

    #[test]
    fn the_pieces_read_and_returned_are_the_ones_the_encode_cut() {
        // Handed over unsorted and overlapping: normalise sorts them and trims the overlap to 25..30.
        let conn = done(&[(20.0, 30.0), (5.0, 25.0)]);
        let asked = RefCell::new(None);
        let read = |file: &Path, spans: &[(f64, f64)]| {
            *asked.borrow_mut() = Some((file.to_path_buf(), spans.to_vec()));
            even(file, spans)
        };

        let found = compare(&conn, Path::new("lib"), 1, read).unwrap();

        let spans: Vec<_> = found.pieces.iter().map(|p| (p.start_s, p.end_s)).collect();
        assert_eq!(spans, [(5.0, 25.0), (25.0, 30.0)]);
        let want = (Path::new("lib").join(KEY), spans);
        assert_eq!(asked.into_inner(), Some(want));
    }

    #[test]
    fn a_binned_original_is_read_from_bin() {
        let root = tempfile::tempdir().unwrap();
        let binned = root.path().join("_Bin").join(KEY);
        std::fs::create_dir_all(binned.parent().unwrap()).unwrap();
        std::fs::write(&binned, b"video").unwrap();
        let conn = done(&[(10.0, 35.0)]);
        let asked = RefCell::new(None);
        let read = |file: &Path, spans: &[(f64, f64)]| {
            *asked.borrow_mut() = Some(file.to_path_buf());
            even(file, spans)
        };

        compare(&conn, root.path(), 1, read).unwrap();

        assert_eq!(asked.into_inner(), Some(binned));
    }

    #[test]
    fn an_original_whose_frame_times_cant_be_read_is_refused_with_the_reason() {
        let root = tempfile::tempdir().unwrap();
        let conn = done(&[(10.0, 35.0)]);
        let failed = |_: &Path, _: &[(f64, f64)]| Err(io::Error::other("ffprobe: invalid data"));

        let gone = compare(&conn, root.path(), 1, failed);
        assert_eq!(code(gone), "job.original.gone");

        let file = root.path().join(KEY);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"not a video").unwrap();
        let unread = compare(&conn, root.path(), 1, failed);
        assert_eq!(code(unread), "job.original.unreadable");

        // Read, but with no frame at or after the piece's start.
        let short = compare(&conn, root.path(), 1, |_, _| {
            Ok((frames(0.0, [1.0]), false))
        });
        assert_eq!(code(short), "job.original.unreadable");
    }

    #[test]
    fn a_missing_ffmpeg_is_named_even_when_the_original_is_gone_too() {
        let conn = done(&[(10.0, 35.0)]);
        let absent =
            |_: &Path, _: &[(f64, f64)]| Err(ffmpeg::not_installed(io::ErrorKind::NotFound.into()));

        let found = compare(&conn, Path::new("lib"), 1, absent);

        assert_eq!(code(found), "ffmpeg.path.missing");
    }

    #[test]
    fn a_clip_is_refused_unless_it_is_done_and_not_deleted_with_its_original_indexed() {
        let refused = |conn: &Connection, id| code(compare(conn, Path::new("lib"), id, even));
        let conn = done(&[(10.0, 35.0)]);
        assert_eq!(refused(&conn, 2), "job.id.unknown");

        conn.execute("UPDATE job SET status = 'pending'", [])
            .unwrap();
        assert_eq!(refused(&conn, 1), "job.status.not_done");

        conn.execute("UPDATE job SET status = 'done'", []).unwrap();
        conn.execute("DELETE FROM source", []).unwrap();
        assert_eq!(refused(&conn, 1), "job.original.gone");

        conn.execute("UPDATE job SET deleted_at = '2026-12-07T10:00:00Z'", [])
            .unwrap();
        assert_eq!(refused(&conn, 1), "job.clip.deleted");
    }
}
