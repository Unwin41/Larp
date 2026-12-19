//! liblarp::crypto: RFC örnekleri ve python3-cryptography ile üretilmiş vektörler
//! (`data/crypto_vectors.txt`, `tools/gen-crypto-vectors.py`).

use std::collections::HashMap;

use crate::crypto::sha2::{Hash, Sha256, Sha384, Sha512};
use crate::crypto::*;

fn h(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn hx(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn vectors(kind: &str) -> Vec<HashMap<String, String>> {
    include_str!("../data/crypto_vectors.txt")
        .lines()
        .filter(|l| l.starts_with(&format!("{kind} ")))
        .map(|l| {
            l.split_whitespace()
                .skip(1)
                .map(|kv| {
                    let (k, v) = kv.split_once('=').unwrap();
                    (k.to_string(), v.to_string())
                })
                .collect()
        })
        .collect()
}

#[test]
fn sha2_known_answers() {
    assert_eq!(hx(&Sha256::digest(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(
        hx(&Sha384::digest(b"abc")),
        "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"
    );
    assert_eq!(
        hx(&Sha512::digest(b"abc")),
        "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
    );
    // İki bloğa taşan ileti (112 bayt)
    let m = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
    assert_eq!(
        hx(&Sha512::digest(m)),
        "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909"
    );
    // Artımlı = tek seferlik
    let data: Vec<u8> = (0..1000u32).map(|i| (i * 31) as u8).collect();
    let mut s = Sha384::new();
    for c in data.chunks(37) {
        s.update(c);
    }
    assert_eq!(s.finish(), Sha384::digest(&data));
}

#[test]
fn hmac_rfc4231() {
    let mac = hmac::hmac::<Sha256>(b"Jefe", b"what do ya want for nothing?");
    assert_eq!(hx(&mac), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    let mac = hmac::hmac::<Sha512>(b"Jefe", b"what do ya want for nothing?");
    assert_eq!(
        hx(&mac),
        "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
    );
    // Blok boyundan uzun anahtar (özetlenir)
    let key = [0xaau8; 131];
    let mac = hmac::hmac::<Sha256>(&key, b"Test Using Larger Than Block-Size Key - Hash Key First");
    assert_eq!(hx(&mac), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
}

#[test]
fn hkdf_rfc5869() {
    let ikm = [0x0bu8; 22];
    let salt = h("000102030405060708090a0b0c");
    let info = h("f0f1f2f3f4f5f6f7f8f9");
    let prk = hkdf::extract::<Sha256>(&salt, &ikm);
    assert_eq!(hx(&prk), "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
    let okm = hkdf::expand::<Sha256>(&prk, &info, 42);
    assert_eq!(hx(&okm), "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865");
}

#[test]
fn tls13_key_schedule_rfc8448() {
    // RFC 8448 §3: basit 1-RTT el sıkışmasından ilk adımlar
    let early = hkdf::extract::<Sha256>(&[], &[0u8; 32]);
    assert_eq!(hx(&early), "33ad0a1c607ec03b09e6cd9893680ce210adf300aa1f2660e1b22e10f170f92a");
    let empty_hash = Sha256::digest(b"");
    let derived = hkdf::derive_secret::<Sha256>(&early, "derived", &empty_hash);
    assert_eq!(hx(&derived), "6f2615a108c702c5678f54fc9dbab69716c076189c48250cebeac3576c3611ba");
    let shared = h("8bd4054fb55b9d63fdfbacf9f04b9f0d35e6d63f537563efd46272900f89492d");
    let hs = hkdf::extract::<Sha256>(&derived, &shared);
    assert_eq!(hx(&hs), "1dc826e93606aa6fdc0aadc12f741b01046aa6b99f691ed221a9f0ca043fbeac");
}

#[test]
fn chacha20poly1305_rfc8439() {
    // §2.5.2 Poly1305
    let key: [u8; 32] = h("85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b").try_into().unwrap();
    let tag = chacha20poly1305::poly1305(&key, b"Cryptographic Forum Research Group");
    assert_eq!(hx(&tag), "a8061dc1305136c6c22b8baf0c0127a9");
    // §2.8.2 AEAD
    let key: [u8; 32] = h("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f").try_into().unwrap();
    let nonce: [u8; 12] = h("070000004041424344454647").try_into().unwrap();
    let aad = h("50515253c0c1c2c3c4c5c6c7");
    let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let sealed = chacha20poly1305::seal(&key, &nonce, &aad, pt);
    assert_eq!(hx(&sealed[pt.len()..]), "1ae10b594f09e26a7e902ecbd0600691");
    assert_eq!(chacha20poly1305::open(&key, &nonce, &aad, &sealed).unwrap(), pt);
}

#[test]
fn aead_vectors() {
    for v in vectors("chacha") {
        let key: [u8; 32] = h(&v["key"]).try_into().unwrap();
        let nonce: [u8; 12] = h(&v["nonce"]).try_into().unwrap();
        let (aad, pt, ct) = (h(&v["aad"]), h(&v["pt"]), h(&v["ct"]));
        assert_eq!(hx(&chacha20poly1305::seal(&key, &nonce, &aad, &pt)), v["ct"], "chacha {} bayt", pt.len());
        assert_eq!(chacha20poly1305::open(&key, &nonce, &aad, &ct).unwrap(), pt);
        let mut bad = ct.clone();
        bad[0] ^= 1;
        assert!(chacha20poly1305::open(&key, &nonce, &aad, &bad).is_none());
    }
    for v in vectors("aesgcm") {
        let key = h(&v["key"]);
        let nonce: [u8; 12] = h(&v["nonce"]).try_into().unwrap();
        let (aad, pt, ct) = (h(&v["aad"]), h(&v["pt"]), h(&v["ct"]));
        let g = aes_gcm::AesGcm::new(&key);
        assert_eq!(hx(&g.seal(&nonce, &aad, &pt)), v["ct"], "aes-gcm-{} {} bayt", key.len() * 8, pt.len());
        assert_eq!(g.open(&nonce, &aad, &ct).unwrap(), pt);
        let mut bad = ct.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0x80;
        assert!(g.open(&nonce, &aad, &bad).is_none());
    }
}

#[test]
fn aes_fips197() {
    let aes = aes_gcm::Aes::new(&h("000102030405060708090a0b0c0d0e0f"));
    let mut b: [u8; 16] = h("00112233445566778899aabbccddeeff").try_into().unwrap();
    aes.encrypt_block(&mut b);
    assert_eq!(hx(&b), "69c4e0d86a7b0430d8cdb78070b4c55a");
    // FIPS 197 C.3: AES-256
    let aes = aes_gcm::Aes::new(&h("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"));
    let mut b: [u8; 16] = h("00112233445566778899aabbccddeeff").try_into().unwrap();
    aes.encrypt_block(&mut b);
    assert_eq!(hx(&b), "8ea2b7ca516745bfeafc49904b496089");
}

#[test]
fn x25519_rfc7748_and_vectors() {
    let k: [u8; 32] = h("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4").try_into().unwrap();
    let u: [u8; 32] = h("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c").try_into().unwrap();
    assert_eq!(hx(&x25519::x25519(&k, &u)), "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552");
    for v in vectors("x25519") {
        let sk: [u8; 32] = h(&v["sk"]).try_into().unwrap();
        let peer: [u8; 32] = h(&v["peer"]).try_into().unwrap();
        assert_eq!(hx(&x25519::public_key(&sk)), v["pk"]);
        assert_eq!(hx(&x25519::x25519(&sk, &peer)), v["shared"]);
    }
}

fn hash_alg(name: &str) -> rsa::HashAlg {
    match name {
        "sha256" => rsa::HashAlg::Sha256,
        "sha384" => rsa::HashAlg::Sha384,
        _ => rsa::HashAlg::Sha512,
    }
}

#[test]
fn rsa_vectors() {
    let mut count = 0;
    for kind in ["rsa-pkcs1", "rsa-pss"] {
        for v in vectors(kind) {
            let (n, e, msg, sig) = (h(&v["n"]), h(&v["e"]), h(&v["msg"]), h(&v["sig"]));
            let key = rsa::PublicKey { n: &n, e: &e };
            let alg = hash_alg(&v["hash"]);
            let verify = |m: &[u8], s: &[u8]| if kind == "rsa-pss" { key.verify_pss(alg, m, s) } else { key.verify_pkcs1(alg, m, s) };
            assert!(verify(&msg, &sig), "{kind} {} {} bit", v["hash"], n.len() * 8);
            let mut bad = sig.clone();
            bad[10] ^= 4;
            assert!(!verify(&msg, &bad), "{kind}: bozuk imza kabul edildi");
            let mut m2 = msg.clone();
            m2.push(0);
            assert!(!verify(&m2, &sig), "{kind}: başka ileti kabul edildi");
            count += 1;
        }
    }
    assert_eq!(count, 18);
}

#[test]
fn ecdsa_vectors() {
    let mut count = 0;
    for v in vectors("ecdsa") {
        let curve = if v["curve"] == "secp256r1" { ecdsa::Curve::P256 } else { ecdsa::Curve::P384 };
        let digest = hash_alg(&v["hash"]).digest(&h(&v["msg"]));
        let (pub_, r, s) = (h(&v["pub"]), h(&v["r"]), h(&v["s"]));
        assert!(ecdsa::verify(curve, &pub_, &digest, &r, &s), "ecdsa {} {}", v["curve"], v["hash"]);
        let (dr, ds) = ecdsa::parse_der_sig(&h(&v["der"])).unwrap();
        assert!(ecdsa::verify(curve, &pub_, &digest, &dr, &ds), "DER imza");
        let mut bad = digest.clone();
        bad[0] ^= 1;
        assert!(!ecdsa::verify(curve, &pub_, &bad, &r, &s), "ecdsa: başka özet kabul edildi");
        let mut bad_s = s.clone();
        let last = bad_s.len() - 1;
        bad_s[last] ^= 1;
        assert!(!ecdsa::verify(curve, &pub_, &digest, &r, &bad_s), "ecdsa: bozuk s kabul edildi");
        count += 1;
    }
    assert_eq!(count, 12);
}

#[test]
fn ecdh_vectors() {
    let mut count = 0;
    for v in vectors("ecdh") {
        let curve = if v["curve"] == "secp256r1" { ecdsa::Curve::P256 } else { ecdsa::Curve::P384 };
        let sk = h(&v["sk"]);
        assert_eq!(hx(&ecdsa::ecdh_public(curve, &sk).unwrap()), v["pk"], "ecdh açık anahtar {}", v["curve"]);
        assert_eq!(hx(&ecdsa::ecdh_shared(curve, &sk, &h(&v["peer"])).unwrap()), v["shared"]);
        // Eğri dışındaki nokta reddedilir
        let mut bad = h(&v["peer"]);
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(ecdsa::ecdh_shared(curve, &sk, &bad).is_none());
        count += 1;
    }
    assert_eq!(count, 6);
    // Rastgele tohumdan gizli skaler [1, n-1] aralığında ve anahtar çifti tutarlı
    let seed = [0xffu8; 40];
    let d = ecdsa::ecdh_secret(ecdsa::Curve::P256, &seed).unwrap();
    assert!(ecdsa::ecdh_public(ecdsa::Curve::P256, &d).is_some());
}

#[test]
fn sha1_known_answers() {
    use crate::crypto::sha1::Sha1;
    assert_eq!(hx(&Sha1::digest(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(hx(&Sha1::digest(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    let m = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    assert_eq!(hx(&Sha1::digest(m)), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
    let mut s = Sha1::new();
    for _ in 0..1000 {
        s.update(&[b'a'; 1000]);
    }
    assert_eq!(hx(&s.finish()), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
}

#[test]
fn ecdsa_sign_rfc6979() {
    // RFC 6979 A.2.5: P-256, SHA-256, mesaj "sample"
    let d = h("c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721");
    let (r, s) = ecdsa::sign(ecdsa::Curve::P256, &d, &sha2::sha256(b"sample")).unwrap();
    assert_eq!(hx(&r), "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716");
    assert_eq!(hx(&s), "f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8");
    // A.2.6: P-384, SHA-384, "sample"
    let d = h("6b9d3dad2e1b8c1c05b19875b6659f4de23c3b667bf297ba9aa47740787137d896d5724e4c70a825f872c9ea60d2edf5");
    let (r, s) = ecdsa::sign(ecdsa::Curve::P384, &d, &Sha384::digest(b"sample")).unwrap();
    assert_eq!(hx(&r), "94edbb92a5ecb8aad4736e56c691916b3f88140666ce9fa73d64c4ea95ad133c81a648152e44acf96e36dd1e80fabe46");
    assert_eq!(hx(&s), "99ef4aeb15f178cea1fe40db2603138f130e740a19624526203b6351d0a3a94fa329c145786e679e7b82c71a38628ac8");
}
