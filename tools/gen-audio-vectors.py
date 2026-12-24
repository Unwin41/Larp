#!/usr/bin/env python3
"""tools/hosttest/data/audio/ altına FLAC/WAV örnekleri ve beklenen ham PCM üretir.

Kaynak: deterministik sentez (akor + gürültü + sessizlik + kare dalga), ffmpeg'in
FLAC kodlayıcısıyla farklı sıkıştırma düzeyleri, örnek derinlikleri ve kanal
sayılarında kodlanır. AD.raw: iç içe, küçük sonlu int32 örnekler (dosyanın kendi
bit derinliğinde). Yeniden üretmek için: python3 tools/gen-audio-vectors.py
"""
import math, os, random, struct, subprocess, tempfile, wave

out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "hosttest", "data", "audio")
os.makedirs(out, exist_ok=True)
for f in os.listdir(out):
    os.remove(os.path.join(out, f))
rnd = random.Random(5)


def synth(n, ch, bits, rate):
    full = (1 << (bits - 1)) - 1
    data = []
    for i in range(n):
        t = i / rate
        for c in range(ch):
            if i < n // 6:
                v = 0  # sessizlik (sabit alt çerçeve)
            elif i < n // 3:
                v = 0.6 if (i // 50) % 2 else -0.6  # kare dalga
            else:
                v = 0.3 * math.sin(2 * math.pi * 440 * (1 + c * 0.25) * t) + 0.2 * math.sin(2 * math.pi * 660 * t) \
                    + 0.05 * (rnd.random() - 0.5)
            data.append(max(-full - 1, min(full, int(v * full))))
    return data


def write_wav(path, data, ch, bits, rate):
    with wave.open(path, "wb") as w:
        w.setnchannels(ch)
        w.setsampwidth(bits // 8)
        w.setframerate(rate)
        if bits == 8:
            w.writeframes(bytes((v + 128) & 255 for v in data))
        elif bits == 16:
            w.writeframes(struct.pack(f"<{len(data)}h", *data))
        else:
            w.writeframes(b"".join(struct.pack("<i", v)[:3] for v in data))


cases = [("s16-stereo-c5", 2, 16, 44100, ["-compression_level", "5"]),
         ("s16-stereo-c0", 2, 16, 44100, ["-compression_level", "0"]),
         ("s16-stereo-c12", 2, 16, 44100, ["-compression_level", "12"]),
         ("s16-mono-fixed", 1, 16, 22050, ["-lpc_type", "fixed"]),
         ("s16-stereo-indep", 2, 16, 48000, ["-ch_mode", "indep"]),
         ("s16-stereo-ms", 2, 16, 48000, ["-ch_mode", "mid_side"]),
         ("s16-stereo-ls", 2, 16, 48000, ["-ch_mode", "left_side"]),
         ("s16-stereo-rs", 2, 16, 48000, ["-ch_mode", "right_side"]),
         ("s24-stereo", 2, 24, 96000, ["-compression_level", "8"]),
         ("s24-mono-bs", 1, 24, 48000, ["-frame_size", "1000"]),
         ("s16-6ch", 6, 16, 48000, []),
         ("s8-mono", 1, 8, 8000, [])]
tmp = tempfile.mkdtemp()
for name, ch, bits, rate, opts in cases:
    n = rate * 3 // 20
    data = synth(n, ch, bits, rate)
    src = os.path.join(tmp, name + ".wav")
    write_wav(src, data, ch, bits, rate)
    fmt = {8: "s16", 16: "s16", 24: "s32"}[bits]
    extra = ["-sample_fmt", fmt] + (["-bits_per_raw_sample", "24"] if bits == 24 else [])
    dst = os.path.join(out, name + ".flac")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", src, *extra, *opts, "-c:a", "flac", dst], check=True)
    # ffmpeg 8 bit'i 16 bit olarak kodlar: beklenen değerler 16 bit ölçeğinde
    exp = [v << 8 for v in data] if bits == 8 else data
    with open(os.path.join(out, name + ".raw"), "wb") as f:
        f.write(struct.pack(f"<{len(exp)}i", *exp))
# WAV örnekleri (kendi çözücümüz için)
for name, ch, bits, rate in [("w16", 2, 16, 44100), ("w24", 1, 24, 48000), ("w8", 2, 8, 11025)]:
    n = rate // 20
    data = synth(n, ch, bits, rate)
    write_wav(os.path.join(out, name + ".wav"), data, ch, bits, rate)
    with open(os.path.join(out, name + ".raw"), "wb") as f:
        f.write(struct.pack(f"<{len(data)}i", *data))
for f in sorted(os.listdir(out)):
    print(f, os.path.getsize(os.path.join(out, f)))
