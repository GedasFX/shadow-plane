use crate::encode_args::{self, Source};
use crate::review::Piece;
use serde::Deserialize;
use std::ffi::OsString;
use std::path::Path;
use std::thread;

// Memory is about 0.7 GB plus 0.2 GB a thread.
const MAX_THREADS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scores {
    pub mean: f64,
    pub p1: f64,
    // The frames VMAF compared.
    pub frames: usize,
}

#[derive(Deserialize)]
struct Log {
    frames: Vec<Frame>,
    pooled_metrics: Pooled,
}

#[derive(Deserialize)]
struct Frame {
    metrics: Metrics,
}

#[derive(Deserialize)]
struct Metrics {
    vmaf: f64,
}

#[derive(Deserialize)]
struct Pooled {
    vmaf: Pooling,
}

#[derive(Deserialize)]
struct Pooling {
    mean: f64,
}

fn threads(logical: usize) -> usize {
    logical.clamp(1, MAX_THREADS)
}

// The arguments scoring `output` against the source cut by the pieces the encode used. libvmaf's
// filter argument can't hold a Windows path, so `log` is a bare file name and ffmpeg runs in its folder.
pub fn args(source: &Source, pieces: &[Piece], output: &Path, log: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["-v".into(), "error".into()];
    let mut input = |cut: &[String], path: &Path| {
        args.extend(cut.iter().map(OsString::from));
        args.extend(["-i".into(), path.into()]);
    };

    input(&[], output);
    for piece in pieces {
        input(&encode_args::cut(piece), source.path);
    }

    let fps = encode_args::fps(source.fps);
    let same = format!("fps={fps},settb=AVTB,setpts=N/({fps}*TB)");
    let size = encode_args::output_size(source.width, source.height);
    let back = match size == (source.width, source.height) {
        true => String::new(),
        false => format!("scale={}:{}:flags=lanczos,", source.width, source.height),
    };
    let mut chains = vec![format!("[0:v]{back}{same}[d]")];
    match pieces {
        [_] => chains.push(format!("[1:v]{same}[r]")),
        _ => {
            chains.extend(encode_args::join(1, pieces.len(), source.audio_tracks));
            chains.push(format!("[vc]{same}[r]"));
            for t in 0..source.audio_tracks {
                chains.push(format!("[ac{t}]anullsink"));
            }
        }
    }
    chains.push(format!(
        "[d][r]libvmaf=log_fmt=json:log_path={log}:n_threads={}",
        threads(thread::available_parallelism().map_or(1, usize::from))
    ));

    args.extend(["-filter_complex".into(), chains.join(";").into()]);
    args.extend(["-an", "-progress", "pipe:1", "-nostats", "-f", "null", "-"].map(OsString::from));

    args
}

// None when the log isn't libvmaf's or has no frame.
pub fn parse(json: &[u8]) -> Option<Scores> {
    let log: Log = serde_json::from_slice(json).ok()?;
    let mut scores: Vec<f64> = log.frames.iter().map(|f| f.metrics.vmaf).collect();
    scores.sort_by(f64::total_cmp);
    let low = *scores.get(scores.len() / 100)?;
    let two_decimals = |v: f64| (v * 100.0).round() / 100.0;

    Some(Scores {
        mean: two_decimals(log.pooled_metrics.vmaf.mean),
        p1: two_decimals(low),
        frames: scores.len(),
    })
}

