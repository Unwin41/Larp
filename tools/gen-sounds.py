#!/usr/bin/env python3
"""Larp'ın sistem seslerini üretir: base/usr/share/sounds/*.wav

Çan benzeri sesler: her nota birkaç harmonikli, üstel sönümlü bir sinüs.
Çıktı 22050 Hz, 16 bit, mono (küçük olsun diye)."""
import math, os, struct, wave

RATE = 22050
OUT = os.path.join(os.path.dirname(__file__), "..", "base", "usr", "share", "sounds")


def bell(buf, start, freq, dur, amp):
    n0 = int(start * RATE)
    n = int(dur * RATE)
    partials = [(1.0, 1.0), (2.0, 0.35), (3.01, 0.12), (4.2, 0.05)]
    for i in range(n):
        t = i / RATE
        attack = min(1.0, t / 0.008)
        env = attack * math.exp(-t * 3.2 / dur * 2.2)
        s = sum(a * math.sin(2 * math.pi * freq * k * t) * math.exp(-t * k * 0.8) for k, a in partials)
        if n0 + i < len(buf):
            buf[n0 + i] += s * env * amp


def write(name, buf):
    peak = max(1e-9, max(abs(x) for x in buf))
    scale = 0.8 * 32767 / peak
    with wave.open(os.path.join(OUT, name), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(b"".join(struct.pack("<h", int(x * scale)) for x in buf))


def note(n):
    return 440.0 * 2 ** ((n - 69) / 12)


os.makedirs(OUT, exist_ok=True)

# Açılış: C5 E5 G5 C6 arpej + son akor
buf = [0.0] * int(RATE * 2.2)
for i, m in enumerate([72, 76, 79, 84]):
    bell(buf, i * 0.12, note(m), 1.6, 1.0 if i < 3 else 1.2)
write("acilis.wav", buf)

# Bildirim: iki nota (G5 → C6)
buf = [0.0] * int(RATE * 0.9)
bell(buf, 0.0, note(79), 0.6, 1.0)
bell(buf, 0.11, note(84), 0.7, 1.0)
write("bildirim.wav", buf)

# Kapanış: inen arpej
buf = [0.0] * int(RATE * 1.8)
for i, m in enumerate([84, 79, 76, 72]):
    bell(buf, i * 0.12, note(m), 1.2, 1.0)
write("kapanis.wav", buf)
