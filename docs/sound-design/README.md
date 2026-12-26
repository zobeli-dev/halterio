# Halterio sounds

Five sounds, one family ([identity spec](../design/halterio-identity.md) §9). They
all use one instrument: a soft mallet on a small tuned bar, close to a kalimba. A
low, rounded contact “tok”, then a sine fundamental with a quiet octave and two
slightly inharmonic overtones that are bright at the strike and gone within tens of
milliseconds. Most of the note’s energy is in the first ~10 ms, then it rings on
quietly, under a gentle 5.2 kHz low-pass. Everything is in **D major**. The sounds
should be quiet, short and warm, never a notification-centre “ding”.

| File | When it plays | Figure | Length |
| --- | --- | --- | ---: |
| [`request.wav`](../../crates/ui/assets/sounds/request.wav) | An agent asks for permission or input | Rising fourth E5 → A5, 95 ms apart. It stops on the fifth, so it sounds like a question. | 0.60 s |
| [`attention.wav`](../../crates/ui/assets/sounds/attention.wav) | A run failed or the connection dropped (a session needs you) | Falling minor third A5 → F♯5, the “calling” interval. Two even notes 180 ms apart, the widest spacing in the family. | 0.65 s |
| [`done.wav`](../../crates/ui/assets/sounds/done.wav) | An agent turn finished | Three quick falling steps F♯5 E5 D5, 70 ms apart, landing on the tonic with the longest ring. | 0.52 s |
| [`voice-start.wav`](../../crates/ui/assets/sounds/voice-start.wav) | A voice call starts | Low rising fifth D4 → A4, 150 ms apart. | 0.90 s |
| [`voice-end.wav`](../../crates/ui/assets/sounds/voice-end.wav) | A voice call ends | The same pair falling, A4 → D4. | 0.86 s |

People hear `request`, `attention` and `done` while looking at something else, so
they differ in more than pitch. `request` has two notes going up close together.
`attention` has two even notes going down with a gap. `done` has three notes going
down in steps. The voice pair sits an octave lower, so it never sounds like an
agent event.

## Format and level

All five are 48 kHz, stereo, 16-bit PCM WAV. Each has the same sample count, peak
and loudness as the file it replaced, so changing sounds made nothing
louder or quieter. Loudness is BS.1770 K-weighted, ungated (the files are shorter
than a gating block). The stereo image is two faint early reflections of the tone
(23 ms left, 31 ms right). The contact tick stays dry and centred. Each file
starts at zero and ends with a 60 ms cosine fade to digital silence.

The old files’ peaks came from sharp clicks, so peak and loudness can only both
match with a short transient. The generator sets the loudness first, then sizes the
contact tick until the peak hits the target. The tick ends up 1.5–4.7 times the
strike’s tonal peak (highest in `done`). Its spectrum peaks near 400 Hz, which is
meant to read as a felt mallet, not a click. `CONTACT_TICK = False` in the script
drops it for a purely tonal strike. The peaks then land 4.5–7 dB under the old ones
at the same loudness.

## Regenerating

```sh
python3 scripts/generate-halterio-sounds.py            # all five, into crates/ui/assets/sounds
python3 scripts/generate-halterio-sounds.py done       # just one
python3 scripts/generate-halterio-sounds.py --out-dir /tmp/sounds
```

It uses only the standard library and no samples, and is deterministic: the same
script gives byte-identical files. Notes, decays, instrument partials and the
per-file targets are constants at the top of the script.

`scripts/generate-notification-sounds.py` and
`scripts/generate-sound-auditions.py --install-attention` made the earlier
sounds. They still write into `crates/ui/assets/sounds`, so running them would
bring the old sounds back.

## Earlier auditions

[`auditions/`](auditions/README.md) holds the earlier “rounded” family’s auditions
(send, queue, upload ready and others). They are kept for reference, nothing plays
them, and they are not part of the Halterio family.
