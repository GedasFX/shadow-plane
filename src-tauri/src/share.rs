// Sharing a done clip: one upload at a time, in the order asked, and the links they gave. The list
// lives in memory, so closing the app drops it; only the links are stored.

use crate::jobs;
use crate::settings;
use crate::zipline::Tokens;
use crate::zipline_upload::{Limits, Source, Upload as Request};
use rusqlite::Connection;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const PROGRESS_EVERY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Uploading,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Upload {
    // The clip's job.
    pub id: i64,
    pub state: State,
    // Why it failed: a house code, or Zipline's own message.
    pub error: Option<String>,
    // Bytes of the file sent so far, and its size; both 0 until its turn.
    pub sent: u64,
    pub total: u64,
    // None until there is a rate.
    pub left_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    pub id: i64,
    pub sent: u64,
    pub total: u64,
    pub left_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ended {
    // The clip's title, or its file's name without one.
    pub name: String,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Changed,
    Progress(Progress),
    // An upload finished or failed, not one cancelled: the list alone doesn't tell them apart.
    Ended(Ended),
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Link {
    pub url: String,
    // UTC, RFC 3339.
    pub created_at: String,
}

// A clip's links, newest first.
pub fn links(conn: &Connection, id: i64) -> rusqlite::Result<Vec<Link>> {
    let mut rows = conn.prepare(
        "SELECT url, created_at FROM share_link WHERE job_id = ?1 ORDER BY created_at DESC, id DESC",
    )?;
    let links = rows.query_map([id], |row| {
        Ok(Link {
            url: row.get(0)?,
            created_at: row.get(1)?,
        })
    })?;

    links.collect()
}

fn keep(conn: &Connection, id: i64, url: &str) -> rusqlite::Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO share_link (job_id, url, created_at) VALUES (?1, ?2, ?3)",
        (id, url, now),
    )?;

    Ok(())
}

fn clip_name(conn: &Connection, id: i64) -> String {
    let job = jobs::get(conn, id).ok().flatten();
    let name = job.map(|j| {
        if j.title.is_empty() {
            j.file_name
        } else {
            j.title
        }
    });

    name.unwrap_or_default()
}

fn clip_file(conn: &Connection, id: i64) -> Result<PathBuf, String> {
    let root = settings::get(conn, settings::LIBRARY).map_err(|e| e.to_string())?;
    let root = root.ok_or("No library folder chosen yet")?;

    jobs::output_path(conn, Path::new(&root), id).map_err(|e| e.to_string())
}

struct Entry {
    upload: Upload,
    // While it uploads: dropped with the entry, which ends the upload.
    cancel: Option<oneshot::Sender<()>>,
}

struct Shared {
    db: Arc<Mutex<Connection>>,
    tokens: Box<dyn Tokens + Send + Sync>,
    limits: Limits,
    emit: Box<dyn Fn(Event) + Send + Sync>,
    list: Mutex<Vec<Entry>>,
    wake: Condvar,
}

#[derive(Clone)]
pub struct Shares {
    shared: Arc<Shared>,
}

fn uploading(list: &mut [Entry], id: i64) -> Option<&mut Upload> {
    let found = list
        .iter_mut()
        .find(|e| e.upload.id == id && e.upload.state == State::Uploading);

    found.map(|e| &mut e.upload)
}

fn waiting(id: i64) -> Entry {
    Entry {
        upload: Upload {
            id,
            state: State::Waiting,
            error: None,
            sent: 0,
            total: 0,
            left_s: None,
        },
        cancel: None,
    }
}

impl Shares {
    pub fn new(
        db: Arc<Mutex<Connection>>,
        tokens: impl Tokens + Send + Sync + 'static,
        limits: Limits,
        emit: impl Fn(Event) + Send + Sync + 'static,
    ) -> Shares {
        Shares {
            shared: Arc::new(Shared {
                db,
                tokens: Box::new(tokens),
                limits,
                emit: Box::new(emit),
                list: Mutex::new(Vec::new()),
                wake: Condvar::new(),
            }),
        }
    }

    pub fn spawn(&self) {
        let shares = self.clone();
        thread::spawn(move || {
            loop {
                let list = shares.list();
                let idle =
                    |list: &mut Vec<Entry>| !list.iter().any(|e| e.upload.state == State::Waiting);
                drop(shares.shared.wake.wait_while(list, idle).unwrap());
                shares.run_next();
            }
        });
    }

    fn list(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.shared.list.lock().unwrap()
    }

    fn changed(&self) {
        (self.shared.emit)(Event::Changed);
        self.shared.wake.notify_all();
    }

