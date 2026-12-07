use crate::jobs::{self, Job};
use crate::media;
use crate::quality::{self, Band};
use crate::review::Error;
use rusqlite::{Connection, Params};
use serde::Serialize;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::Mutex;

// One finished clip for the History screen: its job, what the file and the original are now, and the
// scores it was graded on.
#[derive(Debug, PartialEq, Serialize)]
pub struct Row {
    #[serde(flatten)]
    pub job: Job,
    // UTC, RFC 3339.
    pub finished_at: String,
    // The original's size; None once it has left the index.
    pub original_size: Option<i64>,
    pub binned: bool,
    // Read from the file on each call; None when it isn't there.
    pub size: Option<u64>,
    pub encoder: Option<String>,
    pub setting: Option<f64>,
    pub vmaf_mean: Option<f64>,
    pub vmaf_p1: Option<f64>,
    // What the clip was graded against.
    pub band: Band,
    // A re-encode waits or runs: the row still describes the old file.
    pub reencoding: bool,
}

// Done and failed jobs, and a re-encode in the queue, newest first.
const SHOWN: &str = "WHERE j.status IN ('done', 'failed') OR (j.status IN ('pending', 'running') AND j.output IS NOT NULL)
     ORDER BY j.finished_at DESC, j.id DESC";

fn rows(conn: &Connection, filter: &str, params: impl Params) -> rusqlite::Result<Vec<Row>> {
    let sql = format!(
        "SELECT {}, coalesce(j.finished_at, ''), j.encoder, j.setting, j.vmaf_mean, j.vmaf_p1, s.size, coalesce(s.binned, 0)
         {} {filter}",
        jobs::COLUMNS,
        jobs::FROM
    );
    let mut rows = conn.prepare(&sql)?;
    let rows = rows.query_map(params, |row| {
        let job = jobs::job(row)?;

        Ok(Row {
            finished_at: row.get(15)?,
            encoder: row.get(16)?,
            setting: row.get(17)?,
            vmaf_mean: row.get(18)?,
            vmaf_p1: row.get(19)?,
            original_size: row.get(20)?,
            binned: row.get(21)?,
            reencoding: matches!(job.status.as_str(), "pending" | "running"),
            band: quality::band(conn, &job.key, &job.game)?,
            size: None,
            job,
        })
    })?;

    rows.collect()
}

// The database is locked for the query only; the files are read after, which a NAS may make slow.
pub fn list(db: &Mutex<Connection>, root: &Path) -> rusqlite::Result<Vec<Row>> {
    let rows = rows(&db.lock().unwrap(), SHOWN, [])?;

    Ok(with_sizes(rows, root))
}

// A video's clips for the Library, in clip order: every job but a cancelled one, including a job not
// yet encoded, which has no file, scores or size.
pub fn of_video(db: &Mutex<Connection>, root: &Path, key: &str) -> rusqlite::Result<Vec<Row>> {
    let rows = rows(
        &db.lock().unwrap(),
        "WHERE c.decision_source = ?1 AND j.status != 'cancelled' ORDER BY c.position",
        [key],
    )?;

    Ok(with_sizes(rows, root))
}

fn with_sizes(mut rows: Vec<Row>, root: &Path) -> Vec<Row> {
    for row in &mut rows {
        let file = row
            .job
            .output
            .as_deref()
            .and_then(|o| media::below(root, o));
        let meta = file.and_then(|file| fs::metadata(file).ok());
        row.size = meta.filter(|m| m.is_file()).map(|m| m.len());
    }

    rows
}

