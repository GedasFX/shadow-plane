use crate::bin;
use crate::clip_name;
use crate::encode_args::{self, Source};
use crate::ffmpeg::{Probe, Streams, Version};
use crate::files;
use crate::jobs;
use crate::media;
use crate::quality;
use crate::review::Piece;
use crate::settings;
use crate::verify;
use crate::vmaf;
use rusqlite::Connection;
use serde::Serialize;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const PROCESSED: &str = "_Processed";

const PROGRESS_EVERY: Duration = Duration::from_millis(250);
// The check phase's two passes share its percentage: the decode is quick, the VMAF pass is not.
const DECODE_SHARE: f64 = 0.1;
const GONE: &str = "The video isn't in the library any more";

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Encode,
    Check,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    pub id: i64,
    pub phase: Phase,
    pub done_s: f64,
    pub kept_s: f64,
    // From the phase's own rate, paused time left out; None until there is a rate, and in a pass that
    // another follows, whose length it can't tell.
    pub left_s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    QueueChanged,
    Progress(Progress),
}

pub trait Control: Send + Sync {
    fn pause(&self) -> io::Result<()>;
    fn resume(&self) -> io::Result<()>;
    fn kill(&self) -> io::Result<()>;
}

// What the worker reads off a finished output besides the probe checks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Facts {
    pub video_bps: i64,
    // The video stream's frame count, when the container states one.
    pub frames: Option<i64>,
}

pub struct Process {
    pub control: Arc<dyn Control>,
    // Blocks until the process ends; Ok holds its stderr tail.
    pub wait: Box<dyn FnOnce() -> Result<String, String> + Send>,
}

// What the worker needs of ffmpeg, so a test can stand in for it.
pub trait Tools: Send + Sync + 'static {
    fn streams(&self, file: &Path) -> io::Result<Streams>;
    // Runs in `dir`; `on_progress` gets the seconds of output written so far, on a thread of its own.
    fn start(
        &self,
        args: &[OsString],
        dir: &Path,
        on_progress: Box<dyn FnMut(f64) + Send>,
    ) -> io::Result<Process>;
    fn probes(&self, file: &Path, size: (i64, i64), kept_s: f64) -> Result<(), String>;
    fn facts(&self, file: &Path) -> Result<Facts, String>;
    fn version(&self) -> io::Result<Version>;
}

const MIN_MAJOR: u32 = 9;

// Why the queue can't run: FFmpeg is missing or older than libvmaf's backlog fix.
fn unfit(tools: &dyn Tools) -> Option<String> {
    match tools.version() {
        Ok(Version::Release { major, text }) if major < MIN_MAJOR => Some(format!(
            "FFmpeg {MIN_MAJOR} or newer is needed; this is {text}"
        )),
        Ok(_) => None,
        Err(e) => Some(e.to_string()),
    }
}

#[cfg(windows)]
pub struct Real(pub crate::encoder::Encoder);

#[cfg(windows)]
impl Control for crate::encoder::Control {
    fn pause(&self) -> io::Result<()> {
        self.pause()
    }

    fn resume(&self) -> io::Result<()> {
        self.resume()
    }

    fn kill(&self) -> io::Result<()> {
        self.kill()
    }
}

#[cfg(windows)]
impl Tools for Real {
    fn streams(&self, file: &Path) -> io::Result<Streams> {
        crate::ffmpeg::streams(file)
    }

    fn start(
        &self,
        args: &[OsString],
        dir: &Path,
        on_progress: Box<dyn FnMut(f64) + Send>,
    ) -> io::Result<Process> {
        let running = self.0.start(args, dir, on_progress)?;
        let control = Arc::new(running.control());

        Ok(Process {
            control,
            wait: Box::new(move || running.wait()),
        })
    }

    fn probes(&self, file: &Path, size: (i64, i64), kept_s: f64) -> Result<(), String> {
        verify::probes(file, size, kept_s)
    }

    fn version(&self) -> io::Result<Version> {
        crate::ffmpeg::version()
    }

    fn facts(&self, file: &Path) -> Result<Facts, String> {
        let probe = crate::ffmpeg::probe(file)
            .map_err(|e| e.to_string())?
            .ok_or("The output has no video stream")?;
        let frames = crate::ffmpeg::frames(file).map_err(|e| e.to_string())?;

        Ok(Facts {
            video_bps: probe.video_bps,
            frames,
        })
    }
}

// Rate and throttle of one ffmpeg's progress; the clock is passed in. `span` is the part of its
// phase's bar it fills, as fractions: the check phase's two passes run 0 to 1 once between them.
struct Tracker {
    id: i64,
    phase: Phase,
    kept_s: f64,
    span: (f64, f64),
    started: Instant,
    paused_total: Duration,
    paused_since: Option<Instant>,
    last_sent: Option<Instant>,
}

impl Tracker {
    fn new(id: i64, phase: Phase, kept_s: f64, span: (f64, f64), now: Instant) -> Tracker {
        Tracker {
            id,
            phase,
            kept_s,
            span,
            started: now,
            paused_total: Duration::ZERO,
            paused_since: None,
            last_sent: None,
        }
    }

    fn pause(&mut self, now: Instant) {
        self.paused_since.get_or_insert(now);
    }

    fn resume(&mut self, now: Instant) {
        if let Some(since) = self.paused_since.take() {
            self.paused_total += now - since;
        }
    }

    // None when one went out less than a quarter second ago.
    fn sample(&mut self, now: Instant, done_s: f64) -> Option<Progress> {
        if self.last_sent.is_some_and(|at| now - at < PROGRESS_EVERY) {
            return None;
        }
        self.last_sent = Some(now);

        let done_s = done_s.min(self.kept_s);
        let paused = self.paused_total + self.paused_since.map_or(Duration::ZERO, |s| now - s);
        let active_s = (now - self.started).saturating_sub(paused).as_secs_f64();
        let left_s = (self.span.1 == 1.0 && done_s > 0.0 && active_s > 0.0)
            .then(|| (self.kept_s - done_s) / (done_s / active_s));

        Some(Progress {
            id: self.id,
            phase: self.phase,
            done_s: self.kept_s
                * (self.span.0 + (self.span.1 - self.span.0) * done_s / self.kept_s),
            kept_s: self.kept_s,
            left_s,
        })
    }
}

#[derive(Default)]
struct State {
    paused: bool,
    // Why FFmpeg keeps the queue paused; Resume checks again.
    unfit: Option<String>,
    active: Option<Active>,
}

// The job being worked on.
struct Active {
    id: i64,
    cancelled: bool,
    frozen: bool,
    // Set while an ffmpeg of the job runs.
    running: Option<Live>,
}

struct Live {
    control: Arc<dyn Control>,
    tracker: Arc<Mutex<Tracker>>,
}

struct Shared {
    db: Arc<Mutex<Connection>>,
    tools: Box<dyn Tools>,
    stage: PathBuf,
    emit: Box<dyn Fn(Event) + Send + Sync>,
    state: Mutex<State>,
    wake: Condvar,
}

// What the job's encode is made with: its profile and the setting predicted for it.
struct Plan {
    key: quality::Key,
    setting: f64,
}

// A measured encode's scores, how they grade, and the setting to try next.
struct Scored {
    mean: f64,
    p1: f64,
    grade: quality::Grade,
    next: Option<f64>,
}

// What a finished encode puts on its job, all at once: the file, how it was made, and its scores
// (none when they couldn't be measured).
struct Made {
    output: String,
    encoder: &'static str,
    setting: f64,
    scored: Option<Scored>,
}

fn log_name(id: i64) -> String {
    format!("{id}.vmaf.json")
}

fn kept_s(pieces: &[Piece]) -> f64 {
    pieces.iter().map(|p| p.end_s - p.start_s).sum()
}

enum Stop {
    Cancelled,
    Failed(String),
}

fn failed(e: impl ToString) -> Stop {
    Stop::Failed(e.to_string())
}

