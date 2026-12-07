use serde::Deserialize;
use std::io;
use std::path::Path;
use std::process::{self, Command};

#[derive(Debug, PartialEq)]
pub struct Probe {
    pub duration_s: f64,
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    // The video stream's bit rate.
    pub video_bps: i64,
}

#[derive(Deserialize)]
struct Output {
    streams: Vec<Stream>,
    format: Format,
}

#[derive(Deserialize)]
struct Stream {
    width: i64,
    height: i64,
    avg_frame_rate: String,
    r_frame_rate: String,
    bit_rate: Option<String>,
}

#[derive(Deserialize)]
struct Format {
    duration: String,
    bit_rate: Option<String>,
}

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const NOT_INSTALLED: &str = "FFmpeg isn't installed or isn't on PATH";

#[derive(Debug, PartialEq)]
pub enum Version {
    Release { major: u32, text: String },
    // A build that names no release counts as new.
    Snapshot,
}

#[derive(Debug, Default, PartialEq)]
pub struct Colour {
    pub space: Option<String>,
    pub primaries: Option<String>,
    pub trc: Option<String>,
}

// What an encode's arguments need and the index lacks.
#[derive(Debug, PartialEq)]
pub struct Streams {
    pub audio_tracks: usize,
    pub colour: Colour,
}

#[derive(Deserialize)]
struct Tagged {
    codec_type: Option<String>,
    color_space: Option<String>,
    color_primaries: Option<String>,
    color_transfer: Option<String>,
}

#[derive(Deserialize)]
struct Tags {
    streams: Vec<Tagged>,
}

// A video's length, size and frame rate, or None when ffprobe can't read the file as a video.
pub fn probe(file: &Path) -> io::Result<Option<Probe>> {
    let mut ffprobe = Command::new("ffprobe");
    ffprobe
        .args(["-v", "error", "-select_streams", "v:0"])
        .args([
            "-show_entries",
            "stream=width,height,avg_frame_rate,r_frame_rate,bit_rate:format=duration,bit_rate",
            "-of",
            "json",
        ])
        .arg(file);

    let output = run(ffprobe)?;

    Ok(parse(&output.stdout))
}

// The video stream's frame count from its header; None when the container doesn't state one.
pub fn frames(file: &Path) -> io::Result<Option<i64>> {
    let mut ffprobe = Command::new("ffprobe");
    ffprobe
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=nb_frames", "-of", "json"])
        .arg(file);

    let output = run(ffprobe)?;

    Ok(parse_frames(&output.stdout))
}

// The audio track count and the first video stream's colour tags.
pub fn streams(file: &Path) -> io::Result<Streams> {
    let mut ffprobe = Command::new("ffprobe");
    ffprobe
        .args(["-v", "error", "-show_entries"])
        .args([
            "stream=codec_type,color_space,color_primaries,color_transfer",
            "-of",
            "json",
        ])
        .arg(file);

    let output = run(ffprobe)?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(error.into_owned()));
    }

    parse_streams(&output.stdout).ok_or_else(|| io::Error::other("ffprobe printed no streams"))
}

// The video's first frame, 320 px wide, as a JPEG.
pub fn frame(video: &Path, jpeg: &Path) -> io::Result<()> {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg
        .args(["-v", "error", "-y", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale=320:-2", "-q:v", "5"])
        .arg(jpeg);

    let output = run(ffmpeg)?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(error.into_owned()));
    }

    Ok(())
}

// The presentation time of the first video packet at or after `t`: the frame an encode's `-ss t` keeps,
// which is up to a frame later than `t`. Packets, not frames: demuxing is enough, a decode would read
// minutes of a long source.
pub fn first_frame_at(file: &Path, t: f64) -> io::Result<Option<f64>> {
    // ffprobe opens the interval at the keyframe before `from`, so the window must still reach `t`:
    // captures keep a GOP of about half a second, and a second more is slack.
    let from = (t - 1.5).max(0.0);
    let mut ffprobe = Command::new("ffprobe");
    ffprobe
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-read_intervals", &format!("{from:.3}%+3")])
        .args(["-show_entries", "packet=pts_time", "-of", "csv=p=0"])
        .arg(file);

    let output = run(ffprobe)?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(error.into_owned()));
    }

    Ok(parse_first_at(&String::from_utf8_lossy(&output.stdout), t))
}

