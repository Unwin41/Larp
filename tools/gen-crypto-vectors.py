#!/usr/bin/env python3
"""tools/hosttest/data/crypto_vectors.txt üretir (python3-cryptography ile).

Her satır: TÜR alan=onaltılık ... Ana makine testleri (make unit) bu dosyayı
okuyup liblarp::crypto'nun sonuçlarını karşılaştırır. Yeniden üretmek için:
python3 tools/gen-crypto-vectors.py
"""
import os, random
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import rsa, ec, padding, x25519, utils
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305, AESGCM

rnd = random.Random(41)
def rb(n): return bytes(rnd.getrandbits(8) for _ in range(n))
out = []
def line(kind, **kv): out.append(kind + " " + " ".join(f"{k}={v.hex() if isinstance(v, bytes) else v}" for k, v in kv.items()))

for n in [0, 1, 15, 16, 17, 63, 64, 65, 200, 1000]:
    k, nonce, aad, pt = rb(32), rb(12), rb(rnd.choice([0, 5, 13, 16])), rb(n)
    line("chacha", key=k, nonce=nonce, aad=aad, pt=pt, ct=ChaCha20Poly1305(k).encrypt(nonce, pt, aad))
    k16 = rb(16)
    line("aesgcm", key=k16, nonce=nonce, aad=aad, pt=pt, ct=AESGCM(k16).encrypt(nonce, pt, aad))
    k32 = rb(32)
    line("aesgcm", key=k32, nonce=nonce, aad=aad, pt=pt, ct=AESGCM(k32).encrypt(nonce, pt, aad))
for _ in range(4):
    a, b = x25519.X25519PrivateKey.generate(), x25519.X25519PrivateKey.generate()
    from cryptography.hazmat.primitives import serialization as s
    raw = lambda k: k.private_bytes(s.Encoding.Raw, s.PrivateFormat.Raw, s.NoEncryption())
    pub = lambda k: k.public_key().public_bytes(s.Encoding.Raw, s.PublicFormat.Raw)
    line("x25519", sk=raw(a), pk=pub(a), peer=pub(b), shared=a.exchange(b.public_key()))
for curve in [ec.SECP256R1(), ec.SECP384R1()]:
    for _ in range(3):
        a, b = ec.generate_private_key(curve), ec.generate_private_key(curve)
        size = curve.key_size // 8
        from cryptography.hazmat.primitives import serialization as s2
        pub = lambda k: k.public_key().public_bytes(s2.Encoding.X962, s2.PublicFormat.UncompressedPoint)
        line("ecdh", curve=curve.name, sk=a.private_numbers().private_value.to_bytes(size, "big"), pk=pub(a),
             peer=pub(b), shared=a.exchange(ec.ECDH(), b.public_key()))
H = {"sha256": hashes.SHA256(), "sha384": hashes.SHA384(), "sha512": hashes.SHA512()}
for bits in [2048, 3072, 4096]:
    key = rsa.generate_private_key(public_exponent=65537, key_size=bits)
    nums = key.public_key().public_numbers()
    n = nums.n.to_bytes((bits + 7) // 8, "big")
    e = nums.e.to_bytes(3, "big")
    for hn, h in H.items():
        msg = rb(rnd.randint(0, 300))
        sig = key.sign(msg, padding.PKCS1v15(), h)
        line("rsa-pkcs1", hash=hn, n=n, e=e, msg=msg, sig=sig)
        sig = key.sign(msg, padding.PSS(mgf=padding.MGF1(h), salt_length=h.digest_size), h)
        line("rsa-pss", hash=hn, n=n, e=e, msg=msg, sig=sig)
for curve, hn in [(ec.SECP256R1(), "sha256"), (ec.SECP384R1(), "sha384"), (ec.SECP256R1(), "sha384"), (ec.SECP384R1(), "sha256")]:
    for _ in range(3):
        key = ec.generate_private_key(curve)
        msg = rb(rnd.randint(0, 300))
        sig = key.sign(msg, ec.ECDSA(H[hn]))
        r, s_ = utils.decode_dss_signature(sig)
        size = curve.key_size // 8
        pub = key.public_key().public_bytes(s.Encoding.X962, s.PublicFormat.UncompressedPoint)
        line("ecdsa", curve=curve.name, hash=hn, pub=pub, msg=msg, r=r.to_bytes(size, "big"), s=s_.to_bytes(size, "big"), der=sig)

import zlib, gzip as _gz
samples = [b"", b"a", b"merhaba dunya " * 50, bytes(range(256)) * 8, rb(3000),
           ("Larp isletim sistemi; " * 200).encode() + rb(500)]
for i, data in enumerate(samples):
    for lvl in (0, 1, 6, 9):
        line("zlib", level=str(lvl), data=data, z=zlib.compress(data, lvl))
    line("gzip", data=data, z=_gz.compress(data, 9, mtime=0))
path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "hosttest", "data", "crypto_vectors.txt")
with open(path, "w") as f:
    f.write("# python3 tools/gen-crypto-vectors.py ile üretildi\n" + "\n".join(out) + "\n")
print(path, len(out), "satır")
