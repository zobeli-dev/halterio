//! Phone voice mode: transcribe a recording a phone sends
//! (docs/design/mobile-app.md §4.11, docs/design/desktop-parakeet-v3.md).
//!
//! The phone records 16 kHz mono PCM16 and sends it in chunks
//! (`TranscribeAudio`); the last chunk's reply carries the words. This
//! computer transcribes with the Parakeet model its desktop Settings → Voice
//! downloaded, in the data directory the app and the engine share.
//!
//! Inference never runs in the engine process. The engine starts the
//! desktop app's executable as a worker (`halterio transcribe-worker`,
//! [`AppWorker`]) and talks to it over stdin/stdout: the app already links
//! the ONNX runtime and the model code, the engine stays without them, a
//! native crash takes down only the worker, and the model's memory goes when
//! the worker exits after [`WORKER_IDLE`].
//!
//! Rules: one recording at a time (another phone's upload or inference gets
//! [`BUSY`]); a recording is at most [`MAX_SECONDS`] and each chunk at most
//! [`MAX_CHUNK_BYTES`]; the audio lives in memory only, is never written to
//! a document, journal or disk, and is dropped once transcribed, refused or
//! abandoned for [`UPLOAD_IDLE`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use halterio_rpc::{RpcError, RpcReply, methods};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Where Settings → Voice keeps the model, under the data directory
/// (`halterio_ui::dictation`).
pub const MODEL_DIR: &str = "models/parakeet-tdt-0.6b-v3-int8";
/// The only sample rate taken: what the phones record.
pub const SAMPLE_RATE: u32 = 16_000;
/// The longest recording, as the desktop's dictation.
pub const MAX_SECONDS: usize = 60;
/// A minute of 16-bit samples.
pub const MAX_BYTES: usize = SAMPLE_RATE as usize * 2 * MAX_SECONDS;
/// Largest chunk of raw audio: under the account relay's 1 MiB message
/// limit once base64'd.
pub const MAX_CHUNK_BYTES: usize = 512 * 1024;
/// An upload nobody continued for this long is dropped, and another may start.
pub const UPLOAD_IDLE: Duration = Duration::from_secs(20);
/// The worker exits when nothing came for this long, and its model memory
/// with it.
pub const WORKER_IDLE: Duration = Duration::from_secs(90);
/// Longest wait for the worker: loading the model takes seconds, a minute
/// of audio a few more.
const INFERENCE_TIMEOUT: Duration = Duration::from_secs(120);

pub const NO_MODEL: &str =
    "The speech model isn’t downloaded on that computer. Download it there in Settings → Voice.";
pub const NO_WORKER: &str = "That computer can’t transcribe: it needs the Halterio desktop app, with the speech model downloaded in Settings → Voice.";
pub const BUSY: &str = "That computer is transcribing another recording. Try again in a moment.";
pub const TOO_LONG: &str = "Recordings can be up to a minute.";
pub const INTERRUPTED: &str = "The recording didn’t arrive in one piece. Record it again.";
pub const FAILED: &str = "Couldn’t transcribe the recording. Try again.";

/// What turns samples into words. [`AppWorker`] in the engine; tests put in
/// their own.
#[async_trait]
pub trait Recognize: Send + Sync + 'static {
    /// The model is downloaded and verified.
    fn model_ready(&self) -> bool;
    /// There is something to run it with (the desktop app).
    fn worker_available(&self) -> bool;
    /// Mono 16-bit samples at [`SAMPLE_RATE`] to words, or a sentence for
    /// the person.
    async fn transcribe(&self, samples: Vec<i16>) -> Result<String, String>;
}

/// The engine's transcription service; clones share one state.
#[derive(Clone)]
pub struct Transcriber {
    backend: Arc<dyn Recognize>,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    upload: Option<Upload>,
    inferring: bool,
}

struct Upload {
    id: String,
    next: u32,
    bytes: Vec<u8>,
    touched: Instant,
}

/// Marks the one inference as running until dropped, whatever happens to
/// the call (a dropped connection cancels the future).
struct Inferring(Arc<Mutex<State>>);

impl Drop for Inferring {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).inferring = false;
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AudioParams {
    upload_id: String,
    index: u32,
    #[serde(rename = "final")]
    last: bool,
    sample_rate: u32,
    audio: String,
}

pub(crate) fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::TRANSCRIBE_STATUS | methods::TRANSCRIBE_AUDIO
    )
}