    // A clip with a failed upload starts over.
    pub fn share(&self, id: i64) -> Result<(), String> {
        clip_file(&self.shared.db.lock().unwrap(), id)?;
        {
            let mut list = self.list();
            let busy = |e: &Entry| e.upload.id == id && e.upload.state != State::Failed;
            if list.iter().any(busy) {
                return Err("upload.clip.active".to_string());
            }
            list.retain(|e| e.upload.id != id);
            list.push(waiting(id));
        }
        self.changed();

        Ok(())
    }

    pub fn uploads(&self) -> Vec<Upload> {
        self.list().iter().map(|e| e.upload.clone()).collect()
    }

    // Ends a running upload, and takes a waiting or failed one away.
    pub fn cancel(&self, id: i64) {
        self.list().retain(|e| e.upload.id != id);
        self.changed();
    }

    // A failed upload goes to the end of the line.
    pub fn retry(&self, id: i64) {
        {
            let mut list = self.list();
            let failed = |e: &Entry| e.upload.id == id && e.upload.state == State::Failed;
            let Some(at) = list.iter().position(failed) else {
                return;
            };
            list.remove(at);
            list.push(waiting(id));
        }
        self.changed();
    }

    // Uploads the first waiting clip, if there is one.
    fn run_next(&self) -> bool {
        let (cancel, cancelled) = oneshot::channel();
        let id = {
            let mut list = self.list();
            let next = list.iter_mut().find(|e| e.upload.state == State::Waiting);
            let Some(entry) = next else { return false };
            entry.upload.state = State::Uploading;
            entry.cancel = Some(cancel);
            entry.upload.id
        };
        self.changed();

        // Dropping the upload's future is what stops it, stalled or not.
        let outcome = tauri::async_runtime::block_on(async {
            tokio::select! {
                _ = cancelled => None,
                result = self.upload(id) => Some(result),
            }
        });
        if let Some(result) = outcome {
            self.finish(id, result);
        }

        true
    }

    // A cancel that came in as the link did wins: nothing is stored.
    fn finish(&self, id: i64, result: Result<String, String>) {
        let failed = {
            let mut list = self.list();
            if uploading(&mut list, id).is_none() {
                return;
            }
            let kept = result.and_then(|url| {
                keep(&self.shared.db.lock().unwrap(), id, &url).map_err(|e| e.to_string())
            });
            match kept {
                Ok(()) => {
                    list.retain(|e| e.upload.id != id);
                    false
                }
                Err(error) => {
                    let upload = uploading(&mut list, id).expect("found above");
                    upload.state = State::Failed;
                    upload.error = Some(error);
                    upload.left_s = None;
                    true
                }
            }
        };
        let name = clip_name(&self.shared.db.lock().unwrap(), id);
        (self.shared.emit)(Event::Ended(Ended { name, failed }));
        self.changed();
    }

    // The server and its token are read under one lock: a sign-in changes both.
    fn signed_in(&self) -> Result<(String, String), String> {
        let conn = self.shared.db.lock().unwrap();
        let server = settings::get(&conn, settings::ZIPLINE_SERVER).map_err(|e| e.to_string())?;
        let token = self.shared.tokens.get()?;

        server
            .zip(token)
            .ok_or_else(|| "zipline.sign_in.missing".to_string())
    }

    async fn upload(&self, id: i64) -> Result<String, String> {
        let (server, token) = self.signed_in()?;
        let path = clip_file(&self.shared.db.lock().unwrap(), id)?;
        let source = Arc::new(Source::open(path).await?);
        let total = source.len;
        if let Some(upload) = uploading(&mut self.list(), id) {
            upload.total = total;
        }

        let shares = self.clone();
        let started = Instant::now();
        let last = Mutex::new(None::<Instant>);
        let sent = move |bytes| {
            let Some(mut progress) = shares.add(id, bytes) else {
                return;
            };
            let mut last = last.lock().unwrap();
            let soon = last.is_some_and(|at| at.elapsed() < PROGRESS_EVERY);
            if soon && progress.sent < progress.total {
                return;
            }
            // The first block is read at once, which says nothing of the rate.
            let rated = last.is_some() || progress.sent == progress.total;
            *last = Some(Instant::now());
            let rate = progress.sent as f64 / started.elapsed().as_secs_f64();
            progress.left_s = rated.then(|| (progress.total - progress.sent) as f64 / rate);
            if let Some(upload) = uploading(&mut shares.list(), id) {
                upload.left_s = progress.left_s;
            }
            (shares.shared.emit)(Event::Progress(progress));
        };

        let request = Request {
            server,
            token,
            source,
            sent: Arc::new(sent),
            limits: self.shared.limits,
        };

        request.run().await
    }

