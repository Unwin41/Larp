#!/usr/bin/env python3
"""İlk /etc/shadow dosyasını üretir (liblarp::users ile aynı özet biçimi).

Kullanım: mkshadow.py ad=parola ...  → stdout
"""
import hashlib
import os
import sys

ROUNDS = 5000


def hash_password(pw: str, salt: bytes, rounds: int = ROUNDS) -> str:
    p = pw.encode()
    d = hashlib.sha256(salt + p).digest()
    for _ in range(rounds):
        d = hashlib.sha256(d + salt + p).digest()
    return f"$larp${rounds}${salt.hex()}${d.hex()}"


for arg in sys.argv[1:]:
    name, pw = arg.split("=", 1)
    print(f"{name}:{hash_password(pw, os.urandom(16))}")
