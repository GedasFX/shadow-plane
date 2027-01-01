// One file's upload to YouTube: a session for its title and visibility, then one streamed request,
// continued from what YouTube kept when the connection drops. Dropping the future cancels it.

use crate::source::{self, Sent, Source, TYPE};
use crate::youtube::{self, Google};
use chrono::NaiveDate;
use reqwest::{Client, Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

// YouTube's "Gaming".
const CATEGORY: &str = "20";
const UNREACHABLE: &str = "youtube.server.unreachable";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Privacy {
    Public,
    Unlisted,
    Private,
}

// What the user says of one upload.
#[derive(Debug, Clone, PartialEq)]
pub struct Video {
    pub title: String,
    pub privacy: Privacy,
}

impl Video {
    // YouTube's own limits on a title, checked before anything is sent.
    pub fn new(title: &str, privacy: Privacy) -> Result<Video, String> {
        let title = title.trim();
        if !(1..=100).contains(&title.chars().count()) {
            return Err("youtube.title.length".to_string());
        }
        if title.contains(['<', '>']) {
            return Err("youtube.title.characters".to_string());
        }

        Ok(Video {
            title: title.to_string(),
            privacy,
        })
    }
}

#[derive(Clone, Copy)]
pub struct Limits {
    // The wait before asking what arrived, and how long to go on with nothing moving or arriving.
    pub retry_every: Duration,
    pub give_up: Duration,
    // A request that moves no bytes for this long is a lost connection.
    pub silence: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            retry_every: Duration::from_secs(5),
            give_up: Duration::from_secs(600),
            silence: Duration::from_secs(120),
        }
    }
}

// What a request to the session came to.
enum Reply {
    // The video's id.
    Done(String),
    // YouTube has the first bytes up to here, and waits for the rest.
    Kept(u64),
    // No answer worth the name: ask again later.
    Lost,
}

pub struct Upload {
    pub google: Arc<Google>,
    pub refresh_token: String,
    pub video: Video,
    // The day its original was recorded, for the description.
    pub recorded_on: Option<NaiveDate>,
    pub source: Arc<Source>,
    pub sent: Sent,
    pub limits: Limits,
}

impl Upload {
    // The link, as soon as YouTube has the last byte: it may still be processing the video.
    pub async fn run(&self) -> Result<String, String> {
        let access = youtube::access_token(&self.google, &self.refresh_token).await?;
        let client = youtube::client()?;
        let session = self.start(&client, &access).await?;

        let id = self.deliver(&client, &session).await?;

        Ok(format!("https://youtu.be/{id}"))
    }

    // The session's address, which takes the file without a token.
    async fn start(&self, client: &Client, access: &str) -> Result<String, String> {
        let url = format!(
            "{}/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status",
            self.google.api_url
        );
        let description = self
            .recorded_on
            .map_or(String::new(), |day| format!("Originally recorded at {day}"));
        let about = json!({
            "snippet": {
                "title": self.video.title,
                "description": description,
                "categoryId": CATEGORY,
            },
            "status": { "privacyStatus": self.video.privacy, "selfDeclaredMadeForKids": false },
        });
        let request = client
            .post(url)
            .bearer_auth(access)
            .header("x-upload-content-length", self.source.len)
            .header("x-upload-content-type", TYPE)
            .json(&about)
            .timeout(Duration::from_secs(30));

        // Read the session's address from YouTube's reply
        let reply = request.send().await.map_err(|_| UNREACHABLE)?;
        if !reply.status().is_success() {
            return Err(refusal(reply).await);
        }
        let session = reply.headers().get(header::LOCATION);
        let session = session.and_then(|s| s.to_str().ok()).map(str::to_string);

        session.ok_or_else(|| "YouTube gave no upload address".to_string())
    }

    // Sends the file until YouTube has all of it, and gives the video's id.
    async fn deliver(&self, client: &Client, session: &str) -> Result<String, String> {
        let mut from = 0;
        let mut most = 0;
        let mut idle = Duration::ZERO;

        loop {
            let (reply, quiet) = self.send(client, session, from).await?;
            if let Reply::Done(id) = reply {
                return Ok(id);
            }
            // Bytes that were still going out don't count as time without progress.
            idle += quiet;

            // Ask what arrived until there is something to go on from
            from = loop {
                let since = Instant::now();

                tokio::time::sleep(self.limits.retry_every).await;

                let reply = self.ask(client, session).await?;
                idle += since.elapsed();

                match reply {
                    Reply::Done(id) => return Ok(id),
                    Reply::Kept(kept) if kept < self.source.len => {
                        if kept > most {
                            (most, idle) = (kept, Duration::ZERO);
                        }
                        break kept;
                    }
                    _ if idle >= self.limits.give_up => return Err(UNREACHABLE.to_string()),
                    _ => {}
                }
            };
            if idle >= self.limits.give_up {
                return Err(UNREACHABLE.to_string());
            }
            (self.sent)(from);
        }
    }