    // None once the upload is cancelled.
    fn add(&self, id: i64, bytes: u64) -> Option<Progress> {
        let mut list = self.list();
        let upload = uploading(&mut list, id)?;
        upload.sent = (upload.sent + bytes).min(upload.total);

        Some(Progress {
            id,
            sent: upload.sent,
            total: upload.total,
            left_s: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::zipline_upload::tests::{accept, bytes, quick, reply, serve};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    struct Token(Option<&'static str>);

    impl Tokens for Token {
        fn get(&self) -> Result<Option<String>, String> {
            Ok(self.0.map(str::to_string))
        }

        fn set(&self, _: &str) -> Result<(), String> {
            Ok(())
        }

        fn delete(&self) -> Result<(), String> {
            Ok(())
        }
    }

    struct Setup {
        dir: tempfile::TempDir,
        db: Arc<Mutex<Connection>>,
        shares: Shares,
        events: mpsc::Receiver<Event>,
    }

    // Done clips 1 and 2, each with a file, and a sign-in to `server`.
    fn setup(server: &str, token: Option<&'static str>) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let conn = db::memory();
        conn.execute_batch(
            "INSERT INTO decision (source, action, decided_at) VALUES ('a.mp4', 'queue', '2027-01-01');
             INSERT INTO clip (id, decision_source, position, title, blend) VALUES (1, 'a.mp4', 0, 'Photo finish', 'hard'), (2, 'a.mp4', 1, NULL, 'hard');
             INSERT INTO job (id, clip_id, position, status, output) VALUES (1, 1, 0, 'done', '1.mp4'), (2, 2, 1, 'done', '2.mp4');",
        )
        .unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        settings::set(&conn, settings::LIBRARY, &root).unwrap();
        settings::set(&conn, settings::ZIPLINE_SERVER, server).unwrap();
        for name in ["1.mp4", "2.mp4"] {
            std::fs::write(dir.path().join(name), bytes(100)).unwrap();
        }

        let db = Arc::new(Mutex::new(conn));
        let (emit, events) = mpsc::channel();
        let shares = Shares::new(db.clone(), Token(token), quick(), move |event| {
            let _ = emit.send(event);
        });

        Setup {
            dir,
            db,
            shares,
            events,
        }
    }

    impl Setup {
        fn states(&self) -> Vec<(i64, State, Option<String>)> {
            let uploads = self.shares.uploads().into_iter();

            uploads.map(|u| (u.id, u.state, u.error)).collect()
        }

        fn urls(&self, id: i64) -> Vec<String> {
            let links = links(&self.db.lock().unwrap(), id).unwrap();

            links.into_iter().map(|l| l.url).collect()
        }
    }

    fn failed(id: i64, code: &str) -> (i64, State, Option<String>) {
        (id, State::Failed, Some(code.to_string()))
    }

    // The uploads the events told of: each clip's name, and whether it failed.
    fn ended(events: impl IntoIterator<Item = Event>) -> Vec<(String, bool)> {
        let ended = events.into_iter().filter_map(|event| match event {
            Event::Ended(Ended { name, failed }) => Some((name, failed)),
            _ => None,
        });

        ended.collect()
    }

    #[test]
    fn clips_upload_in_turn_and_their_links_are_stored() {
        let (server, _requests) = serve(accept);
        let setup = setup(&server, Some("secret"));
        setup.shares.share(1).unwrap();
        setup.shares.share(2).unwrap();
        let active = Err("upload.clip.active".to_string());
        assert_eq!(setup.shares.share(1), active);

        assert!(setup.shares.run_next());

        assert_eq!(setup.states(), [(2, State::Waiting, None)]);
        assert_eq!(setup.urls(1), [format!("{server}/u/a.mp4")]);
        assert!(setup.urls(2).is_empty());
        let done = Progress {
            id: 1,
            sent: 100,
            total: 100,
            left_s: Some(0.0),
        };
        let events: Vec<Event> = setup.events.try_iter().collect();
        assert!(events.contains(&Event::Progress(done)), "{events:?}");
        assert_eq!(ended(events), [("Photo finish".to_string(), false)]);

        // Shared already, it may be shared again.
        setup.shares.share(1).unwrap();
        while setup.shares.run_next() {}
        assert!(setup.states().is_empty());
        assert_eq!(setup.urls(1).len(), 2);
    }

    #[test]
    fn progress_is_not_told_of_every_block() {
        let (server, _requests) = serve(accept);
        let setup = setup(&server, Some("secret"));
        let len = 8 * 1024 * 1024;
        std::fs::write(setup.dir.path().join("1.mp4"), bytes(len)).unwrap();
        setup.shares.share(1).unwrap();

        setup.shares.run_next();

        let told: Vec<Progress> = setup
            .events
            .try_iter()
            .filter_map(|event| match event {
                Event::Progress(progress) => Some(progress),
                _ => None,
            })
            .collect();
        assert!(told.len() < 8, "{told:?}");
        assert_eq!(told[0].left_s, None);
        assert_eq!(told.last().unwrap().sent, len);
    }

    #[test]
    fn a_cancel_as_the_link_arrives_stores_nothing() {
        let setup = setup("http://127.0.0.1:1", Some("secret"));
        setup.shares.share(1).unwrap();
        setup.shares.cancel(1);

        setup
            .shares
            .finish(1, Ok("http://a.example.org/u/a.mp4".into()));

        assert!(setup.urls(1).is_empty());
        assert!(ended(setup.events.try_iter()).is_empty());
    }

    #[test]
    fn a_failed_upload_stays_and_the_next_goes_on() {
        let (server, requests) = serve(accept);
        let setup = setup(&server, Some("secret"));
        setup.shares.share(1).unwrap();
        setup.shares.share(2).unwrap();
        std::fs::remove_file(setup.dir.path().join("1.mp4")).unwrap();

        while setup.shares.run_next() {}

        assert_eq!(setup.states(), [failed(1, "upload.file.gone")]);
        assert_eq!(setup.urls(2).len(), 1);
        // Clip 2 has no title, so its file names it.
        let untitled = jobs::get(&setup.db.lock().unwrap(), 2).unwrap().unwrap();
        let told = [
            ("Photo finish".to_string(), true),
            (untitled.file_name, false),
        ];
        assert_eq!(ended(setup.events.try_iter()), told);
        assert_eq!(requests.try_iter().count(), 2);

        // Tried again, it goes behind the clip that was waiting.
        setup.shares.share(2).unwrap();
        setup.shares.retry(1);
        let order = [(2, State::Waiting, None), (1, State::Waiting, None)];
        assert_eq!(setup.states(), order);
        setup.shares.cancel(1);
        setup.shares.cancel(2);
        setup.shares.share(1).unwrap();
        setup.shares.run_next();
        assert_eq!(ended(setup.events.try_iter()).len(), 1);

        // A try that fails at once is told too.
        setup.shares.retry(1);
        setup.shares.run_next();
        let again = [("Photo finish".to_string(), true)];
        assert_eq!(ended(setup.events.try_iter()), again);

        // Try again, then away with it.
        std::fs::write(setup.dir.path().join("1.mp4"), bytes(100)).unwrap();
        setup.shares.retry(1);
        assert_eq!(setup.states(), [(1, State::Waiting, None)]);
        setup.shares.cancel(1);
        assert!(!setup.shares.run_next());
        assert!(setup.states().is_empty());
    }

    #[test]
    fn without_a_sign_in_nothing_is_sent() {
        let (server, requests) = serve(accept);
        let setup = setup(&server, None);
        setup.shares.share(1).unwrap();

        setup.shares.run_next();

        assert_eq!(setup.states(), [failed(1, "zipline.sign_in.missing")]);
        assert_eq!(requests.try_iter().count(), 0);
    }

    #[test]
    fn a_clip_without_its_file_is_refused() {
        let setup = setup("http://127.0.0.1:1", Some("secret"));
        let conn = setup.db.lock().unwrap();
        conn.execute("UPDATE job SET deleted_at = '2027-01-01' WHERE id = 1", [])
            .unwrap();
        drop(conn);

        let deleted = Err("job.clip.deleted".to_string());
        assert_eq!(setup.shares.share(1), deleted);
        assert!(setup.states().is_empty());
    }

    #[test]
    fn a_refused_token_fails_the_upload() {
        let (server, _requests) = serve(|_, _| reply("401 Unauthorized", ""));
        let setup = setup(&server, Some("secret"));
        setup.shares.share(1).unwrap();

        setup.shares.run_next();

        assert_eq!(setup.states(), [failed(1, "zipline.token.refused")]);
        assert!(setup.urls(1).is_empty());
    }

    #[test]
    fn a_cancel_ends_a_stalled_upload_at_once() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let setup = setup(&server, Some("secret"));
        setup.shares.share(1).unwrap();
        let shares = setup.shares.clone();
        let running = thread::spawn(move || shares.run_next());

        // The server takes the connection and never answers.
        let (mut stream, _) = listener.accept().unwrap();
        stream.read_exact(&mut [0; 4]).unwrap();
        setup.shares.cancel(1);

        running.join().unwrap();
        assert!(ended(setup.events.try_iter()).is_empty());
        // The connection is closed: reading it runs out.
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let _ = stream.write_all(b"");
        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).unwrap();
        assert!(setup.states().is_empty());
        assert!(setup.urls(1).is_empty());
    }
}
