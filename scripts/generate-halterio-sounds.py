#!/usr/bin/env python3
"""Generate Halterio's five UI sounds: one soft mallet instrument, one key.

Writes done, request, attention, voice-start and voice-end into
crates/ui/assets/sounds (or --out-dir). Standard library only, deterministic,
no samples. The sounds and the reasoning behind them are described in
docs/sound-design/README.md.

Format matches the files these replaced: 48 kHz, stereo, 16-bit PCM, the same
sample counts and the same peak and loudness, given per sound in
SOUNDS below. Each sound is scaled to its loudness target; the mallet's
contact tick is then sized so the peak lands on its target too.
"""
import argparse
import math
from pathlib import Path
import struct
import wave

RATE = 48000

# D major. Equal temperament, A4 = 440 Hz.
D4, A4 = 293.66, 440.00
D5, E5, FS5, A5 = 587.33, 659.26, 739.99, 880.00

# The instrument: (frequency ratio, level, decay as a fraction of the note's
# decay). The fundamental carries the note; a quiet octave warms it; the two
# inharmonic partials are the bar's own overtones, bright at the strike and
# gone within a few tens of milliseconds.
PARTIALS = [
    (1.000, 1.000, 1.00),
    (2.000, 0.100, 0.55),
    (3.932, 0.220, 0.15),
    (6.814, 0.060, 0.07),
]
ATTACK = 0.0035      # fundamental rise time (s); soft, never a click
# Two-stage decay, as on a struck bar: most of the strike's energy goes in
# the first ~10 ms, then the note rings on at about a third of that level.
STRIKE = 0.70        # share of the envelope in the fast stage
STRIKE_DECAY = 0.010 # fast stage time constant (s)
TICK_WIDTH = 0.0008  # mallet contact pulse width (s): a low, felt "tok"
# The old files' peaks came from sharp clicks, so matching their peak at the
# same loudness needs a contact transient. False drops it: a purely tonal
# strike whose peaks land 4.5-7 dB under the old files at the same loudness.
CONTACT_TICK = True
LOWPASS_HZ = 5200.0  # gentle 2-pole low-pass over the whole sound
FADE = 0.060         # cosine fade to digital silence at the end (s)

# name: (frames, target peak dBFS, target loudness (ungated K-weighted LUFS),
#        notes [(onset s, Hz, level, decay s)])
SOUNDS = {
    # An agent asks permission: a short rising fourth, E5 to A5. It stops on
    # the fifth of the key, so it sounds like a question, not an answer.
    'request': (28800, -18.75, -40.71, [
        (0.002, E5, 0.80, 0.070),
        (0.097, A5, 1.00, 0.110),
    ]),
    # A session needs you: a falling minor third, A5 to F#5, the call
    # interval. Two even notes, the widest spacing in the family.
    'attention': (31200, -19.62, -40.43, [
        (0.002, A5, 1.00, 0.085),
        (0.182, FS5, 0.95, 0.120),
    ]),
    # A turn finished: three quick falling steps, F#5 E5 D5, landing on the
    # tonic with the longest ring.
    'done': (24960, -18.75, -39.63, [
        (0.002, FS5, 0.70, 0.055),
        (0.072, E5, 0.75, 0.055),
        (0.142, D5, 1.00, 0.100),
    ]),
    # A voice call starts: a low rising fifth, D4 to A4.
    'voice-start': (43200, -20.10, -42.95, [
        (0.002, D4, 0.85, 0.120),
        (0.152, A4, 1.00, 0.160),
    ]),
    # A voice call ends: the same pair, falling.
    'voice-end': (41280, -20.09, -42.66, [
        (0.002, A4, 0.85, 0.120),
        (0.152, D4, 1.00, 0.160),
    ]),
}


def biquad(xs, b, a):
    b0, b1, b2 = b
    _, a1, a2 = a
    y = []
    x1 = x2 = y1 = y2 = 0.0
    for x in xs:
        v = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
        x2, x1, y2, y1 = x1, x, y1, v
        y.append(v)
    return y


def butter2(kind, cutoff):
    """RBJ cookbook 2-pole Butterworth (Q = 1/sqrt 2)."""
    w = 2 * math.pi * cutoff / RATE
    alpha = math.sin(w) / math.sqrt(2)
    c = math.cos(w)
    a0 = 1 + alpha
    if kind == 'low':
        b = [(1 - c) / 2, 1 - c, (1 - c) / 2]
    else:
        b = [(1 + c) / 2, -(1 + c), (1 + c) / 2]
    return [v / a0 for v in b], [1.0, -2 * c / a0, (1 - alpha) / a0]