// Encodes the saved clips one at a time, in queue order, into the library's _Processed folder.
#[derive(Clone)]
pub struct Worker {
    shared: Arc<Shared>,
}

impl Worker {
    // A job left running by the last exit goes back in line, and the stage folder, which holds only
    // that exit's leftovers, is emptied.
    pub fn new(
        db: Arc<Mutex<Connection>>,
        tools: impl Tools,
        stage: PathBuf,
        emit: impl Fn(Event) + Send + Sync + 'static,
    ) -> rusqlite::Result<Worker> {
        jobs::reset_running(&db.lock().unwrap())?;
        let _ = fs::remove_dir_all(&stage);
        let unfit = unfit(&tools);

        Ok(Worker {
            shared: Arc::new(Shared {
                db,
                tools: Box::new(tools),
                stage,
                emit: Box::new(emit),
                state: Mutex::new(State {
                    paused: unfit.is_some(),
                    unfit,
                    active: None,
                }),
                wake: Condvar::new(),
            }),
        })
    }

    pub fn spawn(&self) {
        let worker = self.clone();
        thread::spawn(move || {
            loop {
                let mut state = worker.shared.state.lock().unwrap();
                let (id, root) = loop {
                    if let Some(next) = worker.claim(&mut state) {
                        break next;
                    }
                    state = worker.shared.wake.wait(state).unwrap();
                };
                drop(state);
                worker.work(id, &root);
            }
        });
    }

    pub fn paused(&self) -> bool {
        self.shared.state.lock().unwrap().paused
    }

    pub fn unfit(&self) -> Option<String> {
        self.shared.state.lock().unwrap().unfit.clone()
    }

    // The queue changed: tells the page and wakes the worker.
    pub fn changed(&self) {
        self.announce();
        self.wake();
    }

    fn announce(&self) {
        (self.shared.emit)(Event::QueueChanged);
    }

    pub fn wake(&self) {
        // Under the lock the worker holds while it looks for work, so the wake can't fall between.
        let _state = self.shared.state.lock().unwrap();
        self.shared.wake.notify_all();
    }

    pub fn pause(&self) -> Result<(), String> {
        let frozen = {
            let mut state = self.shared.state.lock().unwrap();
            state.paused = true;
            match state.active.as_mut() {
                Some(active) if !active.frozen => active.freeze(Instant::now()),
                _ => Ok(()),
            }
        };
        self.changed();

        frozen.map_err(|e| e.to_string())
    }

    pub fn resume(&self) -> Result<(), String> {
        let unfit = unfit(self.shared.tools.as_ref());
        let thawed = {
            let mut state = self.shared.state.lock().unwrap();
            state.paused = unfit.is_some();
            state.unfit = unfit;
            let paused = state.paused;
            match state.active.as_mut() {
                Some(active) if active.frozen && !paused => active.thaw(Instant::now()),
                _ => Ok(()),
            }
        };
        self.changed();

        thawed.map_err(|e| e.to_string())
    }

    // The running job is killed and ends cancelled; a pending one is removed.
    pub fn cancel(&self, id: i64) -> Result<(), String> {
        {
            let mut state = self.shared.state.lock().unwrap();
            if let Some(active) = state.active.as_mut().filter(|a| a.id == id) {
                active.cancelled = true;
                if let Some(Live { control, .. }) = &active.running {
                    control.kill().map_err(|e| e.to_string())?;
                }
                return Ok(());
            }
        }

        jobs::remove(&self.shared.db.lock().unwrap(), id).map_err(|e| e.to_string())?;
        self.changed();

        Ok(())
    }

    // Takes the first pending job if the queue isn't paused and a library folder is chosen. For a test.
    #[cfg(test)]
    fn run_next(&self) -> bool {
        let next = self.claim(&mut self.shared.state.lock().unwrap());

        match next {
            Some((id, root)) => {
                self.work(id, &root);
                true
            }
            None => false,
        }
    }

    // The claim and the active job are set under one state lock, so a pause or a cancel finds it.
    fn claim(&self, state: &mut State) -> Option<(i64, PathBuf)> {
        if state.paused {
            return None;
        }

        let db = self.shared.db.lock().unwrap();
        let root = settings::get(&db, settings::LIBRARY).ok().flatten()?;
        let id = jobs::claim(&db).ok().flatten()?;
        state.active = Some(Active {
            id,
            cancelled: false,
            frozen: false,
            running: None,
        });

        Some((id, PathBuf::from(root)))
    }

    fn work(&self, id: i64, root: &Path) {
        self.announce();
        let staged = self.shared.stage.join(format!("{id}.mp4"));
        let again = self.has_output(id);
        let outcome = self.encode(id, root, &staged);
        let _ = fs::remove_file(&staged);
        let _ = fs::remove_file(self.shared.stage.join(log_name(id)));

        let now = chrono::Utc::now().to_rfc3339();
        let finished = {
            let db = self.shared.db.lock().unwrap();
            match &outcome {
                Ok(made) => Self::done(&db, id, made, &now),
                Err(Stop::Cancelled) if again => jobs::back_to_done(&db, id),
                Err(Stop::Cancelled) => jobs::finish(&db, id, "cancelled", None, None, &now),
                Err(Stop::Failed(error)) => {
                    jobs::finish(&db, id, "failed", None, Some(error), &now)
                }
            }
        };
        self.shared.state.lock().unwrap().active = None;
        self.announce();

        if finished.is_ok() && outcome.is_ok() {
            self.bin_if_all_done(id, root);
        }
        self.wake();
    }

    // The job is done, with the file and everything that describes it, in one transaction.
    fn done(conn: &Connection, id: i64, made: &Made, now: &str) -> rusqlite::Result<()> {
        let tx = conn.unchecked_transaction()?;
        jobs::finish(&tx, id, "done", Some(&made.output), None, now)?;
        jobs::set_encode(&tx, id, made.encoder, made.setting)?;
        match &made.scored {
            Some(s) => jobs::set_scores(&tx, id, (s.mean, s.p1), s.grade, s.next)?,
            None => jobs::clear_scores(&tx, id)?,
        }

        tx.commit()
    }

    // A re-encode: the job already has a file.
    fn has_output(&self, id: i64) -> bool {
        let job = jobs::get(&self.shared.db.lock().unwrap(), id);

        job.ok().flatten().is_some_and(|j| j.output.is_some())
    }

    // The original goes to _Bin once every clip of its video is made.
    fn bin_if_all_done(&self, id: i64, root: &Path) {
        let db = &self.shared.db;
        let key = jobs::get(&db.lock().unwrap(), id)
            .ok()
            .flatten()
            .map(|j| j.key);
        let Some(key) = key else { return };
        if !jobs::all_done(&db.lock().unwrap(), &key).unwrap_or(false) {
            return;
        }

        if let Err(e) = bin::bin(db, root, &key) {
            let error = format!("The original stayed in place: {e}");
            let _ = jobs::set_error(&db.lock().unwrap(), id, &error);
        }
        self.announce();
    }

