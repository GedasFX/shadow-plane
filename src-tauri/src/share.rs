// Sharing a done clip: one upload at a time, in the order asked, and the links they gave. The list
// lives in memory, so closing the app drops it; only the links are stored.

use crate::clip_name;
use crate::jobs;
use crate::library::NO_GAME;
use crate::review::file_of;
use crate::settings;
use crate::source::{Sent, Source};
use crate::tokens::Tokens;
use crate::trim::{self, Cut, Trimmed};
use crate::youtube::Google;
use crate::youtube_upload::{self, Privacy, Video};
use crate::zipline_upload;
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::fs;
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    Zipline,
    Youtube,
}

impl Host {
    // As `share_link.host` has it.
    fn name(self) -> &'static str {
        match self {
            Host::Zipline => "zipline",
            Host::Youtube => "youtube",
        }
    }
}

// Where an upload goes, with what the user said of it: kept for Try again.
#[derive(Clone)]
enum Target {
    Zipline,
    Youtube(Video),
}

impl Target {
    fn host(&self) -> Host {
        match self {
            Target::Zipline => Host::Zipline,
            Target::Youtube(_) => Host::Youtube,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Upload {
    // The clip's job.
    pub id: i64,
    pub host: Host,
    pub state: State,
    // Why it failed: a house code, or the host's own message.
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
    pub host: Host,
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
    pub host: Host,
    pub url: String,
    // UTC, RFC 3339.
    pub created_at: String,
}

// A clip's links, newest first.
pub fn links(conn: &Connection, id: i64) -> rusqlite::Result<Vec<Link>> {
    let mut rows = conn.prepare(
        "SELECT url, created_at, host FROM share_link WHERE job_id = ?1 ORDER BY created_at DESC, id DESC",
    )?;
    let links = rows.query_map([id], |row| {
        let host: String = row.get(2)?;
        let host = match host.as_str() {
            "youtube" => Host::Youtube,
            _ => Host::Zipline,
        };

        Ok(Link {
            host,
            url: row.get(0)?,
            created_at: row.get(1)?,
        })
    })?;

    links.collect()
}

fn keep(conn: &Connection, id: i64, host: Host, url: &str) -> rusqlite::Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO share_link (job_id, host, url, created_at) VALUES (?1, ?2, ?3, ?4)",
        (id, host.name(), url, now),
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

fn library(conn: &Connection) -> Result<PathBuf, String> {
    let root = settings::get(conn, settings::LIBRARY).map_err(|e| e.to_string())?;

    Ok(root.ok_or("No library folder chosen yet")?.into())
}

// What YouTube's description says: the clip's game, and the day its original was recorded while that
// is in the index.
fn description(conn: &Connection, id: i64) -> rusqlite::Result<String> {
    let Some(job) = jobs::get(conn, id)? else {
        return Ok(String::new());
    };
    let modified_ms = conn
        .query_row(
            "SELECT modified_ms FROM source WHERE path = ?1",
            [&job.key],
            |row| row.get(0),
        )
        .optional()?;

    // YouTube refuses a description with < or >.
    let game = (job.game != NO_GAME).then(|| job.game.replace(['<', '>'], ""));
    let recorded = modified_ms.map(|ms| {
        let (at, _) = clip_name::recorded(file_of(&job.key), ms);
        format!("Originally recorded at {}", at.date())
    });
    let lines: Vec<String> = game.into_iter().chain(recorded).collect();

    Ok(lines.join("\n"))
}

// A clip's finished file; refused once the clip is deleted.
fn clip_file(conn: &Connection, id: i64) -> Result<PathBuf, String> {
    let root = library(conn)?;

    jobs::output_path(conn, &root, id).map_err(|e| e.to_string())
}

// The YouTube account and how uploads to it go.
pub struct Youtube {
    pub google: Arc<Google>,
    pub tokens: Box<dyn Tokens + Send + Sync>,
    pub limits: youtube_upload::Limits,
    // Where a trimmed original waits for its upload; emptied at start.
    pub trims: PathBuf,
}

struct Entry {
    upload: Upload,
    target: Target,
    // While it uploads: dropped with the entry, which ends the upload.
    cancel: Option<oneshot::Sender<()>>,
}

struct Shared {
    db: Arc<Mutex<Connection>>,
    tokens: Box<dyn Tokens + Send + Sync>,
    limits: zipline_upload::Limits,
    youtube: Youtube,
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

fn waiting(id: i64, target: Target) -> Entry {
    Entry {
        upload: Upload {
            id,
            host: target.host(),
            state: State::Waiting,
            error: None,
            sent: 0,
            total: 0,
            left_s: None,
        },
        target,
        cancel: None,
    }
}

impl Shares {
    pub fn new(
        db: Arc<Mutex<Connection>>,
        tokens: impl Tokens + Send + Sync + 'static,
        limits: zipline_upload::Limits,
        youtube: Youtube,
        emit: impl Fn(Event) + Send + Sync + 'static,
    ) -> Shares {
        // Only a crash leaves a trimmed file behind.
        let _ = fs::remove_dir_all(&youtube.trims);

        Shares {
            shared: Arc::new(Shared {
                db,
                tokens: Box::new(tokens),
                limits,
                youtube,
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

    pub fn share(&self, id: i64) -> Result<(), String> {
        self.queue(id, Target::Zipline)
    }

    pub fn share_youtube(&self, id: i64, title: &str, privacy: Privacy) -> Result<(), String> {
        let video = Video::new(title, privacy)?;

        self.queue(id, Target::Youtube(video))
    }

    // A clip with a failed upload starts over.
    fn queue(&self, id: i64, target: Target) -> Result<(), String> {
        clip_file(&self.shared.db.lock().unwrap(), id)?;
        {
            let mut list = self.list();
            let busy = |e: &Entry| e.upload.id == id && e.upload.state != State::Failed;
            if list.iter().any(busy) {
                return Err("upload.clip.active".to_string());
            }
            list.retain(|e| e.upload.id != id);
            list.push(waiting(id, target));
        }
        self.changed();

        Ok(())
    }

    // What a YouTube upload of the clip would send now; its turn decides again.
    pub fn sends_original(&self, id: i64) -> Result<bool, String> {
        Ok(self.cut(id)?.is_some())
    }

    fn cut(&self, id: i64) -> Result<Option<Cut>, String> {
        let conn = self.shared.db.lock().unwrap();
        let root = library(&conn)?;

        trim::original(&conn, &root, id).map_err(|e| e.to_string())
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
            let old = list.remove(at);
            list.push(waiting(id, old.target));
        }
        self.changed();
    }

    // Uploads the first waiting clip, if there is one.
    fn run_next(&self) -> bool {
        let (cancel, cancelled) = oneshot::channel();
        let (id, target) = {
            let mut list = self.list();
            let next = list.iter_mut().find(|e| e.upload.state == State::Waiting);
            let Some(entry) = next else { return false };
            entry.upload.state = State::Uploading;
            entry.cancel = Some(cancel);
            (entry.upload.id, entry.target.clone())
        };
        self.changed();

        // Dropping the upload's future is what stops it, stalled or not.
        let outcome = tauri::async_runtime::block_on(async {
            tokio::select! {
                _ = cancelled => None,
                result = self.upload(id, &target) => Some(result),
            }
        });
        if let Some(result) = outcome {
            self.finish(id, target.host(), result);
        }

        true
    }

    // A cancel that came in as the link did wins: nothing is stored.
    fn finish(&self, id: i64, host: Host, result: Result<String, String>) {
        let failed = {
            let mut list = self.list();
            if uploading(&mut list, id).is_none() {
                return;
            }
            let kept = result.and_then(|url| {
                keep(&self.shared.db.lock().unwrap(), id, host, &url).map_err(|e| e.to_string())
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
        (self.shared.emit)(Event::Ended(Ended { name, host, failed }));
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

    async fn upload(&self, id: i64, target: &Target) -> Result<String, String> {
        match target {
            Target::Zipline => {
                let (server, token) = self.signed_in()?;
                let path = clip_file(&self.shared.db.lock().unwrap(), id)?;
                let source = self.source(id, path).await?;
                let request = zipline_upload::Upload {
                    server,
                    token,
                    source,
                    sent: self.sent(id),
                    limits: self.shared.limits,
                };

                request.run().await
            }
            Target::Youtube(video) => {
                let youtube = &self.shared.youtube;
                let signed_in = youtube.tokens.get()?;
                let refresh_token = signed_in.ok_or("youtube.sign_in.missing")?;

                // Get the file to send; a trimmed one lasts as long as this.
                let clip = clip_file(&self.shared.db.lock().unwrap(), id)?;
                let trimmed = self.trimmed(id, &clip).await?;
                let path = trimmed.as_ref().map_or(clip, |t| t.0.clone());

                let description = description(&self.shared.db.lock().unwrap(), id);

                let request = youtube_upload::Upload {
                    google: youtube.google.clone(),
                    refresh_token,
                    video: video.clone(),
                    description: description.map_err(|e| e.to_string())?,
                    source: self.source(id, path).await?,
                    sent: self.sent(id),
                    limits: youtube.limits,
                };

                request.run().await
            }
        }
    }

    // The clip's original, trimmed, under the clip's file name; None when the clip itself is sent.
    async fn trimmed(&self, id: i64, clip: &Path) -> Result<Option<Trimmed>, String> {
        let Some(cut) = self.cut(id)? else {
            return Ok(None);
        };
        let name = clip.file_name().unwrap_or_default();

        let trimmed = trim::trim(&cut, self.shared.youtube.trims.join(name)).await?;

        Ok(Some(trimmed))
    }

    // The file to send, its size shown on the upload.
    async fn source(&self, id: i64, path: PathBuf) -> Result<Arc<Source>, String> {
        let source = Arc::new(Source::open(path).await?);
        if let Some(upload) = uploading(&mut self.list(), id) {
            upload.total = source.len;
        }

        Ok(source)
    }

    // Keeps the upload's position and tells of it, a few times a second at most.
    fn sent(&self, id: i64) -> Sent {
        let shares = self.clone();
        let started = Instant::now();
        let last = Mutex::new(None::<Instant>);

        Arc::new(move |bytes| {
            let Some(mut progress) = shares.reach(id, bytes) else {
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
        })
    }

    // None once the upload is cancelled.
    fn reach(&self, id: i64, bytes: u64) -> Option<Progress> {
        let mut list = self.list();
        let upload = uploading(&mut list, id)?;
        upload.sent = bytes.min(upload.total);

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
    use crate::trim::tests as trimming;
    use crate::youtube::tests::{Token as Refresh, google};
    use crate::youtube_upload::tests as youtube;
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
        setup_both(server, token, server, Some("refresh"))
    }

    fn setup_both(
        server: &str,
        token: Option<&'static str>,
        youtube_server: &str,
        refresh: Option<&str>,
    ) -> Setup {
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
        let account = Youtube {
            google: Arc::new(google(youtube_server)),
            tokens: Box::new(Refresh(Mutex::new(refresh.map(str::to_string)))),
            limits: youtube::quick(),
            trims: dir.path().join("trims"),
        };
        let shares = Shares::new(db.clone(), Token(token), quick(), account, move |event| {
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
            Event::Ended(Ended { name, failed, .. }) => Some((name, failed)),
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
            .finish(1, Host::Zipline, Ok("http://a.example.org/u/a.mp4".into()));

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

    fn hosts(setup: &Setup, id: i64) -> Vec<(Host, String)> {
        let links = links(&setup.db.lock().unwrap(), id).unwrap();

        links.into_iter().map(|l| (l.host, l.url)).collect()
    }

    #[test]
    fn both_hosts_share_one_queue_and_each_link_keeps_its_host() {
        let (server, _requests) = serve(accept);
        let (google, _sent) = youtube::server(|_| youtube::done());
        let setup = setup_both(&server, Some("secret"), &google, Some("refresh"));
        setup
            .shares
            .share_youtube(1, "Photo finish", Privacy::Public)
            .unwrap();
        // One upload per clip, whichever host.
        let active = Err("upload.clip.active".to_string());
        assert_eq!(setup.shares.share(1), active);
        setup.shares.share(2).unwrap();
        let queued: Vec<Host> = setup.shares.uploads().iter().map(|u| u.host).collect();
        assert_eq!(queued, [Host::Youtube, Host::Zipline]);

        while setup.shares.run_next() {}

        assert!(setup.states().is_empty());
        let link = (Host::Youtube, "https://youtu.be/abc".to_string());
        assert_eq!(hosts(&setup, 1), [link]);
        assert_eq!(
            hosts(&setup, 2),
            [(Host::Zipline, format!("{server}/u/a.mp4"))]
        );
        let told: Vec<Host> = setup
            .events
            .try_iter()
            .filter_map(|event| match event {
                Event::Ended(ended) => Some(ended.host),
                _ => None,
            })
            .collect();
        assert_eq!(told, [Host::Youtube, Host::Zipline]);
    }

    #[test]
    fn try_again_keeps_the_title_and_who_can_watch() {
        let mut starts = 0;
        let (google, requests) = serve(move |request, server| match request.line() {
            "POST /token HTTP/1.1" => reply("200 OK", r#"{"access_token":"a"}"#),
            line if line.starts_with("POST") => {
                starts += 1;
                match starts {
                    1 => reply("401 Unauthorized", ""),
                    _ => format!(
                        "HTTP/1.1 200 OK\r\nlocation: {server}/session\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                    ),
                }
            }
            _ => youtube::done(),
        });
        let setup = setup_both("http://127.0.0.1:1", None, &google, Some("refresh"));
        setup
            .shares
            .share_youtube(1, "Big jump", Privacy::Private)
            .unwrap();
        setup.shares.run_next();
        assert_eq!(setup.states(), [failed(1, "youtube.sign_in.refused")]);

        setup.shares.retry(1);
        setup.shares.run_next();

        assert!(setup.states().is_empty());
        let about: Vec<Vec<u8>> = requests
            .try_iter()
            .filter(|r| r.line().starts_with("POST /upload/"))
            .map(|r| r.body)
            .collect();
        assert_eq!(about.len(), 2);
        assert_eq!(about[0], about[1]);
        let sent = String::from_utf8_lossy(&about[1]).into_owned();
        assert!(
            sent.contains("Big jump") && sent.contains("private"),
            "{sent}"
        );
    }

    #[test]
    fn a_youtube_upload_needs_a_sign_in_and_a_title() {
        let (google, requests) = serve(accept);
        let setup = setup_both("http://127.0.0.1:1", None, &google, None);
        let untitled = Err("youtube.title.length".to_string());
        assert_eq!(setup.shares.share_youtube(1, "", Privacy::Public), untitled);
        assert!(setup.states().is_empty());

        setup
            .shares
            .share_youtube(1, "Photo finish", Privacy::Public)
            .unwrap();
        setup.shares.run_next();

        assert_eq!(setup.states(), [failed(1, "youtube.sign_in.missing")]);
        assert_eq!(requests.try_iter().count(), 0);
    }

    #[test]
    fn the_position_steps_back_when_youtube_kept_less() {
        let mut puts = 0;
        let (google, _requests) = youtube::server(move |_| {
            puts += 1;
            match puts {
                1 => String::new(),
                // Longer than the events are held apart, so the step back is told.
                2 => {
                    thread::sleep(PROGRESS_EVERY);
                    youtube::kept(40)
                }
                _ => youtube::done(),
            }
        });
        let setup = setup_both("http://127.0.0.1:1", None, &google, Some("refresh"));
        setup
            .shares
            .share_youtube(1, "Photo finish", Privacy::Public)
            .unwrap();

        setup.shares.run_next();

        let told: Vec<u64> = setup
            .events
            .try_iter()
            .filter_map(|event| match event {
                Event::Progress(progress) => Some(progress.sent),
                _ => None,
            })
            .collect();
        assert_eq!(told, [100, 40, 100]);
    }

    // Makes clip 1 these pieces of a 6 s recording `a.mp4`, which lies in `folder` of the library.
    fn recorded(setup: &Setup, folder: &str, pieces: &[(f64, f64)]) {
        let folder = setup.dir.path().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        trimming::recording(&folder.join("a.mp4"));
        let conn = setup.db.lock().unwrap();
        conn.execute(
            "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES ('a.mp4', 1, 1, 6, 320, 180, 30, 1)",
            [],
        )
        .unwrap();
        for (position, (start_s, end_s)) in pieces.iter().enumerate() {
            conn.execute(
                "INSERT INTO segment (clip_id, position, source, start_s, end_s) VALUES (1, ?1, 'a.mp4', ?2, ?3)",
                (position as i64, start_s, end_s),
            )
            .unwrap();
        }
    }

    // The bytes YouTube was sent for clip 1.
    fn sent_to_youtube(folder: &str, pieces: &[(f64, f64)]) -> Vec<u8> {
        let (google, requests) = youtube::server(|_| youtube::done());
        let setup = setup_both("http://127.0.0.1:1", None, &google, Some("refresh"));
        recorded(&setup, folder, pieces);
        let original = !matches!(pieces, [_, _, ..]) && folder != "elsewhere";
        assert_eq!(setup.shares.sends_original(1), Ok(original));
        setup
            .shares
            .share_youtube(1, "Photo finish", Privacy::Public)
            .unwrap();

        setup.shares.run_next();

        assert!(setup.states().is_empty(), "{:?}", setup.states());
        let body = requests
            .try_iter()
            .find(|r| r.line().starts_with("PUT"))
            .unwrap()
            .body;
        let sizes = setup.events.try_iter().filter_map(|event| match event {
            Event::Progress(progress) => Some(progress.total),
            _ => None,
        });
        assert_eq!(sizes.last(), Some(body.len() as u64));
        // The trimmed file is gone with the upload.
        let left = std::fs::read_dir(setup.dir.path().join("trims"));
        assert_eq!(left.map_or(0, Iterator::count), 0);

        body
    }

    #[test]
    fn youtube_gets_the_original_trimmed_for_one_piece_of_it() {
        for folder in ["", "_Bin"] {
            let body = sent_to_youtube(folder, &[(2.0, 4.0)]);

            assert_eq!(&body[4..8], b"ftyp");
        }
    }

    #[test]
    fn youtube_gets_the_finished_clip_for_a_join_or_without_the_original() {
        assert_eq!(sent_to_youtube("", &[(1.0, 2.0), (3.0, 4.0)]), bytes(100));
        assert_eq!(sent_to_youtube("elsewhere", &[(2.0, 4.0)]), bytes(100));
    }

    #[test]
    fn youtube_is_told_the_game_and_the_day_of_the_recording() {
        let described = |key: &str, game: Option<&str>, indexed: bool| {
            let (google, requests) = youtube::server(|_| youtube::done());
            let setup = setup_both("http://127.0.0.1:1", None, &google, Some("refresh"));
            {
                let conn = setup.db.lock().unwrap();
                let decision = "INSERT INTO decision (source, action, decided_at) VALUES (?1, 'queue', '2027-01-01')";
                conn.execute(decision, [key]).unwrap();
                let clip = "UPDATE clip SET decision_source = ?1, game = ?2 WHERE id = 1";
                conn.execute(clip, (key, game)).unwrap();
                let source = "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES (?1, 1, 1, 6, 320, 180, 30, 1)";
                if indexed {
                    conn.execute(source, [key]).unwrap();
                }
            }
            setup
                .shares
                .share_youtube(1, "Photo finish", Privacy::Public)
                .unwrap();

            setup.shares.run_next();

            let start = requests
                .try_iter()
                .find(|r| r.line().starts_with("POST /upload"))
                .unwrap();
            let about: serde_json::Value = serde_json::from_slice(&start.body).unwrap();

            about["snippet"]["description"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let peak = "PEAK/PEAK 2026.12.30 - 23.59.55.02.DVR.mp4";
        let loose = "PEAK 2026.12.30 - 23.59.55.02.DVR.mp4";
        let day = "Originally recorded at 2026-12-30";

        assert_eq!(described(peak, None, true), format!("PEAK\n{day}"));
        let renamed = described(peak, Some("<Make> Way"), true);
        assert_eq!(renamed, format!("Make Way\n{day}"));
        assert_eq!(described(loose, None, true), day);
        assert_eq!(described(peak, None, false), "PEAK");
    }

    #[test]
    fn a_failed_trim_fails_the_upload_and_sends_nothing() {
        let (google, requests) = serve(accept);
        let setup = setup_both("http://127.0.0.1:1", None, &google, Some("refresh"));
        recorded(&setup, "", &[(2.0, 4.0)]);
        std::fs::write(setup.dir.path().join("a.mp4"), b"not a video").unwrap();
        setup
            .shares
            .share_youtube(1, "Photo finish", Privacy::Public)
            .unwrap();

        setup.shares.run_next();

        assert_eq!(setup.states(), [failed(1, "upload.trim.failed")]);
        assert_eq!(requests.try_iter().count(), 0);
    }

    #[test]
    fn a_trimmed_file_left_by_a_crash_is_removed_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let trims = dir.path().join("trims");
        std::fs::create_dir_all(&trims).unwrap();
        std::fs::write(trims.join("1.mp4"), b"half").unwrap();
        let account = Youtube {
            google: Arc::new(google("http://127.0.0.1:1")),
            tokens: Box::new(Refresh(Mutex::new(None))),
            limits: youtube::quick(),
            trims: trims.clone(),
        };

        Shares::new(
            Arc::new(Mutex::new(db::memory())),
            Token(None),
            quick(),
            account,
            |_| {},
        );

        assert!(!trims.exists());
    }
}