    // One request carrying the file from `from` to its end, streamed from disk. Also gives how long no
    // bytes had moved when it ended.
    async fn send(
        &self,
        client: &Client,
        session: &str,
        from: u64,
    ) -> Result<(Reply, Duration), String> {
        // Stream the rest of the file, noting each block
        let total = self.source.len;
        let moved = Arc::new(Mutex::new(Instant::now()));
        let sent: Sent = Arc::new({
            let (moved, sent) = (moved.clone(), self.sent.clone());
            move |bytes| {
                sent(bytes);
                *moved.lock().unwrap() = Instant::now();
            }
        });
        let (body, broken) = source::body(&self.source, from, total, &sent);
        let mut request = client
            .put(session)
            .header(header::CONTENT_TYPE, TYPE)
            .header(header::CONTENT_LENGTH, total - from)
            .body(body);
        if from > 0 {
            let range = format!("bytes {from}-{}/{total}", total - 1);
            request = request.header(header::CONTENT_RANGE, range);
        }

        let silent = async {
            loop {
                let until = *moved.lock().unwrap() + self.limits.silence;
                if Instant::now() >= until {
                    return;
                }
                tokio::time::sleep_until(until).await;
            }
        };
        let reply = tokio::select! {
            reply = async { read(request.send().await.ok()).await } => reply,
            _ = silent => Ok(Reply::Lost),
        };
        if let Some(code) = broken.lock().unwrap().take() {
            return Err(code);
        }

        let quiet = moved.lock().unwrap().elapsed();

        Ok((reply?, quiet))
    }

    async fn ask(&self, client: &Client, session: &str) -> Result<Reply, String> {
        let request = client
            .put(session)
            .header(
                header::CONTENT_RANGE,
                format!("bytes */{}", self.source.len),
            )
            .header(header::CONTENT_LENGTH, 0)
            .timeout(Duration::from_secs(30).min(self.limits.silence));

        read(request.send().await.ok()).await
    }
}

async fn read(reply: Option<Response>) -> Result<Reply, String> {
    let Some(reply) = reply else {
        return Ok(Reply::Lost);
    };

    match reply.status().as_u16() {
        200 | 201 => {
            let Ok(video) = reply.json::<Value>().await else {
                return Ok(Reply::Lost);
            };
            let id = video["id"].as_str().ok_or("YouTube gave no link")?;

            Ok(Reply::Done(id.to_string()))
        }
        308 => {
            let range = reply.headers().get(header::RANGE);
            let last = range
                .and_then(|r| r.to_str().ok())
                .and_then(|r| r.rsplit_once('-'))
                .and_then(|(_, last)| last.parse::<u64>().ok());

            Ok(Reply::Kept(last.map_or(0, |last| last + 1)))
        }
        500 | 502 | 503 | 504 => Ok(Reply::Lost),
        _ => Err(refusal(reply).await),
    }
}