    fn encode(&self, id: i64, root: &Path, staged: &Path) -> Result<Made, Stop> {
        let (job, source, pieces) = {
            let db = self.shared.db.lock().unwrap();
            let job = jobs::get(&db, id)
                .map_err(failed)?
                .ok_or_else(|| failed(GONE))?;
            let source = jobs::source(&db, &job.key).map_err(failed)?;
            (job, source, jobs::pieces(&db, id).map_err(failed)?)
        };
        let source = source.ok_or_else(|| failed(GONE))?;
        let file = media::below(root, &job.key)
            .map(|file| media::in_bin_if_gone(root, &job.key, file))
            .filter(|file| file.exists())
            .ok_or_else(|| failed(GONE))?;

        let streams = self.shared.tools.streams(&file).map_err(failed)?;
        let pieces = encode_args::normalise(&pieces, source.duration_s);
        let kept_s = kept_s(&pieces);
        fs::create_dir_all(&self.shared.stage).map_err(failed)?;
        let input = Source {
            path: &file,
            duration_s: source.duration_s,
            width: source.width,
            height: source.height,
            fps: source.fps,
            audio_tracks: streams.audio_tracks,
            colour: streams.colour,
        };
        let plan = self.plan(&job, &source)?;
        let args = encode_args::args(&input, &pieces, plan.setting as u32, staged);

        self.run(id, Phase::Encode, &args, kept_s, (0.0, 1.0))?;
        self.not_cancelled()?;
        let size = encode_args::output_size(source.width, source.height);
        self.shared
            .tools
            .probes(staged, size, kept_s)
            .map_err(failed)?;
        self.not_cancelled()?;

        let decode = verify::decode_args(staged);
        let errors = self.run(id, Phase::Check, &decode, kept_s, (0.0, DECODE_SHARE))?;
        if !errors.trim().is_empty() {
            return Err(failed(errors));
        }
        self.not_cancelled()?;

        let scored = self.measure(&input, &pieces, staged, &plan, &job)?;

        let output = match &job.output {
            Some(old) => replace(root, staged, old),
            None => publish(root, staged, &job.game, &job.file_name),
        };

        Ok(Made {
            output: output.map_err(failed)?,
            encoder: plan.key.encoder,
            setting: plan.setting,
            scored,
        })
    }

    // The job's profile and quality setting. A re-encode takes the setting its last
    // measurement asked for, a first encode the one predicted from the measurements of clips like it.
    fn plan(&self, job: &jobs::Job, source: &Probe) -> Result<Plan, Stop> {
        let db = self.shared.db.lock().unwrap();
        let (_, height) = encode_args::output_size(source.width, source.height);
        let key = quality::key(quality::SVT_AV1, &job.game, height, source);
        let setting = match job.next_setting.filter(|_| job.output.is_some()) {
            Some(next) => next,
            None => {
                let points = quality::points(&db, &key).map_err(failed)?;
                let band = quality::band(&db, &job.key, &job.game).map_err(failed)?;
                quality::predict(&points, band, key.bpp_band).setting
            }
        };
        Ok(Plan { key, setting })
    }

    // Scores the output against its source and records the measurement, which stands whatever becomes of
    // the file. The decode check proved the file, so a failed or suspect measurement is None and the clip
    // still goes out.
    fn measure(
        &self,
        input: &Source,
        pieces: &[Piece],
        staged: &Path,
        plan: &Plan,
        job: &jobs::Job,
    ) -> Result<Option<Scored>, Stop> {
        let id = job.id;
        let args = vmaf::args(input, pieces, staged, &log_name(id));
        let span = (DECODE_SHARE, 1.0);
        match self.run(id, Phase::Check, &args, kept_s(pieces), span) {
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(Stop::Failed(_)) => return Ok(None),
            Ok(_) => {}
        }

        let scores = fs::read(self.shared.stage.join(log_name(id)))
            .ok()
            .and_then(|json| vmaf::parse(&json));
        let facts = self.shared.tools.facts(staged);
        let (Some(scores), Ok(facts)) = (scores, facts) else {
            return Ok(None);
        };
        if vmaf::suspect(&scores, facts.frames) {
            return Ok(None);
        }

        let point = quality::Point {
            setting: plan.setting,
            mean: scores.mean,
            p1: scores.p1,
        };
        let mbps = (facts.video_bps as f64 / 1e6 * 1000.0).round() / 1000.0;
        let now = chrono::Utc::now().to_rfc3339();
        let db = self.shared.db.lock().unwrap();
        quality::record(&db, &plan.key, id, mbps, &point, &now).map_err(failed)?;
        let (grade, next) = Self::grade(&db, job, plan, &point).map_err(failed)?;

        Ok(Some(Scored {
            mean: scores.mean,
            p1: scores.p1,
            grade,
            next,
        }))
    }

    // The point's grade against the job's band, and the setting to try next: by the profile's slopes,
    // never one the job has measured already.
    fn grade(
        conn: &Connection,
        job: &jobs::Job,
        plan: &Plan,
        point: &quality::Point,
    ) -> rusqlite::Result<(quality::Grade, Option<f64>)> {
        let band = quality::band(conn, &job.key, &job.game)?;
        let grade = quality::grade(point.mean, point.p1, band);
        let slopes = quality::slopes(&quality::points(conn, &plan.key)?, plan.key.bpp_band);
        let tried = quality::job_settings(conn, job.id)?;
        let next = quality::next_setting(
            grade,
            point.setting,
            (point.mean, point.p1),
            band,
            slopes,
            &tried,
        );

        Ok((grade, next))
    }

    fn not_cancelled(&self) -> Result<(), Stop> {
        let state = self.shared.state.lock().unwrap();

        match state.active.as_ref().is_some_and(|a| a.cancelled) {
            true => Err(Stop::Cancelled),
            false => Ok(()),
        }
    }

    // One ffmpeg of the job, registered so pause, resume and cancel reach it; Ok is its stderr tail.
    fn run(
        &self,
        id: i64,
        phase: Phase,
        args: &[OsString],
        kept_s: f64,
        span: (f64, f64),
    ) -> Result<String, Stop> {
        let tracker = Arc::new(Mutex::new(Tracker::new(
            id,
            phase,
            kept_s,
            span,
            Instant::now(),
        )));
        let on_progress = {
            let tracker = tracker.clone();
            let shared = self.shared.clone();
            move |done_s: f64| {
                let sample = tracker.lock().unwrap().sample(Instant::now(), done_s);
                if let Some(progress) = sample {
                    (shared.emit)(Event::Progress(progress));
                }
            }
        };
        let process = self
            .shared
            .tools
            .start(args, &self.shared.stage, Box::new(on_progress))
            .map_err(failed)?;

        {
            let mut state = self.shared.state.lock().unwrap();
            let paused = state.paused;
            let active = state.active.as_mut().expect("a job being worked on");
            active.running = Some(Live {
                control: process.control.clone(),
                tracker,
            });
            if active.cancelled {
                let _ = process.control.kill();
            } else if paused {
                // Pause told the page already if this fails.
                let _ = active.freeze(Instant::now());
            }
        }

        let result = (process.wait)();
        {
            let mut state = self.shared.state.lock().unwrap();
            let active = state.active.as_mut().expect("a job being worked on");
            active.running = None;
            active.frozen = false;
            if active.cancelled {
                return Err(Stop::Cancelled);
            }
        }

        result.map_err(Stop::Failed)
    }
}

impl Active {
    fn freeze(&mut self, now: Instant) -> io::Result<()> {
        let Some(Live { control, tracker }) = &self.running else {
            return Ok(());
        };
        control.pause()?;
        tracker.lock().unwrap().pause(now);
        self.frozen = true;

        Ok(())
    }

    fn thaw(&mut self, now: Instant) -> io::Result<()> {
        let Some(Live { control, tracker }) = &self.running else {
            return Ok(());
        };
        control.resume()?;
        tracker.lock().unwrap().resume(now);
        self.frozen = false;

        Ok(())
    }
}

// Copies the staged file to _Processed/<game>/<file name>, ` (2)`, ` (3)` … when taken; the output's
// key. An existing file is never overwritten, and a copy that differs is deleted.
fn publish(root: &Path, staged: &Path, game: &str, file_name: &str) -> io::Result<String> {
    let folder = match clip_name::sanitize(game).as_str() {
        "" => "Misc".to_string(),
        game => game.to_string(),
    };
    let dir = root.join(PROCESSED).join(&folder);
    fs::create_dir_all(&dir)?;

    let name = Path::new(file_name);
    let stem = name
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let ext = name
        .extension()
        .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    for n in 1.. {
        let candidate = match n {
            1 => file_name.to_string(),
            n => format!("{stem} ({n}){ext}"),
        };
        match files::copy_verified(staged, &dir.join(&candidate)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            done => return done.map(|()| format!("{PROCESSED}/{folder}/{candidate}")),
        }
    }

    unreachable!("the loop returns")
}

