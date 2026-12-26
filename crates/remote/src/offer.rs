//! The pairing offer (design §4.1): the `halterio://pair?…` link a QR code
//! carries, and the 12-character code typed on devices without a camera.
//!
//! Both are read by the client from untrusted input (a scanned image, a pasted
//! link, a keyboard), so the parsers are strict about what they accept.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use crate::frame::PROTOCOL_VERSION;
use crate::identity::{KEY_LEN, random_bytes};
use crate::{RemoteError, Result};

/// An offer is good for five minutes.
pub const OFFER_TTL_SECS: u64 = 5 * 60;
/// Link prefix; the query string follows.
pub const OFFER_PREFIX: &str = "halterio://pair?";
/// Longest link accepted. Real ones are a few hundred bytes.
pub const MAX_OFFER_LEN: usize = 2048;
/// Longest host name accepted, in bytes after decoding.
pub const MAX_NAME_LEN: usize = 128;
/// Most addresses an offer may list.
pub const MAX_ADDRS: usize = 8;

/// What a QR code or pairing link carries. `Debug` leaves out the secret.
#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub device_id: String,
    pub name: String,
    /// The host's static key; the client pins it (design §4.2).
    pub host_key: [u8; KEY_LEN],
    /// The 32-byte pairing secret ([`crate::pair_psk`] with `Via::Qr`).
    pub secret: [u8; 32],
    /// `host:port` candidates: LAN addresses, a tailnet name.
    pub addrs: Vec<String>,
    /// Unix seconds.
    pub expires_at: u64,
}

impl Offer {
    pub fn is_expired(&self, now: u64) -> bool {
        now >= self.expires_at
    }

    /// The `halterio://pair?…` link.
    pub fn to_uri(&self) -> String {
        format!(
            "{OFFER_PREFIX}v={PROTOCOL_VERSION}&d={}&n={}&k={}&s={}&a={}&e={}",
            percent_encode(&self.device_id),
            percent_encode(&self.name),
            URL_SAFE_NO_PAD.encode(self.host_key),
            URL_SAFE_NO_PAD.encode(self.secret),
            self.addrs
                .iter()
                .map(|addr| percent_encode(addr))
                .collect::<Vec<_>>()
                .join(","),
            self.expires_at,
        )
    }

    /// Parse a link. Unknown parameters are ignored so newer hosts can add
    /// some; a missing, repeated or malformed known one is an error.
    pub fn parse(uri: &str) -> Result<Offer> {
        if uri.len() > MAX_OFFER_LEN {
            return Err(RemoteError::TooLarge {
                limit: MAX_OFFER_LEN,
            });
        }
        let query = uri
            .strip_prefix(OFFER_PREFIX)
            .ok_or_else(|| invalid("not a halterio://pair link"))?;
        let mut fields: [Option<&str>; 7] = [None; 7];
        const KEYS: [&str; 7] = ["v", "d", "n", "k", "s", "a", "e"];
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if let Some(slot) = KEYS.iter().position(|k| *k == key)
                && fields[slot].replace(value).is_some()
            {
                return Err(invalid(format!("`{key}` given twice")));
            }
        }
        let field = |key: &str| {
            let slot = KEYS.iter().position(|k| *k == key).expect("known key");
            fields[slot].ok_or_else(|| invalid(format!("missing `{key}`")))
        };

        let version: u32 = field("v")?.parse().map_err(|_| invalid("bad version"))?;
        if version != PROTOCOL_VERSION {
            return Err(invalid(format!("unsupported version {version}")));
        }
        let device_id = percent_decode(field("d")?)?;
        if device_id.is_empty() || device_id.len() > MAX_NAME_LEN {
            return Err(invalid("bad device id"));
        }
        let name = clean_label(&percent_decode(field("n")?)?, MAX_NAME_LEN)
            .ok_or_else(|| invalid("bad host name"))?;
        let host_key = key32(field("k")?).ok_or_else(|| invalid("bad host key"))?;
        let secret = key32(field("s")?).ok_or_else(|| invalid("bad secret"))?;
        let addrs = field("a")?
            .split(',')
            .filter(|addr| !addr.is_empty())
            .map(|addr| {
                let addr = percent_decode(addr)?;
                valid_addr(&addr)
                    .then_some(addr)
                    .ok_or_else(|| invalid("bad address"))
            })
            .collect::<Result<Vec<_>>>()?;
        if addrs.len() > MAX_ADDRS {
            return Err(invalid("too many addresses"));
        }
        let expires_at = field("e")?.parse().map_err(|_| invalid("bad expiry"))?;
        Ok(Offer {
            device_id,
            name,
            host_key,
            secret,
            addrs,
            expires_at,
        })
    }
}

