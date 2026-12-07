use crate::clip_name;
use crate::ffmpeg::Probe;
use crate::library;
use crate::media;
use crate::quality;
use crate::review::{Error, Piece, file_of};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Serialize)]
pub struct Job {
    pub id: i64,
    pub status: String,
    // The video the clip is cut from.
    pub key: String,
    pub title: String,
    pub game: String,
    pub file_name: String,
    // The pieces' total length.
    pub kept_s: f64,
    pub output: Option<String>,
    pub error: Option<String>,
    // `green`, `low` or `high` against the quality band; None until measured, or when it couldn't be.
    pub grade: Option<String>,
    // A done, graded job with a setting to try next can be encoded again.
    pub can_reencode: bool,
    // The clip's file was deleted; the job and its scores stay.
    pub deleted: bool,
    #[serde(skip)]
    pub next_setting: Option<f64>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Queue {
    pub running: Option<Job>,
    pub pending: Vec<Job>,
    pub done: Vec<Job>,
    // New jobs wait; the one running, if any, is frozen.
    pub paused: bool,
    // Why FFmpeg keeps it paused; none when it isn't.
    pub reason: Option<String>,
}

const DONE_SHOWN: i64 = 5;

// Last in line.
pub fn queue_clip(conn: &Connection, clip_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO job (clip_id, position) VALUES (?1, (SELECT coalesce(max(position), -1) + 1 FROM job))",
        [clip_id],
    )?;
    Ok(())
}

// The columns `job` reads, in its order; a query may add its own after them.
pub const COLUMNS: &str = "j.id, j.status, c.decision_source, c.title, c.game, c.great, c.best,
        coalesce(s.modified_ms, 0),
        (SELECT coalesce(sum(end_s - start_s), 0) FROM segment WHERE clip_id = c.id),
        (SELECT start_s FROM segment WHERE clip_id = c.id ORDER BY position LIMIT 1),
        j.output, j.error, j.grade, j.next_setting, j.deleted_at IS NOT NULL";

pub const FROM: &str =
    "FROM job j JOIN clip c ON c.id = j.clip_id LEFT JOIN source s ON s.path = c.decision_source";

pub fn job(row: &rusqlite::Row) -> rusqlite::Result<Job> {
    let key: String = row.get(2)?;
    let title: Option<String> = row.get(3)?;
    let game: Option<String> = row.get(4)?;
    let title = title.unwrap_or_default();
    let game = game.unwrap_or_else(|| library::game(&key));
    let start_s: Option<f64> = row.get(9)?;
    let status: String = row.get(1)?;
    let grade: Option<String> = row.get(12)?;
    let next_setting: Option<f64> = row.get(13)?;
    let deleted: bool = row.get(14)?;

    Ok(Job {
        id: row.get(0)?,
        can_reencode: status == "done" && !deleted && grade.is_some() && next_setting.is_some(),
        deleted,
        status,
        file_name: clip_name::file_name(
            &game,
            &title,
            row.get(5)?,
            row.get(6)?,
            file_of(&key),
            row.get(7)?,
            start_s.unwrap_or(0.0),
        ),
        kept_s: row.get(8)?,
        output: row.get(10)?,
        error: row.get(11)?,
        grade,
        next_setting,
        key,
        title,
        game,
    })
}

fn jobs(conn: &Connection, filter: &str) -> rusqlite::Result<Vec<Job>> {
    let mut rows = conn.prepare(&format!("SELECT {COLUMNS} {FROM} {filter}"))?;
    let rows = rows.query_map([], job)?;

    rows.collect()
}

