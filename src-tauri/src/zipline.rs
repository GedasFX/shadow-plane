// The user's Zipline server: its address, the account's upload token and the sign-in that fetches it.

use crate::settings;
use reqwest::blocking::Client;
use reqwest::redirect::Policy;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;
use std::sync::Mutex;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;
use tauri::{
    AppHandle, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

const WINDOW: &str = "signin";

// Where the account's upload token is kept.
pub trait Tokens {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, token: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

// Windows Credential Manager, under the app's identifier: a build with another one has its own token.
pub struct Credential<'a>(pub &'a str);

impl Credential<'_> {
    fn entry(&self) -> Result<keyring::Entry, String> {
        keyring::Entry::new(self.0, "zipline").map_err(|e| e.to_string())
    }
}

impl Tokens for Credential<'_> {
    fn get(&self) -> Result<Option<String>, String> {
        match self.entry()?.get_password() {
            Ok(token) => Ok(Some(token)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, token: &str) -> Result<(), String> {
        self.entry()?.set_password(token).map_err(|e| e.to_string())
    }

    fn delete(&self) -> Result<(), String> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

// What the page knows of the sign-in; the token itself stays here.
#[derive(Debug, PartialEq, Serialize)]
pub struct Status {
    pub server: Option<String>,
    pub signed_in: bool,
}

pub fn status(conn: &Connection, tokens: &impl Tokens) -> Result<Status, String> {
    let server = settings::get(conn, settings::ZIPLINE_SERVER).map_err(|e| e.to_string())?;
    let signed_in = tokens.get()?.is_some();

    Ok(Status { server, signed_in })
}

// A token is for one server, so the two change together.
fn keep(conn: &Connection, tokens: &impl Tokens, server: &str, token: &str) -> Result<(), String> {
    let change = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    settings::set(&change, settings::ZIPLINE_SERVER, server).map_err(|e| e.to_string())?;
    tokens.set(token)?;

    change.commit().map_err(|e| e.to_string())
}

// The server's address as stored, from what the user typed.
fn address(typed: &str) -> Result<String, String> {
    let refused = || "zipline.server.invalid".to_string();
    let mut typed = typed.trim().to_string();
    if !typed.contains("://") {
        typed.insert_str(0, "https://");
    }

    let url = Url::parse(&typed).map_err(|_| refused())?;
    let web = matches!(url.scheme(), "http" | "https");
    let named = !url.username().is_empty() || url.password().is_some();
    let more = url.path() != "/" || url.query().is_some() || url.fragment().is_some();
    if !web || named || more {
        return Err(refused());
    }

    Ok(url.origin().ascii_serialization())
}

// No redirects: a login in front of the server answers with one, and the cookies must not follow it.
fn client() -> Result<Client, String> {
    Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())
}

// None until the cookies are a signed-in session's.
fn fetch_token(client: &Client, server: &str, cookies: &str) -> Option<String> {
    let url = format!("{server}/api/user/token");
    let reply = client.get(url).header("cookie", cookies).send().ok()?;
    if reply.status() != 200 {
        return None;
    }
    let found: Value = reply.json().ok()?;

    found["token"].as_str().map(str::to_string)
}

// Held while the login window is open: one sign-in at a time.
#[derive(Default)]
pub struct SigningIn(Mutex<()>);

// The login window goes with the app: left open, it keeps the app running behind it.
pub fn close_sign_in(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.destroy();
    }
}

// Opens the server's own login in a window; true once its token is stored, false when the user closes
// it. Blocks until then, and never on the main thread: reading cookies there deadlocks on Windows.
pub fn sign_in(app: &AppHandle, db: &Mutex<Connection>, typed: &str) -> Result<bool, String> {
    let server = address(typed)?;
    let signing_in = app.state::<SigningIn>();
    let Ok(_one_at_a_time) = signing_in.0.try_lock() else {
        if let Some(window) = app.get_webview_window(WINDOW) {
            let _ = window.set_focus();
        }
        return Err("zipline.sign_in.open".to_string());
    };

    // Open the server's own login in a window
    let site = Url::parse(&server).map_err(|e| e.to_string())?;
    let login = site.join("auth/login").map_err(|e| e.to_string())?;
    let client = client()?;
    let window = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::External(login))
        .title("Sign in to Zipline")
        .inner_size(1000.0, 800.0)
        .build()
        .map_err(|e| e.to_string())?;

    let Some(token) = wait_for_token(&window, &client, &server, &site) else {
        return Ok(false);
    };
    let credential = Credential(&app.config().identifier);
    let kept = keep(&db.lock().unwrap(), &credential, &server, &token);

    // Left there, a sign-in after Sign out would silently take the same account.
    for cookie in window.cookies_for_url(site).unwrap_or_default() {
        let _ = window.delete_cookie(cookie);
    }
    let _ = window.destroy();

    kept.map(|()| true)
}

