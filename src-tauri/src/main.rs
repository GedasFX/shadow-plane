// A release build is a windowed app: no console window opens beside it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bin;
mod clip_name;
mod compare;
mod db;
mod encode_args;
#[cfg(windows)]
mod encoder;
mod ffmpeg;
mod files;
mod history;
mod jobs;
mod library;
mod media;
mod quality;
mod review;
mod settings;
mod share;
mod source;
mod tokens;
mod trim;
mod verify;
mod vmaf;
mod worker;
mod youtube;
mod youtube_upload;
mod zipline;
mod zipline_upload;

use rusqlite::Connection;
use share::Shares;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;
use tokens::Tokens;
use worker::{Event, Worker};
use youtube::Google;
use youtube_upload::Privacy;

struct Db(Arc<Mutex<Connection>>);

// The cache folder of the library's thumbnails.
struct Thumbnails(PathBuf);

// Held through a scan: a second scan waits, then works from the first one's index and the latest folder.
struct Scanning(Mutex<()>);

// On Windows the installer closes the app and starts the new version, so this returns only when
// there is nothing to install; restart() is for the other platforms.
#[tauri::command]
async fn update(app: tauri::AppHandle) -> Result<(), String> {
    let found = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    let Some(next) = found else {
        return Ok(());
    };
    next.download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    app.restart()
}

#[tauri::command]
fn library(db: State<Db>) -> Result<Option<String>, String> {
    settings::get(&db.0.lock().unwrap(), settings::LIBRARY).map_err(|e| e.to_string())
}

#[tauri::command]
fn videos(db: State<Db>) -> Result<Vec<review::Video>, String> {
    review::videos(&db.0.lock().unwrap()).map_err(|e| e.to_string())
}

#[tauri::command]
fn games(db: State<Db>) -> Result<Vec<String>, String> {
    review::games(&db.0.lock().unwrap()).map_err(|e| e.to_string())
}

#[tauri::command]
fn video(db: State<Db>, key: String) -> Result<Option<review::VideoDetail>, String> {
    review::detail(&db.0.lock().unwrap(), &key).map_err(|e| e.to_string())
}

#[tauri::command]
fn clip_file_name(db: State<Db>, key: String, clip: review::ClipInput) -> Result<String, String> {
    review::clip_file_name(&db.0.lock().unwrap(), &key, &clip).map_err(|e| e.to_string())
}

#[tauri::command]
fn save(
    db: State<Db>,
    worker: State<Worker>,
    key: String,
    clip: review::ClipInput,
) -> Result<(), String> {
    let now = chrono::Utc::now().to_rfc3339();
    review::save(&mut db.0.lock().unwrap(), &key, &clip, &now).map_err(|e| e.to_string())?;
    worker.changed();

    Ok(())
}

// Moves the file to _Bin first, so a move that fails records no decision. A NAS copy can take a while.
#[tauri::command]
async fn discard(app: tauri::AppHandle, key: String) -> Result<(), String> {
    let work = tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Db>();
        let root =
            settings::get(&db.0.lock().unwrap(), settings::LIBRARY).map_err(|e| e.to_string())?;
        let root = root.ok_or("No library folder chosen yet")?;
        let encoding = jobs::is_running(&db.0.lock().unwrap(), &key).map_err(|e| e.to_string())?;
        if encoding {
            return Err("This video is being encoded. Cancel its job first.".to_string());
        }
        bin::bin(&db.0, Path::new(&root), &key).map_err(|e| e.to_string())?;

        let now = chrono::Utc::now().to_rfc3339();
        review::discard(&db.0.lock().unwrap(), &key, &now).map_err(|e| e.to_string())?;
        app.state::<Worker>().changed();

        Ok(())
    });

    work.await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn queue(db: State<Db>, worker: State<Worker>) -> Result<jobs::Queue, String> {
    jobs::queue(&db.0.lock().unwrap(), worker.paused(), worker.unfit()).map_err(|e| e.to_string())
}

#[tauri::command]
fn remove_job(db: State<Db>, worker: State<Worker>, id: i64) -> Result<(), String> {
    jobs::remove(&db.0.lock().unwrap(), id).map_err(|e| e.to_string())?;
    worker.changed();

    Ok(())
}

