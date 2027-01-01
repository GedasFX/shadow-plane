// The original recording cut to a clip's one piece without re-encoding: what YouTube is sent in the
// finished clip's place.

use crate::encode_args::{length, normalise, seek, whole};
use crate::encoder::{Control, Encoder};
use crate::ffmpeg;
use crate::jobs;
use crate::media;
use crate::review::Piece;
use rusqlite::Connection;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

const FAILED: &str = "upload.trim.failed";

pub struct Cut {
    file: PathBuf,
    piece: Piece,
    duration_s: f64,
}

// None when the finished clip is sent: it has more pieces than one, or its original has left.
pub fn original(conn: &Connection, root: &Path, id: i64) -> rusqlite::Result<Option<Cut>> {
    let Some(job) = jobs::get(conn, id)? else {
        return Ok(None);
    };
    let Some(source) = jobs::source(conn, &job.key)? else {
        return Ok(None);
    };

    let pieces = jobs::pieces(conn, id)?;
    let mut pieces = normalise(&pieces, source.duration_s);
    let (Some(piece), true) = (pieces.pop(), pieces.is_empty()) else {
        return Ok(None);
    };

    let file = media::below(root, &job.key).map(|file| media::in_bin_if_gone(root, &job.key, file));

    Ok(file.filter(|file| file.is_file()).map(|file| Cut {
        file,
        piece,
        duration_s: source.duration_s,
    }))
}

// The copy starts at the keyframe before the piece; `make_zero` keeps its timestamps in order.
fn args(cut: &Cut, output: &Path) -> Vec<OsString> {
    // Read the recording from the piece's start to its end
    let mut args: Vec<OsString> = ["-v", "error", "-y"].map(OsString::from).into();
    if let Some(start) = seek(&cut.piece, cut.duration_s) {
        args.extend(["-ss".into(), start.to_string().into()]);
    }
    args.extend(["-i".into(), cut.file.clone().into()]);
    if !whole(&cut.piece, cut.duration_s) {
        args.extend(["-t".into(), length(&cut.piece).to_string().into()]);
    }
    let copy = [
        "-map",
        "0:v:0",
        "-map",
        "0:a:0?",
        "-map",
        "0:a:1?",
        "-c",
        "copy",
        "-avoid_negative_ts",
        "make_zero",
        "-movflags",
        "+faststart",
    ];
    args.extend(copy.map(OsString::from));
    args.push(output.into());

    args
}

// A trimmed file, removed when dropped.
pub struct Trimmed(pub PathBuf);