// None when the user closes the window first.
fn wait_for_token(
    window: &WebviewWindow,
    client: &Client,
    server: &str,
    site: &Url,
) -> Option<String> {
    let (gone, closed) = mpsc::channel();
    window.on_window_event(move |event| {
        if let WindowEvent::Destroyed = event {
            let _ = gone.send(());
        }
    });

    while closed.recv_timeout(Duration::from_secs(1)) == Err(RecvTimeoutError::Timeout) {
        let Ok(cookies) = window.cookies_for_url(site.clone()) else {
            continue;
        };
        let pairs = cookies
            .iter()
            .map(|c| format!("{}={}", c.name(), c.value()));
        let header = pairs.collect::<Vec<_>>().join("; ");

        if let Some(token) = fetch_token(client, server, &header) {
            return Some(token);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use std::cell::RefCell;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    #[derive(Default)]
    struct Fake {
        token: RefCell<Option<String>>,
        locked: bool,
    }

    impl Tokens for Fake {
        fn get(&self) -> Result<Option<String>, String> {
            Ok(self.token.borrow().clone())
        }

        fn set(&self, token: &str) -> Result<(), String> {
            if self.locked {
                return Err("locked".to_string());
            }
            self.token.replace(Some(token.to_string()));
            Ok(())
        }

        fn delete(&self) -> Result<(), String> {
            self.token.replace(None);
            Ok(())
        }
    }

    // A server answering every request with `reply`; hands back the address and each request's head.
    fn serve(reply: &'static str) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let (seen, requests) = mpsc::channel();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(&stream).lines().map(Result::unwrap);
                let head: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
                let _ = seen.send(head.join("\n"));
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });

        (server, requests)
    }

    #[test]
    fn an_address_is_stored_as_scheme_host_and_port() {
        for (typed, stored) in [
            (" zipline.example.org ", "https://zipline.example.org"),
            (
                "https://Zipline.Example.org/",
                "https://zipline.example.org",
            ),
            ("http://192.168.1.2:3000", "http://192.168.1.2:3000"),
            ("localhost:3211/", "https://localhost:3211"),
        ] {
            assert_eq!(address(typed), Ok(stored.to_string()), "{typed}");
        }
    }

    #[test]
    fn anything_but_a_servers_address_is_refused() {
        for typed in [
            "",
            "two words",
            "ftp://example.org",
            "example.org/dashboard",
            "https://example.org/?a=1",
            "https://example.org/#top",
            "https://name@example.org",
            "https://name:secret@example.org",
        ] {
            let refused = Err("zipline.server.invalid".to_string());
            assert_eq!(address(typed), refused, "{typed}");
        }
    }

    #[test]
    fn the_token_is_fetched_with_the_windows_cookies() {
        let (server, requests) = serve(
            "HTTP/1.1 200 OK\r\ncontent-length: 15\r\nconnection: close\r\n\r\n{\"token\":\"abc\"}",
        );

        let token = fetch_token(&client().unwrap(), &server, "a=1; b=2");

        assert_eq!(token.as_deref(), Some("abc"));
        let head = requests.recv().unwrap().to_lowercase();
        assert!(head.starts_with("get /api/user/token "), "{head}");
        assert!(head.contains("\ncookie: a=1; b=2"), "{head}");
    }

    #[test]
    fn a_refusal_or_a_redirect_gives_no_token() {
        for reply in [
            "HTTP/1.1 401 Unauthorized\r\ncontent-length: 15\r\nconnection: close\r\n\r\n{\"token\":\"abc\"}",
            "HTTP/1.1 302 Found\r\nlocation: /login\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        ] {
            let (server, requests) = serve(reply);

            assert_eq!(fetch_token(&client().unwrap(), &server, ""), None);
            assert_eq!(requests.try_iter().count(), 1, "{reply}");
        }
    }

    #[test]
    fn a_sign_in_stores_the_address_with_the_token() {
        let conn = db::memory();
        let tokens = Fake::default();
        let none = Status {
            server: None,
            signed_in: false,
        };
        assert_eq!(status(&conn, &tokens), Ok(none));

        keep(&conn, &tokens, "https://a.example.org", "abc").unwrap();

        let signed_in = Status {
            server: Some("https://a.example.org".to_string()),
            signed_in: true,
        };
        assert_eq!(status(&conn, &tokens), Ok(signed_in));
    }

    #[test]
    fn an_address_that_cant_be_stored_keeps_the_old_token() {
        let conn = db::memory();
        let tokens = Fake::default();
        keep(&conn, &tokens, "https://a.example.org", "abc").unwrap();
        conn.pragma_update(None, "query_only", true).unwrap();

        assert!(keep(&conn, &tokens, "https://b.example.org", "def").is_err());

        assert_eq!(tokens.get(), Ok(Some("abc".to_string())));
    }

    #[test]
    fn a_token_that_cant_be_stored_keeps_the_old_address() {
        let conn = db::memory();
        let mut tokens = Fake::default();
        keep(&conn, &tokens, "https://a.example.org", "abc").unwrap();
        tokens.locked = true;

        assert!(keep(&conn, &tokens, "https://b.example.org", "def").is_err());

        let server = status(&conn, &tokens).unwrap().server;
        assert_eq!(server.as_deref(), Some("https://a.example.org"));
        assert_eq!(tokens.get(), Ok(Some("abc".to_string())));
    }
}
