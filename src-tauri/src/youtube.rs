// The YouTube account: Google's sign-in in the user's browser (PKCE, answered on a loopback port) and
// the access token each upload starts with.

use crate::tokens::{Credential, Tokens};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinSet;

const SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";
const DONE: &str = "Done. You can close this tab and go back to Shadow Plane.";

// The Google Cloud project's "Desktop app" client, and where Google is; tests point these at their own
// server. Google doesn't treat such a client's secret as confidential, but it stays out of git.
pub struct Google {
    pub client_id: String,
    // None in a build made without it.
    pub secret: Option<String>,
    pub consent_url: String,
    pub token_url: String,
    pub api_url: String,
}

impl Default for Google {
    fn default() -> Google {
        let secret = option_env!("YOUTUBE_CLIENT_SECRET").filter(|s| !s.is_empty());

        Google {
            client_id: "186487836213-ejbfe4i5mnhi26hfnqtincmkollonl3p.apps.googleusercontent.com"
                .to_string(),
            secret: secret.map(str::to_string),
            consent_url: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            token_url: "https://oauth2.googleapis.com/token".to_string(),
            api_url: "https://www.googleapis.com".to_string(),
        }
    }
}

// The Credential Manager entry of the refresh token.
pub fn credential(app: &str) -> Credential {
    Credential {
        app: app.to_string(),
        name: "youtube",
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Status {
    // False in a build without the client secret.
    pub available: bool,
    pub signed_in: bool,
}

pub fn status(google: &Google, tokens: &(dyn Tokens + Send + Sync)) -> Result<Status, String> {
    Ok(Status {
        available: google.secret.is_some(),
        signed_in: tokens.get()?.is_some(),
    })
}

// No redirects: a resumable upload answers 308, which is not one to follow.
pub fn client() -> Result<Client, String> {
    Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}

// Google's reply to a token request, or the failure the page can tell apart.
async fn token(google: &Google, fields: &[(&str, &str)]) -> Result<Value, String> {
    let secret = google.secret.as_deref().ok_or("youtube.secret.missing")?;
    let mut form = vec![
        ("client_id", google.client_id.as_str()),
        ("client_secret", secret),
    ];
    form.extend_from_slice(fields);

    let request = client()?
        .post(&google.token_url)
        .form(&form)
        .timeout(Duration::from_secs(30));
    let reply = request.send().await;
    let reply = reply.map_err(|_| "youtube.server.unreachable")?;

    let status = reply.status();
    let body: Value = reply.json().await.unwrap_or_default();

    if status.is_success() {
        return Ok(body);
    }
    if status.is_server_error() {
        return Err("youtube.server.unreachable".to_string());
    }

    match body["error"].as_str() {
        Some("invalid_grant") => Err("youtube.sign_in.refused".to_string()),
        Some(error) => Err(format!("Google answered {error}")),
        None => Err(format!("Google answered {status}")),
    }
}

// The access token an upload starts with.
pub async fn access_token(google: &Google, refresh: &str) -> Result<String, String> {
    let fields = [("grant_type", "refresh_token"), ("refresh_token", refresh)];
    let reply = token(google, &fields).await?;
    let found = reply["access_token"].as_str().map(str::to_string);

    found.ok_or_else(|| "Google gave no access token".to_string())
}

// The sign-in that is waiting for the browser, to end it.
#[derive(Default)]
pub struct SigningIn(Mutex<Option<oneshot::Sender<()>>>);

impl SigningIn {
    // One at a time. The receiver ends the sign-in when `cancel` is called.
    pub fn start(&self) -> Result<oneshot::Receiver<()>, String> {
        // Refuse while one waits, else keep the way to end this one
        let mut waiting = self.0.lock().unwrap();
        if waiting.as_ref().is_some_and(|w| !w.is_closed()) {
            return Err("youtube.sign_in.open".to_string());
        }
        let (cancel, cancelled) = oneshot::channel();
        *waiting = Some(cancel);

        Ok(cancelled)
    }

    pub fn cancel(&self) {
        self.0.lock().unwrap().take();
    }
}

fn random() -> Result<String, String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;

    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

// True once the refresh token is stored; false when cancelled, here or on Google's page.
pub async fn sign_in(
    google: &Google,
    tokens: &(dyn Tokens + Send + Sync),
    open: impl FnOnce(&str) -> Result<(), String>,
    cancelled: oneshot::Receiver<()>,
) -> Result<bool, String> {
    if google.secret.is_none() {
        return Err("youtube.secret.missing".to_string());
    }

    let signed = tokio::select! {
        _ = cancelled => None,
        signed = ask(google, open) => signed?,
    };
    let Some(refresh) = signed else {
        return Ok(false);
    };

    tokens.set(&refresh).map(|()| true)
}

// The refresh token Google gives once the user has agreed in the browser; None when they refuse.
async fn ask(
    google: &Google,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    // Listen on a free loopback port for the answer
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = random()?;
    let state = random()?;

    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    // Without select_account, signing in again can silently pick the same account.
    let page = Url::parse_with_params(
        &google.consent_url,
        [
            ("client_id", google.client_id.as_str()),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("access_type", "offline"),
            ("prompt", "consent select_account"),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ],
    )
    .map_err(|e| e.to_string())?;
    open(page.as_str())?;

    let code = match answer(listener, &state).await? {
        Answer::Code(code) => code,
        Answer::Refused(error) if error == "access_denied" => return Ok(None),
        Answer::Refused(error) => return Err(format!("Google answered {error}")),
    };

    let fields = [
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect),
        ("code_verifier", &verifier),
    ];
    let reply = token(google, &fields).await?;
    let refresh = reply["refresh_token"].as_str().map(str::to_string);

    refresh
        .map(Some)
        .ok_or_else(|| "Google gave no sign-in".to_string())
}

enum Answer {
    Code(String),
    Refused(String),
}

// Waits for the browser to come back with our `state`. Each connection is read on its own task: a
// browser may open one and send nothing.
async fn answer(listener: TcpListener, state: &str) -> Result<Answer, String> {
    let mut reading = JoinSet::new();

    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted.map_err(|e| e.to_string())?;
                reading.spawn(receive(stream, state.to_string()));
            }
            Some(read) = reading.join_next() => {
                if let Ok(Some(answer)) = read {
                    return Ok(answer);
                }
            }
        }
    }
}

