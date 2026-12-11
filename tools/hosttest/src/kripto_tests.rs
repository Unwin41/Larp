//! `kripto` kütüphanesi: Python `cryptography` ile üretilmiş vektörler
//! (`data/kripto-gen.py` → `data/kripto-vec.txt`).

use kripto::sha2::{Digest, HashAlg, Sha256, Sha384, Sha512};
use kripto::util::unhex;
use std::time::Instant;

fn h(s: &str) -> Vec<u8> {
    if s == "2d" { Vec::new() } else { unhex(s).unwrap() }
}

fn alg(s: &str) -> HashAlg {
    match s {
        "sha256" => HashAlg::Sha256,
        "sha384" => HashAlg::Sha384,
        _ => HashAlg::Sha512,
    }
}

#[test]
fn vectors() {
    let text = include_str!("../data/kripto-vec.txt");
    let (mut ok, mut bad) = (0, 0);
    let mut per: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let t0 = Instant::now();
        let pass = match f[0] {
            "sha256" => Sha256::digest(&h(f[1])) == h(f[2]),
            "sha384" => Sha384::digest(&h(f[1])) == h(f[2]),
            "sha512" => Sha512::digest(&h(f[1])) == h(f[2]),
            "hmac256" => kripto::hmac::hmac(HashAlg::Sha256, &h(f[1]), &h(f[2])) == h(f[3]),
            "hmac384" => kripto::hmac::hmac(HashAlg::Sha384, &h(f[1]), &h(f[2])) == h(f[3]),
            "hkdf256" => {
                let prk = kripto::hmac::hkdf_extract(HashAlg::Sha256, &h(f[2]), &h(f[1]));
                kripto::hmac::hkdf_expand(HashAlg::Sha256, &prk, &h(f[3]), f[4].parse().unwrap()) == h(f[5])
            }
            "chacha" => {
                let k: [u8; 32] = h(f[1]).try_into().unwrap();
                let n: [u8; 12] = h(f[2]).try_into().unwrap();
                let ct = kripto::chacha::seal(&k, &n, &h(f[3]), &h(f[4]));
                let back = kripto::chacha::open(&k, &n, &h(f[3]), &ct);
                let mut tampered = ct.clone();
                tampered[0] ^= 1;
                ct == h(f[5]) && back == Some(h(f[4])) && kripto::chacha::open(&k, &n, &h(f[3]), &tampered).is_none()
            }
            "gcm" => {
                let g = kripto::aes::AesGcm::new(&h(f[1]));
                let n: [u8; 12] = h(f[2]).try_into().unwrap();
                let ct = g.seal(&n, &h(f[3]), &h(f[4]));
                let mut tampered = ct.clone();
                let l = tampered.len();
                tampered[l - 1] ^= 1;
                ct == h(f[5]) && g.open(&n, &h(f[3]), &ct) == Some(h(f[4])) && g.open(&n, &h(f[3]), &tampered).is_none()
            }
            "x25519" => {
                let a: [u8; 32] = h(f[1]).try_into().unwrap();
                let b: [u8; 32] = h(f[2]).try_into().unwrap();
                kripto::x25519::x25519(&a, &b).to_vec() == h(f[3])
            }
            "x25519pub" => {
                let a: [u8; 32] = h(f[1]).try_into().unwrap();
                kripto::x25519::public_key(&a).to_vec() == h(f[2])
            }
            "rsa1" | "pss" => {
                let k = kripto::rsa::PublicKey { n: h(f[2]), e: h(f[3]) };
                let r = if f[0] == "rsa1" {
                    k.verify_pkcs1(alg(f[1]), &h(f[4]), &h(f[5]))
                } else {
                    k.verify_pss(alg(f[1]), &h(f[4]), &h(f[5]))
                };
                r == (f[6] == "1")
            }
            "ecdsa" => {
                let c = if f[1] == "p256" { kripto::ec::Curve::P256 } else { kripto::ec::Curve::P384 };
                c.verify_der(&h(f[2]), &h(f[3]), &h(f[4])) == (f[5] == "1")
            }
            "ecdh256" => kripto::ec::Curve::P256.ecdh(&h(f[1]), &h(f[2])) == Some(h(f[3])),
            "ecpub256" => kripto::ec::Curve::P256.public_key(&h(f[1])) == Some(h(f[2])),
            _ => {
                println!("bilinmeyen: {}", f[0]);
                false
            }
        };
        let e = per.entry(format!("{} ({:?})", f[0], f.get(1).filter(|_| ["rsa1", "pss", "ecdsa"].contains(&f[0])))).or_default();
        if pass {
            ok += 1;
            e.0 += 1;
        } else {
            bad += 1;
            e.1 += 1;
            eprintln!("BAŞARISIZ: {} ...", &line[..line.len().min(80)]);
        }
        let dt = t0.elapsed();
        if dt.as_millis() > 50 {
            eprintln!("  yavaş: {} {:?}", f[0], dt);
        }
    }
    assert_eq!(bad, 0, "{bad} vektör kaldı ({ok} geçti)");
    assert!(ok > 250);
    let _ = per;
}

#[test]
fn der_pem_roundtrip() {
    let data: Vec<u8> = (0..=255u8).collect();
    for n in 0..20 {
        let s = kripto::pem::base64_encode(&data[..n * 13 % 256]);
        assert_eq!(kripto::pem::base64_decode(&s).unwrap(), &data[..n * 13 % 256]);
    }
    assert_eq!(kripto::der::oid_string(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07]), "1.2.840.10045.3.1.7");
}

/// RFC 8448 §3: HKDF-Expand-Label ile el sıkışma anahtarı türetme
#[test]
fn tls13_key_schedule_rfc8448() {
    use kripto::hmac::{expand_label, hkdf_extract};
    let h = HashAlg::Sha256;
    let early = hkdf_extract(h, &[], &[0u8; 32]);
    assert_eq!(kripto::util::hex(&early), "33ad0a1c607ec03b09e6cd9893680ce210adf300aa1f2660e1b22e10f170f92a");
    let derived = expand_label(h, &early, "derived", &h.digest(&[]), 32);
    assert_eq!(kripto::util::hex(&derived), "6f2615a108c702c5678f54fc9dbab69716c076189c48250cebeac3576c3611ba");
    let shared = unhex("8bd4054fb55b9d63fdfbacf9f04b9f0d35e6d63f537563efd46272900f89492d").unwrap();
    let hs = hkdf_extract(h, &derived, &shared);
    assert_eq!(kripto::util::hex(&hs), "1dc826e93606aa6fdc0aadc12f741b01046aa6b99f691ed221a9f0ca043fbeac");
    let th = unhex("860c06edc07858ee8e78f0e7428c58edd6b43f2ca3e6e95f02ed063cf0e1cad8").unwrap();
    let c_hs = expand_label(h, &hs, "c hs traffic", &th, 32);
    assert_eq!(kripto::util::hex(&c_hs), "b3eddb126e067f35a780b3abf45e2d8f3b1a950738f52e9600746a0e27a55a21");
    let s_hs = expand_label(h, &hs, "s hs traffic", &th, 32);
    let key = expand_label(h, &s_hs, "key", &[], 16);
    assert_eq!(kripto::util::hex(&key), "3fce516009c21727d0f2e4e86ee403bc");
}