// A done clip off its band goes to the end of the queue to be encoded again.
#[tauri::command]
fn reencode(db: State<Db>, worker: State<Worker>, id: i64) -> Result<(), String> {
    jobs::reencode(&db.0.lock().unwrap(), id).map_err(|e| e.to_string())?;
    worker.changed();

    Ok(())
}

// A done clip's file is deleted and the job marked so; its scores stay.
#[tauri::command]
fn delete_clip(db: State<Db>, worker: State<Worker>, id: i64) -> Result<(), String> {
    let conn = db.0.lock().unwrap();
    let root = settings::get(&conn, settings::LIBRARY).map_err(|e| e.to_string())?;
    let root = root.ok_or("No library folder chosen yet")?;
    let now = chrono::Utc::now().to_rfc3339();
    jobs::delete(&conn, Path::new(&root), id, &now).map_err(|e| e.to_string())?;
    drop(conn);
    worker.changed();

    Ok(())
}

// Every finished clip, newest first. Async: it reads each file's size, which a NAS may make slow.
#[tauri::command]
async fn history(app: tauri::AppHandle) -> Result<Vec<history::Row>, String> {
    let work = tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Db>();
        let root =
            settings::get(&db.0.lock().unwrap(), settings::LIBRARY).map_err(|e| e.to_string())?;
        let root = root.ok_or("No library folder chosen yet")?;

        history::list(&db.0, Path::new(&root)).map_err(|e| e.to_string())
    });

    work.await.map_err(|e| e.to_string())?
}

// A saved video's clips for the Library. Async for the same reason as `history`.
#[tauri::command]
async fn video_clips(app: tauri::AppHandle, key: String) -> Result<Vec<history::Row>, String> {
    let work = tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Db>();
        let root =
            settings::get(&db.0.lock().unwrap(), settings::LIBRARY).map_err(|e| e.to_string())?;
        let root = root.ok_or("No library folder chosen yet")?;

        history::of_video(&db.0, Path::new(&root), &key).map_err(|e| e.to_string())
    });

    work.await.map_err(|e| e.to_string())?
}

// What the page needs to wipe a done clip against its original. Async: it reads the original's packets,
// which a NAS may make slow.
#[tauri::command]
async fn compare(app: tauri::AppHandle, id: i64) -> Result<compare::Compare, String> {
    let work = tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Db>();
        let root =
            settings::get(&db.0.lock().unwrap(), settings::LIBRARY).map_err(|e| e.to_string())?;
        let root = root.ok_or("No library folder chosen yet")?;
        let read = |file: &Path, spans: &[(f64, f64)]| {
            let times = ffmpeg::frame_times(file, spans)?;
            let streams = ffmpeg::streams(file)?;

            Ok((times, streams.audio_tracks > 0))
        };

        let conn = db.0.lock().unwrap();
        compare::compare(&conn, Path::new(&root), id, read).map_err(|e| e.to_string())
    });

    work.await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn pause(worker: State<Worker>) -> Result<(), String> {
    worker.pause()
}

#[tauri::command]
fn resume(worker: State<Worker>) -> Result<(), String> {
    worker.resume()
}

// The running job is killed; a pending one is removed.
#[tauri::command]
fn cancel_job(worker: State<Worker>, id: i64) -> Result<(), String> {
    worker.cancel(id)
}