impl fmt::Debug for Offer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Offer")
            .field("device_id", &self.device_id)
            .field("name", &self.name)
            .field("host", &crate::fingerprint(&self.host_key))
            .field("addrs", &self.addrs)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// The typed pairing code: 60 random bits as 12 Crockford base32 characters,
/// `XXXX-XXXX-XXXX`. `Debug` leaves out the value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairingCode(u64);

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_CHARS: usize = 12;
const CODE_BITS: u32 = 60;

impl PairingCode {
    pub fn generate() -> Result<PairingCode> {
        let bytes: [u8; 8] = random_bytes()?;
        Ok(PairingCode(u64::from_be_bytes(bytes) >> (64 - CODE_BITS)))
    }

    /// The secret that keys the PSK ([`crate::pair_psk`] with `Via::Code`).
    pub fn secret(&self) -> [u8; 8] {
        self.0.to_be_bytes()
    }

    /// Parse what someone typed: case-insensitive, hyphens and spaces
    /// ignored, and Crockford's look-alikes (`O`→0, `I`/`L`→1) accepted.
    pub fn parse(text: &str) -> Result<PairingCode> {
        let mut value = 0u64;
        let mut count = 0;
        for c in text.chars() {
            let digit = match c.to_ascii_uppercase() {
                '-' | ' ' => continue,
                'O' => 0,
                'I' | 'L' => 1,
                c => CROCKFORD
                    .iter()
                    .position(|d| char::from(*d) == c)
                    .ok_or_else(|| invalid("the code has a character that isn't in it"))?
                    as u64,
            };
            count += 1;
            if count > CODE_CHARS {
                break;
            }
            value = value << 5 | digit;
        }
        if count != CODE_CHARS {
            return Err(invalid(format!("the code has {CODE_CHARS} characters")));
        }
        Ok(PairingCode(value))
    }
}

impl fmt::Display for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for i in 0..CODE_CHARS {
            if i > 0 && i % 4 == 0 {
                f.write_str("-")?;
            }
            let shift = 5 * (CODE_CHARS - 1 - i);
            let digit = (self.0 >> shift) & 31;
            write!(f, "{}", char::from(CROCKFORD[digit as usize]))?;
        }
        Ok(())
    }
}

impl fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingCode(..)")
    }
}

/// A label shown to people: trimmed, control characters removed, at most
/// `max` bytes, not empty.
pub(crate) fn clean_label(text: &str, max: usize) -> Option<String> {
    let cleaned: String = text.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty() && cleaned.len() <= max).then(|| cleaned.to_string())
}

/// `host:port`, `[v6]:port` or `name:port`, port 1–65535.
fn valid_addr(addr: &str) -> bool {
    let Some((host, port)) = addr.rsplit_once(':') else {
        return false;
    };
    let port_ok = port.parse::<u16>().is_ok_and(|p| p != 0);
    let host_ok = !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-.:[]%_".contains(c));
    port_ok && host_ok
}

fn key32(text: &str) -> Option<[u8; 32]> {
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}

fn invalid(why: impl Into<String>) -> RemoteError {
    RemoteError::Offer(why.into())
}