// A re-encode's file takes the old one's place: copied in beside it under a temporary name, compared,
// then renamed over it (Windows replaces the file in one step, so a good file is always there). With
// the old gone it just lands. A failed rename leaves the old file and removes the temporary.
fn replace(root: &Path, staged: &Path, output: &str) -> io::Result<String> {
    let target = root.join(output);
    let mut name = target
        .file_name()
        .expect("an output names a file")
        .to_owned();
    name.push(".tmp");
    let temporary = target.with_file_name(name);
    fs::create_dir_all(target.parent().expect("an output is in a folder"))?;
    let _ = fs::remove_file(&temporary);

    files::copy_verified(staged, &temporary)?;
    if let Err(e) = fs::rename(&temporary, &target) {
        let _ = fs::remove_file(&temporary);
        return Err(e);
    }

    Ok(output.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::ffmpeg::Colour;
    use crate::review::{self, ClipInput, Piece};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const PEAK: &str = "PEAK/PEAK 2024.02.20 - 23.46.01.02.DVR.mp4";
    const OTHER: &str = "PEAK/PEAK 2024.02.21 - 20.00.00.02.DVR.mp4";

    #[derive(Default)]
    struct Fake {
        // Hold every encode until it is killed or released.
        hold: AtomicBool,
        // Hold only the check passes.
        hold_check: AtomicBool,
        release: AtomicBool,
        fail_encode: AtomicBool,
        bad_decode: AtomicBool,
        fail_vmaf: AtomicBool,
        // The log the VMAF pass writes; none writes nothing.
        vmaf_log: Mutex<Option<String>>,
        // The frame count the output's container states.
        output_frames: Mutex<Option<i64>>,
        live: AtomicUsize,
        most_live: AtomicUsize,
        paused: AtomicBool,
        // The job ids encoded, in order.
        started: Mutex<Vec<String>>,
        // The -crf value of each encode, in order.
        settings: Mutex<Vec<String>>,
        // The first line of `ffmpeg -version`; none is no FFmpeg.
        version: Mutex<Option<&'static str>>,
    }

    struct FakeControl(Arc<Fake>, AtomicBool);

    impl Control for FakeControl {
        fn pause(&self) -> io::Result<()> {
            self.0.paused.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn resume(&self) -> io::Result<()> {
            self.0.paused.store(false, Ordering::SeqCst);
            Ok(())
        }

        fn kill(&self) -> io::Result<()> {
            self.1.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    impl Tools for Arc<Fake> {
        fn streams(&self, _: &Path) -> io::Result<Streams> {
            Ok(Streams {
                audio_tracks: 1,
                colour: Colour::default(),
            })
        }

        fn start(
            &self,
            args: &[OsString],
            dir: &Path,
            mut on_progress: Box<dyn FnMut(f64) + Send>,
        ) -> io::Result<Process> {
            let text: Vec<String> = args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            let decoding = text.iter().any(|a| a == "-xerror");
            let measuring = text.iter().any(|a| a.contains("libvmaf"));
            let checking = decoding || measuring;
            let fake = self.clone();
            if measuring && let Some(json) = fake.vmaf_log.lock().unwrap().as_ref() {
                let graph = text.iter().find(|a| a.contains("log_path=")).unwrap();
                let (_, from) = graph.split_once("log_path=").unwrap();
                let name = from.split(':').next().unwrap();
                fs::write(dir.join(name), json)?;
            }
            if !checking {
                let output = Path::new(args.last().unwrap());
                fs::write(output, b"encoded")?;
                let id = output.file_stem().unwrap().to_string_lossy().into_owned();
                fake.started.lock().unwrap().push(id);
                let crf = args.iter().position(|a| a == "-crf").unwrap();
                let crf = args[crf + 1].to_string_lossy().into_owned();
                fake.settings.lock().unwrap().push(crf);
            }
            let live = fake.live.fetch_add(1, Ordering::SeqCst) + 1;
            fake.most_live.fetch_max(live, Ordering::SeqCst);
            on_progress(1.0);

            let killed = Arc::new(FakeControl(fake.clone(), AtomicBool::new(false)));
            let control = killed.clone();
            let wait = move || {
                while (fake.hold.load(Ordering::SeqCst)
                    || checking && fake.hold_check.load(Ordering::SeqCst))
                    && !fake.release.load(Ordering::SeqCst)
                    && !killed.1.load(Ordering::SeqCst)
                {
                    thread::sleep(Duration::from_millis(5));
                }
                fake.live.fetch_sub(1, Ordering::SeqCst);

                if killed.1.load(Ordering::SeqCst) {
                    Err("killed".to_string())
                } else if !checking && fake.fail_encode.load(Ordering::SeqCst) {
                    Err("ffmpeg failed: bad input".to_string())
                } else if measuring && fake.fail_vmaf.load(Ordering::SeqCst) {
                    Err("ffmpeg failed: no libvmaf".to_string())
                } else if decoding && fake.bad_decode.load(Ordering::SeqCst) {
                    Ok("invalid data found".to_string())
                } else {
                    Ok(String::new())
                }
            };

            Ok(Process {
                control,
                wait: Box::new(wait),
            })
        }

        fn probes(&self, _: &Path, _: (i64, i64), _: f64) -> Result<(), String> {
            Ok(())
        }

        fn version(&self) -> io::Result<Version> {
            let line = (*self.version.lock().unwrap())
                .ok_or_else(|| crate::ffmpeg::not_installed(io::ErrorKind::NotFound.into()))?;

            crate::ffmpeg::parse_version(line).ok_or_else(|| io::Error::other("unreadable"))
        }

        fn facts(&self, _: &Path) -> Result<Facts, String> {
            Ok(Facts {
                video_bps: 5_000_000,
                frames: *self.output_frames.lock().unwrap(),
            })
        }
    }

    // The log of `frames` frames each scoring `score`.
    fn log(frames: usize, score: f64) -> String {
        let each = format!(r#"{{"metrics":{{"vmaf":{score}}}}}"#);
        let all = vec![each; frames].join(",");

        format!(r#"{{"frames":[{all}],"pooled_metrics":{{"vmaf":{{"mean":{score}}}}}}}"#)
    }

    struct Setup {
        root: tempfile::TempDir,
        stage: tempfile::TempDir,
        db: Arc<Mutex<Connection>>,
        fake: Arc<Fake>,
        worker: Worker,
        events: Arc<Mutex<Vec<Event>>>,
    }

    // A library of two 60 s videos on disk and in the index.
    fn setup() -> Setup {
        let root = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir().unwrap();
        let conn = db::memory();
        settings::set(&conn, settings::LIBRARY, root.path().to_str().unwrap()).unwrap();
        for key in [PEAK, OTHER] {
            let file = root.path().join(key);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, key).unwrap();
            conn.execute(
                "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES (?1, 500, 1, 60, 2560, 1440, 59.94, 20000000)",
                [key],
            )
            .unwrap();
        }
        let db = Arc::new(Mutex::new(conn));
        let fake = Arc::new(Fake::default());
        *fake.version.lock().unwrap() = Some("ffmpeg version 9.0.2-full_build-www.gyan.dev");
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        let worker = Worker::new(
            db.clone(),
            fake.clone(),
            stage.path().join("stage"),
            move |event| log.lock().unwrap().push(event),
        )
        .unwrap();

        Setup {
            root,
            stage,
            db,
            fake,
            worker,
            events,
        }
    }

    impl Setup {
        fn save(&self, key: &str, title: &str) -> i64 {
            let clip = ClipInput {
                title: title.into(),
                game: "PEAK".into(),
                great: false,
                best: false,
                pieces: vec![Piece {
                    start_s: 1.0,
                    end_s: 5.0,
                }],
            };
            let mut conn = self.db.lock().unwrap();
            review::save(&mut conn, key, &clip, "2026-11-06T10:00:00Z").unwrap();

            conn.query_row("SELECT max(id) FROM job", [], |row| row.get(0))
                .unwrap()
        }

        fn job(&self, id: i64) -> jobs::Job {
            jobs::get(&self.db.lock().unwrap(), id).unwrap().unwrap()
        }

        fn status(&self, id: i64) -> String {
            self.job(id).status
        }

        fn processed(&self) -> Vec<String> {
            let dir = self.root.path().join(PROCESSED).join("PEAK");
            let mut names: Vec<String> = fs::read_dir(dir)
                .map(|d| {
                    d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }

        fn staged(&self) -> Vec<PathBuf> {
            fs::read_dir(self.stage.path().join("stage"))
                .map(|d| d.map(|e| e.unwrap().path()).collect())
                .unwrap_or_default()
        }

        fn in_bin(&self, key: &str) -> bool {
            self.root.path().join("_Bin").join(key).exists()
        }
    }

    fn until(mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() && started.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(done(), "timed out");
    }

    #[test]
    fn jobs_run_in_queue_order_one_at_a_time() {
        let s = setup();
        let a = s.save(PEAK, "a");
        let b = s.save(PEAK, "b");
        let c = s.save(OTHER, "c");
        s.fake.hold.store(true, Ordering::SeqCst);
        s.fake.release.store(true, Ordering::SeqCst);

        s.worker.spawn();
        s.worker.wake();
        until(|| [a, b, c].iter().all(|&id| s.status(id) == "done"));

        let order: Vec<String> = s.fake.started.lock().unwrap().clone();
        assert_eq!(order, [a, b, c].map(|id| id.to_string()));
        assert_eq!(s.fake.most_live.load(Ordering::SeqCst), 1);
    }

    fn recorded(s: &Setup, id: i64) -> (Option<String>, Option<f64>) {
        s.db.lock()
            .unwrap()
            .query_row(
                "SELECT encoder, setting FROM job WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    #[test]
    fn a_job_encodes_at_the_setting_its_profiles_measurements_predict() {
        let s = setup();
        // PEAK's 1440p source is 0.09 bits per pixel: lean. Mean 92 at 40 and 84 at 50 reach the
        // default band's midpoint, 90.5, at 41.9; the 1% low reaches its floor, 76, at 49.
        s.db.lock()
            .unwrap()
            .execute_batch(
                "INSERT INTO quality_profile (id, encoder, game, tier, bpp_band) VALUES (1, 'svt-av1', 'PEAK', 1440, 'lean');
                 INSERT INTO quality_measurement (profile_id, setting, mbps, vmaf_mean, vmaf_p1, measured_at) VALUES
                   (1, 40, 5, 92, 85, '2026-01-01'), (1, 50, 4, 84, 75, '2026-01-02');",
            )
            .unwrap();
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        assert_eq!(s.fake.settings.lock().unwrap().as_slice(), ["42"]);
        assert_eq!(recorded(&s, id), (Some("svt-av1".to_string()), Some(42.0)));
    }

    #[test]
    fn a_job_with_no_profile_encodes_at_its_bpp_bands_default_and_creates_none() {
        let s = setup();
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        assert_eq!(s.fake.settings.lock().unwrap().as_slice(), ["52"]);
        assert_eq!(recorded(&s, id), (Some("svt-av1".to_string()), Some(52.0)));
        let profiles: i64 =
            s.db.lock()
                .unwrap()
                .query_row("SELECT count(*) FROM quality_profile", [], |row| row.get(0))
                .unwrap();
        assert_eq!(profiles, 0);
    }

    fn measurements(s: &Setup) -> Vec<(i64, f64, f64, f64, f64, Option<i64>)> {
        let db = s.db.lock().unwrap();
        let mut rows = db
            .prepare(
                "SELECT profile_id, setting, mbps, vmaf_mean, vmaf_p1, job_id FROM quality_measurement ORDER BY id",
            )
            .unwrap();
        rows.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    fn scores(s: &Setup, id: i64) -> (Option<f64>, Option<f64>) {
        s.db.lock()
            .unwrap()
            .query_row(
                "SELECT vmaf_mean, vmaf_p1 FROM job WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn profiles(s: &Setup) -> i64 {
        s.db.lock()
            .unwrap()
            .query_row("SELECT count(*) FROM quality_profile", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_measured_job_keeps_its_scores_and_makes_its_profile_with_its_first_point() {
        let s = setup();
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 90.0));
        *s.fake.output_frames.lock().unwrap() = Some(120);
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        // The 1440p source at 20 Mbps is 0.09 bits per pixel: lean, which starts at 52.
        assert_eq!(s.status(id), "done");
        assert_eq!(scores(&s, id), (Some(90.0), Some(90.0)));
        assert_eq!(measurements(&s), [(1, 52.0, 5.0, 90.0, 90.0, Some(id))]);
        let band: String =
            s.db.lock()
                .unwrap()
                .query_row("SELECT bpp_band FROM quality_profile", [], |row| row.get(0))
                .unwrap();
        assert_eq!(band, "lean");
        assert!(s.staged().is_empty());
    }

    fn grade_of(s: &Setup, id: i64) -> (Option<String>, Option<f64>) {
        s.db.lock()
            .unwrap()
            .query_row(
                "SELECT grade, next_setting FROM job WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    // The default band is 89 to 92, midpoint 90.5, 1% low floor 76; lean's slopes are 0.37 and 1.14, and
    // a lean clip starts at 52.
    #[test]
    fn a_job_in_its_band_is_green_with_no_next_setting() {
        let s = setup();
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 90.0));
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        assert_eq!(grade_of(&s, id), (Some("green".to_string()), None));
        assert!(!s.job(id).can_reencode);
    }

    #[test]
    fn a_job_under_its_band_is_low_and_gets_the_lower_setting() {
        let s = setup();
        // (90.5 - 87) / 0.37 = 9.46 up to 10: 52 - 10.
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 87.0));
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        assert_eq!(grade_of(&s, id), (Some("low".to_string()), Some(42.0)));
        assert!(s.job(id).can_reencode);
    }

    #[test]
    fn a_job_over_its_band_is_high_and_gets_the_higher_setting() {
        let s = setup();
        // (93 - 90.5) / 0.37 = 6.76 down to 6: 52 + 6.
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 93.0));
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        assert_eq!(grade_of(&s, id), (Some("high".to_string()), Some(58.0)));
    }

    #[test]
    fn a_job_with_no_measurement_has_no_grade() {
        let s = setup();
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        assert_eq!(grade_of(&s, id), (None, None));
        assert!(!s.job(id).can_reencode);
    }

    impl Setup {
        // The job's file, which the test then marks as the old one.
        fn old_output(&self, id: i64) -> PathBuf {
            let output = self.job(id).output.unwrap();
            let file = self.root.path().join(output);
            fs::write(&file, "old").unwrap();

            file
        }

        fn again(&self, id: i64) {
            jobs::reencode(&self.db.lock().unwrap(), id).unwrap();
        }
    }

    // A clip encoded and measured low (87 against the default band's 89 to 92): it asks for setting 42.
    fn done_low(s: &Setup) -> (i64, PathBuf) {
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 87.0));
        let id = s.save(PEAK, "a");
        s.worker.run_next();
        let old = s.old_output(id);

        (id, old)
    }

    #[test]
    fn a_re_encode_encodes_at_the_next_setting_and_replaces_the_file_at_its_path() {
        let s = setup();
        let (id, old) = done_low(&s);
        let name = s.processed();
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 90.0));
        s.again(id);

        s.worker.run_next();

        assert_eq!(s.fake.settings.lock().unwrap().as_slice(), ["52", "42"]);
        assert_eq!(recorded(&s, id), (Some("svt-av1".to_string()), Some(42.0)));
        assert_eq!(s.status(id), "done");
        assert_eq!(fs::read_to_string(&old).unwrap(), "encoded");
        assert_eq!(s.processed(), name);
        assert_eq!(grade_of(&s, id), (Some("green".to_string()), None));
        assert_eq!(scores(&s, id), (Some(90.0), Some(90.0)));
        assert_eq!(measurements(&s).len(), 2);
        assert!(s.staged().is_empty());
    }

    #[test]
    fn a_re_encode_whose_old_file_is_gone_lands_at_its_path_as_a_new_file() {
        let s = setup();
        let (id, old) = done_low(&s);
        fs::remove_file(&old).unwrap();
        s.again(id);

        s.worker.run_next();

        assert_eq!(fs::read_to_string(&old).unwrap(), "encoded");
        assert_eq!(s.processed().len(), 1);
    }

    #[test]
    fn a_re_encode_goes_to_the_end_of_the_queue() {
        let s = setup();
        let (id, _) = done_low(&s);
        let waiting = s.save(OTHER, "b");

        s.again(id);

        assert!(s.worker.run_next());
        assert_eq!(s.status(waiting), "done");
        assert_eq!(s.status(id), "pending");
    }

    #[test]
    fn a_re_encode_taken_out_of_the_queue_is_done_again_with_its_old_file() {
        let s = setup();
        let (id, old) = done_low(&s);
        s.again(id);

        s.worker.cancel(id).unwrap();

        assert_eq!(s.status(id), "done");
        assert_eq!(fs::read_to_string(&old).unwrap(), "old");
        assert_eq!(grade_of(&s, id), (Some("low".to_string()), Some(42.0)));
        assert!(!s.worker.run_next());
    }

    #[test]
    fn a_cancelled_re_encode_is_done_again_with_its_old_file_and_scores() {
        let s = setup();
        let (id, old) = done_low(&s);
        let finished = s.job(id);
        s.again(id);
        s.fake.hold.store(true, Ordering::SeqCst);
        s.worker.spawn();
        s.worker.wake();
        until(|| s.status(id) == "running" && s.fake.live.load(Ordering::SeqCst) == 1);

        s.worker.cancel(id).unwrap();

        until(|| s.status(id) == "done");
        assert_eq!(fs::read_to_string(&old).unwrap(), "old");
        assert_eq!(scores(&s, id), (Some(87.0), Some(87.0)));
        assert_eq!(s.job(id).output, finished.output);
        assert!(s.job(id).can_reencode && s.staged().is_empty());
    }

    #[test]
    fn a_re_encode_cancelled_during_its_check_leaves_the_setting_and_scores_as_they_were() {
        let s = setup();
        let (id, _) = done_low(&s);
        s.again(id);
        s.fake.hold_check.store(true, Ordering::SeqCst);
        s.worker.spawn();
        s.worker.wake();
        until(|| {
            s.fake.settings.lock().unwrap().len() == 2 && s.fake.live.load(Ordering::SeqCst) == 1
        });

        s.worker.cancel(id).unwrap();

        until(|| s.status(id) == "done");
        assert_eq!(recorded(&s, id), (Some("svt-av1".to_string()), Some(52.0)));
        assert_eq!(scores(&s, id), (Some(87.0), Some(87.0)));
        assert_eq!(grade_of(&s, id), (Some("low".to_string()), Some(42.0)));
    }

    #[test]
    fn a_failed_re_encode_is_failed_and_its_old_file_stays_its_output() {
        let s = setup();
        let (id, old) = done_low(&s);
        let output = s.job(id).output;
        s.fake.fail_encode.store(true, Ordering::SeqCst);
        s.again(id);

        s.worker.run_next();

        let job = s.job(id);
        assert_eq!(job.status, "failed");
        assert_eq!(job.error.as_deref(), Some("ffmpeg failed: bad input"));
        assert_eq!(job.output, output);
        assert_eq!(fs::read_to_string(&old).unwrap(), "old");
    }

    #[test]
    fn a_re_encode_that_cannot_take_the_old_files_place_fails_and_leaves_no_temporary() {
        let s = setup();
        let (id, old) = done_low(&s);
        // A folder where the file was: nothing can be renamed over it.
        fs::remove_file(&old).unwrap();
        fs::create_dir(&old).unwrap();
        fs::write(old.join("keep"), "x").unwrap();
        s.again(id);

        s.worker.run_next();

        assert_eq!(s.status(id), "failed");
        assert!(old.join("keep").exists());
        assert_eq!(s.processed(), [old.file_name().unwrap().to_string_lossy()]);
    }

    #[test]
    fn a_re_encode_with_no_measurement_clears_the_old_scores_it_replaced() {
        let s = setup();
        let (id, old) = done_low(&s);
        s.fake.fail_vmaf.store(true, Ordering::SeqCst);
        s.again(id);

        s.worker.run_next();

        assert_eq!(fs::read_to_string(&old).unwrap(), "encoded");
        assert_eq!(scores(&s, id), (None, None));
        assert_eq!(grade_of(&s, id), (None, None));
        assert!(!s.job(id).can_reencode);
    }

    #[test]
    fn a_re_encode_leaves_the_original_in_bin_where_it_is() {
        let s = setup();
        let (id, _) = done_low(&s);
        assert!(s.in_bin(PEAK));
        s.again(id);

        s.worker.run_next();

        assert!(s.in_bin(PEAK) && !s.root.path().join(PEAK).exists());
        assert_eq!(s.job(id).error, None);
    }

    #[test]
    fn a_re_encode_still_low_steps_on_from_its_own_setting() {
        let s = setup();
        let (id, _) = done_low(&s);
        // 87 at 52 and at 42 is a flat fit, so lean's slopes stay: 42 - 10.
        s.again(id);
        s.worker.run_next();

        assert_eq!(grade_of(&s, id), (Some("low".to_string()), Some(32.0)));
    }

    #[test]
    fn a_measurement_joins_the_profile_that_exists() {
        let s = setup();
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 90.0));
        s.db.lock()
            .unwrap()
            .execute_batch(
                "INSERT INTO quality_profile (id, encoder, game, tier, bpp_band) VALUES (7, 'svt-av1', 'PEAK', 1440, 'lean');",
            )
            .unwrap();
        let id = s.save(PEAK, "a");

        s.worker.run_next();

        assert_eq!(profiles(&s), 1);
        assert_eq!(measurements(&s), [(7, 52.0, 5.0, 90.0, 90.0, Some(id))]);
    }

    #[test]
    fn a_suspect_measurement_publishes_the_clip_with_no_scores_and_records_nothing() {
        let s = setup();
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 50.0));
        let low = s.save(PEAK, "low");
        s.worker.run_next();
        // Good scores, but 119 frames compared where the output has 120.
        *s.fake.vmaf_log.lock().unwrap() = Some(log(119, 90.0));
        *s.fake.output_frames.lock().unwrap() = Some(120);
        let short = s.save(OTHER, "short");

        s.worker.run_next();

        for id in [low, short] {
            assert_eq!(s.status(id), "done");
            assert_eq!(scores(&s, id), (None, None));
        }
        assert_eq!(s.processed().len(), 2);
        assert!(measurements(&s).is_empty() && profiles(&s) == 0);
    }

    #[test]
    fn a_failed_or_unreadable_measurement_publishes_the_clip_with_no_scores() {
        let s = setup();
        s.fake.fail_vmaf.store(true, Ordering::SeqCst);
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 90.0));
        let failed = s.save(PEAK, "failed");
        s.worker.run_next();
        s.fake.fail_vmaf.store(false, Ordering::SeqCst);
        *s.fake.vmaf_log.lock().unwrap() = Some("{".to_string());
        let unreadable = s.save(OTHER, "unreadable");

        s.worker.run_next();

        for id in [failed, unreadable] {
            assert_eq!(s.status(id), "done");
            assert_eq!(scores(&s, id), (None, None));
        }
        assert_eq!(s.processed().len(), 2);
        assert!(measurements(&s).is_empty() && s.staged().is_empty());
    }

    #[test]
    fn a_measurement_outlives_its_discarded_clip() {
        let s = setup();
        *s.fake.vmaf_log.lock().unwrap() = Some(log(120, 90.0));
        s.save(PEAK, "a");
        s.worker.run_next();

        review::discard(&s.db.lock().unwrap(), PEAK, "2026-11-06T11:00:00Z").unwrap();

        assert_eq!(
            s.db.lock()
                .unwrap()
                .query_row("SELECT count(*) FROM job", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(measurements(&s), [(1, 52.0, 5.0, 90.0, 90.0, None)]);
    }

    #[test]
    fn the_check_phase_runs_from_zero_to_the_end_once_across_both_passes() {
        let s = setup();
        s.save(PEAK, "a");

        s.worker.run_next();

        // 4 s kept. The decode fills the first tenth, the VMAF pass the rest; each reports 1 s of 4.
        let events = s.events.lock().unwrap();
        let checks: Vec<f64> = events
            .iter()
            .filter_map(|e| match e {
                Event::Progress(p) if p.phase == Phase::Check => Some(p.done_s),
                _ => None,
            })
            .collect();
        assert_eq!(checks.len(), 2);
        assert!((checks[0] - 0.1).abs() < 1e-9, "{checks:?}");
        assert!((checks[1] - 1.3).abs() < 1e-9, "{checks:?}");
    }

    #[test]
    fn a_finished_clip_lands_in_processed_and_a_taken_name_gets_a_number() {
        let s = setup();
        let one = s.save(PEAK, "same");
        let two = s.save(PEAK, "same");

        assert!(s.worker.run_next() && s.worker.run_next() && !s.worker.run_next());

        let (one, two) = (s.job(one), s.job(two));
        let name = one.file_name.clone();
        let numbered = name.replace(".mp4", " (2).mp4");
        assert_eq!(one.output.unwrap(), format!("_Processed/PEAK/{name}"));
        assert_eq!(two.output.unwrap(), format!("_Processed/PEAK/{numbered}"));
        assert_eq!(s.processed(), {
            let mut both = vec![name, numbered];
            both.sort();
            both
        });
        assert_eq!(
            fs::read(
                s.root
                    .path()
                    .join(PROCESSED)
                    .join("PEAK")
                    .join(&one.file_name)
            )
            .unwrap(),
            b"encoded"
        );
        assert!(s.staged().is_empty());
        assert_eq!((one.error, two.status.as_str()), (None, "done"));
    }

    #[test]
    fn a_failed_encode_keeps_the_original_deletes_the_staged_file_and_the_next_job_runs() {
        let s = setup();
        let bad = s.save(PEAK, "bad");
        let good = s.save(OTHER, "good");
        s.fake.fail_encode.store(true, Ordering::SeqCst);

        s.worker.run_next();
        s.fake.fail_encode.store(false, Ordering::SeqCst);
        s.worker.run_next();

        let bad = s.job(bad);
        assert_eq!(bad.status, "failed");
        assert!(bad.error.unwrap().contains("bad input"));
        assert_eq!(s.status(good), "done");
        assert!(s.root.path().join(PEAK).exists() && !s.in_bin(PEAK));
        assert_eq!(s.processed().len(), 1);
        assert!(s.staged().is_empty());
    }

    #[test]
    fn a_decode_error_fails_the_job_and_publishes_nothing() {
        let s = setup();
        let id = s.save(PEAK, "a");
        s.fake.bad_decode.store(true, Ordering::SeqCst);

        s.worker.run_next();

        assert_eq!(s.status(id), "failed");
        assert_eq!(s.job(id).error.as_deref(), Some("invalid data found"));
        assert!(s.processed().is_empty() && s.staged().is_empty());
        assert!(s.root.path().join(PEAK).exists());
    }

    #[test]
    fn a_video_gone_from_the_library_fails_its_job() {
        let s = setup();
        let id = s.save(PEAK, "a");
        fs::remove_file(s.root.path().join(PEAK)).unwrap();

        s.worker.run_next();

        assert_eq!(s.status(id), "failed");
        assert_eq!(
            s.job(id).error.as_deref(),
            Some("The video isn't in the library any more")
        );
    }

    #[test]
    fn a_binned_video_is_encoded_from_bin() {
        let s = setup();
        let id = s.save(PEAK, "a");
        let bin = s.root.path().join("_Bin").join(PEAK);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::rename(s.root.path().join(PEAK), bin).unwrap();

        s.worker.run_next();

        assert_eq!(s.status(id), "done");
    }

    #[test]
    fn the_original_goes_to_bin_when_every_clip_of_the_video_is_done() {
        let s = setup();
        let a = s.save(PEAK, "a");
        let b = s.save(PEAK, "b");
        s.save(OTHER, "c");

        s.worker.run_next();
        assert!(!s.in_bin(PEAK), "one clip of the video is still pending");
        s.worker.run_next();
        assert!(s.in_bin(PEAK) && !s.root.path().join(PEAK).exists());
        assert_eq!(
            (s.status(a).as_str(), s.status(b).as_str()),
            ("done", "done")
        );
        assert_eq!(s.job(b).error, None);
    }

    #[test]
    fn one_failed_clip_keeps_the_original_in_place() {
        let s = setup();
        s.save(PEAK, "a");
        s.save(PEAK, "b");
        s.fake.fail_encode.store(true, Ordering::SeqCst);
        s.worker.run_next();
        s.fake.fail_encode.store(false, Ordering::SeqCst);

        s.worker.run_next();

        assert!(!s.in_bin(PEAK));
        assert!(s.root.path().join(PEAK).exists());
    }

    #[test]
    fn a_failed_move_to_bin_leaves_the_job_done_with_a_note() {
        let s = setup();
        let id = s.save(PEAK, "a");
        let taken = s.root.path().join("_Bin").join(PEAK);
        fs::create_dir_all(taken.parent().unwrap()).unwrap();
        fs::write(taken, "another").unwrap();

        s.worker.run_next();

        let job = s.job(id);
        assert_eq!(job.status, "done");
        assert!(
            job.error
                .unwrap()
                .starts_with("The original stayed in place")
        );
        assert!(s.root.path().join(PEAK).exists());
    }

    #[test]
    fn cancelling_the_running_job_kills_it_and_deletes_the_staged_file() {
        let s = setup();
        let id = s.save(PEAK, "a");
        let next = s.save(OTHER, "b");
        s.fake.hold.store(true, Ordering::SeqCst);
        s.worker.spawn();
        s.worker.wake();
        until(|| s.status(id) == "running" && s.fake.live.load(Ordering::SeqCst) == 1);

        s.worker.cancel(id).unwrap();
        s.fake.release.store(true, Ordering::SeqCst);

        until(|| s.status(next) == "done");
        assert_eq!(s.status(id), "cancelled");
        assert!(s.processed().len() == 1 && s.staged().is_empty());
        assert!(s.root.path().join(PEAK).exists());
    }

    #[test]
    fn cancelling_a_pending_job_removes_it() {
        let s = setup();
        let id = s.save(PEAK, "a");

        s.worker.cancel(id).unwrap();

        assert_eq!(s.status(id), "cancelled");
        assert!(!s.worker.run_next());
    }

    #[test]
    fn pause_holds_the_queue_and_freezes_the_running_encode_until_resume() {
        let s = setup();
        s.worker.pause().unwrap();
        let first = s.save(PEAK, "a");
        s.worker.spawn();
        s.worker.changed();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(s.status(first), "pending");
        assert!(s.worker.paused());

        s.worker.resume().unwrap();
        s.fake.hold.store(true, Ordering::SeqCst);
        let second = s.save(OTHER, "b");
        s.worker.changed();
        until(|| s.status(first) == "running" && s.fake.live.load(Ordering::SeqCst) == 1);

        s.worker.pause().unwrap();
        assert!(s.fake.paused.load(Ordering::SeqCst));
        s.worker.resume().unwrap();
        assert!(!s.fake.paused.load(Ordering::SeqCst));
        s.worker.pause().unwrap();
        s.fake.release.store(true, Ordering::SeqCst);
        until(|| s.status(first) == "done");
        thread::sleep(Duration::from_millis(200));
        assert_eq!(s.status(second), "pending");

        s.worker.resume().unwrap();
        until(|| s.status(second) == "done");
    }

    fn launch(s: &Setup) -> Worker {
        let stage = s.stage.path().join("again");

        Worker::new(s.db.clone(), s.fake.clone(), stage, |_| {}).unwrap()
    }

    #[test]
    fn an_old_ffmpeg_pauses_the_queue_at_launch_and_resume_stays_paused_until_it_is_new() {
        let s = setup();
        let id = s.save(PEAK, "a");
        *s.fake.version.lock().unwrap() = Some("ffmpeg version 8.1.2-full_build-www.gyan.dev");

        let worker = launch(&s);

        assert!(worker.paused());
        assert_eq!(
            worker.unfit().as_deref(),
            Some("FFmpeg 9 or newer is needed; this is 8.1.2")
        );
        assert!(!worker.run_next());
        assert_eq!(s.status(id), "pending");

        worker.resume().unwrap();
        assert!(worker.paused());
        assert!(worker.unfit().is_some());
        assert!(!worker.run_next());

        *s.fake.version.lock().unwrap() = Some("ffmpeg version n9.0.2");
        worker.resume().unwrap();
        assert!(!worker.paused());
        assert_eq!(worker.unfit(), None);
        assert!(worker.run_next());
        assert_eq!(s.status(id), "done");
    }

    #[test]
    fn a_missing_ffmpeg_pauses_the_queue_with_its_own_reason() {
        let s = setup();
        let id = s.save(PEAK, "a");
        *s.fake.version.lock().unwrap() = None;

        let worker = launch(&s);

        assert!(worker.paused());
        assert_eq!(
            worker.unfit().as_deref(),
            Some("FFmpeg isn't installed or isn't on PATH")
        );
        assert!(!worker.run_next());
        assert_eq!(s.status(id), "pending");
    }

    #[test]
    fn the_queue_waits_for_a_library_folder() {
        let s = setup();
        s.save(PEAK, "a");
        s.db.lock()
            .unwrap()
            .execute("DELETE FROM setting", [])
            .unwrap();

        assert!(!s.worker.run_next());
    }

    #[test]
    fn at_launch_a_running_job_goes_back_in_line_and_the_stage_is_emptied() {
        let s = setup();
        let id = s.save(PEAK, "a");
        s.db.lock()
            .unwrap()
            .execute("UPDATE job SET status = 'running'", [])
            .unwrap();
        let stage = s.stage.path().join("stage");
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("9.mp4"), "leftover").unwrap();

        let worker = Worker::new(s.db.clone(), s.fake.clone(), stage, |_| {}).unwrap();

        assert_eq!(s.status(id), "pending");
        assert!(s.staged().is_empty());
        assert!(!worker.paused());
    }

    #[test]
    fn the_page_hears_of_each_change_and_of_progress() {
        let s = setup();
        s.save(PEAK, "a");

        s.worker.run_next();

        let events = s.events.lock().unwrap();
        assert!(events.contains(&Event::QueueChanged));
        let phases: Vec<Phase> = events
            .iter()
            .filter_map(|e| match e {
                Event::Progress(p) => Some(p.phase),
                _ => None,
            })
            .collect();
        assert_eq!(phases, [Phase::Encode, Phase::Check, Phase::Check]);
    }

    #[test]
    fn progress_comes_at_most_four_a_second_with_a_rate_that_skips_paused_time() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut tracker = Tracker::new(1, Phase::Encode, 100.0, (0.0, 1.0), t0);

        assert_eq!(tracker.sample(at(0), 0.0).unwrap().left_s, None);
        assert!(tracker.sample(at(100), 1.0).is_none());
        // 10 s of output in 5 s of work: 10 s/s, 80 s to go.
        let first = tracker.sample(at(5000), 10.0).unwrap();
        assert_eq!((first.done_s, first.left_s), (10.0, Some(45.0)));
        tracker.pause(at(6000));
        tracker.resume(at(66000));
        // 20 s of output in 10 s of work, though 70 s have passed.
        let later = tracker.sample(at(70000), 20.0).unwrap();
        assert_eq!(later.left_s, Some(40.0));
        assert_eq!(tracker.sample(at(80000), 150.0).unwrap().done_s, 100.0);
    }

    #[test]
    fn only_the_last_pass_of_a_phase_tells_the_time_left() {
        let t0 = Instant::now();
        let at = t0 + Duration::from_secs(5);
        let mut decode = Tracker::new(1, Phase::Check, 100.0, (0.0, DECODE_SHARE), t0);
        let mut vmaf = Tracker::new(1, Phase::Check, 100.0, (DECODE_SHARE, 1.0), t0);

        assert_eq!(decode.sample(at, 10.0).unwrap().left_s, None);
        assert_eq!(vmaf.sample(at, 10.0).unwrap().left_s, Some(45.0));
    }

    #[cfg(windows)]
    #[test]
    fn a_real_clip_is_encoded_through_the_queue_into_processed() {
        use crate::{encoder::Encoder, ffmpeg};
        use std::process::Command;

        let root = tempfile::tempdir().unwrap();
        let file = root.path().join(PEAK);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=30:duration=4")
            .args(["-f", "lavfi", "-i", "sine=duration=4"])
            .args(["-c:v", "mpeg4", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&file);
        assert!(ffmpeg::run(ffmpeg).unwrap().status.success());
        let probe = ffmpeg::probe(&file).unwrap().unwrap();
        let conn = db::memory();
        settings::set(&conn, settings::LIBRARY, root.path().to_str().unwrap()).unwrap();
        conn.execute(
            "INSERT INTO source (path, size, modified_ms, duration_s, width, height, fps, video_bps) VALUES (?1, 1, 1, ?2, ?3, ?4, ?5, ?6)",
            (
                PEAK,
                probe.duration_s,
                probe.width,
                probe.height,
                probe.fps,
                probe.video_bps,
            ),
        )
        .unwrap();
        let db = Arc::new(Mutex::new(conn));
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        let stage = root.path().join("stage");
        let worker = Worker::new(
            db.clone(),
            Real(Encoder::new().unwrap()),
            stage.clone(),
            move |event| log.lock().unwrap().push(event),
        )
        .unwrap();
        let clip = ClipInput {
            title: "real".into(),
            game: "PEAK".into(),
            great: false,
            best: false,
            pieces: vec![Piece {
                start_s: 0.5,
                end_s: 2.5,
            }],
        };
        review::save(&mut db.lock().unwrap(), PEAK, &clip, "2026-11-06T10:00:00Z").unwrap();

        assert!(worker.run_next());

        let job = jobs::get(&db.lock().unwrap(), 1).unwrap().unwrap();
        assert_eq!((job.status.as_str(), job.error), ("done", None));
        let output = root.path().join(job.output.unwrap());
        verify::probes(&output, (320, 180), 2.0).unwrap();
        let (mean, p1): (f64, f64) = db
            .lock()
            .unwrap()
            .query_row("SELECT vmaf_mean, vmaf_p1 FROM job", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert!(mean > 60.0 && p1 > 20.0, "{mean} {p1}");
        let measured: i64 = db
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM quality_measurement", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(measured, 1);
        assert!(root.path().join("_Bin").join(PEAK).exists());
        assert!(!stage.join("1.mp4").exists() && !stage.join("1.vmaf.json").exists());
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Event::Progress(_)))
        );
    }
}
