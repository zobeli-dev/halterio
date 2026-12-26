//! A recording in progress: three threads, one for the pointer and keys, one
//! sampling the screen, one for the microphone.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::ink::{LiveInk, Tracker};
use crate::platform::{self, ScreenSource};
use crate::{Click, Display, Grid, Sample, Stroke};

/// How often the pointer and keys are read.
const INPUT_EVERY: Duration = Duration::from_millis(4);
/// How often the screen is sampled when nothing happens.
const SAMPLE_EVERY: Duration = Duration::from_millis(500);
/// A sample is kept when this share of the screen changed since the last kept.
const KEEP_CHANGED: f32 = 0.004;
/// Kept samples stop (except right after a click or mark) past this many.
const MAX_SAMPLES: usize = 600;
/// Samples (and so keyframes) are at most this many pixels on the long side.
pub const LONG_EDGE: u32 = 1920;
/// A window left out this soon after the start is taken out of the opening
/// sample too, by taking it again: the capsule opens while the recording
/// starts, so the first sample can show it.
const RETAKE_OPENING: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub struct Options {
    /// Scratch space for samples; the bundle is built from it.
    pub work_dir: PathBuf,
    /// A display id, or `None` for the one under the pointer.
    pub display: Option<u32>,
    /// A `halterio_voice::InputDevice` id; `None` is the system default.
    pub microphone: Option<String>,
    /// Record narration at all.
    pub narrate: bool,
    pub max_seconds: u64,
    /// Shift held alone draws, as well as the held shortcut.
    pub shift_draws: bool,
}

/// What a finished recording hands to [`crate::build`].
#[derive(Debug)]
pub struct Recording {
    pub display: Display,
    pub started_at: chrono::DateTime<chrono::Local>,
    pub duration_ms: u64,
    pub strokes: Vec<Stroke>,
    pub clicks: Vec<Click>,
    pub samples: Vec<Sample>,
    /// Mono samples and their rate.
    pub audio: Option<(Vec<f32>, u32)>,
    /// Why there is no narration, when the microphone failed.
    pub audio_error: Option<String>,
    pub work_dir: PathBuf,
}

#[derive(Default)]
struct Events {
    strokes: Vec<Stroke>,
    clicks: Vec<Click>,
}

/// Wakes the sampler early, right after a click or a mark.
#[derive(Default)]
struct Trigger {
    pending: Mutex<bool>,
    wake: Condvar,
}

impl Trigger {
    fn fire(&self) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }
    /// Waits up to `timeout`; true when fired.
    fn wait(&self, timeout: Duration) -> bool {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let (mut pending, _) = self
            .wake
            .wait_timeout_while(pending, timeout, |p| !*p)
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *pending)
    }
}

struct Shared {
    stop: AtomicBool,
    pen: AtomicBool,
    level: Arc<AtomicU32>,
    exclude: Mutex<Vec<u32>>,
    trigger: Trigger,
    events: Mutex<Events>,
    samples: Mutex<Vec<Sample>>,
    sample_error: Mutex<Option<String>>,
    ink: Arc<LiveInk>,
}

pub struct Recorder {
    options: Options,
    display: Display,
    started: Instant,
    started_at: chrono::DateTime<chrono::Local>,
    shared: Arc<Shared>,
    input: Option<JoinHandle<()>>,
    sampler: Option<JoinHandle<()>>,
    microphone: Option<JoinHandle<(Option<(Vec<f32>, u32)>, Option<String>)>>,
}

