use crate::encode_args::{fps, normalise};
use crate::jobs;
use crate::media;
use crate::review::Error;
use rusqlite::Connection;
use serde::Serialize;
use std::path::Path;

// One piece of the clip as the encode cut it, with the original's first frame at or after its start.
#[derive(Debug, PartialEq, Serialize)]
pub struct Aligned {
    pub start_s: f64,
    pub end_s: f64,
    // None when the original's packets couldn't be read: the page counts from `start_s`.
    pub t0: Option<f64>,
}

// What the page needs to put the original on the frame the clip shows.
#[derive(Debug, PartialEq, Serialize)]
pub struct Compare {
    // The original's key, for its `video` URL.
    pub key: String,
    // The frame rate the encode wrote: the grid the clip's frames are counted on.
    pub fps: f64,
    // The original's own rate: half of its frame, not of the encode's, centres a seek.
    pub source_fps: f64,
    pub pieces: Vec<Aligned>,
}

// A done clip's compare data; refused when the clip is deleted or not done, or its original has left
// the index. `first_frame_at` finds a file's first video packet at or after a time.
pub fn compare<F>(
    conn: &Connection,
    root: &Path,
    id: i64,
    first_frame_at: F,
) -> Result<Compare, Error>
where
    F: Fn(&Path, f64) -> Option<f64>,
{
    let job = jobs::get(conn, id)?.ok_or(Error::Invalid("job.id.unknown"))?;
    if job.deleted {
        return Err(Error::Invalid("job.clip.deleted"));
    }
    if job.status != "done" {
        return Err(Error::Invalid("job.status.not_done"));
    }
    let source = jobs::source(conn, &job.key)?.ok_or(Error::Invalid("job.original.gone"))?;

    let file = media::below(root, &job.key).map(|file| media::in_bin_if_gone(root, &job.key, file));
    let pieces = jobs::pieces(conn, id)?;
    let pieces = normalise(&pieces, source.duration_s)
        .into_iter()
        .map(|piece| Aligned {
            t0: file
                .as_deref()
                .and_then(|file| first_frame_at(file, piece.start_s)),
            start_s: piece.start_s,
            end_s: piece.end_s,
        })
        .collect();

    Ok(Compare {
        key: job.key,
        fps: fps(source.fps),
        source_fps: source.fps,
        pieces,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::review::{self, ClipInput, Piece};
    use std::cell::RefCell;

    const KEY: &str = "PEAK/PEAK 2024.02.20 - 23.46.01.02.DVR.mp4";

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

    // Each piece's first frame is 9 ms after its start.
    fn nine_ms_later(_: &Path, t: f64) -> Option<f64> {
        Some(t + 0.009)
    }

    #[test]
    fn one_piece_carries_the_first_frame_the_encode_kept_and_the_fps_it_wrote() {
        let conn = done(&[(10.0, 35.0)]);

        let found = compare(&conn, Path::new("lib"), 1, nine_ms_later).unwrap();

        assert_eq!(found.key, KEY);
        assert_eq!(found.fps, 60.0);
        assert_eq!(found.source_fps, 59.94);
        let first = Aligned {
            start_s: 10.0,
            end_s: 35.0,
            t0: Some(10.009),
        };
        assert_eq!(found.pieces, [first]);
    }

    #[test]
    fn two_pieces_are_the_ones_the_encode_cut_in_order_each_with_its_own_first_frame() {
        // Handed over unsorted and overlapping: normalise sorts them and trims the overlap to 20..30.
        let conn = done(&[(20.0, 30.0), (5.0, 25.0)]);
        let asked = RefCell::new(Vec::new());
        let first_at = |file: &Path, t: f64| {
            asked.borrow_mut().push((file.to_path_buf(), t));
            Some(t + 0.5)
        };

        let found = compare(&conn, Path::new("lib"), 1, first_at).unwrap();

        let spans: Vec<_> = found.pieces.iter().map(|p| (p.start_s, p.end_s)).collect();
        assert_eq!(spans, [(5.0, 25.0), (25.0, 30.0)]);
        let t0s: Vec<_> = found.pieces.iter().map(|p| p.t0).collect();
        assert_eq!(t0s, [Some(5.5), Some(25.5)]);
        assert_eq!(asked.borrow()[0].0, Path::new("lib").join(KEY));
    }

    #[test]
    fn a_piece_whose_packets_cant_be_read_has_no_first_frame() {
        let conn = done(&[(10.0, 35.0)]);

        let found = compare(&conn, Path::new("lib"), 1, |_, _| None).unwrap();

        assert_eq!(found.pieces[0].t0, None);
    }

    #[test]
    fn a_binned_original_is_read_from_bin() {
        let root = tempfile::tempdir().unwrap();
        let binned = root.path().join("_Bin").join(KEY);
        std::fs::create_dir_all(binned.parent().unwrap()).unwrap();
        std::fs::write(&binned, b"video").unwrap();
        let conn = done(&[(10.0, 35.0)]);
        let asked = RefCell::new(None);
        let first_at = |file: &Path, _: f64| {
            *asked.borrow_mut() = Some(file.to_path_buf());
            None
        };

        compare(&conn, root.path(), 1, first_at).unwrap();

        assert_eq!(*asked.borrow(), Some(binned));
    }

    #[test]
    fn a_clip_is_refused_unless_it_is_done_and_not_deleted_with_its_original_indexed() {
        let refused =
            |conn: &Connection, id| code(compare(conn, Path::new("lib"), id, nine_ms_later));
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
