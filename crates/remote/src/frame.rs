//! Wire codec: the plaintext prelude and transport fragments (design §4).
//!
//! A Noise transport message holds at most 65,535 bytes including its 16-byte
//! tag, and RPC envelopes are unbounded, so every plaintext starts with a
//! 1-byte header: [`MORE`] for a fragment with more to come, [`LAST`] for the
//! one that completes an envelope. [`Reassembler`] caps an envelope at
//! [`MAX_ENVELOPE`].

use serde::{Deserialize, Serialize};

use crate::{RemoteError, Result};

/// Wire protocol version, in the offer and the prelude.
pub const PROTOCOL_VERSION: u32 = 1;
/// Noise's limit on one message, tag included.
pub const MAX_NOISE_MESSAGE: usize = 65_535;
/// ChaChaPoly tag.
pub const TAG_LEN: usize = 16;
/// Envelope bytes per fragment: one Noise message minus the tag and header.
pub const MAX_FRAGMENT: usize = MAX_NOISE_MESSAGE - TAG_LEN - 1;
/// Largest envelope a peer may send.
pub const MAX_ENVELOPE: usize = 16 * 1024 * 1024;
/// Largest prelude accepted; the real ones are under 50 bytes.
pub const MAX_PRELUDE: usize = 128;

/// Fragment header: more fragments of this envelope follow.
pub const MORE: u8 = 0;
/// Fragment header: this fragment completes the envelope.
pub const LAST: u8 = 1;

/// Which handshake follows the prelude.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// First contact: `XXpsk3` with the offer's secret.
    Pair,
    /// A paired device reconnecting: `IK`.
    Resume,
}

/// Which pairing secret the client holds (design §4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// The QR or link: 32-byte secret, host key pinned.
    Qr,
    /// The typed 12-character code: 60-bit secret, no pinned key.
    Code,
}

impl Via {
    pub fn as_str(self) -> &'static str {
        match self {
            Via::Qr => "qr",
            Via::Code => "code",
        }
    }
}

/// The text message that opens a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prelude {
    pub v: u32,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Via>,
}

impl Prelude {
    pub fn pair(via: Via) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            mode: Mode::Pair,
            via: Some(via),
        }
    }

    pub fn resume() -> Self {
        Self {
            v: PROTOCOL_VERSION,
            mode: Mode::Resume,
            via: None,
        }
    }

    /// The text to send. Its bytes are also the Noise prologue.
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("a prelude always serializes")
    }

    /// Parse a received prelude. Strict: unknown fields, other versions, and
    /// `via` on a resume (or missing on a pair) are refused.
    pub fn decode(text: &str) -> Result<Self> {
        if text.len() > MAX_PRELUDE {
            return Err(RemoteError::TooLarge { limit: MAX_PRELUDE });
        }
        let prelude: Prelude =
            serde_json::from_str(text).map_err(|err| RemoteError::Prelude(err.to_string()))?;
        if prelude.v != PROTOCOL_VERSION {
            return Err(RemoteError::Prelude(format!(
                "unsupported version {}",
                prelude.v
            )));
        }
        match (prelude.mode, prelude.via) {
            (Mode::Pair, None) => Err(RemoteError::Prelude("pair needs via".into())),
            (Mode::Resume, Some(_)) => Err(RemoteError::Prelude("resume takes no via".into())),
            _ => Ok(prelude),
        }
    }
}

/// Split `envelope` into fragment plaintexts (header + at most
/// [`MAX_FRAGMENT`] bytes). An empty envelope is one empty [`LAST`] fragment.
pub fn fragments(envelope: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    let count = envelope.len().div_ceil(MAX_FRAGMENT).max(1);
    (0..count).map(move |i| {
        let chunk = &envelope
            [(i * MAX_FRAGMENT).min(envelope.len())..((i + 1) * MAX_FRAGMENT).min(envelope.len())];
        let mut fragment = Vec::with_capacity(chunk.len() + 1);
        fragment.push(if i + 1 == count { LAST } else { MORE });
        fragment.extend_from_slice(chunk);
        fragment
    })
}

