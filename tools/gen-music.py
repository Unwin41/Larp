#!/usr/bin/env python3
"""base/usr/share/muzik/ altındaki kısa özgün parçaları sentezler (FLAC, ffmpeg ile).

Basit toplamalı sentez: sönümlü sinüs notaları, yumuşak bas ve hafif yankı.
Yeniden üretmek için: python3 tools/gen-music.py
"""
import math, os, struct, subprocess, tempfile, wave
import numpy as np

RATE = 22050
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "base", "usr", "share", "muzik")
os.makedirs(out, exist_ok=True)


def note_freq(n):
    return 440.0 * 2 ** ((n - 69) / 12)


def render(notes, length, bpm):
    beat = 60 / bpm
    buf = np.zeros(int(length * beat * RATE) + RATE * 2)
    for start, midi, dur, vel in notes:
        t = np.arange(int((dur * beat + 1.2) * RATE)) / RATE
        f = note_freq(midi)
        env = np.exp(-t * 2.6) * np.minimum(1, t * 200)
        tone = (np.sin(2 * np.pi * f * t) + 0.35 * np.sin(4 * np.pi * f * t) + 0.12 * np.sin(6 * np.pi * f * t)) * env * vel
        i = int(start * beat * RATE)
        buf[i:i + len(tone)] += tone[:len(buf) - i]
    # Yankı
    d = int(0.28 * RATE)
    for k, g in ((1, 0.32), (2, 0.14)):
        buf[d * k:] += buf[:-d * k] * g
    buf /= np.max(np.abs(buf)) * 1.15
    return (buf * 32767).astype(np.int16)


def save(name, pcm):
    tmp = os.path.join(tempfile.mkdtemp(), "a.wav")
    with wave.open(tmp, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(RATE)
        w.writeframes(pcm.tobytes())
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", tmp, "-compression_level", "8", "-c:a", "flac",
                    os.path.join(out, name)], check=True)


# 1) "Sabah": La minör - Fa - Do - Sol üzerinde arpej ve basit ezgi
chords = [(57, 60, 64), (53, 57, 60), (48, 52, 55), (55, 59, 62)]
notes = []
for bar in range(8):
    ch = chords[bar % 4]
    notes.append((bar * 4, ch[0] - 12, 4, 0.5))
    for k in range(8):
        notes.append((bar * 4 + k * 0.5, ch[k % 3] + (12 if k >= 4 else 0), 0.5, 0.22))
melody = [76, 74, 72, 71, 72, 74, 76, 79, 77, 76, 74, 72, 74, 72, 71, 69]
for i, m in enumerate(melody):
    notes.append((16 + i * 1.0, m, 1.0, 0.35))
save("sabah.flac", render(notes, 32, 96))

# 2) "Gece Yürüyüşü": Re dorian, yavaş bas ve aralıklı ezgi
notes = []
scale = [62, 64, 65, 67, 69, 71, 72, 74]
seq = [0, 2, 4, 3, 1, 4, 6, 5, 4, 2, 3, 1, 0, 2, 1, 0]
for bar in range(8):
    root = [50, 48, 46, 48][bar % 4]
    notes.append((bar * 4, root, 4, 0.55))
    notes.append((bar * 4 + 2, root + 7, 2, 0.25))
for i, s in enumerate(seq):
    notes.append((i * 2.0, scale[s] + 12, 1.5, 0.3))
    if i % 2:
        notes.append((i * 2.0 + 1, scale[(s + 2) % 8] + 12, 0.75, 0.18))
save("gece-yuruyusu.flac", render(notes, 32, 84))
for f in sorted(os.listdir(out)):
    print(f, os.path.getsize(os.path.join(out, f)) // 1024, "KiB")