pub fn queue(conn: &Connection, paused: bool, reason: Option<String>) -> rusqlite::Result<Queue> {
    let running = jobs(
        conn,
        "WHERE j.status = 'running' ORDER BY j.position LIMIT 1",
    )?;
    let pending = jobs(conn, "WHERE j.status = 'pending' ORDER BY j.position")?;
    let done = jobs(
        conn,
        &format!(
            "WHERE j.status IN ('done', 'failed') ORDER BY j.finished_at DESC, j.id DESC LIMIT {DONE_SHOWN}"
        ),
    )?;

    Ok(Queue {
        running: running.into_iter().next(),
        pending,
        done,
        paused,
        reason,
    })
}

pub fn get(conn: &Connection, id: i64) -> rusqlite::Result<Option<Job>> {
    Ok(jobs(conn, &format!("WHERE j.id = {id}"))?
        .into_iter()
        .next())
}

// A done job's file below the library folder; an error code when the job has none.
pub fn output_path(conn: &Connection, root: &Path, id: i64) -> Result<PathBuf, Error> {
    let job = get(conn, id)?.ok_or(Error::Invalid("job.id.unknown"))?;
    if job.deleted {
        return Err(Error::Invalid("job.clip.deleted"));
    }
    let output = job.output.ok_or(Error::Invalid("job.output.missing"))?;

    Ok(root.join(output))
}

// The first pending job by position becomes running, in the one statement that finds it.
pub fn claim(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "UPDATE job SET status = 'running'
         WHERE id = (SELECT id FROM job WHERE status = 'pending' ORDER BY position LIMIT 1)
         RETURNING id",
        [],
        |row| row.get(0),
    )
    .optional()
}

// The job's clip, as the video's own time.
pub fn pieces(conn: &Connection, id: i64) -> rusqlite::Result<Vec<Piece>> {
    let mut rows = conn.prepare(
        "SELECT start_s, end_s FROM segment
         WHERE clip_id = (SELECT clip_id FROM job WHERE id = ?1) ORDER BY position",
    )?;
    let pieces = rows.query_map([id], |row| {
        Ok(Piece {
            start_s: row.get(0)?,
            end_s: row.get(1)?,
        })
    })?;

    pieces.collect()
}

// What the index knows of a video; None once it has left the index.
pub fn source(conn: &Connection, key: &str) -> rusqlite::Result<Option<Probe>> {
    conn.query_row(
        "SELECT duration_s, width, height, fps, video_bps FROM source WHERE path = ?1",
        [key],
        |row| {
            Ok(Probe {
                duration_s: row.get(0)?,
                width: row.get(1)?,
                height: row.get(2)?,
                fps: row.get(3)?,
                video_bps: row.get(4)?,
            })
        },
    )
    .optional()
}

// `status` is done, failed or cancelled.
// A re-encode that ends with no output keeps its old file.
pub fn finish(
    conn: &Connection,
    id: i64,
    status: &str,
    output: Option<&str>,
    error: Option<&str>,
    now: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE job SET status = ?2, output = coalesce(?3, output), error = ?4, finished_at = ?5 WHERE id = ?1",
        (id, status, output, error, now),
    )?;
    Ok(())
}

// What the finished encode was made with.
pub fn set_encode(conn: &Connection, id: i64, encoder: &str, setting: f64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE job SET encoder = ?2, setting = ?3 WHERE id = ?1",
        (id, encoder, setting),
    )?;
    Ok(())
}

// The scores of the finished encode, its grade and the setting to try next.
pub fn set_scores(
    conn: &Connection,
    id: i64,
    (mean, p1): (f64, f64),
    grade: quality::Grade,
    next_setting: Option<f64>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE job SET vmaf_mean = ?2, vmaf_p1 = ?3, grade = ?4, next_setting = ?5 WHERE id = ?1",
        (id, mean, p1, grade.name(), next_setting),
    )?;
    Ok(())
}

