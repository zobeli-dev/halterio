//! Phone voice mode on another computer (docs/design/mobile-app.md §4.11):
//! the phone records, and a computer's Halterio transcribes the recording
//! with its Parakeet model (`TranscribeStatus`, `TranscribeAudio`).
//!
//! The recording goes in chunks: the account relay's edge closes a
//! WebSocket message over 1 MiB, and a minute of 16 kHz PCM16 is 1.9 MB
//! before base64. Each chunk stays well under that.

use base64::Engine as _;
use halterio_rpc::{RpcError, methods};
use serde_json::json;

use crate::{Link, LinkError, on_runtime};

/// What the phone records for a computer to transcribe: mono, 16-bit, at
/// this rate. The engine takes no other.
pub const SAMPLE_RATE: u32 = 16_000;
/// The longest recording a computer takes, in seconds.
pub const MAX_SECONDS: u32 = 60;
/// Raw audio bytes per `TranscribeAudio` chunk (base64 makes it ~700 KB).
pub const CHUNK_BYTES: usize = 512 * 1024;

const CAPABILITY: &str = halterio_proto::capabilities::TRANSCRIBE_AUDIO_V1;

/// Mono 16-bit samples per second a recording for a computer has.
#[uniffi::export]
pub fn transcribe_sample_rate() -> u32 {
    SAMPLE_RATE
}

/// The longest recording a computer transcribes, in seconds.
#[uniffi::export]
pub fn transcribe_max_seconds() -> u32 {
    MAX_SECONDS
}

/// Whether a computer can transcribe for the phone now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TranscribeReadiness {
    pub ready: bool,
    /// Its Halterio predates phone voice mode.
    pub needs_update: bool,
    /// Why not, in words for a person; `None` when ready.
    pub message: Option<String>,
}

pub(crate) const NEEDS_UPDATE: &str = "Update Halterio on that computer to transcribe there.";

#[uniffi::export]
impl Link {
    /// Ask the computer whether it can transcribe: new enough, the speech
    /// model downloaded, the desktop app there. Never throws: a failure is
    /// a reason not to use it.
    pub async fn transcribe_readiness(&self) -> TranscribeReadiness {
        let client = self.client.clone();
        on_runtime(async move {
            let info = client.call(methods::ENGINE_INFO, json!({})).await?;
            Ok(readiness(&info, || async {
                client.call(methods::TRANSCRIBE_STATUS, json!({})).await
            })
            .await)
        })
        .await
        .unwrap_or_else(|err| TranscribeReadiness {
            ready: false,
            needs_update: false,
            message: Some(err.to_string()),
        })
    }

    /// Transcribe a recording on the computer: `pcm16` is mono 16-bit
    /// little-endian samples at `sample_rate` (only [`SAMPLE_RATE`]). The
    /// words, trimmed; empty when it heard no speech.
    pub async fn transcribe_audio(
        &self,
        pcm16: Vec<u8>,
        sample_rate: u32,
    ) -> Result<String, LinkError> {
        let client = self.client.clone();
        let sending = self.uploads.begin(pcm16.len());
        on_runtime(async move {
            let _sending = sending;
            let upload = upload_id();
            let mut text = String::new();
            for (index, chunk) in chunks(&pcm16, sample_rate)?.into_iter().enumerate() {
                let reply = client
                    .call(methods::TRANSCRIBE_AUDIO, chunk.params(&upload, index))
                    .await
                    .map_err(transcribe_error)?;
                if chunk.last {
                    text = reply["text"].as_str().unwrap_or_default().trim().to_owned();
                }
            }
            Ok(text)
        })
        .await
    }
}

async fn readiness<F, Fut>(info: &serde_json::Value, status: F) -> TranscribeReadiness
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<serde_json::Value, RpcError>>,
{
    let supports = info["capabilities"]
        .as_array()
        .is_some_and(|caps| caps.iter().any(|cap| cap.as_str() == Some(CAPABILITY)));
    if !supports {
        return TranscribeReadiness {
            ready: false,
            needs_update: true,
            message: Some(NEEDS_UPDATE.into()),
        };
    }
    match status().await {
        Ok(reply) => {
            let ready = reply["ready"].as_bool().unwrap_or(false);
            TranscribeReadiness {
                ready,
                needs_update: false,
                message: (!ready).then(|| {
                    reply["message"]
                        .as_str()
                        .unwrap_or("That computer can’t transcribe right now.")
                        .to_owned()
                }),
            }
        }
        Err(err) => {
            let err = transcribe_error(err);
            TranscribeReadiness {
                ready: false,
                needs_update: matches!(err, LinkError::Failed { .. }),
                message: Some(err.to_string()),
            }
        }
    }
}

/// An unknown method means an engine older than the method.
fn transcribe_error(err: RpcError) -> LinkError {
    match err {
        RpcError::UnknownMethod(_) => LinkError::Failed {
            message: NEEDS_UPDATE.into(),
        },
        other => other.into(),
    }
}

fn upload_id() -> String {
    let mut bytes = [0u8; 12];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Debug)]
struct Chunk<'a> {
    bytes: &'a [u8],
    rate: u32,
    last: bool,
}

