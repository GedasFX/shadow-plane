// One file's upload to Zipline, until its link opens. Dropping the future cancels it.

use futures_util::stream;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::multipart::{Form, Part};
use reqwest::redirect::Policy;
use reqwest::{Body, Client, RequestBuilder, Response, Url, header};
use serde_json::Value;
use std::io::{self, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::time::Instant;

const MIB: u64 = 1024 * 1024;
const BLOCK: u64 = MIB;
const TYPE: &str = "video/mp4";

#[derive(Clone, Copy)]
pub struct Limits {
    // A file up to this size goes in one request: Cloudflare refuses one over 100 MB.
    pub single: u64,
    pub part: u64,
    // How often the link is asked for, and for how long.
    pub link_every: Duration,
    pub link_for: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            single: 95 * MIB,
            part: 25 * MIB,
            link_every: Duration::from_secs(1),
            link_for: Duration::from_secs(600),
        }
    }
}

// The file as it was when the upload started. It is opened for each block and never held, so a delete
// or a re-encode goes through, and a block of another file is never sent.
pub struct Source {
    path: PathBuf,
    pub len: u64,
    modified: Option<SystemTime>,
}

fn unreadable(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "upload.file.gone".to_string(),
        io::ErrorKind::UnexpectedEof => "upload.file.changed".to_string(),
        _ => e.to_string(),
    }
}

impl Source {
    pub async fn open(path: PathBuf) -> Result<Source, String> {
        let found = tokio::fs::metadata(&path).await.map_err(unreadable)?;

        Ok(Source {
            path,
            len: found.len(),
            modified: found.modified().ok(),
        })
    }

    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();

        name.to_string_lossy().into_owned()
    }

    async fn read(&self, offset: u64, most: u64) -> Result<Vec<u8>, String> {
        let mut file = tokio::fs::File::open(&self.path)
            .await
            .map_err(unreadable)?;
        let found = file.metadata().await.map_err(unreadable)?;
        if found.len() != self.len || found.modified().ok() != self.modified {
            return Err("upload.file.changed".to_string());
        }

        let mut block = vec![0; most.min(self.len - offset) as usize];
        file.seek(SeekFrom::Start(offset))
            .await
            .map_err(unreadable)?;
        file.read_exact(&mut block).await.map_err(unreadable)?;

        Ok(block)
    }
}

pub type Sent = Arc<dyn Fn(u64) + Send + Sync>;

pub struct Upload {
    // The signed-in server and its token; the token goes nowhere else.
    pub server: String,
    pub token: String,
    pub source: Arc<Source>,
    // Gets the size of each block as it goes out.
    pub sent: Sent,
    pub limits: Limits,
}

impl Upload {
    // The link, once it opens.
    pub async fn run(&self) -> Result<String, String> {
        // No total time limit, and no redirects: a login in front of the server answers with one.
        let client = Client::builder()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;

        let reply = match self.source.len <= self.limits.single {
            true => self.whole(&client).await?,
            false => self.parts(&client).await?,
        };
        let link = reply["files"][0]["url"]
            .as_str()
            .ok_or("Zipline gave no link")?;

        self.opened(&client, link).await?;

        Ok(link.to_string())
    }

    async fn whole(&self, client: &Client) -> Result<Value, String> {
        let request = client.post(format!("{}/api/upload", self.server));

        self.send(request, 0, self.source.len).await
    }

    // The last part's reply has the link.
    async fn parts(&self, client: &Client) -> Result<Value, String> {
        let url = format!("{}/api/upload/partial", self.server);
        let total = self.source.len;
        let name = utf8_percent_encode(&self.source.name(), NON_ALPHANUMERIC).to_string();
        let mut start = 0;
        let mut token = None;

        loop {
            let end = (start + self.limits.part).min(total);
            let range = format!("bytes {start}-{}/{total}", end - 1);
            let mut request = client
                .post(&url)
                .header(header::CONTENT_RANGE, range)
                .header("x-zipline-p-filename", &name)
                .header("x-zipline-p-content-type", TYPE)
                .header("x-zipline-p-content-length", total)
                .header("x-zipline-p-lastchunk", (end == total).to_string());
            if let Some(token) = &token {
                request = request.header("x-zipline-p-token", token);
            }
            let reply = self.send(request, start, end).await?;
            if end == total {
                return Ok(reply);
            }

            let next = reply["partialToken"].as_str();
            token = Some(next.ok_or("Zipline gave no part token")?.to_string());
            start = end;
        }
    }