/// Percent-encode everything but RFC 3986 unreserved characters and `:`
/// (legal in a query, and in every address).
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~:".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                // Two hex digits exactly: `from_str_radix` alone would also
                // take a sign (`%+1`).
                let hex = bytes
                    .get(i + 1..i + 3)
                    .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
                    .and_then(|h| std::str::from_utf8(h).ok())
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or_else(|| invalid("bad percent escape"))?;
                out.push(hex);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| invalid("not UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> Offer {
        Offer {
            device_id: "dev-1".into(),
            name: "Daniel's MacBook Pro & co".into(),
            host_key: [3; 32],
            secret: [9; 32],
            addrs: vec![
                "192.168.1.20:28655".into(),
                "[fd7a:115c:a1e0::1]:28655".into(),
                "mac.tail1234.ts.net:28655".into(),
            ],
            expires_at: 1_800_000_000,
        }
    }

    #[test]
    fn offers_round_trip_through_the_link() {
        let offer = offer();
        let uri = offer.to_uri();
        assert!(uri.starts_with("halterio://pair?v=1&d=dev-1&n=Daniel%27s%20MacBook"));
        assert!(uri.len() < 400, "{} bytes", uri.len());
        assert_eq!(Offer::parse(&uri).unwrap(), offer);
    }

    #[test]
    fn unknown_parameters_are_ignored_and_known_ones_checked() {
        let uri = offer().to_uri();
        assert!(Offer::parse(&format!("{uri}&future=1")).is_ok());
        for bad in [
            uri.replace("v=1", "v=2"),
            uri.replace("&e=", "&e=x"),
            format!("{uri}&d=again"),
            uri.replace("&k=", "&k=AAAA"),
            uri.replace("&s=", "&x="),
            uri.replace("halterio://", "https://"),
            uri.replace("192.168.1.20:28655", "192.168.1.20"),
            uri.replace("192.168.1.20:28655", "a b:1"),
            uri.replace("n=Daniel%27s%20MacBook%20Pro%20%26%20co", "n=%0A%20%09"),
            uri.replace("n=Daniel", "n=%FF"),
            uri.replace("n=Daniel", "n=%4"),
            // Security review 2026-10-28, R-10: a sign isn't a hex digit.
            uri.replace("n=Daniel", "n=%+1Daniel"),
            format!("{uri}&{}", "x".repeat(MAX_OFFER_LEN)),
        ] {
            assert!(Offer::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_offer_expires() {
        let offer = offer();
        assert!(!offer.is_expired(offer.expires_at - 1));
        assert!(offer.is_expired(offer.expires_at));
    }

    #[test]
    fn debug_leaves_out_the_secrets() {
        let offer = offer();
        let debug = format!("{offer:?}");
        assert!(!debug.contains(&URL_SAFE_NO_PAD.encode(offer.secret)));
        assert!(!debug.contains("secret"));
        let code = PairingCode::generate().unwrap();
        assert_eq!(format!("{code:?}"), "PairingCode(..)");
    }

    #[test]
    fn codes_are_twelve_crockford_characters_in_three_groups() {
        for _ in 0..100 {
            let code = PairingCode::generate().unwrap();
            let text = code.to_string();
            assert_eq!(text.len(), 14);
            assert_eq!(text.matches('-').count(), 2);
            assert_eq!(PairingCode::parse(&text).unwrap(), code);
            assert!(code.0 < 1 << CODE_BITS);
        }
    }

    #[test]
    fn typed_codes_forgive_case_spacing_and_look_alikes() {
        let code = PairingCode::parse("0123-4567-89AB").unwrap();
        for typed in ["0123 4567 89ab", "o123-4567-89ab", "012345678 9AB"] {
            assert_eq!(PairingCode::parse(typed).unwrap(), code, "{typed}");
        }
        assert_eq!(
            PairingCode::parse("1111-1111-1111").unwrap(),
            PairingCode::parse("iIlL-1111-1111").unwrap()
        );
        for bad in [
            "0123-4567-89A",
            "0123-4567-89ABC",
            "0123-4567-89AU",
            "",
            "----",
        ] {
            assert!(PairingCode::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn labels_are_trimmed_and_cleaned() {
        assert_eq!(
            clean_label("  iPhone\u{7}  ", 64).as_deref(),
            Some("iPhone")
        );
        assert_eq!(clean_label(" \n ", 64), None);
        assert_eq!(clean_label(&"x".repeat(65), 64), None);
    }
}