impl Recorder {
    /// Starts recording. Fails at once when the screen can't be captured
    /// (permission, OS) rather than recording nothing.
    pub fn start(options: Options) -> Result<Self> {
        platform::availability()?;
        let display = match options.display {
            Some(id) => platform::displays().into_iter().find(|d| d.id == id),
            None => platform::display_at(platform::input().pointer),
        }
        .context("No display to record")?;
        std::fs::create_dir_all(options.work_dir.join("samples"))
            .context("Couldn’t create the annotation folder")?;
        let started = Instant::now();
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            pen: AtomicBool::new(false),
            level: Arc::new(AtomicU32::new(0)),
            exclude: Mutex::new(Vec::new()),
            trigger: Trigger::default(),
            events: Mutex::new(Events::default()),
            samples: Mutex::new(Vec::new()),
            sample_error: Mutex::new(None),
            ink: Arc::new(LiveInk::default()),
        });

        // The first sample proves the screen can be recorded.
        let (first_tx, first_rx) = std::sync::mpsc::sync_channel::<Result<()>>(1);
        let sampler = {
            let shared = shared.clone();
            let dir = options.work_dir.join("samples");
            std::thread::Builder::new()
                .name("annotate-screen".into())
                .spawn(move || sample(shared, display, dir, started, first_tx))?
        };
        match first_rx.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = sampler.join();
                let _ = std::fs::remove_dir_all(&options.work_dir);
                return Err(e);
            }
            Err(_) => {
                shared.stop.store(true, Ordering::Release);
                shared.trigger.fire();
                let _ = std::fs::remove_dir_all(&options.work_dir);
                anyhow::bail!("The screen didn’t answer in time")
            }
        }

        let input = {
            let shared = shared.clone();
            let shift_draws = options.shift_draws;
            std::thread::Builder::new()
                .name("annotate-input".into())
                .spawn(move || track(shared, display, started, shift_draws))?
        };
        let microphone = options.narrate.then(|| {
            let shared = shared.clone();
            let device = options.microphone.clone();
            let seconds = options.max_seconds as usize + 5;
            std::thread::Builder::new()
                .name("annotate-microphone".into())
                .spawn(move || listen(shared, device, seconds))
        });
        let microphone = match microphone {
            Some(Ok(handle)) => Some(handle),
            Some(Err(e)) => {
                tracing::warn!(error = %e, "Annotate microphone thread didn't start");
                None
            }
            None => None,
        };
        Ok(Self {
            options,
            display,
            started,
            started_at: chrono::Local::now(),
            shared,
            input: Some(input),
            sampler: Some(sampler),
            microphone,
        })
    }

    pub fn display(&self) -> Display {
        self.display
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn reached_limit(&self) -> bool {
        self.elapsed().as_secs() >= self.options.max_seconds
    }

    /// The shortcut is held: the pointer draws.
    pub fn set_pen(&self, down: bool) {
        self.shared.pen.store(down, Ordering::Release);
    }

    /// Leave this window (a CGWindowID) out of every later sample.
    pub fn exclude_window(&self, id: u32) {
        let mut exclude = self
            .shared
            .exclude
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !exclude.contains(&id) {
            exclude.push(id);
            exclude.sort_unstable();
            drop(exclude);
            // Sample again now, without it.
            self.shared.trigger.fire();
        }
    }

    pub fn ink(&self) -> Arc<LiveInk> {
        self.shared.ink.clone()
    }

    /// Peak microphone level (0–1) since the last call.
    pub fn take_level(&self) -> f32 {
        f32::from_bits(self.shared.level.swap(0, Ordering::Relaxed))
    }

    /// A screen sampling error after the start, if sampling stopped.
    pub fn sample_error(&self) -> Option<String> {
        self.shared
            .sample_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stops and gathers everything. Joins threads, so call it off the UI
    /// thread.
    pub fn finish(mut self) -> Recording {
        let duration_ms = self.started.elapsed().as_millis() as u64;
        self.stop();
        let (audio, audio_error) = match self.microphone.take().map(|h| h.join()) {
            Some(Ok(result)) => result,
            Some(Err(_)) => (None, Some("The microphone stopped unexpectedly".into())),
            None => (None, None),
        };
        let events =
            std::mem::take(&mut *self.shared.events.lock().unwrap_or_else(|e| e.into_inner()));
        let samples = std::mem::take(
            &mut *self
                .shared
                .samples
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        Recording {
            display: self.display,
            started_at: self.started_at,
            duration_ms,
            strokes: events.strokes,
            clicks: events.clicks,
            samples,
            audio,
            audio_error,
            work_dir: self.options.work_dir.clone(),
        }
    }

    /// Stops and throws the recording away.
    pub fn cancel(mut self) {
        self.stop();
        if let Some(h) = self.microphone.take() {
            let _ = h.join();
        }
        let _ = std::fs::remove_dir_all(&self.options.work_dir);
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.trigger.fire();
        for handle in [self.input.take(), self.sampler.take()]
            .into_iter()
            .flatten()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.trigger.fire();
    }
}

fn track(shared: Arc<Shared>, display: Display, started: Instant, shift_draws: bool) {
    let mut tracker = Tracker::new(display, started);
    while !shared.stop.load(Ordering::Acquire) {
        let input = platform::input();
        let drawing = shared.pen.load(Ordering::Acquire) || (shift_draws && input.shift_alone);
        let step = tracker.step(
            Instant::now(),
            input.pointer,
            input.primary_down,
            drawing,
            &shared.ink,
        );
        if step.clicked.is_some() || step.stroke_ended.is_some() {
            let mut events = shared.events.lock().unwrap_or_else(|e| e.into_inner());
            events.clicks.extend(step.clicked);
            events.strokes.extend(step.stroke_ended);
            drop(events);
            shared.trigger.fire();
        }
        std::thread::sleep(INPUT_EVERY);
    }
    if let Some(stroke) = tracker.end(Instant::now(), &shared.ink) {
        shared
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .strokes
            .push(stroke);
    }
}

fn sample(
    shared: Arc<Shared>,
    display: Display,
    dir: PathBuf,
    started: Instant,
    first: std::sync::mpsc::SyncSender<Result<()>>,
) {
    let mut source = ScreenSource::new(display);
    let mut first = Some(first);
    let mut last: Option<Grid> = None;
    let mut failures = 0;
    let mut excluded = 0;
    loop {
        let triggered = first.is_none() && shared.trigger.wait(SAMPLE_EVERY);
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let exclude = shared
            .exclude
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let retake = exclude.len() > excluded && started.elapsed() < RETAKE_OPENING;
        excluded = exclude.len();
        let at = Instant::now();
        let image = match source.capture(&exclude, LONG_EDGE) {
            Ok(image) => image,
            Err(e) => {
                if let Some(first) = first.take() {
                    let _ = first.send(Err(e));
                    return;
                }
                failures += 1;
                if failures >= 5 {
                    tracing::warn!(error = %e, "Annotate stopped sampling the screen");
                    *shared
                        .sample_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                    return;
                }
                continue;
            }
        };
        failures = 0;
        if let Some(first) = first.take() {
            let _ = first.send(Ok(()));
        }
        let grid = Grid::of(&image.rgba, image.width as usize, image.height as usize);
        if retake && retake_opening(&shared, &image, &grid) {
            last = Some(grid);
            continue;
        }
        let changed = last
            .as_ref()
            .is_none_or(|l| l.difference(&grid) >= KEEP_CHANGED);
        let count = shared
            .samples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        if !changed || (count >= MAX_SAMPLES && !triggered) {
            continue;
        }
        let at_ms = at.saturating_duration_since(started).as_millis() as u64;
        let path = dir.join(format!("{count:04}.png"));
        if let Err(e) = crate::render::write_png(&path, &image) {
            tracing::warn!(error = %e, "Annotate couldn't save a screen sample");
            continue;
        }
        last = Some(grid.clone());
        shared
            .samples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Sample { at_ms, path, grid });
    }
}

/// Replaces the opening sample (the only one so far) with `image`, keeping
/// its time. False when there are more samples already.
fn retake_opening(shared: &Shared, image: &crate::platform::Image, grid: &Grid) -> bool {
    let mut samples = shared.samples.lock().unwrap_or_else(|e| e.into_inner());
    let [opening] = samples.as_mut_slice() else {
        return false;
    };
    if let Err(e) = crate::render::write_png(&opening.path, image) {
        tracing::warn!(error = %e, "Annotate couldn't retake the opening sample");
        return false;
    }
    opening.grid = grid.clone();
    true
}

fn listen(
    shared: Arc<Shared>,
    device: Option<String>,
    seconds: usize,
) -> (Option<(Vec<f32>, u32)>, Option<String>) {
    let capture = match halterio_voice::Capture::start_limited(
        device.as_deref(),
        shared.level.clone(),
        seconds,
    ) {
        Ok(capture) => capture,
        Err(e) => return (None, Some(e.to_string())),
    };
    while !shared.stop.load(Ordering::Acquire) && !capture.ended() {
        std::thread::sleep(Duration::from_millis(20));
    }
    match capture.finish() {
        Ok(audio) => (Some(audio), None),
        Err(e) => (None, Some(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trigger_wakes_the_sampler_once() {
        let trigger = Trigger::default();
        trigger.fire();
        assert!(trigger.wait(Duration::from_millis(1)));
        assert!(!trigger.wait(Duration::from_millis(1)));
    }
}