// A finished encode that has no scores; a re-encode's old ones no longer describe its file.
pub fn clear_scores(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE job SET vmaf_mean = NULL, vmaf_p1 = NULL, grade = NULL, next_setting = NULL WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

// A re-encode that didn't finish: its old file and scores stand.
pub fn back_to_done(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("UPDATE job SET status = 'done' WHERE id = ?1", [id])?;
    Ok(())
}

pub fn set_error(conn: &Connection, id: i64, error: &str) -> rusqlite::Result<()> {
    conn.execute("UPDATE job SET error = ?2 WHERE id = ?1", (id, error))?;
    Ok(())
}

// A done job with a next setting goes to the end of the queue, to be encoded again over its file.
pub fn reencode(conn: &Connection, id: i64) -> Result<(), Error> {
    let job = get(conn, id)?.ok_or(Error::Invalid("job.id.unknown"))?;
    if job.deleted {
        return Err(Error::Invalid("job.clip.deleted"));
    }
    if job.status != "done" {
        return Err(Error::Invalid("job.status.not_done"));
    }
    if job.next_setting.is_none() {
        return Err(Error::Invalid("job.next_setting.none"));
    }

    conn.execute(
        "UPDATE job SET status = 'pending', position = (SELECT max(position) + 1 FROM job) WHERE id = ?1",
        [id],
    )?;

    Ok(())
}

// A done job's file is removed, then the job is marked deleted; it keeps its scores. The file goes
// first, so a failed removal leaves the job as it was.
pub fn delete(conn: &Connection, root: &Path, id: i64, now: &str) -> Result<(), Error> {
    let job = get(conn, id)?.ok_or(Error::Invalid("job.id.unknown"))?;
    if job.deleted {
        return Err(Error::Invalid("job.clip.deleted"));
    }
    if matches!(job.status.as_str(), "pending" | "running") && job.output.is_some() {
        return Err(Error::Invalid("job.reencode.active"));
    }
    if job.status != "done" {
        return Err(Error::Invalid("job.status.not_done"));
    }
    let output = job.output.ok_or(Error::Invalid("job.output.missing"))?;
    let file = media::below(root, &output).ok_or(Error::Invalid("job.output.outside"))?;
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            return Err(Error::Invalid("job.file.remove"));
        }
        _ => {}
    }

    conn.execute("UPDATE job SET deleted_at = ?2 WHERE id = ?1", (id, now))?;

    Ok(())
}

// A job still running at launch was killed by the app's exit.
pub fn reset_running(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE job SET status = 'pending' WHERE status = 'running'",
        [],
    )?;
    Ok(())
}

pub fn is_running(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM job j JOIN clip c ON c.id = j.clip_id
         WHERE j.status = 'running' AND c.decision_source = ?1)",
        [key],
        |row| row.get(0),
    )
}

// Every job of the video is done: a pending, failed or cancelled one keeps the original.
pub fn all_done(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM job j JOIN clip c ON c.id = j.clip_id
         WHERE j.status != 'done' AND c.decision_source = ?1)",
        [key],
        |row| row.get(0),
    )
}