impl Drop for Trimmed {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// Kills ffmpeg and waits until it is gone, so that its file can be removed.
struct End(Control);

impl Drop for End {
    fn drop(&mut self) {
        self.0.end();
    }
}

// Writes the cut to `output`. Dropping the future stops ffmpeg and removes what it wrote.
pub async fn trim(cut: &Cut, output: PathBuf) -> Result<Trimmed, String> {
    let folder = output.parent().ok_or(FAILED)?;
    fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let trimmed = Trimmed(output);

    run(&args(cut, &trimmed.0), &trimmed.0).await?;

    Ok(trimmed)
}

async fn run(args: &[OsString], output: &Path) -> Result<(), String> {
    // A kill-on-close job of its own: an app that closes or crashes takes this ffmpeg with it.
    let encoder = Encoder::new().map_err(|e| e.to_string())?;
    let folder = output.parent().ok_or(FAILED)?;
    let running = encoder
        .start(args, folder, |_| {})
        .map_err(|e| e.to_string())?;
    let _end = End(running.control());

    // Wait for ffmpeg, then check it left a video
    let output = output.to_path_buf();
    let work = tauri::async_runtime::spawn_blocking(move || {
        let errors = running.wait().map_err(|_| FAILED)?;
        let video = ffmpeg::probe(&output).map_err(|e| e.to_string())?;
        if !errors.trim().is_empty() || video.is_none() {
            return Err(FAILED.to_string());
        }

        Ok(())
    });

    work.await.map_err(|e| e.to_string())?
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    // 6 s at 30 fps with a keyframe every 0.5 s and two audio tracks.
    pub fn recording(file: &Path) {
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg
            .args(["-v", "error", "-y"])
            .args([
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=6",
            ])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
            .args(["-f", "lavfi", "-i", "sine=frequency=880:duration=6"])
            .args(["-map", "0", "-map", "1", "-map", "2"])
            .args([
                "-c:v", "mpeg4", "-g", "15", "-pix_fmt", "yuv420p", "-c:a", "aac",
            ])
            .arg(file);
        let made = ffmpeg::run(ffmpeg).unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
    }

    // Each video packet's data, as a hash.
    fn packets(file: &Path) -> Vec<String> {
        let mut ffprobe = Command::new("ffprobe");
        ffprobe
            .args(["-v", "error", "-select_streams", "v:0"])
            .args([
                "-show_data_hash",
                "md5",
                "-show_entries",
                "packet=data_hash",
            ])
            .args(["-of", "csv=p=0"])
            .arg(file);
        let read = ffmpeg::run(ffprobe).unwrap();
        let text = String::from_utf8(read.stdout).unwrap();

        text.split_whitespace().map(str::to_string).collect()
    }

    fn cut(file: &Path, start_s: f64, end_s: f64) -> Cut {
        Cut {
            file: file.to_path_buf(),
            piece: Piece { start_s, end_s },
            duration_s: 6.0,
        }
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tauri::async_runtime::block_on(future)
    }

    #[test]
    fn copies_the_piece_from_the_keyframe_before_it_and_removes_the_file_after() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("PEAK a b.mp4");
        recording(&file);
        let output = folder.path().join("trims").join("clip.mp4");

        let trimmed = block_on(trim(&cut(&file, 2.2, 4.7), output.clone())).unwrap();

        // The recording's own packets, from the keyframe at 2.0 s to the piece's end.
        let copied = packets(&output);
        assert!((80..=82).contains(&copied.len()), "{}", copied.len());
        assert_eq!(copied, packets(&file)[60..60 + copied.len()]);
        let length = ffmpeg::probe(&output).unwrap().unwrap().duration_s;
        assert!((2.65..=2.8).contains(&length), "{length}");
        assert_eq!(ffmpeg::streams(&output).unwrap().audio_tracks, 2);
        // It starts with the file: the audio's priming sets the video a few ms in.
        let times = ffmpeg::frame_times(&output, &[(0.0, 1.0)]).unwrap().times;
        assert!(times[0] < 0.05, "{}", times[0]);

        drop(trimmed);
        assert!(!output.exists());
    }

    #[test]
    fn a_piece_spanning_the_recording_is_not_cut() {
        let file = Path::new("a.mp4");
        let has = |start_s, end_s, flag: &str| {
            args(&cut(file, start_s, end_s), Path::new("out.mp4")).contains(&flag.into())
        };

        assert!(!has(0.0, 6.0, "-ss") && !has(0.0, 6.0, "-t"));
        assert!(!has(0.0, 3.0, "-ss") && has(0.0, 3.0, "-t"));
        assert!(has(2.0, 6.0, "-ss") && has(2.0, 6.0, "-t"));
    }

    #[test]
    fn a_recording_ffmpeg_cannot_copy_fails_and_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("broken.mp4");
        fs::write(&file, b"not a video").unwrap();
        let output = folder.path().join("clip.mp4");

        let failed = block_on(trim(&cut(&file, 1.0, 2.0), output.clone()));

        assert_eq!(failed.err(), Some(FAILED.to_string()));
        assert!(!output.exists());
    }

    #[test]
    fn a_dropped_trim_kills_ffmpeg() {
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("slow.mp4");
        // `-re` writes a second of video a second: 60 s, unless killed.
        let mut args: Vec<OsString> = [
            "-v",
            "error",
            "-y",
            "-re",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30:duration=60",
            "-c:v",
            "mpeg4",
        ]
        .map(OsString::from)
        .into();
        args.push(output.clone().into());
        let started = Instant::now();

        block_on(async {
            let running = run(&args, &output);
            let cancel = tokio::time::timeout(Duration::from_secs(2), running).await;
            assert!(cancel.is_err());
        });

        assert!(started.elapsed() < Duration::from_secs(30));
        // Gone, so its file is free to remove.
        fs::remove_file(&output).unwrap();
    }
}