// A real encode can't score like this: the two sides showed different moments. `output_frames` is
// the output's own count when its container states one.
pub fn suspect(scores: &Scores, output_frames: Option<i64>) -> bool {
    scores.mean < 60.0
        || scores.mean - scores.p1 > 40.0
        || scores.p1 < 20.0
        || output_frames.is_some_and(|n| n != scores.frames as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::Colour;

    fn source(path: &Path, width: i64, height: i64) -> Source<'_> {
        Source {
            path,
            duration_s: 100.0,
            width,
            height,
            fps: 59.94,
            audio_tracks: 2,
            colour: Colour::default(),
        }
    }

    fn piece(start_s: f64, end_s: f64) -> Piece {
        Piece { start_s, end_s }
    }

    fn line(source: &Source, pieces: &[Piece]) -> String {
        let args = args(source, pieces, Path::new("out.mp4"), "7.vmaf.json");
        let parts: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();

        parts.join(" ")
    }

    const SAME: &str = "fps=60,settb=AVTB,setpts=N/(60*TB)";

    #[test]
    fn one_piece_is_cut_like_the_encode_and_paired_by_frame_index_at_the_encodes_rate() {
        let path = Path::new("in.mp4");

        let got = line(&source(path, 1280, 720), &[piece(10.0, 25.5)]);

        let expected = format!(
            "-v error -i out.mp4 -ss 10 -t 15.5 -i in.mp4 -filter_complex \
            [0:v]{SAME}[d];[1:v]{SAME}[r];\
            [d][r]libvmaf=log_fmt=json:log_path=7.vmaf.json:n_threads="
        );
        let (head, threads) = got.split_at(expected.len());
        assert_eq!(head, expected);
        assert!(
            threads.ends_with(" -an -progress pipe:1 -nostats -f null -"),
            "{got}"
        );
    }

    #[test]
    fn several_pieces_are_joined_with_their_audio_as_the_encode_joins_them() {
        let path = Path::new("in.mp4");

        let got = line(
            &source(path, 1280, 720),
            &[piece(1.0, 3.0), piece(10.0, 14.5)],
        );

        let expected = format!(
            "-v error -i out.mp4 -ss 1 -t 2 -i in.mp4 -ss 10 -t 4.5 -i in.mp4 -filter_complex \
            [0:v]{SAME}[d];[1:v]setpts=PTS-STARTPTS[v1];[1:a:0]asetpts=PTS-STARTPTS[a1_0];\
            [1:a:1]asetpts=PTS-STARTPTS[a1_1];[2:v]setpts=PTS-STARTPTS[v2];\
            [2:a:0]asetpts=PTS-STARTPTS[a2_0];[2:a:1]asetpts=PTS-STARTPTS[a2_1];\
            [v1][a1_0][a1_1][v2][a2_0][a2_1]concat=n=2:v=1:a=2[vc][ac0][ac1];\
            [vc]{SAME}[r];[ac0]anullsink;[ac1]anullsink;[d][r]libvmaf="
        );
        assert!(got.starts_with(&expected), "{got}");
    }

    #[test]
    fn no_input_is_throttled_at_any_height() {
        let path = Path::new("in.mp4");
        let pieces = [piece(1.0, 3.0), piece(10.0, 14.5)];

        let tall = line(&source(path, 2560, 1440), &pieces);
        let short = line(&source(path, 1280, 720), &pieces);

        assert!(!tall.contains("-re "), "{tall}");
        assert!(!short.contains("-re "), "{short}");
        assert!(tall.starts_with("-v error -i out.mp4 -ss 1"), "{tall}");
    }

    #[test]
    fn libvmaf_gets_the_logical_processors_up_to_16() {
        assert_eq!(threads(4), 4);
        assert_eq!(threads(16), 16);
        assert_eq!(threads(32), 16);
        assert_eq!(threads(0), 1);

        let got = line(&source(Path::new("in.mp4"), 1920, 1080), &[piece(1.0, 3.0)]);
        let n = got
            .split("n_threads=")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        assert!((1..=16).contains(&n.parse::<usize>().unwrap()), "{got}");
    }

    #[test]
    fn the_output_is_scaled_back_to_the_sources_size_only_when_they_differ() {
        let path = Path::new("in.mp4");

        let odd = line(&source(path, 1281, 721), &[piece(1.0, 3.0)]);
        let even = line(&source(path, 1280, 720), &[piece(1.0, 3.0)]);

        assert!(
            odd.contains(&format!("[0:v]scale=1281:721:flags=lanczos,{SAME}")),
            "{odd}"
        );
        assert!(!even.contains("scale"), "{even}");
    }

    fn log(scores: &[f64], mean: f64) -> Vec<u8> {
        let frames: Vec<String> = scores
            .iter()
            .enumerate()
            .map(|(n, v)| format!(r#"{{"frameNum":{n},"metrics":{{"vmaf":{v}}}}}"#))
            .collect();

        format!(
            r#"{{"frames":[{}],"pooled_metrics":{{"vmaf":{{"min":1,"mean":{mean}}}}}}}"#,
            frames.join(",")
        )
        .into_bytes()
    }

    #[test]
    fn the_mean_is_libvmafs_pooled_one_and_the_low_is_the_frame_at_one_percent() {
        // 250 frames scoring 0 to 249, in reverse. Sorted, index floor(250 * 0.01) = 2 holds 2.
        let mut scores: Vec<f64> = (0..250).map(f64::from).collect();
        scores.reverse();

        let got = parse(&log(&scores, 91.2349)).unwrap();

        let expected = Scores {
            mean: 91.23,
            p1: 2.0,
            frames: 250,
        };
        assert_eq!(got, expected);
    }

    #[test]
    fn under_a_hundred_frames_the_low_is_the_worst() {
        // floor(3 * 0.01) = 0: the smallest, 80.004 rounded.
        let got = parse(&log(&[90.126, 80.004, 95.0], 88.0)).unwrap();

        assert_eq!((got.p1, got.frames), (80.0, 3));
    }

    #[test]
    fn a_log_that_is_not_libvmafs_or_has_no_frames_is_nothing() {
        assert_eq!(parse(b""), None);
        assert_eq!(parse(b"{}"), None);
        assert_eq!(parse(&log(&[], 0.0)), None);
    }

    fn scores(mean: f64, p1: f64) -> Scores {
        Scores {
            mean,
            p1,
            frames: 120,
        }
    }

    #[test]
    fn a_plausible_encode_passes_every_guard_at_its_limits() {
        assert!(!suspect(&scores(91.0, 80.0), Some(120)));
        assert!(!suspect(&scores(91.0, 80.0), None));
        // Mean 60, a spread of exactly 40, a 1% low of exactly 20.
        assert!(!suspect(&scores(60.0, 20.0), Some(120)));
    }

    #[test]
    fn each_guard_flags_a_misaligned_comparison() {
        assert!(suspect(&scores(59.9, 59.0), Some(120)), "mean under 60");
        assert!(suspect(&scores(85.0, 44.9), Some(120)), "spread over 40");
        assert!(suspect(&scores(55.0, 15.0), Some(120)), "1% low under 20");
        assert!(suspect(&scores(91.0, 80.0), Some(121)), "frames differ");
    }

    #[cfg(windows)]
    #[test]
    fn a_real_encode_scores_high_over_every_frame_of_its_output() {
        use crate::encoder::Encoder;
        use crate::ffmpeg;
        use std::process::Command;

        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("source.mp4");
        let mut make = Command::new("ffmpeg");
        make.args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=321x181:rate=30:duration=4")
            .args(["-f", "lavfi", "-i", "sine=duration=4"])
            .args(["-c:v", "mpeg4", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&file);
        assert!(ffmpeg::run(make).unwrap().status.success());
        let probe = ffmpeg::probe(&file).unwrap().unwrap();
        let input = Source {
            path: &file,
            duration_s: probe.duration_s,
            width: probe.width,
            height: probe.height,
            fps: probe.fps,
            audio_tracks: 1,
            colour: Colour::default(),
        };
        let pieces = [piece(0.2, 1.2), piece(2.0, 3.5)];
        let output = folder.path().join("out.mp4");
        let encoder = Encoder::new().unwrap();
        let encode = encode_args::args(&input, &pieces, 40, &output);
        encoder
            .start(&encode, folder.path(), |_| {})
            .unwrap()
            .wait()
            .unwrap();

        let measure = args(&input, &pieces, &output, "log.json");
        encoder
            .start(&measure, folder.path(), |_| {})
            .unwrap()
            .wait()
            .unwrap();

        let scores = parse(&std::fs::read(folder.path().join("log.json")).unwrap()).unwrap();
        let frames = ffmpeg::frames(&output).unwrap();
        assert!(scores.mean > 60.0, "{scores:?}");
        assert_eq!(Some(scores.frames as i64), frames, "{scores:?}");
        assert!(!suspect(&scores, frames), "{scores:?}");
    }
}