/// Joins decrypted fragments back into envelopes.
#[derive(Debug)]
pub struct Reassembler {
    buf: Vec<u8>,
    max: usize,
}

impl Default for Reassembler {
    fn default() -> Self {
        Self::new(MAX_ENVELOPE)
    }
}

impl Reassembler {
    pub fn new(max: usize) -> Self {
        Self {
            buf: Vec::new(),
            max,
        }
    }

    /// Add one fragment plaintext; returns the envelope it completes, if any.
    pub fn push(&mut self, fragment: &[u8]) -> Result<Option<Vec<u8>>> {
        let (&header, body) = fragment
            .split_first()
            .ok_or(RemoteError::Frame("empty fragment"))?;
        if body.len() > MAX_FRAGMENT {
            return Err(RemoteError::TooLarge {
                limit: MAX_FRAGMENT,
            });
        }
        if self.buf.len() + body.len() > self.max {
            return Err(RemoteError::TooLarge { limit: self.max });
        }
        match header {
            MORE => {
                self.buf.extend_from_slice(body);
                Ok(None)
            }
            LAST => {
                self.buf.extend_from_slice(body);
                Ok(Some(std::mem::take(&mut self.buf)))
            }
            _ => Err(RemoteError::Frame("unknown fragment header")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preludes_round_trip_and_stay_short() {
        for prelude in [
            Prelude::pair(Via::Qr),
            Prelude::pair(Via::Code),
            Prelude::resume(),
        ] {
            let text = prelude.encode();
            assert!(text.len() < 50, "{text}");
            assert_eq!(Prelude::decode(&text).unwrap(), prelude);
        }
        assert_eq!(
            Prelude::pair(Via::Qr).encode(),
            r#"{"v":1,"mode":"pair","via":"qr"}"#
        );
    }

    #[test]
    fn bad_preludes_are_refused() {
        for text in [
            r#"{"v":2,"mode":"resume"}"#,
            r#"{"v":1,"mode":"pair"}"#,
            r#"{"v":1,"mode":"resume","via":"qr"}"#,
            r#"{"v":1,"mode":"resume","extra":1}"#,
            r#"{"v":1,"mode":"shell"}"#,
            "",
            "null",
        ] {
            assert!(Prelude::decode(text).is_err(), "{text}");
        }
        let long = format!(r#"{{"v":1,"mode":"resume"{}}}"#, " ".repeat(MAX_PRELUDE));
        assert!(matches!(
            Prelude::decode(&long),
            Err(RemoteError::TooLarge { .. })
        ));
    }

    #[test]
    fn fragments_reassemble_at_every_boundary() {
        for len in [
            0,
            1,
            MAX_FRAGMENT - 1,
            MAX_FRAGMENT,
            MAX_FRAGMENT + 1,
            3 * MAX_FRAGMENT + 7,
        ] {
            let envelope: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let parts: Vec<_> = fragments(&envelope).collect();
            assert_eq!(parts.len(), len.div_ceil(MAX_FRAGMENT).max(1), "len {len}");
            assert!(parts.iter().all(|p| p.len() <= MAX_FRAGMENT + 1));
            let mut joiner = Reassembler::default();
            let (last, rest) = parts.split_last().unwrap();
            for part in rest {
                assert_eq!(joiner.push(part).unwrap(), None);
            }
            assert_eq!(joiner.push(last).unwrap(), Some(envelope));
        }
    }

    #[test]
    fn the_envelope_cap_holds_across_fragments() {
        let mut joiner = Reassembler::new(10);
        assert_eq!(joiner.push(&[MORE, 1, 2, 3, 4, 5, 6]).unwrap(), None);
        assert!(matches!(
            joiner.push(&[LAST, 7, 8, 9, 10, 11]),
            Err(RemoteError::TooLarge { limit: 10 })
        ));
    }

    #[test]
    fn malformed_fragments_are_refused() {
        let mut joiner = Reassembler::default();
        assert!(joiner.push(&[]).is_err());
        assert!(joiner.push(&[7, 1]).is_err());
        assert!(joiner.push(&vec![LAST; MAX_FRAGMENT + 2]).is_err());
    }
}