impl Transcriber {
    /// The engine's: the model under `data_dir`, the app's worker.
    pub fn new(data_dir: &Path) -> Self {
        Self::with_backend(Arc::new(AppWorker::new(data_dir.join(MODEL_DIR))))
    }

    pub fn with_backend(backend: Arc<dyn Recognize>) -> Self {
        Self {
            backend,
            state: Arc::default(),
        }
    }

    pub(crate) async fn dispatch(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::TRANSCRIBE_STATUS => RpcReply::value(&self.status()),
            methods::TRANSCRIBE_AUDIO => {
                let params: AudioParams = serde_json::from_value(params)
                    .map_err(|err| RpcError::BadParams(err.to_string()))?;
                RpcReply::value(&self.audio(params).await?)
            }
            _ => Err(RpcError::UnknownMethod(method.to_owned())),
        }
    }

    fn status(&self) -> serde_json::Value {
        let model = self.backend.model_ready();
        let worker = self.backend.worker_available();
        let busy = {
            let state = self.lock();
            state.inferring || state.upload.as_ref().is_some_and(Upload::live)
        };
        let message = if !worker {
            Some(NO_WORKER)
        } else if !model {
            Some(NO_MODEL)
        } else {
            None
        };
        json!({
            "ready": message.is_none(),
            "model": model,
            "worker": worker,
            "busy": busy,
            "message": message,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn audio(&self, params: AudioParams) -> Result<serde_json::Value, RpcError> {
        if params.sample_rate != SAMPLE_RATE {
            return Err(RpcError::BadParams(format!(
                "sampleRate must be {SAMPLE_RATE}"
            )));
        }
        if params.upload_id.is_empty() || params.upload_id.len() > 64 {
            return Err(RpcError::BadParams("uploadId".into()));
        }
        // Refuse a chunk before decoding anything larger than one can be.
        if params.audio.len() > MAX_CHUNK_BYTES.div_ceil(3) * 4 {
            return Err(failed(TOO_LONG));
        }
        let chunk = base64::engine::general_purpose::STANDARD
            .decode(params.audio.as_bytes())
            .map_err(|_| RpcError::BadParams("audio is not base64".into()))?;
        if chunk.len() > MAX_CHUNK_BYTES {
            return Err(failed(TOO_LONG));
        }
        if !self.backend.worker_available() {
            return Err(failed(NO_WORKER));
        }
        if !self.backend.model_ready() {
            return Err(failed(NO_MODEL));
        }
        let samples = {
            let mut state = self.lock();
            if state.inferring {
                return Err(failed(BUSY));
            }
            let ours = state
                .upload
                .as_ref()
                .is_some_and(|upload| upload.id == params.upload_id);
            if !ours {
                if state.upload.as_ref().is_some_and(Upload::live) {
                    return Err(failed(BUSY));
                }
                state.upload = None;
                if params.index != 0 {
                    return Err(failed(INTERRUPTED));
                }
                state.upload = Some(Upload {
                    id: params.upload_id.clone(),
                    next: 0,
                    bytes: Vec::new(),
                    touched: Instant::now(),
                });
            }
            let upload = state.upload.as_mut().expect("set above");
            if params.index != upload.next {
                state.upload = None;
                return Err(failed(INTERRUPTED));
            }
            if upload.bytes.len() + chunk.len() > MAX_BYTES {
                state.upload = None;
                return Err(failed(TOO_LONG));
            }
            upload.bytes.extend_from_slice(&chunk);
            upload.next += 1;
            upload.touched = Instant::now();
            if !params.last {
                return Ok(json!({ "received": upload.bytes.len() }));
            }
            let bytes = state.upload.take().expect("set above").bytes;
            if bytes.len() % 2 != 0 {
                return Err(RpcError::BadParams(
                    "16-bit audio has an even number of bytes".into(),
                ));
            }
            state.inferring = true;
            bytes
                .chunks_exact(2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>()
        };
        let _inferring = Inferring(self.state.clone());
        let text = self
            .backend
            .transcribe(samples)
            .await
            .map_err(failed_owned)?;
        Ok(json!({ "text": text.trim() }))
    }
}

impl Upload {
    /// Still being sent: another recording waits for it.
    fn live(&self) -> bool {
        self.touched.elapsed() < UPLOAD_IDLE
    }
}

fn failed(message: &str) -> RpcError {
    RpcError::Failed(message.to_owned())
}

fn failed_owned(message: String) -> RpcError {
    RpcError::Failed(message)
}

// MARK: The worker

/// The desktop app's executable in its `transcribe-worker` mode, started on
/// the first recording and kept for [`WORKER_IDLE`].
///
/// Protocol, one recording at a time: the engine writes a JSON line
/// `{"modelDir", "sampleRate", "samples"}` and then `samples` 16-bit
/// little-endian samples; the worker answers one JSON line, `{"text"}` or
/// `{"error"}`. End of input ends the worker.
pub struct AppWorker {
    model_dir: PathBuf,
    running: Arc<tokio::sync::Mutex<Option<Running>>>,
    /// Bumped on every recording, so an idle timer only ends a worker
    /// nothing used since.
    generation: Arc<std::sync::atomic::AtomicU64>,
}

struct Running {
    // Killed when dropped (`kill_on_drop`).
    _child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: BufReader<tokio::process::ChildStdout>,
}

/// The hidden subcommand of the `halterio` executable.
pub const WORKER_SUBCOMMAND: &str = "transcribe-worker";

impl AppWorker {
    pub fn new(model_dir: PathBuf) -> Self {
        Self {
            model_dir,
            running: Arc::default(),
            generation: Arc::default(),
        }
    }

    fn spawn(exe: &Path) -> std::io::Result<Running> {
        let mut command = tokio::process::Command::new(exe);
        command
            .arg(WORKER_SUBCOMMAND)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        Ok(Running {
            _child: child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    /// End the worker, and free its model's memory, once nothing used it
    /// for [`WORKER_IDLE`] after recording `generation`.
    fn end_when_idle(&self, generation: u64) {
        let running = Arc::downgrade(&self.running);
        let current = Arc::downgrade(&self.generation);
        tokio::spawn(async move {
            tokio::time::sleep(WORKER_IDLE).await;
            let (Some(running), Some(current)) = (running.upgrade(), current.upgrade()) else {
                return;
            };
            if current.load(std::sync::atomic::Ordering::Acquire) == generation
                && let Ok(mut running) = running.try_lock()
            {
                *running = None;
            }
        });
    }

    async fn exchange(
        running: &mut Running,
        header: &[u8],
        audio: &[u8],
    ) -> Result<String, String> {
        let io = |err: std::io::Error| err.to_string();
        running.stdin.write_all(header).await.map_err(io)?;
        running.stdin.write_all(audio).await.map_err(io)?;
        running.stdin.flush().await.map_err(io)?;
        let mut line = String::new();
        if running.stdout.read_line(&mut line).await.map_err(io)? == 0 {
            return Err("the worker ended".into());
        }
        let reply: serde_json::Value =
            serde_json::from_str(&line).map_err(|err| err.to_string())?;
        match (reply["text"].as_str(), reply["error"].as_str()) {
            (Some(text), _) => Ok(text.to_owned()),
            (None, Some(error)) => Err(format!("worker: {error}")),
            _ => Err("the worker answered nothing".into()),
        }
    }
}

#[async_trait]
impl Recognize for AppWorker {
    /// The model's last step writes `verified` (`halterio_voice::download`),
    /// and removing it in Settings deletes the folder. The worker checks the
    /// files themselves before loading them.
    fn model_ready(&self) -> bool {
        std::fs::read_to_string(self.model_dir.join("verified"))
            .is_ok_and(|revision| !revision.trim().is_empty())
    }

    fn worker_available(&self) -> bool {
        app_executable().is_some()
    }

    async fn transcribe(&self, samples: Vec<i16>) -> Result<String, String> {
        let exe = app_executable().ok_or_else(|| NO_WORKER.to_owned())?;
        let generation = self
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1;
        self.end_when_idle(generation);
        let mut header = serde_json::to_vec(&json!({
            "modelDir": self.model_dir,
            "sampleRate": SAMPLE_RATE,
            "samples": samples.len(),
        }))
        .map_err(|err| err.to_string())?;
        header.push(b'\n');
        let audio: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        drop(samples);
        let mut running = self.running.lock().await;
        if running.is_none() {
            *running = Some(Self::spawn(&exe).map_err(|err| {
                tracing::warn!(%err, exe = %exe.display(), "transcribe: couldn't start the worker");
                FAILED.to_owned()
            })?);
        }
        let worker = running.as_mut().expect("started above");
        match tokio::time::timeout(INFERENCE_TIMEOUT, Self::exchange(worker, &header, &audio)).await
        {
            Ok(Ok(text)) => Ok(text),
            Ok(Err(err)) => {
                // A worker in an unknown state isn't reused.
                *running = None;
                tracing::warn!(%err, "transcribe: the worker failed");
                Err(worker_error(&err))
            }
            Err(_) => {
                *running = None;
                tracing::warn!("transcribe: the worker took too long");
                Err(FAILED.to_owned())
            }
        }
    }
}

/// The worker's own sentence when it has one for the person (a damaged or
/// missing model), else [`FAILED`].
fn worker_error(err: &str) -> String {
    match err.strip_prefix("worker: ") {
        Some(model) if model.contains("model") || model.contains("Model") => NO_MODEL.to_owned(),
        _ => FAILED.to_owned(),
    }
}

/// The desktop app's executable on this computer, which runs the worker.
/// `HALTERIO_APP` (set by the app that started this engine: the bundle on
/// macOS, the executable elsewhere), else beside this engine: a macOS
/// bundle's `Contents/MacOS` when the engine is in `Contents/Helpers`, or the
/// same folder (Windows, Linux, a `cargo build`). An engine without the app
/// (a Cloud computer, a WSL distro) has none.
pub fn app_executable() -> Option<PathBuf> {
    let from_env = std::env::var_os(crate::managed::APP_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let here = std::env::current_exe().ok();
    candidates(from_env.as_deref(), here.as_deref())
        .into_iter()
        .find(|path| path.is_file())
}

const APP_NAMES: &[&str] = if cfg!(windows) {
    &["halterio.exe"]
} else {
    &["halterio"]
};

fn candidates(app: Option<&Path>, engine: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(app) = app {
        if app.extension().is_some_and(|ext| ext == "app") {
            out.extend(
                APP_NAMES
                    .iter()
                    .map(|name| app.join("Contents/MacOS").join(name)),
            );
        } else {
            out.push(app.to_path_buf());
        }
    }
    if let Some(dir) = engine.and_then(Path::parent) {
        if dir.file_name().is_some_and(|name| name == "Helpers")
            && let Some(contents) = dir.parent()
        {
            out.extend(
                APP_NAMES
                    .iter()
                    .map(|name| contents.join("MacOS").join(name)),
            );
        }
        out.extend(APP_NAMES.iter().map(|name| dir.join(name)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fake {
        model: bool,
        worker: bool,
        calls: AtomicUsize,
        /// Holds a transcription until notified.
        gate: Option<Arc<tokio::sync::Notify>>,
        reply: Result<String, String>,
    }

    impl Fake {
        fn ready() -> Self {
            Self {
                model: true,
                worker: true,
                calls: AtomicUsize::new(0),
                gate: None,
                reply: Ok("  hello there ".into()),
            }
        }
    }

    #[async_trait]
    impl Recognize for Fake {
        fn model_ready(&self) -> bool {
            self.model
        }
        fn worker_available(&self) -> bool {
            self.worker
        }
        async fn transcribe(&self, samples: Vec<i16>) -> Result<String, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert!(!samples.is_empty() || self.reply.is_ok());
            if let Some(gate) = &self.gate {
                gate.notified().await;
            }
            self.reply.clone()
        }
    }

    fn chunk(id: &str, index: u32, last: bool, bytes: &[u8]) -> serde_json::Value {
        json!({
            "uploadId": id,
            "index": index,
            "final": last,
            "sampleRate": SAMPLE_RATE,
            "audio": base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    async fn call(t: &Transcriber, params: serde_json::Value) -> Result<serde_json::Value, String> {
        match t.dispatch(methods::TRANSCRIBE_AUDIO, params).await {
            Ok(reply) => Ok(reply_value(reply)),
            Err(err) => Err(err.to_string()),
        }
    }

    fn reply_value(reply: RpcReply) -> serde_json::Value {
        match reply {
            RpcReply::Value(value) => value,
            _ => panic!("a value reply"),
        }
    }

    #[tokio::test]
    async fn chunks_are_put_together_and_the_last_answers_the_words() {
        let fake = Arc::new(Fake::ready());
        let t = Transcriber::with_backend(fake.clone());
        let first = call(&t, chunk("a", 0, false, &[1, 0, 2, 0])).await.unwrap();
        assert_eq!(first["received"], 4);
        let last = call(&t, chunk("a", 1, true, &[3, 0])).await.unwrap();
        assert_eq!(last["text"], "hello there");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        // Nothing is left behind.
        assert!(t.lock().upload.is_none());
        assert!(!t.lock().inferring);
        let status = reply_value(
            t.dispatch(methods::TRANSCRIBE_STATUS, json!({}))
                .await
                .unwrap(),
        );
        assert_eq!(status["ready"], true);
        assert_eq!(status["busy"], false);
    }

    #[tokio::test]
    async fn a_missing_model_is_said_before_any_audio_is_kept() {
        let fake = Arc::new(Fake {
            model: false,
            ..Fake::ready()
        });
        let t = Transcriber::with_backend(fake.clone());
        let err = call(&t, chunk("a", 0, true, &[1, 0])).await.unwrap_err();
        assert_eq!(err, NO_MODEL);
        assert!(t.lock().upload.is_none());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
        let status = reply_value(
            t.dispatch(methods::TRANSCRIBE_STATUS, json!({}))
                .await
                .unwrap(),
        );
        assert_eq!(status["ready"], false);
        assert_eq!(status["model"], false);
        assert_eq!(status["message"], NO_MODEL);
    }

    #[tokio::test]
    async fn without_the_app_there_is_no_worker() {
        let t = Transcriber::with_backend(Arc::new(Fake {
            worker: false,
            ..Fake::ready()
        }));
        assert_eq!(
            call(&t, chunk("a", 0, true, &[1, 0])).await.unwrap_err(),
            NO_WORKER
        );
        let status = reply_value(
            t.dispatch(methods::TRANSCRIBE_STATUS, json!({}))
                .await
                .unwrap(),
        );
        assert_eq!(status["message"], NO_WORKER);
    }

    #[tokio::test]
    async fn sizes_and_lengths_are_bounded() {
        let t = Transcriber::with_backend(Arc::new(Fake::ready()));
        // One chunk too large.
        let big = vec![0u8; MAX_CHUNK_BYTES + 2];
        assert_eq!(
            call(&t, chunk("a", 0, false, &big)).await.unwrap_err(),
            TOO_LONG
        );
        // A recording past a minute, chunk by chunk: refused and dropped.
        let piece = vec![0u8; MAX_CHUNK_BYTES];
        let mut index = 0;
        let err = loop {
            match call(&t, chunk("b", index, false, &piece)).await {
                Ok(_) => index += 1,
                Err(err) => break err,
            }
        };
        assert_eq!(err, TOO_LONG);
        assert_eq!(index as usize, MAX_BYTES / MAX_CHUNK_BYTES);
        assert!(t.lock().upload.is_none());
        // Only 16 kHz.
        let mut wrong = chunk("c", 0, true, &[0, 0]);
        wrong["sampleRate"] = json!(44_100);
        assert!(call(&t, wrong).await.unwrap_err().contains("sampleRate"));
        // An odd number of bytes isn't 16-bit audio.
        assert!(
            call(&t, chunk("d", 0, true, &[0, 0, 0]))
                .await
                .unwrap_err()
                .contains("even")
        );
        assert!(t.lock().upload.is_none());
    }

    #[tokio::test]
    async fn chunks_out_of_order_start_over() {
        let t = Transcriber::with_backend(Arc::new(Fake::ready()));
        assert_eq!(
            call(&t, chunk("a", 1, false, &[0, 0])).await.unwrap_err(),
            INTERRUPTED
        );
        call(&t, chunk("a", 0, false, &[0, 0])).await.unwrap();
        assert_eq!(
            call(&t, chunk("a", 2, true, &[0, 0])).await.unwrap_err(),
            INTERRUPTED
        );
        assert!(t.lock().upload.is_none());
    }

    #[tokio::test]
    async fn one_recording_at_a_time() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let fake = Arc::new(Fake {
            gate: Some(gate.clone()),
            ..Fake::ready()
        });
        let t = Transcriber::with_backend(fake.clone());
        // Another phone's upload in progress holds the slot…
        call(&t, chunk("a", 0, false, &[0, 0])).await.unwrap();
        assert_eq!(
            call(&t, chunk("b", 0, true, &[0, 0])).await.unwrap_err(),
            BUSY
        );
        let status = reply_value(
            t.dispatch(methods::TRANSCRIBE_STATUS, json!({}))
                .await
                .unwrap(),
        );
        assert_eq!(status["busy"], true);
        // …and so does its inference.
        let running = {
            let t = t.clone();
            tokio::spawn(async move { call(&t, chunk("a", 1, true, &[0, 0])).await })
        };
        while fake.calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            call(&t, chunk("b", 0, true, &[0, 0])).await.unwrap_err(),
            BUSY
        );
        gate.notify_one();
        assert_eq!(running.await.unwrap().unwrap()["text"], "hello there");
        // Free again.
        let next = {
            let t = t.clone();
            tokio::spawn(async move { call(&t, chunk("b", 0, true, &[0, 0])).await })
        };
        while fake.calls.load(Ordering::SeqCst) == 1 {
            tokio::task::yield_now().await;
        }
        gate.notify_one();
        assert_eq!(next.await.unwrap().unwrap()["text"], "hello there");
    }

    #[tokio::test]
    async fn an_abandoned_upload_gives_way() {
        let t = Transcriber::with_backend(Arc::new(Fake::ready()));
        call(&t, chunk("a", 0, false, &[0, 0])).await.unwrap();
        t.lock().upload.as_mut().unwrap().touched = Instant::now() - UPLOAD_IDLE;
        assert_eq!(
            call(&t, chunk("b", 0, true, &[0, 0])).await.unwrap()["text"],
            "hello there"
        );
    }

    #[tokio::test]
    async fn a_cancelled_call_frees_the_slot() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let fake = Arc::new(Fake {
            gate: Some(gate),
            ..Fake::ready()
        });
        let t = Transcriber::with_backend(fake.clone());
        let running = {
            let t = t.clone();
            tokio::spawn(async move { call(&t, chunk("a", 0, true, &[0, 0])).await })
        };
        while fake.calls.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        running.abort();
        let _ = running.await;
        assert!(!t.lock().inferring);
    }

    #[tokio::test]
    async fn worker_failures_keep_the_reason_short() {
        let t = Transcriber::with_backend(Arc::new(Fake {
            reply: Err(FAILED.into()),
            ..Fake::ready()
        }));
        assert_eq!(
            call(&t, chunk("a", 0, true, &[0, 0])).await.unwrap_err(),
            FAILED
        );
        assert!(!t.lock().inferring);
        assert_eq!(
            worker_error("worker: Could not load the model. Remove it…"),
            NO_MODEL
        );
        assert_eq!(
            worker_error("worker: Could not transcribe this recording"),
            FAILED
        );
        assert_eq!(worker_error("broken pipe"), FAILED);
    }

    #[test]
    fn the_app_is_found_beside_the_engine_or_in_its_bundle() {
        let mac = candidates(
            Some(Path::new("/Applications/Halterio.app")),
            Some(Path::new(
                "/Applications/Halterio.app/Contents/Helpers/halterio-engine",
            )),
        );
        if !cfg!(windows) {
            assert_eq!(
                mac[0],
                Path::new("/Applications/Halterio.app/Contents/MacOS/halterio")
            );
            assert!(mac.contains(&PathBuf::from(
                "/Applications/Halterio.app/Contents/MacOS/halterio"
            )));
            let linux = candidates(None, Some(Path::new("/opt/halterio/halterio-engine")));
            assert_eq!(linux, vec![PathBuf::from("/opt/halterio/halterio")]);
        }
        let exe = candidates(Some(Path::new("/x/halterio")), None);
        assert_eq!(exe, vec![PathBuf::from("/x/halterio")]);
    }

    /// The real worker, over a fake `halterio` that answers the protocol:
    /// a shell script echoing how many samples it got.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_worker_protocol_round_trips() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("halterio");
        std::fs::write(
            &script,
            "#!/bin/sh\n[ \"$1\" = transcribe-worker ] || exit 2\n\
             while read -r header; do\n\
               n=$(printf '%s' \"$header\" | sed 's/.*\"samples\":\\([0-9]*\\).*/\\1/')\n\
               head -c $((n * 2)) >/dev/null\n\
               printf '{\"text\":\"got %s\"}\\n' \"$n\"\n\
             done\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut running = AppWorker::spawn(&script).unwrap();
        for n in [3usize, 5] {
            let header = format!("{{\"samples\":{n}}}\n");
            let text = AppWorker::exchange(&mut running, header.as_bytes(), &vec![0u8; n * 2])
                .await
                .unwrap();
            assert_eq!(text, format!("got {n}"));
        }
    }
}