// None for a request that isn't the sign-in's answer.
async fn receive(mut stream: TcpStream, state: String) -> Option<Answer> {
    let mut head = Vec::new();
    let mut block = [0; 4096];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut block).await.ok()?;
        if read == 0 || head.len() > 64 * 1024 {
            return None;
        }
        head.extend_from_slice(&block[..read]);
    }

    // Check the request carries our state
    let head = String::from_utf8_lossy(&head);
    let path = head.split(' ').nth(1)?;
    let url = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
    let find = |name| url.query_pairs().find(|(key, _)| key == name);
    let ours = find("state").is_some_and(|(_, value)| value == state);

    let reply = match ours {
        true => format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{DONE}",
            DONE.len()
        ),
        false => "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into(),
    };
    let _ = stream.write_all(reply.as_bytes()).await;
    if !ours {
        return None;
    }

    if let Some((_, code)) = find("code") {
        return Some(Answer::Code(code.into_owned()));
    }

    find("error").map(|(_, error)| Answer::Refused(error.into_owned()))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::zipline_upload::tests::{reply, serve};
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::thread;

    #[derive(Default)]
    pub struct Token(pub Mutex<Option<String>>);

    impl Tokens for Token {
        fn get(&self) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().clone())
        }

        fn set(&self, token: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(token.to_string());
            Ok(())
        }

        fn delete(&self) -> Result<(), String> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    pub fn google(server: &str) -> Google {
        Google {
            client_id: "id".to_string(),
            secret: Some("hush".to_string()),
            consent_url: format!("{server}/auth"),
            token_url: format!("{server}/token"),
            api_url: server.to_string(),
        }
    }

    fn param(url: &str, name: &str) -> String {
        let url = Url::parse(url).unwrap();
        let found = url.query_pairs().find(|(key, _)| key == name);

        found.map(|(_, v)| v.into_owned()).unwrap_or_default()
    }

    fn get(address: &str, path: &str) -> String {
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
        let mut answered = String::new();
        stream.read_to_string(&mut answered).unwrap();

        answered
    }

    // A browser: hands back the consent page's URL, after a request that isn't ours, one that sends
    // nothing and then the answer `query` with our state.
    fn browser(
        query: &'static str,
        opened: mpsc::Sender<String>,
    ) -> impl FnOnce(&str) -> Result<(), String> {
        move |page: &str| {
            let page = page.to_string();
            thread::spawn(move || {
                let redirect = param(&page, "redirect_uri");
                let address = redirect.trim_start_matches("http://");
                let idle = std::net::TcpStream::connect(address).unwrap();
                let stranger = get(address, "/?code=theirs&state=wrong");
                assert!(stranger.starts_with("HTTP/1.1 404"), "{stranger}");
                let state = param(&page, "state");
                let ours = get(address, &format!("/?{query}&state={state}"));
                assert!(ours.ends_with(DONE), "{ours}");
                drop(idle);
                opened.send(page).unwrap();
            });

            Ok(())
        }
    }

    fn run(
        google: &Google,
        tokens: &Token,
        open: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<bool, String> {
        let signing_in = SigningIn::default();
        let cancelled = signing_in.start().unwrap();

        tauri::async_runtime::block_on(sign_in(google, tokens, open, cancelled))
    }

    #[test]
    fn a_sign_in_trades_the_browsers_code_for_a_refresh_token() {
        let (server, requests) =
            serve(|_, _| reply("200 OK", r#"{"access_token":"a","refresh_token":"r"}"#));
        let tokens = Token::default();
        let (opened, pages) = mpsc::channel();

        let signed = run(&google(&server), &tokens, browser("code=4%2Fabc", opened));

        assert_eq!(signed, Ok(true));
        assert_eq!(tokens.get(), Ok(Some("r".to_string())));
        let page = pages.recv().unwrap();
        assert!(page.starts_with(&format!("{server}/auth?")), "{page}");
        for (name, value) in [
            ("client_id", "id"),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("access_type", "offline"),
            ("prompt", "consent select_account"),
            ("code_challenge_method", "S256"),
        ] {
            assert_eq!(param(&page, name), value, "{name}");
        }
        assert!(!page.contains("hush"), "{page}");

        let request = requests.recv().unwrap();
        assert_eq!(request.line(), "POST /token HTTP/1.1");
        let form = format!("http://x/?{}", String::from_utf8_lossy(&request.body));
        assert_eq!(param(&form, "grant_type"), "authorization_code");
        assert_eq!(param(&form, "code"), "4/abc");
        assert_eq!(param(&form, "client_id"), "id");
        assert_eq!(param(&form, "client_secret"), "hush");
        assert_eq!(param(&form, "redirect_uri"), param(&page, "redirect_uri"));
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(param(&form, "code_verifier")));
        assert_eq!(param(&page, "code_challenge"), challenge);
    }

    #[test]
    fn a_refusal_on_googles_page_signs_nobody_in() {
        let tokens = Token::default();
        let (opened, _pages) = mpsc::channel();

        let signed = run(
            &google("http://127.0.0.1:1"),
            &tokens,
            browser("error=access_denied", opened),
        );

        assert_eq!(signed, Ok(false));
        assert_eq!(tokens.get(), Ok(None));
    }

    #[test]
    fn a_cancel_ends_the_wait_and_the_next_can_start() {
        let signing_in = SigningIn::default();
        let cancelled = signing_in.start().unwrap();
        let open = "youtube.sign_in.open".to_string();
        assert_eq!(signing_in.start().err(), Some(open));
        let tokens = Token::default();
        let google = google("http://127.0.0.1:1");

        let signed = tauri::async_runtime::block_on(sign_in(
            &google,
            &tokens,
            |_| {
                signing_in.cancel();
                Ok(())
            },
            cancelled,
        ));

        assert_eq!(signed, Ok(false));
        assert!(signing_in.start().is_ok());
    }

    #[test]
    fn a_build_without_the_secret_says_so() {
        let tokens = Token::default();
        let mut google = google("http://127.0.0.1:1");
        google.secret = None;

        let signed = run(&google, &tokens, |_| panic!("no browser"));

        let missing = "youtube.secret.missing".to_string();
        assert_eq!(signed, Err(missing.clone()));
        let refreshed = tauri::async_runtime::block_on(access_token(&google, "r"));
        assert_eq!(refreshed, Err(missing));
        let found = status(&google, &tokens).unwrap();
        assert!(!found.available && !found.signed_in);
    }

    #[test]
    fn a_refresh_token_google_refuses_is_a_sign_out() {
        for (status, body, code) in [
            (
                "400 Bad Request",
                r#"{"error":"invalid_grant"}"#,
                "youtube.sign_in.refused",
            ),
            (
                "401 Unauthorized",
                r#"{"error":"invalid_client"}"#,
                "Google answered invalid_client",
            ),
            ("503 Service Unavailable", "", "youtube.server.unreachable"),
        ] {
            let (server, _requests) = serve(move |_, _| reply(status, body));

            let token = tauri::async_runtime::block_on(access_token(&google(&server), "refresh"));

            assert_eq!(token, Err(code.to_string()));
        }
    }
}