// The earliest packet time at or after `t` in ffprobe's lines, one time each; packets come in decode
// order, so not sorted.
fn parse_first_at(text: &str, t: f64) -> Option<f64> {
    text.lines()
        .filter_map(|line| line.trim().parse::<f64>().ok())
        .filter(|time| *time >= t - 1e-6)
        .min_by(f64::total_cmp)
}

// The installed FFmpeg's version, from the first line of `ffmpeg -version`.
pub fn version() -> io::Result<Version> {
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.arg("-version");

    let output = run(ffmpeg)?;

    parse_version(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| io::Error::other("FFmpeg's version couldn't be read"))
}

pub fn run(mut tool: Command) -> io::Result<process::Output> {
    // A windowed app's console child opens a console window of its own unless told not to.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        tool.creation_flags(CREATE_NO_WINDOW);
    }

    tool.output().map_err(not_installed)
}

pub fn not_installed(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::NotFound => io::Error::new(e.kind(), NOT_INSTALLED),
        _ => e,
    }
}

// "ffmpeg version 9.0.2-full_build-www.gyan.dev" and BtbN's "n9.0.2" are releases; a git snapshot
// ("N-12345-g…", a date) names none.
pub fn parse_version(text: &str) -> Option<Version> {
    let line = text.lines().next()?;
    let name = line
        .strip_prefix("ffmpeg version ")?
        .split_whitespace()
        .next()?;
    let name = name
        .strip_prefix('n')
        .filter(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(name);
    let number = name.split('-').next()?;
    let major = number
        .split_once('.')
        .and_then(|(major, _)| major.parse().ok());

    Some(match major {
        Some(major) => Version::Release {
            major,
            text: number.to_string(),
        },
        None => Version::Snapshot,
    })
}

// The output decides, not the exit code: a file ffprobe fails on prints no video stream.
fn parse(json: &[u8]) -> Option<Probe> {
    let output: Output = serde_json::from_slice(json).ok()?;
    let video = output.streams.first()?;
    let duration_s = output.format.duration.parse().ok()?;

    // A variable-rate capture reports 0/0 as its average; its base rate then stands in.
    let fps = fraction(&video.avg_frame_rate).or_else(|| fraction(&video.r_frame_rate))?;

    // A container-level rate counts the audio too; the legacy rule takes 97% of it for the video.
    let video_bps = number(&video.bit_rate)
        .or_else(|| number(&output.format.bit_rate).map(|bps| bps * 0.97))
        .unwrap_or(0.0)
        .round() as i64;

    Some(Probe {
        duration_s,
        width: video.width,
        height: video.height,
        fps,
        video_bps,
    })
}

fn parse_frames(json: &[u8]) -> Option<i64> {
    #[derive(Deserialize)]
    struct Counted {
        streams: Vec<Frames>,
    }
    #[derive(Deserialize)]
    struct Frames {
        nb_frames: Option<String>,
    }

    let counted: Counted = serde_json::from_slice(json).ok()?;

    counted.streams.first()?.nb_frames.as_deref()?.parse().ok()
}

fn parse_streams(json: &[u8]) -> Option<Streams> {
    let tags: Tags = serde_json::from_slice(json).ok()?;
    let is = |kind: &'static str| move |s: &&Tagged| s.codec_type.as_deref() == Some(kind);
    let known = |tag: &Option<String>| tag.clone().filter(|t| t != "unknown");

    let video = tags.streams.iter().find(is("video"))?;

    Some(Streams {
        audio_tracks: tags.streams.iter().filter(is("audio")).count(),
        colour: Colour {
            space: known(&video.color_space),
            primaries: known(&video.color_primaries),
            trc: known(&video.color_transfer),
        },
    })
}

fn number(text: &Option<String>) -> Option<f64> {
    text.as_deref()?.parse().ok().filter(|n| *n > 0.0)
}

// "60000/1001" as 59.94; None for "0/0".
fn fraction(text: &str) -> Option<f64> {
    let (top, bottom) = text.split_once('/')?;
    let (top, bottom): (f64, f64) = (top.parse().ok()?, bottom.parse().ok()?);

    (top > 0.0 && bottom > 0.0).then(|| top / bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_length_and_height_ffprobe_reports() {
        let json = br#"{
            "programs": [],
            "stream_groups": [],
            "streams": [{
                "width": 2560, "height": 1440,
                "avg_frame_rate": "60000/1001", "r_frame_rate": "60/1",
                "bit_rate": "12000000"
            }],
            "format": { "duration": "150.267133", "bit_rate": "12400000" }
        }"#;
        let probe = Probe {
            duration_s: 150.267133,
            width: 2560,
            height: 1440,
            fps: 60000.0 / 1001.0,
            video_bps: 12_000_000,
        };
        assert_eq!(parse(json), Some(probe));
    }

    #[test]
    fn a_zero_average_rate_falls_back_to_the_base_rate() {
        let json = br#"{
            "streams": [{
                "width": 1920, "height": 1080,
                "avg_frame_rate": "0/0", "r_frame_rate": "30/1"
            }],
            "format": { "duration": "3.0" }
        }"#;
        assert_eq!(parse(json).unwrap().fps, 30.0);
    }

    #[test]
    fn without_a_stream_rate_the_formats_stands_in_at_97_percent() {
        let json = br#"{
            "streams": [{
                "width": 1920, "height": 1080,
                "avg_frame_rate": "30/1", "r_frame_rate": "30/1"
            }],
            "format": { "duration": "3.0", "bit_rate": "10000000" }
        }"#;
        assert_eq!(parse(json).unwrap().video_bps, 9_700_000);
    }

    #[test]
    fn counts_audio_tracks_and_keeps_known_colour_tags() {
        let json = br#"{ "streams": [
            { "codec_type": "video", "color_space": "smpte170m",
              "color_primaries": "unknown", "color_transfer": "bt709" },
            { "codec_type": "audio" }, { "codec_type": "audio" }
        ] }"#;
        let streams = parse_streams(json).unwrap();

        assert_eq!(streams.audio_tracks, 2);
        assert_eq!(streams.colour.space.as_deref(), Some("smpte170m"));
        assert_eq!(streams.colour.primaries, None);
        assert_eq!(streams.colour.trc.as_deref(), Some("bt709"));
    }

    #[test]
    fn reads_the_frame_count_when_the_header_has_one() {
        let counted = br#"{ "streams": [{ "nb_frames": "120" }] }"#;
        assert_eq!(parse_frames(counted), Some(120));
        assert_eq!(parse_frames(br#"{ "streams": [{}] }"#), None);
        assert_eq!(parse_frames(br#"{ "streams": [] }"#), None);
    }

    #[test]
    fn the_first_packet_at_or_after_the_time_is_the_frame_an_encode_keeps() {
        // Decode order: 1.050 comes before 1.0167; the time asked for is 1.0.
        let packets = "0.9833\n1.050\n1.0167\n1.0333\n";

        assert_eq!(parse_first_at(packets, 1.0), Some(1.0167));
        assert_eq!(parse_first_at(packets, 1.0167), Some(1.0167));
        assert_eq!(parse_first_at(packets, 0.9), Some(0.9833));
    }

    #[test]
    fn no_packet_at_or_after_the_time_gives_none() {
        assert_eq!(parse_first_at("0.5\n0.9\n", 1.0), None);
        assert_eq!(parse_first_at("", 1.0), None);
        assert_eq!(parse_first_at("N/A\n\n", 0.0), None);
    }

    #[test]
    fn a_missing_ffmpeg_says_so_plainly() {
        let missing = not_installed(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(
            missing.to_string(),
            "FFmpeg isn't installed or isn't on PATH"
        );
    }

    #[test]
    fn reads_a_releases_version_and_takes_a_snapshot_as_new() {
        let release = |major: u32, text: &str| {
            Some(Version::Release {
                major,
                text: text.into(),
            })
        };

        assert_eq!(
            parse_version(
                "ffmpeg version 9.0.2-full_build-www.gyan.dev Copyright (c) 2000-2026\nbuilt with gcc"
            ),
            release(9, "9.0.2")
        );
        assert_eq!(
            parse_version("ffmpeg version n9.0.2 Copyright"),
            release(9, "9.0.2")
        );
        assert_eq!(
            parse_version("ffmpeg version 8.1.2-essentials_build"),
            release(8, "8.1.2")
        );
        assert_eq!(
            parse_version("ffmpeg version N-12345-gabcdef Copyright"),
            Some(Version::Snapshot)
        );
        assert_eq!(
            parse_version("ffmpeg version 2026-11-30-git-abc-full_build Copyright"),
            Some(Version::Snapshot)
        );
        assert_eq!(parse_version("not ffmpeg at all"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn a_file_without_a_video_is_unreadable() {
        let no_video = br#"{ "streams": [], "format": { "duration": "3.0" } }"#;
        assert_eq!(parse(no_video), None);
        assert_eq!(parse(b""), None);
    }
}
