//! Larp kriptografi kütüphanesi.
//!
//! Dış bağımlılığı olmayan, `no_std` + `alloc` bir kütüphane: özet
//! işlevleri (SHA-256/384/512), HMAC ve HKDF, AES-128/256-GCM,
//! ChaCha20-Poly1305, X25519, büyük tamsayılar, RSA (PKCS#1 v1.5 ve PSS
//! doğrulama), ECDSA (P-256, P-384 doğrulama), DER/PEM/X.509 ayrıştırma ve
//! sertifika zinciri doğrulama, TLS 1.3 istemcisi.
//!
//! Ana makinede `tools/kripto-test` ile Python `cryptography` ve OpenSSL'e
//! karşı sınanır.

#![no_std]

extern crate alloc;

pub mod aes;
pub mod bigint;
pub mod chacha;
pub mod der;
pub mod ec;
pub mod hmac;
pub mod pem;
pub mod rsa;
pub mod sha2;
pub mod tls;
pub mod util;
pub mod x25519;
pub mod x509;