    // One request carrying the file's bytes from `start` to `end`, streamed from disk.
    async fn send(&self, request: RequestBuilder, start: u64, end: u64) -> Result<Value, String> {
        let broken = Arc::new(Mutex::new(None));
        let blocks = stream::unfold(start, {
            let (source, sent, broken) = (self.source.clone(), self.sent.clone(), broken.clone());
            move |offset| {
                let (source, sent, broken) = (source.clone(), sent.clone(), broken.clone());
                async move {
                    if offset >= end {
                        return None;
                    }
                    match source.read(offset, BLOCK.min(end - offset)).await {
                        Ok(block) => {
                            let next = offset + block.len() as u64;
                            sent(block.len() as u64);
                            Some((Ok(block), next))
                        }
                        Err(code) => {
                            *broken.lock().unwrap() = Some(code);
                            Some((Err(io::Error::other("unreadable")), end))
                        }
                    }
                }
            }
        });
        let part = Part::stream_with_length(Body::wrap_stream(blocks), end - start)
            .file_name(self.source.name())
            .mime_str(TYPE)
            .map_err(|e| e.to_string())?;
        // The name as it is: Zipline takes the file's extension and, set so, its name from it.
        let form = Form::new().percent_encode_noop().part("file", part);

        let reply = request
            .header(header::AUTHORIZATION, &self.token)
            .multipart(form)
            .send()
            .await;
        if let Some(code) = broken.lock().unwrap().take() {
            return Err(code);
        }

        answer(reply.map_err(|_| "zipline.server.unreachable")?).await
    }

    // Zipline answers before it has joined a file sent in parts. The link may be on another host, so it
    // is asked for without the token.
    async fn opened(&self, client: &Client, link: &str) -> Result<(), String> {
        let link = Url::parse(link).map_err(|e| e.to_string())?;
        let until = Instant::now() + self.limits.link_for;

        while Instant::now() < until {
            if opens(client, link.clone()).await {
                return Ok(());
            }
            tokio::time::sleep(self.limits.link_every).await;
        }

        Err("zipline.link.unopened".to_string())
    }
}

async fn ask(client: &Client, url: Url) -> Option<Response> {
    let request = client.get(url).timeout(Duration::from_secs(30));

    request.send().await.ok()
}

// The body is never read: the status says enough.
async fn opens(client: &Client, link: Url) -> bool {
    let Some(mut reply) = ask(client, link.clone()).await else {
        return false;
    };

    // With the account's viewer on, the link leads to a page that loads even while the file is missing.
    let to = reply.headers().get(header::LOCATION);
    let viewed = to
        .and_then(|to| to.to_str().ok())
        .and_then(|to| to.split_once("/view/"));
    if let Some((_, name)) = viewed {
        let Ok(raw) = link.join(&format!("/raw/{name}")) else {
            return false;
        };
        let Some(file) = ask(client, raw).await else {
            return false;
        };
        reply = file;
    }

    reply.status().is_success()
}