def notes_signal(count, notes):
    out = [0.0] * count
    for onset, freq, level, decay in notes:
        start = round(onset * RATE)
        for i in range(start, count):
            u = (i - start) / RATE
            rise = 0.5 - 0.5 * math.cos(math.pi * u / ATTACK) if u < ATTACK else 1.0
            fast = STRIKE * math.exp(-u / STRIKE_DECAY)
            v = 0.0
            for ratio, amp, damping in PARTIALS:
                env = (1 - STRIKE) * math.exp(-u / (decay * damping)) + fast
                if env < 1e-6:
                    continue
                # Upper partials rise faster than the fundamental: the bright
                # part of the strike comes first.
                r = rise if ratio == 1.0 else min(1.0, rise * 3)
                v += amp * r * env * math.sin(2 * math.pi * freq * ratio * u)
            out[i] += level * v
    return out


def tick_signal(count, notes):
    """A rounded pressure pulse at each strike: zero-mean, about 1 ms long."""
    out = [0.0] * count
    for onset, _, level, _ in notes:
        centre = onset + 4 * TICK_WIDTH
        lo = max(0, round((centre - 5 * TICK_WIDTH) * RATE))
        hi = min(count, round((centre + 5 * TICK_WIDTH) * RATE))
        for i in range(lo, hi):
            x = (i / RATE - centre) / TICK_WIDTH
            out[i] += level * (1 - 2 * x * x) * math.exp(-x * x)
    return out


def stereo(tone, tick):
    """Two faint early reflections of the tone, one per side, for a little
    width. The tick stays dry and centred: an echoed tick would flam."""
    left, right = [], []
    dl, dr = round(0.023 * RATE), round(0.031 * RATE)
    for i, (v, t) in enumerate(zip(tone, tick)):
        left.append(v + t + (0.05 * tone[i - dl] if i >= dl else 0.0))
        right.append(v + t + (0.05 * tone[i - dr] if i >= dr else 0.0))
    return left, right


def finish(channel):
    b, a = butter2('low', LOWPASS_HZ)
    y = biquad(channel, b, a)
    b, a = butter2('high', 30.0)
    y = biquad(y, b, a)
    n = len(y)
    fade = round(FADE * RATE)
    for i in range(n - fade, n):
        k = (n - 1 - i) / fade  # 1 → 0
        y[i] *= 0.5 - 0.5 * math.cos(math.pi * k)
    y[-1] = 0.0
    return y


def render_parts(count, notes, tick_gain):
    tick = [tick_gain * t for t in tick_signal(count, notes)]
    return [finish(c) for c in stereo(notes_signal(count, notes), tick)]


def peak_db(chs):
    return 20 * math.log10(max(abs(v) for c in chs for v in c))


def loudness(chs):
    """BS.1770 K-weighted level over the whole file, ungated (the files are
    shorter than one 400 ms gating block would make meaningful)."""
    stage1 = ([1.53512485958697, -2.69169618940638, 1.19839281085285],
              [1.0, -1.69065929318241, 0.73248077421585])
    stage2 = ([1.0, -2.0, 1.0], [1.0, -1.99004745483398, 0.99007225036621])
    total = 0.0
    for c in chs:
        k = biquad(biquad(c, *stage1), *stage2)
        total += sum(v * v for v in k) / len(k)
    return -0.691 + 10 * math.log10(total)


def render(name):
    count, peak_target, lufs_target, notes = SOUNDS[name]
    # The tick is linear in its own gain, so search it by bisection: find the
    # tick level at which the loudness-matched sound peaks on target.
    def matched(tick):
        chs = render_parts(count, notes, tick)
        g = 10 ** ((lufs_target - loudness(chs)) / 20)
        chs = [[v * g for v in c] for c in chs]
        return chs, peak_db(chs)

    lo, hi = 0.0, 12.0
    chs, peak = matched(lo)
    if CONTACT_TICK and peak < peak_target:
        for _ in range(14):
            mid = (lo + hi) / 2
            chs, peak = matched(mid)
            if peak < peak_target:
                lo = mid
            else:
                hi = mid
        chs, peak = matched(lo)
    assert max(abs(v) for c in chs for v in c) < 0.5, 'far from clipping'
    return chs


def write(path, chs):
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), 'wb') as f:
        f.setnchannels(2)
        f.setsampwidth(2)
        f.setframerate(RATE)
        f.writeframes(b''.join(struct.pack('<hh', round(l * 32767), round(r * 32767))
                               for l, r in zip(*chs)))
    print(f'{path}: {len(chs[0]) / RATE:.3f}s, peak {peak_db(chs):.2f} dBFS, '
          f'{loudness(chs):.2f} LUFS (ungated)')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--out-dir', type=Path,
                        default=Path(__file__).resolve().parents[1] / 'crates/ui/assets/sounds')
    parser.add_argument('names', nargs='*', metavar='name',
                        help=f'any of {", ".join(SOUNDS)} (default: all)')
    args = parser.parse_args()
    for name in args.names:
        if name not in SOUNDS:
            parser.error(f'unknown sound {name!r}')
    for name in args.names or SOUNDS:
        write(args.out_dir / f'{name}.wav', render(name))