// Google's refusal, as a failure the page can tell apart.
async fn refusal(reply: Response) -> String {
    // Read the reason Google gives
    let status = reply.status();
    let body: Value = reply.json().await.unwrap_or_default();
    let error = &body["error"];
    let reason = error["errors"][0]["reason"].as_str().unwrap_or_default();

    let code = match (reason, status) {
        // Also a 401, so it is told by its reason first.
        ("youtubeSignupRequired", _) => "youtube.channel.missing",
        ("uploadLimitExceeded" | "quotaExceeded", _) => "youtube.upload.limit",
        (_, StatusCode::UNAUTHORIZED) => "youtube.sign_in.refused",
        _ if status.is_server_error() => UNREACHABLE,
        _ => {
            let message = error["message"].as_str().map(str::to_string);
            return message.unwrap_or_else(|| format!("YouTube answered {status}"));
        }
    };

    code.to_string()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::youtube::tests::google;
    use crate::zipline_upload::tests::{Request, bytes, reply, serve};
    use std::io::Read;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::mpsc;

    const MIB: u64 = 1024 * 1024;

    pub fn quick() -> Limits {
        Limits {
            retry_every: Duration::from_millis(10),
            // Long, so that a slow machine doesn't end a test that isn't about giving up.
            give_up: Duration::from_secs(5),
            silence: Duration::from_secs(5),
        }
    }

    fn impatient() -> Limits {
        Limits {
            give_up: Duration::from_millis(500),
            ..quick()
        }
    }

    fn session(server: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nlocation: {server}/session\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        )
    }

    pub fn kept(bytes: u64) -> String {
        let range = match bytes {
            0 => String::new(),
            n => format!("range: bytes=0-{}\r\n", n - 1),
        };

        format!(
            "HTTP/1.1 308 Resume Incomplete\r\n{range}content-length: 0\r\nconnection: close\r\n\r\n"
        )
    }

    // Google as far as the session, and `put` for each request to it.
    pub fn server(
        mut put: impl FnMut(&Request) -> String + Send + 'static,
    ) -> (String, mpsc::Receiver<Request>) {
        serve(move |request, server| match request.line() {
            "POST /token HTTP/1.1" => reply("200 OK", r#"{"access_token":"access"}"#),
            line if line.starts_with("POST /upload/") => session(server),
            _ => put(request),
        })
    }

    pub fn done() -> String {
        reply("200 OK", r#"{"id":"abc"}"#)
    }

    fn is_question(request: &Request) -> bool {
        request
            .header("content-range")
            .is_some_and(|r| r.starts_with("bytes */"))
    }

    struct Run {
        result: Result<String, String>,
        // Every position told, in order.
        sent: Vec<u64>,
    }

    fn file(len: u64) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.mp4");
        std::fs::write(&path, bytes(len)).unwrap();

        (dir, path)
    }

    fn upload(server: &str, path: PathBuf, limits: Limits) -> Run {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let told = sent.clone();

        let result = tauri::async_runtime::block_on(async {
            let upload = Upload {
                google: Arc::new(google(server)),
                refresh_token: "refresh".to_string(),
                video: Video::new("Photo finish", Privacy::Unlisted)?,
                recorded_on: NaiveDate::from_ymd_opt(2026, 12, 30),
                source: Arc::new(Source::open(path).await?),
                sent: Arc::new(move |n| told.lock().unwrap().push(n)),
                limits,
            };
            upload.run().await
        });
        let sent = sent.lock().unwrap().clone();

        Run { result, sent }
    }

    #[test]
    fn a_file_goes_in_one_request_to_the_session_and_gets_its_link() {
        let (_dir, path) = file(3 * MIB);
        let (server, requests) = server(|_| done());

        let run = upload(&server, path, quick());

        assert_eq!(run.result, Ok("https://youtu.be/abc".to_string()));
        assert_eq!(run.sent, [MIB, 2 * MIB, 3 * MIB]);
        let token = requests.recv().unwrap();
        let form = String::from_utf8_lossy(&token.body).into_owned();
        assert!(form.contains("grant_type=refresh_token"), "{form}");
        assert!(form.contains("client_secret=hush"), "{form}");
        let start = requests.recv().unwrap();
        assert_eq!(
            start.line(),
            "POST /upload/youtube/v3/videos?uploadType=resumable&part=snippet,status HTTP/1.1"
        );
        assert_eq!(start.header("authorization"), Some("Bearer access"));
        assert_eq!(start.header("x-upload-content-length"), Some("3145728"));
        assert_eq!(start.header("x-upload-content-type"), Some("video/mp4"));
        let about: Value = serde_json::from_slice(&start.body).unwrap();
        let expected = json!({
            "snippet": {
                "title": "Photo finish",
                "description": "Originally recorded at 2026-12-30",
                "categoryId": "20",
            },
            "status": { "privacyStatus": "unlisted", "selfDeclaredMadeForKids": false },
        });
        assert_eq!(about, expected);
        let put = requests.recv().unwrap();
        assert_eq!(put.line(), "PUT /session HTTP/1.1");
        assert_eq!(put.header("authorization"), None);
        assert_eq!(put.header("content-range"), None);
        assert!(put.body == bytes(3 * MIB));
    }

    #[test]
    fn a_lost_connection_goes_on_from_what_youtube_kept() {
        for lost in [
            String::new(),
            reply("500 Internal Server Error", ""),
            reply("502 Bad Gateway", ""),
            reply("503 Service Unavailable", ""),
            reply("504 Gateway Timeout", ""),
        ] {
            let (_dir, path) = file(3 * MIB);
            let mut puts = 0;
            let first = lost.clone();
            let (server, requests) = server(move |_| {
                puts += 1;
                match puts {
                    1 => first.clone(),
                    2 => kept(MIB / 2),
                    _ => done(),
                }
            });

            let run = upload(&server, path, quick());

            assert!(run.result.is_ok(), "{lost:?} {:?}", run.result);
            // The position steps back to what was kept.
            let told = [MIB, 2 * MIB, 3 * MIB, MIB / 2];
            assert_eq!(run.sent[..4], told, "{lost:?}");
            assert_eq!(run.sent.last(), Some(&(3 * MIB)));
            let puts: Vec<Request> = requests.try_iter().skip(2).collect();
            assert!(is_question(&puts[1]), "{}", puts[1].head);
            assert_eq!(puts[1].header("content-range"), Some("bytes */3145728"));
            assert_eq!(puts[1].header("authorization"), None);
            assert_eq!(
                puts[2].header("content-range"),
                Some("bytes 524288-3145727/3145728")
            );
            assert!(puts[2].body == bytes(3 * MIB)[MIB as usize / 2..]);
        }
    }

    #[test]
    fn nothing_kept_starts_over_and_a_lost_last_reply_is_asked_for() {
        let (_dir, path) = file(10);
        let mut puts = 0;
        let (server, requests) = server(move |_| {
            puts += 1;
            match puts {
                2 => kept(0),
                4 => done(),
                _ => String::new(),
            }
        });

        let run = upload(&server, path, quick());

        assert!(run.result.is_ok(), "{:?}", run.result);
        let puts: Vec<Request> = requests.try_iter().skip(2).collect();
        assert_eq!(puts.len(), 4);
        assert_eq!(puts[2].header("content-range"), None);
        assert!(puts[2].body == bytes(10));
        assert!(is_question(&puts[3]));
    }

    #[test]
    fn it_gives_up_only_once_nothing_new_arrives() {
        // Each cut leaves a byte more: longer in all than `give_up`, and still going.
        let (_dir, path) = file(100);
        let mut arrived = 0;
        let (server, _requests) = server(move |request| {
            if !is_question(request) {
                return String::new();
            }
            arrived += 1;
            std::thread::sleep(Duration::from_millis(80));
            match arrived < 8 {
                true => kept(arrived),
                false => done(),
            }
        });
        assert!(upload(&server, path.clone(), impatient()).result.is_ok());

        let (server, requests) = self::server(|request| match is_question(request) {
            true => kept(5),
            false => String::new(),
        });
        let started = Instant::now();
        let run = upload(&server, path, impatient());

        assert_eq!(run.result, Err(UNREACHABLE.to_string()));
        assert!(started.elapsed() >= impatient().give_up);
        assert!(requests.try_iter().count() > 4);

        // Requests that take the file and go quiet count towards it too.
        let (server, requests) = self::server(|request| match is_question(request) {
            true => kept(0),
            false => {
                std::thread::sleep(impatient().give_up);
                String::new()
            }
        });
        let (_dir, path) = file(100);
        assert_eq!(
            upload(&server, path, impatient()).result,
            Err(UNREACHABLE.to_string())
        );
        assert!(requests.try_iter().count() <= 4);
    }

    #[test]
    fn the_time_a_request_takes_is_not_time_without_progress() {
        // Three blocks, each slow to go out, so every request outlasts `give_up`.
        let (_dir, path) = file(3 * MIB);
        let mut puts = 0;
        let (server, _requests) = server(move |_| {
            puts += 1;
            match puts {
                2 => kept(0),
                5 => kept(5),
                6 => done(),
                _ => String::new(),
            }
        });

        let result = tauri::async_runtime::block_on(async {
            let upload = Upload {
                google: Arc::new(google(&server)),
                refresh_token: "refresh".to_string(),
                video: Video::new("Photo finish", Privacy::Public)?,
                recorded_on: NaiveDate::from_ymd_opt(2026, 12, 30),
                source: Arc::new(Source::open(path).await?),
                sent: Arc::new(|_| std::thread::sleep(impatient().give_up / 2)),
                limits: impatient(),
            };
            upload.run().await
        });

        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn a_connection_that_goes_silent_is_a_lost_one() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stalled = format!("http://{}/session", listener.local_addr().unwrap());
        // Takes the file and says nothing; the question on the next connection is answered.
        std::thread::spawn(move || {
            let (mut silent, _) = listener.accept().unwrap();
            silent.read_exact(&mut [0; 4]).unwrap();
            let (mut asked, _) = listener.accept().unwrap();
            asked.read_exact(&mut [0; 4]).unwrap();
            std::io::Write::write_all(&mut asked, done().as_bytes()).unwrap();
            std::thread::sleep(Duration::from_secs(5));
        });
        let (server, _requests) = serve(move |request, _| match request.line() {
            "POST /token HTTP/1.1" => reply("200 OK", r#"{"access_token":"access"}"#),
            _ => format!(
                "HTTP/1.1 200 OK\r\nlocation: {stalled}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            ),
        });
        let (_dir, path) = file(10);
        let limits = Limits {
            silence: Duration::from_millis(200),
            ..quick()
        };

        let run = upload(&server, path, limits);

        assert!(run.result.is_ok(), "{:?}", run.result);
    }

    fn refused(status: &str, reason: &str) -> String {
        let body = format!(r#"{{"error":{{"message":"No.","errors":[{{"reason":"{reason}"}}]}}}}"#);

        reply(status, &body)
    }

    #[test]
    fn a_refusal_is_told_apart() {
        let (_dir, path) = file(10);
        for (status, reason, code) in [
            (
                "401 Unauthorized",
                "youtubeSignupRequired",
                "youtube.channel.missing",
            ),
            ("401 Unauthorized", "authError", "youtube.sign_in.refused"),
            (
                "400 Bad Request",
                "uploadLimitExceeded",
                "youtube.upload.limit",
            ),
            ("403 Forbidden", "quotaExceeded", "youtube.upload.limit"),
            ("503 Service Unavailable", "backendError", UNREACHABLE),
            ("400 Bad Request", "invalidTitle", "No."),
        ] {
            let (server, requests) = serve(move |request, _| match request.line() {
                "POST /token HTTP/1.1" => reply("200 OK", r#"{"access_token":"access"}"#),
                _ => refused(status, reason),
            });

            let run = upload(&server, path.clone(), quick());

            assert_eq!(run.result, Err(code.to_string()), "{status} {reason}");
            assert_eq!(requests.try_iter().count(), 2, "{status} {reason}");
        }

        // The same from the session, where a retry would not help.
        let (server, requests) = server(|_| refused("404 Not Found", "notFound"));
        assert_eq!(
            upload(&server, path, quick()).result,
            Err("No.".to_string())
        );
        assert_eq!(requests.try_iter().count(), 3);
    }

    #[test]
    fn a_server_that_isnt_there_is_not_reached() {
        let (_dir, path) = file(10);

        let run = upload("http://127.0.0.1:1", path, quick());

        assert_eq!(run.result, Err(UNREACHABLE.to_string()));
    }

    #[test]
    fn a_file_deleted_mid_upload_fails_it_by_name() {
        let (_dir, path) = file(3 * MIB);
        let (server, _requests) = server(|_| done());
        let gone = path.clone();

        let result = tauri::async_runtime::block_on(async {
            let upload = Upload {
                google: Arc::new(google(&server)),
                refresh_token: "refresh".to_string(),
                video: Video::new("Photo finish", Privacy::Public)?,
                recorded_on: NaiveDate::from_ymd_opt(2026, 12, 30),
                source: Arc::new(Source::open(path).await?),
                sent: Arc::new(move |_| {
                    let _ = std::fs::remove_file(&gone);
                }),
                limits: quick(),
            };
            upload.run().await
        });

        assert_eq!(result, Err("upload.file.gone".to_string()));
    }

    #[test]
    fn a_title_youtube_would_refuse_is_refused_here() {
        let long = "é".repeat(100);
        let titled = Video::new(&format!(" {long} "), Privacy::Public).unwrap();
        assert_eq!(titled.title, long);

        for (title, code) in [
            ("", "youtube.title.length"),
            ("  ", "youtube.title.length"),
            (&"a".repeat(101), "youtube.title.length"),
            ("a < b", "youtube.title.characters"),
            ("a > b", "youtube.title.characters"),
        ] {
            let refused = Video::new(title, Privacy::Public);
            assert_eq!(refused, Err(code.to_string()), "{title}");
        }
    }
}