impl Chunk<'_> {
    fn params(&self, upload: &str, index: usize) -> serde_json::Value {
        json!({
            "uploadId": upload,
            "index": index,
            "final": self.last,
            "sampleRate": self.rate,
            "audio": base64::engine::general_purpose::STANDARD.encode(self.bytes),
        })
    }
}

/// The recording in [`CHUNK_BYTES`] pieces, checked first so nothing is sent
/// for a recording the computer would refuse. An empty recording is one
/// empty final chunk.
fn chunks(pcm16: &[u8], rate: u32) -> Result<Vec<Chunk<'_>>, LinkError> {
    if rate != SAMPLE_RATE {
        return Err(LinkError::Failed {
            message: format!("recordings for a computer are {SAMPLE_RATE} Hz"),
        });
    }
    if pcm16.len() % 2 != 0 {
        return Err(LinkError::Failed {
            message: "16-bit audio has an even number of bytes".into(),
        });
    }
    if pcm16.len() > (SAMPLE_RATE * 2 * MAX_SECONDS) as usize {
        return Err(LinkError::Failed {
            message: "Recordings can be up to a minute.".into(),
        });
    }
    if pcm16.is_empty() {
        return Ok(vec![Chunk {
            bytes: pcm16,
            rate,
            last: true,
        }]);
    }
    let count = pcm16.len().div_ceil(CHUNK_BYTES);
    Ok(pcm16
        .chunks(CHUNK_BYTES)
        .enumerate()
        .map(|(index, bytes)| Chunk {
            bytes,
            rate,
            last: index + 1 == count,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_goes_in_chunks_under_the_relay_limit() {
        let minute = vec![0u8; (SAMPLE_RATE * 2 * MAX_SECONDS) as usize];
        let chunks = chunks(&minute, SAMPLE_RATE).unwrap();
        assert_eq!(chunks.len(), 4);
        assert!(chunks[..3].iter().all(|chunk| !chunk.last));
        assert!(chunks[3].last);
        assert_eq!(
            chunks.iter().map(|c| c.bytes.len()).sum::<usize>(),
            minute.len()
        );
        for (index, chunk) in chunks.iter().enumerate() {
            let params = chunk.params("u1", index).to_string();
            // The edge closes a WebSocket message over 1 MiB.
            assert!(params.len() < 900 * 1024, "{}", params.len());
        }
    }

    #[test]
    fn recordings_the_computer_would_refuse_are_never_sent() {
        let long = vec![0u8; (SAMPLE_RATE * 2 * MAX_SECONDS) as usize + 2];
        assert!(chunks(&long, SAMPLE_RATE).is_err());
        assert!(chunks(&[0u8; 3], SAMPLE_RATE).is_err());
        assert!(chunks(&[0u8; 4], 44_100).is_err());
        let empty = chunks(&[], SAMPLE_RATE).unwrap();
        assert_eq!(empty.len(), 1);
        assert!(empty[0].last);
    }

    #[test]
    fn chunk_params_carry_the_order_and_the_audio() {
        let audio = [1u8, 0, 2, 0];
        let chunks = chunks(&audio, SAMPLE_RATE).unwrap();
        let params = chunks[0].params("abc", 0);
        assert_eq!(params["uploadId"], "abc");
        assert_eq!(params["index"], 0);
        assert_eq!(params["final"], true);
        assert_eq!(params["sampleRate"], SAMPLE_RATE);
        assert_eq!(params["audio"], "AQACAA==");
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn an_engine_without_the_capability_needs_an_update() {
        let info = json!({"deviceId": "d", "capabilities": ["hive-v1"]});
        let older = block_on(readiness(&info, || async {
            panic!("an older engine isn't asked");
            #[allow(unreachable_code)]
            Ok(json!({}))
        }));
        assert!(older.needs_update);
        assert!(!older.ready);
        assert_eq!(older.message.as_deref(), Some(NEEDS_UPDATE));
        // No capabilities at all: older still.
        let oldest = block_on(readiness(&json!({"deviceId": "d"}), || async {
            Ok(json!({"ready": true}))
        }));
        assert!(oldest.needs_update);
    }

    #[test]
    fn readiness_passes_on_the_computers_reason() {
        let info = json!({"capabilities": [CAPABILITY]});
        let ready = block_on(readiness(&info, || async { Ok(json!({"ready": true})) }));
        assert_eq!(
            ready,
            TranscribeReadiness {
                ready: true,
                needs_update: false,
                message: None
            }
        );
        let missing = block_on(readiness(&info, || async {
            Ok(json!({"ready": false, "message": "Download the speech model."}))
        }));
        assert!(!missing.ready && !missing.needs_update);
        assert_eq!(
            missing.message.as_deref(),
            Some("Download the speech model.")
        );
        let unknown = block_on(readiness(&info, || async {
            Err(RpcError::UnknownMethod("TranscribeStatus".into()))
        }));
        assert!(unknown.needs_update);
        let failed = block_on(readiness(&info, || async {
            Err(RpcError::Failed("nope".into()))
        }));
        assert!(!failed.needs_update);
        assert_eq!(failed.message.as_deref(), Some("nope"));
    }
}
