import os, sys, hashlib, hmac as H, random, datetime
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.kdf.hkdf import HKDF
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305, AESGCM
from cryptography.hazmat.primitives.asymmetric import x25519, rsa, ec, padding, utils
from cryptography import x509
from cryptography.x509.oid import NameOID
out = open(sys.argv[1], "w")
R = random.Random(7)
def rb(n): return bytes(R.getrandbits(8) for _ in range(n))
def w(*a): out.write(" ".join(x.hex() if isinstance(x, bytes) else str(x) for x in a) + "\n")
for n in list(range(0, 260, 7)) + [1000, 5000]:
    m = rb(n)
    w("sha256", m or b"-", hashlib.sha256(m).digest())
    w("sha384", m or b"-", hashlib.sha384(m).digest())
    w("sha512", m or b"-", hashlib.sha512(m).digest())
for n in [0, 5, 64, 100, 200]:
    k = rb(n + 1); m = rb(n * 3 + 1)
    w("hmac256", k, m, H.new(k, m, "sha256").digest())
    w("hmac384", k, m, H.new(k, m, "sha384").digest())
    hk = HKDF(hashes.SHA256(), 77, rb(13), b"bilgi").derive(k)
for i in range(6):
    ikm, salt, info = rb(22), rb(13), rb(10)
    L = [42, 77, 100][i % 3]
    w("hkdf256", ikm, salt, info, L, HKDF(hashes.SHA256(), L, salt, info).derive(ikm))
for n in [0, 1, 15, 16, 17, 63, 64, 65, 300, 1500]:
    k, nonce, aad, pt = rb(32), rb(12), rb(n % 23), rb(n)
    w("chacha", k, nonce, aad or b"-", pt or b"-", ChaCha20Poly1305(k).encrypt(nonce, pt, aad))
    k16 = rb(16)
    w("gcm", k16, nonce, aad or b"-", pt or b"-", AESGCM(k16).encrypt(nonce, pt, aad))
    w("gcm", k, nonce, aad or b"-", pt or b"-", AESGCM(k).encrypt(nonce, pt, aad))
for i in range(8):
    a = x25519.X25519PrivateKey.generate(); b = x25519.X25519PrivateKey.generate()
    raw = lambda k: k.private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw, serialization.NoEncryption())
    pub = lambda k: k.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    w("x25519", raw(a), pub(b), a.exchange(b.public_key()))
    w("x25519pub", raw(a), pub(a))
HA = {"sha256": hashes.SHA256(), "sha384": hashes.SHA384(), "sha512": hashes.SHA512()}
for bits in [2048, 3072, 4096]:
    k = rsa.generate_private_key(public_exponent=65537, key_size=bits)
    n = k.public_key().public_numbers().n.to_bytes(bits // 8, "big")
    for hn in ["sha256", "sha384", "sha512"]:
        m = rb(50)
        h = hashlib.new(hn, m).digest()
        s = k.sign(m, padding.PKCS1v15(), HA[hn])
        w("rsa1", hn, n, b"\x01\x00\x01", h, s, 1)
        bad = bytearray(s); bad[10] ^= 1
        w("rsa1", hn, n, b"\x01\x00\x01", h, bytes(bad), 0)
        s = k.sign(m, padding.PSS(padding.MGF1(HA[hn]), hashlib.new(hn).digest_size), HA[hn])
        w("pss", hn, n, b"\x01\x00\x01", h, s, 1)
        w("pss", hn, n, b"\x01\x00\x01", hashlib.new(hn, m + b"x").digest(), s, 0)
for cname, curve, hn in [("p256", ec.SECP256R1(), "sha256"), ("p384", ec.SECP384R1(), "sha384"), ("p256", ec.SECP256R1(), "sha384"), ("p384", ec.SECP384R1(), "sha256")]:
    for i in range(4):
        k = ec.generate_private_key(curve)
        pub = k.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
        m = rb(40)
        h = hashlib.new(hn, m).digest()
        s = k.sign(m, ec.ECDSA(HA[hn]))
        w("ecdsa", cname, pub, h, s, 1)
        w("ecdsa", cname, pub, hashlib.new(hn, m + b"!").digest(), s, 0)
for i in range(4):
    a = ec.generate_private_key(ec.SECP256R1()); b = ec.generate_private_key(ec.SECP256R1())
    sk = a.private_numbers().private_value.to_bytes(32, "big")
    pa = a.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
    pb = b.public_key().public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)
    w("ecdh256", sk, pb, a.exchange(ec.ECDH(), b.public_key()))
    w("ecpub256", sk, pa)
out.close()
