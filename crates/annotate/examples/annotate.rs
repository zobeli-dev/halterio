//! Exercise Annotate without the app.
//!
//! ```sh
//! # Record the display under the pointer for 8 s (hold Shift to draw), then
//! # build a bundle under OUT; MODEL is a downloaded dictation model folder.
//! cargo run -p halterio-annotate --example annotate -- record OUT 8 [MODEL]
//!
//! # Word-timed transcript of a 16-bit mono WAV, any length.
//! cargo run -p halterio-annotate --example annotate --release -- words MODEL file.wav
//!
//! # Download and verify the dictation model into MODEL (what Settings →
//! # Voice does), for the above on a machine without Halterio.
//! cargo run -p halterio-annotate --example annotate --release -- fetch MODEL
//! ```
//! Recording needs Screen Recording for the app running this (the terminal)
//! on macOS; nothing on Windows.
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("record") => record(
            PathBuf::from(&args[1]),
            args.get(2).and_then(|s| s.parse().ok()).unwrap_or(8),
            args.get(3).map(PathBuf::from),
        ),
        Some("words") => words(PathBuf::from(&args[1]), &args[2]),
        Some("fetch") => fetch(PathBuf::from(&args[1])),
        _ => {
            anyhow::bail!(
                "usage: annotate record OUT [SECONDS] [MODEL] | annotate words MODEL WAV | annotate fetch MODEL"
            )
        }
    }
}

fn record(out: PathBuf, seconds: u64, model: Option<PathBuf>) -> anyhow::Result<()> {
    let options = halterio_annotate::Options {
        work_dir: halterio_annotate::bundle::work_dir(&out, chrono::Local::now()),
        display: None,
        microphone: None,
        narrate: true,
        max_seconds: seconds + 5,
        shift_draws: true,
    };
    let started = Instant::now();
    let recorder = halterio_annotate::Recorder::start(options)?;
    println!(
        "recording display {:?} (started in {} ms); hold Shift and move the pointer to draw",
        recorder.display(),
        started.elapsed().as_millis()
    );
    std::thread::sleep(Duration::from_secs(seconds));
    let recording = recorder.finish();
    println!(
        "{} samples, {} strokes, {} clicks, audio {:?}",
        recording.samples.len(),
        recording.strokes.len(),
        recording.clicks.len(),
        recording
            .audio
            .as_ref()
            .map(|(s, r)| (s.len(), *r))
            .or(None),
    );
    if let Some(e) = &recording.audio_error {
        println!("audio error: {e}");
    }
    let built = Instant::now();
    let bundle = halterio_annotate::build(recording, |samples, rate| match &model {
        Some(dir) => {
            halterio_voice::transcribe_words(dir.clone(), samples, rate, Duration::from_secs(5))
        }
        None => anyhow::bail!("no model given"),
    })?;
    println!(
        "built in {} ms: {}",
        built.elapsed().as_millis(),
        bundle.dir.display()
    );
    println!("---\n{}\n---\n{}", bundle.prompt, bundle.summary);
    Ok(())
}

fn fetch(model: PathBuf) -> anyhow::Result<()> {
    if halterio_voice::installed(&model) {
        println!("already installed in {}", model.display());
        return Ok(());
    }
    let started = Instant::now();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    halterio_voice::download(&model, &cancel, |_| {})?;
    println!(
        "{:.0} MB in {} s into {}",
        halterio_voice::download_size() as f64 / 1e6,
        started.elapsed().as_secs(),
        model.display()
    );
    Ok(())
}

fn words(model: PathBuf, wav: &str) -> anyhow::Result<()> {
    let mut reader = hound::WavReader::open(wav)?;
    let spec = reader.spec();
    anyhow::ensure!(
        spec.channels == 1 && spec.bits_per_sample == 16,
        "mono PCM16 WAV required"
    );
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|s| s as f32 / 32768.0))
        .collect::<Result<_, _>>()?;
    println!(
        "{:.1} s of audio",
        samples.len() as f32 / spec.sample_rate as f32
    );
    let started = Instant::now();
    let words =
        halterio_voice::transcribe_words(model, samples, spec.sample_rate, Duration::from_secs(5))?;
    println!(
        "{} words in {} ms",
        words.len(),
        started.elapsed().as_millis()
    );
    for w in &words {
        println!("{:7.2} {:7.2}  {}", w.start, w.end, w.text);
    }
    Ok(())
}