// Explorer's arguments to open the folder of a done job's file with it selected. The file must sit
// below the library folder; Explorer wants backslashes.
pub fn show_args(conn: &Connection, root: &Path, id: i64) -> Result<[OsString; 2], Error> {
    let job = jobs::get(conn, id)?.ok_or(Error::Invalid("job.id.unknown"))?;
    if job.deleted {
        return Err(Error::Invalid("job.clip.deleted"));
    }
    let output = job.output.ok_or(Error::Invalid("job.output.missing"))?;
    let file = media::below(root, &output).ok_or(Error::Invalid("job.output.outside"))?;
    let file = file.to_string_lossy().replace('/', "\\");

    Ok(["/select,".into(), file.into()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::review::{self, ClipInput, Piece};

    const KEY: &str = "PEAK/PEAK 2024.02.20 - 23.46.01.02.DVR.mp4";

    fn library() -> Connection {
        let conn = db::memory();
        conn.execute_batch(&format!(
            "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES ('{KEY}', 5000, 1, 60, 2560, 1440, 59.94, 20000000);"
        ))
        .unwrap();
        conn
    }

    fn save(conn: &mut Connection, title: &str, pieces: &[(f64, f64)]) {
        let clip = ClipInput {
            title: title.into(),
            game: "PEAK".into(),
            great: false,
            best: false,
            pieces: pieces
                .iter()
                .map(|&(start_s, end_s)| Piece { start_s, end_s })
                .collect(),
        };
        review::save(conn, KEY, &clip, "2026-12-01T10:00:00Z").unwrap();
    }

    fn titles(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.job.title.as_str()).collect()
    }

    #[test]
    fn done_and_failed_jobs_are_listed_newest_first_and_cancelled_and_pending_are_not() {
        let mut conn = library();
        for title in ["old", "new", "failed", "cancelled", "pending", "running"] {
            save(&mut conn, title, &[(1.0, 2.0)]);
        }
        conn.execute_batch(
            "UPDATE job SET status = 'done', output = 'a.mp4', finished_at = '2026-12-02T10:00:00Z' WHERE id = 1;
             UPDATE job SET status = 'done', output = 'b.mp4', finished_at = '2026-12-03T10:00:00Z' WHERE id = 2;
             UPDATE job SET status = 'failed', error = 'boom', finished_at = '2026-12-02T12:00:00Z' WHERE id = 3;
             UPDATE job SET status = 'cancelled' WHERE id = 4;
             UPDATE job SET status = 'running' WHERE id = 6;",
        )
        .unwrap();

        let rows = rows(&conn, SHOWN, []).unwrap();

        assert_eq!(titles(&rows), ["new", "failed", "old"]);
        assert_eq!(rows[1].job.error.as_deref(), Some("boom"));
        assert_eq!(rows[0].finished_at, "2026-12-03T10:00:00Z");
        assert!(rows.iter().all(|r| !r.reencoding));
    }

    #[test]
    fn a_waiting_or_running_re_encode_is_listed_with_its_old_scores() {
        let mut conn = library();
        save(&mut conn, "waits", &[(1.0, 2.0)]);
        save(&mut conn, "runs", &[(1.0, 2.0)]);
        conn.execute_batch(
            "UPDATE job SET status = 'pending', output = 'a.mp4', encoder = 'svt-av1', setting = 46, vmaf_mean = 88.1,
               vmaf_p1 = 71.6, grade = 'low', next_setting = 40, finished_at = '2026-12-02T10:00:00Z' WHERE id = 1;
             UPDATE job SET status = 'running', output = 'b.mp4', grade = 'high', finished_at = '2026-12-03T10:00:00Z' WHERE id = 2;",
        )
        .unwrap();

        let rows = rows(&conn, SHOWN, []).unwrap();

        assert_eq!(titles(&rows), ["runs", "waits"]);
        let waits = &rows[1];
        assert!(waits.reencoding && rows[0].reencoding);
        assert_eq!(waits.encoder.as_deref(), Some("svt-av1"));
        assert_eq!(
            (waits.setting, waits.vmaf_mean, waits.vmaf_p1),
            (Some(46.0), Some(88.1), Some(71.6))
        );
        assert_eq!(waits.job.grade.as_deref(), Some("low"));
    }

    #[test]
    fn a_row_carries_the_originals_size_and_whether_it_is_binned_and_the_clips_length() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 3.0), (10.0, 14.0)]);
        conn.execute(
            "UPDATE job SET status = 'done', output = 'a.mp4', finished_at = 'x' WHERE id = 1",
            [],
        )
        .unwrap();

        let kept = rows(&conn, SHOWN, []).unwrap();
        conn.execute("UPDATE source SET binned = 1", []).unwrap();
        let binned = rows(&conn, SHOWN, []).unwrap();

        assert_eq!((kept[0].original_size, kept[0].binned), (Some(5000), false));
        assert_eq!(kept[0].job.kept_s, 6.0);
        assert_eq!(kept[0].job.key, KEY);
        assert!(binned[0].binned);
    }

    #[test]
    fn a_row_has_the_band_of_its_game_else_the_default() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        conn.execute(
            "UPDATE job SET status = 'done', output = 'a.mp4', finished_at = 'x' WHERE id = 1",
            [],
        )
        .unwrap();
        assert_eq!(
            rows(&conn, SHOWN, []).unwrap()[0].band,
            quality::DEFAULT_BAND
        );

        conn.execute(
            "INSERT INTO quality_target (game, band_lo, band_hi, p1_floor, edited_at) VALUES ('PEAK', 80, 85, 70, 'x')",
            [],
        )
        .unwrap();

        assert_eq!(
            rows(&conn, SHOWN, []).unwrap()[0].band,
            Band::new(80.0, 85.0, 70.0)
        );
    }

    #[test]
    fn a_clips_size_is_read_from_its_file_and_a_missing_file_has_none() {
        let mut conn = library();
        save(&mut conn, "here", &[(1.0, 2.0)]);
        save(&mut conn, "gone", &[(1.0, 2.0)]);
        save(&mut conn, "failed", &[(1.0, 2.0)]);
        conn.execute_batch(
            "UPDATE job SET status = 'done', output = '_Processed/here.mp4', finished_at = '2026-12-03' WHERE id = 1;
             UPDATE job SET status = 'done', output = '_Processed/gone.mp4', finished_at = '2026-12-02' WHERE id = 2;
             UPDATE job SET status = 'failed', error = 'x', finished_at = '2026-12-01' WHERE id = 3;",
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("_Processed")).unwrap();
        fs::write(root.path().join("_Processed/here.mp4"), b"12345").unwrap();
        let db = Mutex::new(conn);

        let rows = list(&db, root.path()).unwrap();

        let sizes: Vec<_> = rows.iter().map(|r| r.size).collect();
        assert_eq!(sizes, [Some(5), None, None]);
    }

    #[test]
    fn a_videos_clips_come_in_clip_order_with_every_status_but_cancelled() {
        // Clip order is the order they were saved in, not the finish time's.
        let mut conn = library();
        for title in ["pending", "done", "failed", "deleted", "cancelled"] {
            save(&mut conn, title, &[(1.0, 2.0)]);
        }
        conn.execute_batch(
            "UPDATE job SET status = 'done', output = '_Processed/here.mp4', finished_at = '2026-12-05' WHERE id = 2;
             UPDATE job SET status = 'failed', error = 'x', finished_at = '2026-12-01' WHERE id = 3;
             UPDATE job SET status = 'done', output = '_Processed/gone.mp4', finished_at = '2026-12-09', deleted_at = 'x' WHERE id = 4;
             UPDATE job SET status = 'cancelled' WHERE id = 5;",
        )
        .unwrap();
        let other = "OTHER/b.mp4";
        conn.execute(
            "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES (?1, 1, 1, 60, 2560, 1440, 60, 1)",
            [other],
        )
        .unwrap();
        let clip = ClipInput {
            title: "other".into(),
            game: "OTHER".into(),
            great: false,
            best: false,
            pieces: vec![Piece {
                start_s: 1.0,
                end_s: 2.0,
            }],
        };
        review::save(&mut conn, other, &clip, "2026-12-01T10:00:00Z").unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("_Processed")).unwrap();
        fs::write(root.path().join("_Processed/here.mp4"), b"12345").unwrap();
        let db = Mutex::new(conn);

        let rows = of_video(&db, root.path(), KEY).unwrap();

        assert_eq!(titles(&rows), ["pending", "done", "failed", "deleted"]);
        let states: Vec<_> = rows
            .iter()
            .map(|r| (r.job.status.as_str(), r.job.output.is_some(), r.size))
            .collect();
        assert_eq!(
            states,
            [
                ("pending", false, None),
                ("done", true, Some(5)),
                ("failed", false, None),
                ("done", true, None)
            ]
        );
        assert!(rows[3].job.deleted);
    }

    #[test]
    fn explorer_selects_the_file_with_backslashes() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        conn.execute(
            "UPDATE job SET status = 'done', output = '_Processed/PEAK/a b.mp4' WHERE id = 1",
            [],
        )
        .unwrap();

        let args = show_args(&conn, Path::new("Z:/Clips"), 1).unwrap();

        assert_eq!(args, ["/select,", "Z:\\Clips\\_Processed\\PEAK\\a b.mp4"]);
    }

    #[test]
    fn a_file_outside_the_library_or_none_is_refused() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let refused = |conn: &Connection, id| match show_args(conn, Path::new("Z:/Clips"), id) {
            Err(Error::Invalid(code)) => code,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert_eq!(refused(&conn, 1), "job.output.missing");
        assert_eq!(refused(&conn, 2), "job.id.unknown");

        for output in ["../a.mp4", "/etc/passwd", "_Processed/../../a.mp4"] {
            conn.execute("UPDATE job SET output = ?1 WHERE id = 1", [output])
                .unwrap();
            assert_eq!(refused(&conn, 1), "job.output.outside", "{output}");
        }
    }

    #[test]
    fn a_deleted_clip_stays_listed_as_deleted_with_no_folder_to_show() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let root = tempfile::tempdir().unwrap();
        conn.execute(
            "UPDATE job SET status = 'done', output = 'a.mp4', finished_at = '2026-12-02T10:00:00Z' WHERE id = 1",
            [],
        )
        .unwrap();
        fs::write(root.path().join("a.mp4"), b"clip").unwrap();
        jobs::delete(&conn, root.path(), 1, "2026-12-07T10:00:00Z").unwrap();
        let db = Mutex::new(conn);

        let rows = list(&db, root.path()).unwrap();

        assert_eq!(titles(&rows), ["a"]);
        assert!(rows[0].job.deleted && rows[0].size.is_none());
        let refused = show_args(&db.lock().unwrap(), root.path(), 1);
        assert!(matches!(refused, Err(Error::Invalid("job.clip.deleted"))));
    }
}
