//! Phone voice mode's computer path without a phone: pair with a local
//! engine over Direct Link like the apps do, ask whether it can transcribe,
//! and have it transcribe a WAV file (16 kHz mono 16-bit, e.g. from
//! `say -o x.wav --data-format=LEI16@16000 "…"`).
//!
//! ```sh
//! scripts/mobile/live-transcribe.sh <data-dir> <ipc-port> <wav>
//! ```
//!
//! Exits non-zero when a step fails.

use halterio_mobile_link::{
    AccountRoute, PairedRoute, PairingDevice, connect_computer, pair_with_offer, public_key,
};

/// The samples of a PCM16 WAV file: the `data` chunk, after checking the format.
fn pcm16(wav: &[u8]) -> Result<(Vec<u8>, u32), String> {
    if wav.len() < 12 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut at = 12;
    let mut rate = 0;
    while at + 8 <= wav.len() {
        let id = &wav[at..at + 4];
        let size = u32::from_le_bytes(wav[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &wav[at + 8..(at + 8 + size).min(wav.len())];
        match id {
            b"fmt " => {
                let format = u16::from_le_bytes([body[0], body[1]]);
                let channels = u16::from_le_bytes([body[2], body[3]]);
                rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                let bits = u16::from_le_bytes([body[14], body[15]]);
                if format != 1 || channels != 1 || bits != 16 {
                    return Err(format!(
                        "want mono 16-bit PCM, got format {format}, {channels} channels, {bits} bits"
                    ));
                }
            }
            b"data" => return Ok((body.to_vec(), rate)),
            _ => {}
        }
        at += 8 + size + (size & 1);
    }
    Err("no data chunk".into())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let offer = args.next().ok_or("usage: transcribe-live <offer> <wav>")?;
    let wav = args.next().ok_or("usage: transcribe-live <offer> <wav>")?;
    let (audio, rate) = pcm16(&std::fs::read(&wav)?)?;

    let mut key = [0u8; 32];
    getrandom::fill(&mut key)?;
    let device = PairingDevice {
        name: "transcribe-live".into(),
        platform: "ios".into(),
        app_version: "0".into(),
    };
    let host = pair_with_offer(offer, key.to_vec(), device).await?;
    println!("PASS: paired with {} ({:?})", host.name, host.scopes);
    let _ = public_key(key.to_vec())?;
    let link = connect_computer(
        host.host_id,
        key.to_vec(),
        Some(PairedRoute {
            addresses: host.addresses,
            host_key: host.host_key,
        }),
        None,
        AccountRoute::new(),
    )
    .await?;

    let readiness = link.transcribe_readiness().await;
    println!("readiness: {readiness:?}");
    if !readiness.ready {
        return Err(format!("not ready: {readiness:?}").into());
    }
    let started = std::time::Instant::now();
    let text = link.transcribe_audio(audio.clone(), rate).await?;
    println!("PASS: transcribed in {:.1?}: {text:?}", started.elapsed());
    if text.is_empty() {
        return Err("no words".into());
    }
    // Again, on the worker that is still running.
    let started = std::time::Instant::now();
    let again = link.transcribe_audio(audio, rate).await?;
    println!("PASS: again in {:.1?}: {again:?}", started.elapsed());
    // A rate the computer doesn't take never leaves the phone.
    match link.transcribe_audio(vec![0; 4], 44_100).await {
        Err(err) => println!("PASS: 44.1 kHz refused: {err}"),
        Ok(_) => return Err("44.1 kHz was accepted".into()),
    }
    Ok(())
}
