//! `halterio transcribe-worker`: transcribes recordings a phone sent to this
//! computer, for its engine (`halterio_engine::transcribe`, phone voice mode).
//!
//! The engine starts it and keeps it while recordings come; inference stays
//! out of the engine process. One request per recording on stdin: a JSON
//! line `{"modelDir", "sampleRate", "samples"}`, then `samples` 16-bit
//! little-endian mono samples. One JSON line answers on stdout, `{"text"}` or
//! `{"error"}`. End of input ends the worker. Nothing is written to disk.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;

use anyhow::{Context, bail};

pub const SUBCOMMAND: &str = "transcribe-worker";

/// A recording longer than the engine takes can't be one of its requests.
const MAX_SAMPLES: usize = 16_000 * (halterio_voice::MAX_SECONDS + 1);

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    model_dir: PathBuf,
    sample_rate: u32,
    samples: usize,
}

pub fn run() -> anyhow::Result<()> {
    let mut input = BufReader::new(std::io::stdin().lock());
    let mut output = std::io::stdout().lock();
    let mut model: Option<(PathBuf, halterio_voice::Recognizer)> = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let request: Request = match serde_json::from_str(&line) {
            Ok(request) => request,
            // The stream can't be followed past a bad header.
            Err(err) => {
                answer(&mut output, Err(anyhow::anyhow!("bad request: {err}")))?;
                return Ok(());
            }
        };
        if request.samples > MAX_SAMPLES {
            answer(&mut output, Err(anyhow::anyhow!("recording too long")))?;
            return Ok(());
        }
        let mut bytes = vec![0u8; request.samples * 2];
        input.read_exact(&mut bytes)?;
        let samples: Vec<f32> = bytes
            .chunks_exact(2)
            .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32_768.0)
            .collect();
        drop(bytes);
        // A native panic answers this request and drops the model; the
        // engine starts a new worker if this one ends.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            transcribe(&mut model, &request, samples)
        }))
        .unwrap_or_else(|_| {
            model = None;
            Err(anyhow::anyhow!("transcription stopped unexpectedly"))
        });
        answer(&mut output, result)?;
    }
}

fn transcribe(
    model: &mut Option<(PathBuf, halterio_voice::Recognizer)>,
    request: &Request,
    samples: Vec<f32>,
) -> anyhow::Result<String> {
    if model
        .as_ref()
        .is_none_or(|(dir, _)| *dir != request.model_dir)
    {
        *model = None;
        if !halterio_voice::installed(&request.model_dir) {
            bail!("Model not downloaded")
        }
        let loaded = halterio_voice::Recognizer::load(&request.model_dir)
            .context("Could not load the model")?;
        *model = Some((request.model_dir.clone(), loaded));
    }
    let (_, recognizer) = model.as_mut().expect("loaded above");
    recognizer.transcribe(samples, request.sample_rate)
}

fn answer(output: &mut impl Write, result: anyhow::Result<String>) -> std::io::Result<()> {
    let line = match result {
        Ok(text) => serde_json::json!({ "text": text }),
        Err(err) => serde_json::json!({ "error": format!("{err:#}") }),
    };
    writeln!(output, "{line}")?;
    output.flush()
}