// Zipline's reply, or the failure the page can tell apart.
async fn answer(reply: Response) -> Result<Value, String> {
    let status = reply.status();
    let body: Value = reply.json().await.unwrap_or_default();

    let code = match status.as_u16() {
        200 => return Ok(body),
        401 | 403 => "zipline.token.refused",
        300..=399 => "zipline.server.login",
        413 => "zipline.file.too_big",
        _ => {
            let message = body["error"].as_str().map(str::to_string);
            return Err(message.unwrap_or_else(|| format!("Zipline answered {status}")));
        }
    };

    Err(code.to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;

    pub struct Request {
        pub head: String,
        pub body: Vec<u8>,
    }

    impl Request {
        pub fn line(&self) -> &str {
            self.head.lines().next().unwrap_or_default()
        }

        pub fn header(&self, name: &str) -> Option<&str> {
            let mut lines = self.head.lines();

            lines.find_map(|line| line.strip_prefix(&format!("{name}: ")))
        }

        // The bytes of the multipart body's one file.
        pub fn file(&self) -> &[u8] {
            let at = self.body.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let boundary = self.body.windows(2).position(|w| w == b"\r\n").unwrap();

            // The body ends "\r\n--boundary--\r\n".
            &self.body[at + 4..self.body.len() - boundary - 6]
        }
    }

    fn read(stream: &TcpStream) -> Option<Request> {
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .map_or(0, |n| n.parse().unwrap());
        let mut body = vec![0; length];
        reader.read_exact(&mut body).ok()?;

        Some(Request { head, body })
    }

    pub fn reply(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    // A server answering each request with what `answer` makes of it, given its own address; hands
    // back that address and the requests.
    pub fn serve(
        mut answer: impl FnMut(&Request, &str) -> String + Send + 'static,
    ) -> (String, mpsc::Receiver<Request>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let (seen, requests) = mpsc::channel();
        let address = server.clone();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let Some(request) = read(&stream) else {
                    continue;
                };
                let answer = answer(&request, &address);
                let _ = seen.send(request);
                let _ = stream.write_all(answer.as_bytes());
            }
        });

        (server, requests)
    }

    // A reply to an upload's request, with the link on `server`.
    pub fn linked(server: &str) -> String {
        reply(
            "200 OK",
            &format!(r#"{{"files":[{{"url":"{server}/u/a.mp4"}}],"partialToken":"next"}}"#),
        )
    }

    // Takes every upload and opens every link.
    pub fn accept(request: &Request, server: &str) -> String {
        match request.line().starts_with("GET") {
            true => reply("200 OK", ""),
            false => linked(server),
        }
    }

    pub fn quick() -> Limits {
        Limits {
            single: 3 * MIB,
            part: 2 * MIB,
            link_every: Duration::from_millis(10),
            link_for: Duration::from_millis(100),
        }
    }

    pub fn bytes(len: u64) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    fn upload(server: &str, file: &Path) -> (Result<String, String>, u64) {
        let sent = Arc::new(AtomicU64::new(0));
        let count = sent.clone();

        let result = tauri::async_runtime::block_on(async {
            let upload = Upload {
                server: server.to_string(),
                token: "secret".to_string(),
                source: Arc::new(Source::open(file.to_path_buf()).await?),
                sent: Arc::new(move |n| {
                    count.fetch_add(n, Ordering::SeqCst);
                }),
                limits: quick(),
            };
            upload.run().await
        });

        (result, sent.load(Ordering::SeqCst))
    }

    fn file(len: u64) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("PEAK a b.mp4");
        std::fs::write(&path, bytes(len)).unwrap();

        (dir, path)
    }

    #[test]
    fn a_small_file_goes_in_one_request_and_the_link_is_asked_without_the_token() {
        let (_dir, path) = file(3 * MIB);
        let (server, requests) = serve(accept);

        let (link, sent) = upload(&server, &path);

        assert_eq!(link, Ok(format!("{server}/u/a.mp4")));
        assert_eq!(sent, 3 * MIB);
        let post = requests.recv().unwrap();
        assert_eq!(post.line(), "POST /api/upload HTTP/1.1");
        assert_eq!(post.header("authorization"), Some("secret"));
        assert!(post.file() == bytes(3 * MIB));
        assert!(String::from_utf8_lossy(&post.body[..300]).contains(r#"filename="PEAK a b.mp4""#));
        let get = requests.recv().unwrap();
        assert_eq!(get.line(), "GET /u/a.mp4 HTTP/1.1");
        assert_eq!(get.header("authorization"), None);
    }

    #[test]
    fn a_big_file_goes_in_parts_in_order_each_with_the_last_ones_token() {
        let len = 5 * MIB;
        let (_dir, path) = file(len);
        let (server, requests) = serve(accept);

        let (link, sent) = upload(&server, &path);

        assert!(link.is_ok(), "{link:?}");
        assert_eq!(sent, len);
        let parts: Vec<Request> = requests.try_iter().take(3).collect();
        let ranges: Vec<_> = parts.iter().map(|p| p.header("content-range")).collect();
        assert_eq!(
            ranges,
            [
                Some("bytes 0-2097151/5242880"),
                Some("bytes 2097152-4194303/5242880"),
                Some("bytes 4194304-5242879/5242880"),
            ]
        );
        for (i, part) in parts.iter().enumerate() {
            assert_eq!(part.line(), "POST /api/upload/partial HTTP/1.1");
            assert_eq!(part.header("authorization"), Some("secret"));
            assert_eq!(
                part.header("x-zipline-p-filename"),
                Some("PEAK%20a%20b%2Emp4")
            );
            assert_eq!(part.header("x-zipline-p-content-type"), Some("video/mp4"));
            assert_eq!(part.header("x-zipline-p-content-length"), Some("5242880"));
            let last = (i == 2).to_string();
            assert_eq!(part.header("x-zipline-p-lastchunk"), Some(last.as_str()));
            assert_eq!(part.header("x-zipline-p-token"), (i > 0).then_some("next"));
        }
        let whole: Vec<u8> = parts.iter().flat_map(|p| p.file().to_vec()).collect();
        assert!(whole == bytes(len));
    }

    #[test]
    fn a_refusal_is_told_apart() {
        let (_dir, path) = file(10);
        for (status, body, code) in [
            ("401 Unauthorized", "", "zipline.token.refused"),
            ("403 Forbidden", "", "zipline.token.refused"),
            ("302 Found", "", "zipline.server.login"),
            ("413 Payload Too Large", "", "zipline.file.too_big"),
            (
                "400 Bad Request",
                r#"{"error":"E1006: no mp4"}"#,
                "E1006: no mp4",
            ),
            (
                "502 Bad Gateway",
                "<html>",
                "Zipline answered 502 Bad Gateway",
            ),
        ] {
            let (server, requests) = serve(move |_, _| reply(status, body));

            let (result, _) = upload(&server, &path);

            assert_eq!(result, Err(code.to_string()), "{status}");
            assert_eq!(requests.try_iter().count(), 1, "{status}");
        }
    }

    #[test]
    fn a_server_that_isnt_there_is_not_reached() {
        let (_dir, path) = file(10);
        // A port nothing listens on; a freed one could go to another test's server.
        let (result, _) = upload("http://127.0.0.1:1", &path);

        assert_eq!(result, Err("zipline.server.unreachable".to_string()));
    }

    #[test]
    fn the_link_is_waited_for_and_given_up_on() {
        let (_dir, path) = file(10);
        let mut asked = 0;
        let (server, requests) = serve(move |request, server| {
            if request.line().starts_with("POST") {
                return linked(server);
            }
            asked += 1;
            match asked < 3 {
                true => reply("404 Not Found", ""),
                false => reply("200 OK", ""),
            }
        });
        assert!(upload(&server, &path).0.is_ok());
        assert_eq!(requests.try_iter().count(), 4);

        let (server, _requests) =
            serve(|request, server| match request.line().starts_with("POST") {
                true => linked(server),
                false => reply("404 Not Found", ""),
            });
        let unopened = Err("zipline.link.unopened".to_string());
        assert_eq!(upload(&server, &path).0, unopened);
    }

    #[test]
    fn a_link_to_the_viewer_opens_when_the_file_itself_does() {
        let (_dir, path) = file(10);
        let (server, requests) = serve(|request, server| match request.line() {
            "GET /u/a.mp4 HTTP/1.1" => {
                "HTTP/1.1 302 Found\r\nlocation: /view/a.mp4\r\ncontent-length: 0\r\n\r\n".into()
            }
            "GET /raw/a.mp4 HTTP/1.1" => reply("200 OK", ""),
            _ => linked(server),
        });

        assert!(upload(&server, &path).0.is_ok());

        assert_eq!(requests.try_iter().count(), 3);
    }

    #[test]
    fn a_file_deleted_mid_upload_fails_it_by_name() {
        let (_dir, path) = file(3 * MIB);
        let (server, _requests) = serve(accept);
        let gone = path.clone();

        let result = tauri::async_runtime::block_on(async {
            let upload = Upload {
                server,
                token: "secret".to_string(),
                source: Arc::new(Source::open(path).await?),
                // Deleted once the first block is read.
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
    fn a_file_replaced_or_deleted_during_the_upload_is_not_read_on() {
        let (dir, path) = file(10);
        tauri::async_runtime::block_on(async {
            let source = Source::open(path.clone()).await.unwrap();
            assert_eq!(source.read(2, 4).await, Ok(bytes(10)[2..6].to_vec()));

            // A re-encode renames its new file over the old one, also while a block is being read.
            let new = dir.path().join("new");
            std::fs::write(&new, bytes(11)).unwrap();
            let reading = std::fs::File::open(&path).unwrap();
            std::fs::rename(&new, &path).unwrap();
            drop(reading);
            let changed = Err("upload.file.changed".to_string());
            assert_eq!(source.read(2, 4).await, changed);

            let reading = std::fs::File::open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            drop(reading);
            assert_eq!(source.read(2, 4).await, Err("upload.file.gone".to_string()));
        });
    }
}