// A pending job is cancelled; a pending re-encode, which has its file, is done again.
pub fn remove(conn: &Connection, id: i64) -> Result<(), Error> {
    let changed = conn.execute(
        "UPDATE job SET status = CASE WHEN output IS NULL THEN 'cancelled' ELSE 'done' END
         WHERE id = ?1 AND status = 'pending'",
        [id],
    )?;
    if changed == 0 {
        return Err(Error::Invalid("job.status.not_pending"));
    }

    Ok(())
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
            "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES ('{KEY}', 500, 1, 60, 2560, 1440, 59.94, 20000000);"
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
        review::save(conn, KEY, &clip, "2026-11-06T10:00:00Z").unwrap();
    }

    fn titles(jobs: &[Job]) -> Vec<&str> {
        jobs.iter().map(|j| j.title.as_str()).collect()
    }

    fn ids(conn: &Connection) -> Vec<i64> {
        let mut rows = conn
            .prepare("SELECT id FROM job WHERE status = 'pending' ORDER BY position")
            .unwrap();
        rows.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn saving_a_clip_queues_a_job_last_in_line() {
        let mut conn = library();
        save(&mut conn, "one", &[(1.0, 3.0), (10.0, 14.0)]);
        save(&mut conn, "two", &[(5.0, 6.0)]);

        let q = queue(&conn, false, None).unwrap();

        assert_eq!(titles(&q.pending), ["one", "two"]);
        let first = &q.pending[0];
        assert_eq!((first.status.as_str(), first.kept_s), ("pending", 6.0));
        assert_eq!((first.key.as_str(), first.game.as_str()), (KEY, "PEAK"));
        assert!(first.file_name.contains("one"));
        assert_eq!((&first.output, &first.error), (&None, &None));
        assert!(q.running.is_none() && q.done.is_empty());
    }

    #[test]
    fn output_path_is_the_done_file_below_the_library() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];

        let pending = output_path(&conn, Path::new("Z:/Clips"), id);
        assert!(matches!(pending, Err(Error::Invalid("job.output.missing"))));
        let unknown = output_path(&conn, Path::new("Z:/Clips"), id + 1);
        assert!(matches!(unknown, Err(Error::Invalid("job.id.unknown"))));

        conn.execute(
            "UPDATE job SET status = 'done', output = '_Processed/PEAK/a.mp4' WHERE id = ?1",
            [id],
        )
        .unwrap();
        let path = output_path(&conn, Path::new("Z:/Clips"), id).unwrap();
        assert_eq!(path, Path::new("Z:/Clips/_Processed/PEAK/a.mp4"));
    }

    #[test]
    fn remove_cancels_a_pending_job_only() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        save(&mut conn, "b", &[(1.0, 2.0)]);
        let [a, b] = ids(&conn)[..] else { panic!() };
        conn.execute("UPDATE job SET status = 'running' WHERE id = ?1", [a])
            .unwrap();

        remove(&conn, b).unwrap();

        let q = queue(&conn, false, None).unwrap();
        assert!(q.pending.is_empty() && q.done.is_empty());
        assert_eq!(q.running.unwrap().id, a);
        for id in [a, b] {
            match remove(&conn, id) {
                Err(Error::Invalid(code)) => assert_eq!(code, "job.status.not_pending"),
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_done_job_with_a_next_setting_goes_to_the_end_of_the_queue_as_pending() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        save(&mut conn, "b", &[(1.0, 2.0)]);
        let [a, b] = ids(&conn)[..] else { panic!() };
        conn.execute(
            "UPDATE job SET status = 'done', output = 'out/a.mp4', vmaf_mean = 80, grade = 'low', next_setting = 40 WHERE id = ?1",
            [a],
        )
        .unwrap();
        assert!(get(&conn, a).unwrap().unwrap().can_reencode);

        reencode(&conn, a).unwrap();

        assert_eq!(ids(&conn), [b, a]);
        let job = get(&conn, a).unwrap().unwrap();
        assert_eq!(job.output.as_deref(), Some("out/a.mp4"));
        assert_eq!(job.grade.as_deref(), Some("low"));
        assert!(!job.can_reencode);
    }

    #[test]
    fn a_re_encode_is_refused_unless_the_job_is_done_with_a_next_setting() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];
        let refused = |conn: &Connection| match reencode(conn, id) {
            Err(Error::Invalid(code)) => code,
            other => panic!("expected a refusal, got {other:?}"),
        };
        assert_eq!(refused(&conn), "job.status.not_done");

        conn.execute(
            "UPDATE job SET status = 'done', grade = 'green' WHERE id = ?1",
            [id],
        )
        .unwrap();
        assert_eq!(refused(&conn), "job.next_setting.none");
        assert!(matches!(
            reencode(&conn, id + 1),
            Err(Error::Invalid("job.id.unknown"))
        ));
    }

    #[test]
    fn removing_a_pending_re_encode_makes_it_done_again() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];
        conn.execute(
            "UPDATE job SET status = 'pending', output = 'out/a.mp4', grade = 'low', next_setting = 40 WHERE id = ?1",
            [id],
        )
        .unwrap();

        remove(&conn, id).unwrap();

        let job = get(&conn, id).unwrap().unwrap();
        assert_eq!(job.status, "done");
        assert_eq!(job.output.as_deref(), Some("out/a.mp4"));
        assert!(job.can_reencode);
    }

    // A done job `id` whose file is `out/a.mp4` in a library folder; the file exists when `made`.
    fn done_with_file(conn: &Connection, id: i64, made: bool) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("out")).unwrap();
        if made {
            fs::write(root.path().join("out/a.mp4"), b"clip").unwrap();
        }
        conn.execute(
            "UPDATE job SET status = 'done', output = 'out/a.mp4', vmaf_mean = 80, grade = 'low', next_setting = 40 WHERE id = ?1",
            [id],
        )
        .unwrap();

        root
    }

    fn code(result: Result<(), Error>) -> &'static str {
        match result {
            Err(Error::Invalid(code)) => code,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    const LATER: &str = "2026-12-07T10:00:00Z";

    #[test]
    fn deleting_a_clip_removes_its_file_and_marks_the_job() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];
        let root = done_with_file(&conn, id, true);
        conn.execute_batch(&format!(
            "INSERT INTO quality_profile (encoder, game, tier, bpp_band) VALUES ('x264', 'PEAK', 1440, 'lean');
             INSERT INTO quality_measurement (profile_id, setting, mbps, vmaf_mean, vmaf_p1, measured_at, job_id)
             VALUES (1, 20, 5, 90, 85, '2026-12-06T10:00:00Z', {id})"
        ))
        .unwrap();

        delete(&conn, root.path(), id, LATER).unwrap();

        assert!(!root.path().join("out/a.mp4").exists());
        let job = get(&conn, id).unwrap().unwrap();
        assert!(job.deleted && !job.can_reencode);
        assert_eq!(
            (job.status.as_str(), job.output.as_deref()),
            ("done", Some("out/a.mp4"))
        );
        assert_eq!(job.grade.as_deref(), Some("low"));
        let at: String = conn
            .query_row("SELECT deleted_at FROM job WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(at, LATER);
        let kept: Option<i64> = conn
            .query_row("SELECT job_id FROM quality_measurement", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, Some(id));
        let q = queue(&conn, false, None).unwrap();
        assert!(q.done[0].deleted);
    }

    #[test]
    fn a_file_already_gone_still_marks_the_job_deleted() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];
        let root = done_with_file(&conn, id, false);

        delete(&conn, root.path(), id, LATER).unwrap();

        assert!(get(&conn, id).unwrap().unwrap().deleted);
    }

    #[test]
    fn delete_is_refused_unless_the_job_is_done_and_not_deleted() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];
        let root = done_with_file(&conn, id, true);
        let set = |status: &str, output: &str| {
            conn.execute(
                "UPDATE job SET status = ?2, output = nullif(?3, '') WHERE id = ?1",
                (id, status, output),
            )
            .unwrap();
        };
        let refused = || code(delete(&conn, root.path(), id, LATER));

        set("pending", "");
        assert_eq!(refused(), "job.status.not_done");
        set("running", "");
        assert_eq!(refused(), "job.status.not_done");
        set("failed", "");
        assert_eq!(refused(), "job.status.not_done");
        set("pending", "out/a.mp4");
        assert_eq!(refused(), "job.reencode.active");
        set("running", "out/a.mp4");
        assert_eq!(refused(), "job.reencode.active");
        assert!(root.path().join("out/a.mp4").exists());
        assert_eq!(
            code(delete(&conn, root.path(), id + 1, LATER)),
            "job.id.unknown"
        );

        set("done", "out/a.mp4");
        delete(&conn, root.path(), id, LATER).unwrap();
        assert_eq!(refused(), "job.clip.deleted");
    }

    #[test]
    fn a_file_outside_the_library_is_not_deleted() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];
        let root = done_with_file(&conn, id, true);
        conn.execute("UPDATE job SET output = '../out/a.mp4' WHERE id = ?1", [id])
            .unwrap();

        assert_eq!(
            code(delete(&conn, root.path(), id, LATER)),
            "job.output.outside"
        );
        assert!(!get(&conn, id).unwrap().unwrap().deleted);
    }

    #[test]
    fn a_deleted_clip_has_no_path_to_play_and_no_re_encode() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        let id = ids(&conn)[0];
        let root = done_with_file(&conn, id, true);
        delete(&conn, root.path(), id, LATER).unwrap();

        let play = output_path(&conn, root.path(), id);
        assert!(matches!(play, Err(Error::Invalid("job.clip.deleted"))));
        assert_eq!(code(reencode(&conn, id)), "job.clip.deleted");
    }

    #[test]
    fn done_lists_the_last_five_finished_newest_first() {
        let mut conn = library();
        for i in 0..7 {
            save(&mut conn, &format!("c{i}"), &[(1.0, 2.0)]);
        }
        conn.execute_batch(
            "UPDATE job SET status = 'done', output = 'out/x.mp4', finished_at = '2026-11-06T1' || id WHERE id <= 5;
             UPDATE job SET status = 'failed', error = 'boom', finished_at = '2026-11-06T1' || id WHERE id = 6;
             UPDATE job SET status = 'cancelled' WHERE id = 7;",
        )
        .unwrap();

        let q = queue(&conn, false, None).unwrap();

        assert_eq!(titles(&q.done), ["c5", "c4", "c3", "c2", "c1"]);
        assert_eq!(q.done[0].error.as_deref(), Some("boom"));
        assert_eq!(q.done[1].output.as_deref(), Some("out/x.mp4"));
    }

    #[test]
    fn discarding_the_video_deletes_its_jobs() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);

        review::discard(&conn, KEY, "2026-11-06T11:00:00Z").unwrap();

        let left: i64 = conn
            .query_row("SELECT count(*) FROM job", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn a_job_whose_video_left_the_index_stays_in_the_queue() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        conn.execute("DELETE FROM source", []).unwrap();

        let q = queue(&conn, false, None).unwrap();

        assert_eq!(titles(&q.pending), ["a"]);
        assert!(q.pending[0].file_name.contains("PEAK"));
    }

    #[test]
    fn a_claim_takes_the_first_pending_job_once() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        save(&mut conn, "b", &[(1.0, 2.0)]);
        let [a, b] = ids(&conn)[..] else { panic!() };

        assert_eq!(claim(&conn).unwrap(), Some(a));
        assert_eq!(claim(&conn).unwrap(), Some(b));
        assert_eq!(claim(&conn).unwrap(), None);
        assert_eq!(queue(&conn, false, None).unwrap().running.unwrap().id, a);
    }

    #[test]
    fn a_video_with_a_running_job_is_found_and_one_with_unfinished_jobs_is_not_all_done() {
        let mut conn = library();
        save(&mut conn, "a", &[(1.0, 2.0)]);
        save(&mut conn, "b", &[(1.0, 2.0)]);
        let id = claim(&conn).unwrap().unwrap();
        assert!(is_running(&conn, KEY).unwrap());
        assert!(!is_running(&conn, "other.mp4").unwrap());

        finish(&conn, id, "done", Some("out"), None, "2026-11-06T10:00:00Z").unwrap();

        assert!(!is_running(&conn, KEY).unwrap());
        assert!(!all_done(&conn, KEY).unwrap());
        let id = claim(&conn).unwrap().unwrap();
        finish(&conn, id, "done", Some("out"), None, "2026-11-06T10:00:00Z").unwrap();
        assert!(all_done(&conn, KEY).unwrap());
    }
}