// A done job's file, in the default video player.
#[tauri::command]
fn play(app: tauri::AppHandle, db: State<Db>, id: i64) -> Result<(), String> {
    let conn = db.0.lock().unwrap();
    let root = settings::get(&conn, settings::LIBRARY).map_err(|e| e.to_string())?;
    let root = root.ok_or("No library folder chosen yet")?;
    let path = jobs::output_path(&conn, Path::new(&root), id).map_err(|e| e.to_string())?;
    drop(conn);

    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

// A done job's file, selected in Explorer.
#[tauri::command]
fn show_in_folder(db: State<Db>, id: i64) -> Result<(), String> {
    let conn = db.0.lock().unwrap();
    let root = settings::get(&conn, settings::LIBRARY).map_err(|e| e.to_string())?;
    let root = root.ok_or("No library folder chosen yet")?;
    let args = history::show_args(&conn, Path::new(&root), id).map_err(|e| e.to_string())?;
    drop(conn);

    std::process::Command::new("explorer.exe")
        .args(args)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn zipline(app: tauri::AppHandle, db: State<Db>) -> Result<zipline::Status, String> {
    let credential = zipline::credential(&app.config().identifier);
    zipline::status(&db.0.lock().unwrap(), &credential)
}

// Async: a window opened by a command on the main thread deadlocks on Windows.
#[tauri::command]
async fn zipline_sign_in(app: tauri::AppHandle, server: String) -> Result<bool, String> {
    let work = tauri::async_runtime::spawn_blocking(move || {
        zipline::sign_in(&app, &app.state::<Db>().0, &server)
    });

    work.await.map_err(|e| e.to_string())?
}

// Forgets the token; the server's address stays.
#[tauri::command]
fn zipline_sign_out(app: tauri::AppHandle) -> Result<(), String> {
    zipline::credential(&app.config().identifier).delete()
}

#[tauri::command]
fn youtube(app: tauri::AppHandle) -> Result<youtube::Status, String> {
    let credential = youtube::credential(&app.config().identifier);
    youtube::status(&Google::default(), &credential)
}

// Async: it lasts as long as the user takes in their browser.
#[tauri::command]
async fn youtube_sign_in(app: tauri::AppHandle) -> Result<bool, String> {
    let cancelled = app.state::<youtube::SigningIn>().start()?;
    let credential = youtube::credential(&app.config().identifier);
    let open = |page: &str| {
        app.opener()
            .open_url(page, None::<&str>)
            .map_err(|e| e.to_string())
    };

    youtube::sign_in(&Google::default(), &credential, open, cancelled).await
}

#[tauri::command]
fn youtube_cancel_sign_in(signing_in: State<youtube::SigningIn>) {
    signing_in.cancel();
}

// Forgets the token here only: revoking it at Google would end the project's other sign-ins too.
#[tauri::command]
fn youtube_sign_out(app: tauri::AppHandle) -> Result<(), String> {
    youtube::credential(&app.config().identifier).delete()
}

// Uploads a done clip to Zipline, after those already waiting.
#[tauri::command]
fn share(shares: State<Shares>, id: i64) -> Result<(), String> {
    shares.share(id)
}

// Whether YouTube gets the clip's original, trimmed, and not the finished clip.
#[tauri::command]
async fn sends_original(app: tauri::AppHandle, id: i64) -> Result<bool, String> {
    let work =
        tauri::async_runtime::spawn_blocking(move || app.state::<Shares>().sends_original(id));

    work.await.map_err(|e| e.to_string())?
}

// Uploads a done clip to YouTube, in the same queue.
#[tauri::command]
fn share_youtube(
    shares: State<Shares>,
    id: i64,
    title: String,
    privacy: Privacy,
) -> Result<(), String> {
    shares.share_youtube(id, &title, privacy)
}

#[tauri::command]
fn uploads(shares: State<Shares>) -> Vec<share::Upload> {
    shares.uploads()
}

#[tauri::command]
fn clip_links(db: State<Db>, id: i64) -> Result<Vec<share::Link>, String> {
    share::links(&db.0.lock().unwrap(), id).map_err(|e| e.to_string())
}

#[tauri::command]
fn cancel_upload(shares: State<Shares>, id: i64) {
    shares.cancel(id);
}

#[tauri::command]
fn retry_upload(shares: State<Shares>, id: i64) {
    shares.retry(id);
}

// Async, so the dialog blocks a worker thread rather than the window's.
#[tauri::command]
async fn choose_library(
    app: tauri::AppHandle,
    db: State<'_, Db>,
    worker: State<'_, Worker>,
) -> Result<Option<String>, String> {
    let Some(picked) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    let path = path.to_string_lossy().into_owned();
    settings::set(&db.0.lock().unwrap(), settings::LIBRARY, &path).map_err(|e| e.to_string())?;
    worker.wake();
    Ok(Some(path))
}

// The scan waits on ffprobe for seconds, so it runs on a thread meant for blocking work.
#[tauri::command]
async fn scan(app: tauri::AppHandle) -> Result<library::Scan, String> {
    let work = tauri::async_runtime::spawn_blocking(move || {
        let scanning = app.state::<Scanning>();
        let _one_at_a_time = scanning.0.lock().unwrap();
        let db = app.state::<Db>();
        let root =
            settings::get(&db.0.lock().unwrap(), settings::LIBRARY).map_err(|e| e.to_string())?;
        let root = root.ok_or("No library folder chosen yet")?;

        library::scan(&db.0, Path::new(&root), ffmpeg::probe).map_err(|e| e.to_string())
    });

    work.await.map_err(|e| e.to_string())?
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Library videos and their thumbnails for the page, read on a thread meant for blocking work.
        .register_asynchronous_uri_scheme_protocol("media", |ctx, request, responder| {
            if let Some(refused) = media::refusal(ctx.webview_label()) {
                return responder.respond(refused);
            }

            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let db = app.state::<Db>();
                let root = settings::get(&db.0.lock().unwrap(), settings::LIBRARY);
                let root = root.ok().flatten();

                let cache = &app.state::<Thumbnails>().0;
                let root = root.as_deref().map(Path::new);
                let output = |id| {
                    let conn = db.0.lock().unwrap();
                    jobs::get(&conn, id)
                        .ok()
                        .flatten()
                        .filter(|job| !job.deleted)
                        .and_then(|job| job.output)
                };
                responder.respond(media::respond(root, cache, &request, ffmpeg::frame, output));
            });
        })
        .on_window_event(|window, event| {
            if window.label() == "main" && matches!(event, WindowEvent::Destroyed) {
                zipline::close_sign_in(window.app_handle());
            }
        })
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let conn = db::open(&dir.join("shadow-plane.db"))?;
            let db = Arc::new(Mutex::new(conn));
            app.manage(Db(db.clone()));
            app.manage(Scanning(Mutex::new(())));
            app.manage(zipline::SigningIn::default());
            app.manage(youtube::SigningIn::default());
            app.manage(Thumbnails(app.path().app_cache_dir()?.join("thumbnails")));

            let handle = app.handle().clone();
            let tokens = zipline::credential(&app.config().identifier);
            let account = share::Youtube {
                google: Arc::new(Google::default()),
                tokens: Box::new(youtube::credential(&app.config().identifier)),
                limits: Default::default(),
                trims: std::env::temp_dir().join("shadow-plane-upload"),
            };
            let limits = Default::default();
            let shares = Shares::new(db.clone(), tokens, limits, account, move |event| {
                let _ = match event {
                    share::Event::Changed => handle.emit("uploads-changed", ()),
                    share::Event::Progress(progress) => handle.emit("upload-progress", progress),
                    share::Event::Ended(ended) => handle.emit("upload-ended", ended),
                };
            });
            shares.spawn();
            app.manage(shares);

            let handle = app.handle().clone();
            let emit = move |event| {
                let _ = match event {
                    Event::QueueChanged => handle.emit("queue-changed", ()),
                    Event::Progress(progress) => handle.emit("job-progress", progress),
                };
            };
            let stage = std::env::temp_dir().join("shadow-plane-stage");
            let tools = worker::Real(encoder::Encoder::new()?);
            let worker = Worker::new(db, tools, stage, emit)?;
            worker.spawn();
            app.manage(worker);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            update,
            library,
            choose_library,
            scan,
            videos,
            games,
            video,
            clip_file_name,
            save,
            discard,
            queue,
            remove_job,
            reencode,
            delete_clip,
            history,
            video_clips,
            compare,
            pause,
            resume,
            cancel_job,
            play,
            show_in_folder,
            zipline,
            zipline_sign_in,
            zipline_sign_out,
            youtube,
            youtube_sign_in,
            youtube_cancel_sign_in,
            youtube_sign_out,
            share,
            share_youtube,
            sends_original,
            uploads,
            clip_links,
            cancel_upload,
            retry_upload
        ])
        .run(tauri::generate_context!())
        .expect("Shadow Plane failed to start");
}
