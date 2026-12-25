//! Çekirdeğin rastgele üreteci (kernel/src/rng/csprng.rs).

use std::collections::HashSet;

use crate::crypto::chacha20poly1305::chacha20_block;
use crate::rng::csprng::*;

fn h(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn read(g: &mut Generator, n: usize) -> Vec<u8> {
    let mut v = vec![0u8; n];
    fill(|| g.next(), &mut v);
    v
}

fn seeded(key: u8, pool: u8) -> Generator {
    Generator::with_state([key; 32], [pool; 32])
}

#[test]
fn chacha20_block_rfc8439() {
    // §2.3.2
    let key: [u8; 32] = std::array::from_fn(|i| i as u8);
    let nonce: [u8; 12] = h("000000090000004a00000000").try_into().unwrap();
    assert_eq!(
        chacha20_block(&key, 1, &nonce).to_vec(),
        h("10f1e7e4d13b5915500fdd1fa32071c4c7d1f4c733c068030422aa9ac3d46c4e\
           d2826446079faa0914c2d705d98b02a2b5129cd1de164eb9cbd083e8a2503c4e")
    );
    // Ek A.1, 1. örnek: üretecin kullandığı biçim (sayaç ve nonce sıfır)
    assert_eq!(
        chacha20_block(&[0; 32], 0, &[0; 12]).to_vec(),
        h("76b8e0ada0f13d90405d6ae55386bd28bdd219b8a08ded1aa836efcc8b770dc7\
           da41597c5157488d7724e03fb8d84a376a43b8f41518a11cc387b669b2ee6586")
    );
}

/// Beklenen değerler `openssl enc -chacha20` ile ayrıca hesaplandı: her istekte
/// akışın ilk 32 baytı yeni anahtar, gerisi çıktı (32 bayttan uzunsa alt anahtar).
#[test]
fn fast_key_erasure_known_answer() {
    let key: [u8; 32] = std::array::from_fn(|i| i as u8);
    let mut g = Generator::with_state(key, [0; 32]);
    assert_eq!(read(&mut g, 16), h("2b23cce7a26023ab3f0eef693ac87f64"));
    assert_eq!(g.key().to_vec(), h("39fd2b7dd9c5196a8dbd0377b8dc4a498a35d86fbcde6accb2cc7d4cd8ea2492"));
    let long = read(&mut g, 100);
    assert_eq!(
        long,
        h("e6f8a80674948f19d65da9dae6ab9fc353d127ed4e6999e947be051cf1fa88546796137004c91503a0fca5081df82a18\
           5c4e3c2da7c656abe03157f24b147309640f504dd0996b5b101fc159d2161e07ffb097408215edbc8e302c4bd900fdbf\
           7887ff44")
    );
    assert_eq!(read(&mut g, 32), h("5fd844af20c38ddcd79cb934b6ac59c970ec0eea9efc46491e2da0e663d74bb5"));
    assert_eq!(g.key().to_vec(), h("edf8ddc325d45fc8262a0b35761bfc13c6ff33435f1d9e347c026ce7bc04fe52"));
}

/// Parça sınırlarında her bayt yazılıyor ve hiçbir akış parçası yinelenmiyor.
#[test]
fn reads_cover_every_length() {
    let m = MAX_REQUEST;
    for n in [0, 1, 31, 32, 33, 63, 64, 65, m - 1, m, m + 1, m + 33, 2 * m, 3 * m + 7] {
        // Aynı üreteçle farklı içerikli tamponlar: yazılmayan bayt fark yaratır.
        let (mut a, mut b) = (vec![0u8; n], vec![0xffu8; n]);
        let (mut g1, mut g2) = (seeded(1, 2), seeded(1, 2));
        fill(|| g1.next(), &mut a);
        fill(|| g2.next(), &mut b);
        assert_eq!(a, b, "{n} bayt");
        let chunks: Vec<&[u8]> = a.chunks_exact(16).collect();
        assert_eq!(chunks.iter().collect::<HashSet<_>>().len(), chunks.len(), "{n} bayt: yinelenen blok");
    }
}

#[test]
fn reseed_changes_the_stream() {
    let (mut a, mut b) = (seeded(1, 2), seeded(1, 2));
    b.reseed();
    let after_one = read(&mut b, 32);
    assert_ne!(read(&mut a, 32), after_one);
    // Araya veri girmese de havuz ilerler
    b.reseed();
    assert_ne!(read(&mut b, 32), after_one);
}

/// Anahtar da havuz da tek başına sonucu belirleyemez: birini bilen saldırgan
/// öbürünü bilmeden tazelenen çıktıyı bulamaz.
#[test]
fn reseed_depends_on_both_key_and_pool() {
    let out = |key, pool| {
        let mut g = seeded(key, pool);
        g.mix(Source::User, b"saldirganin bildigi veri", 0);
        g.reseed();
        read(&mut g, 32)
    };
    let base = out(1, 2);
    assert_eq!(base, out(1, 2));
    assert_ne!(base, out(3, 2), "eski anahtarın katkısı kayboldu");
    assert_ne!(base, out(1, 3), "havuzun katkısı kayboldu");
}

/// Saldırganın seçtiği veri (yinelenen, sıfır, çok uzun) önceki entropiyi silemez.
#[test]
fn mixing_never_resets_state() {
    let attacks: [&[&[u8]]; 4] = [&[&[0; 32]], &[b"ayni", b"ayni"], &[&[0xff; 10_000]], &[b""]];
    for attack in attacks {
        let mut outs = HashSet::new();
        for secret in 0..32u8 {
            let mut g = seeded(0, 0);
            g.mix(Source::Jitter, &[secret], 8);
            for data in attack {
                g.mix(Source::User, data, u32::MAX);
            }
            g.reseed();
            outs.insert(read(&mut g, 32));
        }
        assert_eq!(outs.len(), 32);
    }
    // Aynı veri iki kez katılınca birbirini götürmez (XOR olsaydı götürürdü).
    let (mut plain, mut twice) = (seeded(1, 2), seeded(1, 2));
    twice.mix(Source::User, b"x", 0);
    twice.mix(Source::User, b"x", 0);
    plain.reseed();
    twice.reseed();
    assert_ne!(read(&mut plain, 32), read(&mut twice, 32));
}

/// Aynı baytların farklı bölünüşü ya da farklı kaynaktan gelişi ayrı katkıdır.
#[test]
fn mixing_is_unambiguous() {
    let run = |parts: &[(Source, &[u8])]| {
        let mut g = seeded(1, 2);
        for (s, d) in parts {
            g.mix(*s, d, 0);
        }
        g.reseed();
        read(&mut g, 32)
    };
    let outs = [
        run(&[(Source::User, b"abcd")]),
        run(&[(Source::User, b"ab"), (Source::User, b"cd")]),
        run(&[(Source::User, b"abc"), (Source::User, b"d")]),
        run(&[(Source::Clock, b"abcd")]),
    ];
    assert_eq!(outs.iter().collect::<HashSet<_>>().len(), outs.len());
}

#[test]
fn readiness_needs_more_than_one_opaque_source() {
    let ready_with = |claims: &[Source]| {
        let mut g = Generator::new();
        for &s in claims {
            // Birkaç kez ve abartılı bildirim tavanı aşamaz
            g.mix(s, b"veri", 100_000);
            g.mix(s, b"veri", u32::MAX);
        }
        assert!(!g.ready(), "tazelemeden hazır olunmaz");
        g.reseed()
    };
    assert!(!ready_with(&[Source::Hardware]));
    assert!(!ready_with(&[Source::SeedFile]));
    assert!(!ready_with(&[Source::User, Source::Clock, Source::Hardware]));
    assert!(ready_with(&[Source::Jitter]), "RDRAND'sız işlemci hazır olabilmeli");
    assert!(ready_with(&[Source::Hardware, Source::SeedFile]));

    // İşlemci varken titreşimin payı 128 bittir: azı yetmez, fazlası gerekmez.
    let mut g = Generator::new();
    g.mix(Source::Hardware, b"veri", READY_BITS);
    g.mix(Source::Jitter, b"veri", 127);
    assert!(!g.reseed());
    g.mix(Source::Jitter, b"veri", 1);
    assert!(g.reseed());

    // Sonradan gelen sıfır entropili veri hazırlığı geri almaz
    let mut g = Generator::new();
    g.mix(Source::Jitter, b"veri", READY_BITS);
    g.reseed();
    g.mix(Source::User, &[0; 64], 0);
    g.reseed();
    assert!(g.ready());
}

#[test]
#[should_panic(expected = "tohumlanmadan")]
fn unseeded_generator_refuses_to_answer() {
    Generator::new().next();
}

/// "Erken tazeleme" saldırısı: entropi damla damla gelirken her tazelemeden
/// sonra bir çıktı (DHCP xid, DNS kimliği...) görünür. Saldırgan başlangıç
/// durumunu bilir ve her adımda gelen 8 bitin 256 olasılığını dener. Havuz
/// parça parça çıktıya yansısaydı her baytı tek tek bulur, sonunda da
/// "256 bitlik" anahtarı bilirdi.
#[test]
fn observer_cannot_track_entropy_trickle() {
    let start = || {
        let mut g = Generator::new();
        g.seed_early(b"saldirgan bunu biliyor");
        g
    };
    let secret: Vec<u8> = (0..32u8).map(|i| i.wrapping_mul(151) ^ 0x5a).collect();
    let step = |g: &mut Generator, byte: u8| {
        g.mix(Source::Jitter, &[byte], 8);
        g.reseed();
        read(g, 16)
    };
    let mut victim = start();
    let mut learned: Vec<u8> = Vec::new();
    for (i, &byte) in secret.iter().enumerate() {
        let seen = step(&mut victim, byte);
        assert_eq!(victim.ready(), i == secret.len() - 1);
        // Şimdiye dek bulduklarıyla aynı yolu yürüyüp yeni baytı dener.
        let fits: Vec<u8> = (0..=255u8)
            .filter(|&guess| {
                let mut g = start();
                for &b in &learned {
                    step(&mut g, b);
                }
                step(&mut g, guess) == seen
            })
            .collect();
        if victim.ready() {
            assert!(fits.is_empty(), "saldırgan hazır üretecin çıktısını bildi");
        } else {
            assert_eq!(fits.len(), 256, "{i}. çıktı havuz hakkında bilgi verdi");
        }
        learned.push(fits.first().copied().unwrap_or(0));
    }
}

/// Hazır olmayan üreteçten saklanan tohum da önceki tohumun entropisini taşır.
#[test]
fn saved_seed_carries_the_pool() {
    let save = |old: &[u8]| {
        let mut g = Generator::new();
        g.seed_early(b"ayni");
        g.mix(Source::SeedFile, old, 0);
        let first = g.saved_seed();
        assert_ne!(first, g.saved_seed(), "aynı tohum iki kez saklanmamalı");
        assert!(!g.ready());
        first
    };
    assert_ne!(save(&[1; 32]), save(&[2; 32]));
}

#[test]
fn broken_hardware_is_recognised() {
    assert!(words_ok(&[0x9e37_79b9_7f4a_7c15, 0xbf58_476d_1ce4_e5b9, 0x94d0_49bb_1331_11eb, 1]));
    assert!(!words_ok(&[]));
    assert!(!words_ok(&[7, 7, 7, 7]), "sabit çıktı");
    assert!(!words_ok(&[u64::MAX, 5, 6, 7]), "AMD: askıdan sonra hep 1");
    assert!(!words_ok(&[3, 0, 6, 7]), "başarı bildirip 0 veren RDSEED");
    assert!(!words_ok(&[3, 4, 3, 4]), "dönüşümlü çıktı");
}

/// Verilen süreler için sayılan entropi
fn measured(times: impl Iterator<Item = u64>) -> u32 {
    let mut m = JitterMeter::default();
    times.take(10_000).for_each(|d| m.sample(d));
    m.bits()
}

#[test]
fn predictable_clocks_earn_no_entropy() {
    assert_eq!(measured(std::iter::repeat(0)), 0, "duran saat");
    assert_eq!(measured(std::iter::repeat(1000)), 0, "sabit hız");
    assert_eq!(measured((0..).map(|i| 1000 + 3 * i)), 0, "düzgün yavaşlama");
    assert_eq!(measured([900, 1100].into_iter().cycle()), 0, "iki değer arasında gidip gelme");
    assert_eq!(measured((0..).map(|i| 1000 + i * i)), 0, "ikinci derece");
    assert_eq!(measured((0..).map(|i| 1000 + i * i * i)), 0, "üçüncü derece");
    // Her uzunlukta döngü: çıplak, eğim binmiş ve arada bir (kesme) bozulmuş
    let mut x = 7u64;
    let noise: Vec<u64> = std::iter::repeat_with(|| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        2000 + (x >> 54)
    })
    .take(JitterMeter::LAGS)
    .collect();
    for len in 1..=JitterMeter::LAGS {
        let cycle = |i: usize| noise[i % len];
        assert_eq!(measured((0..).map(cycle)), 0, "{len} adımlı döngü");
        assert_eq!(measured((0..).map(|i| cycle(i) + 5 * i as u64)), 0, "{len} adımlı döngü + eğim");
        assert_eq!(measured((0..).map(|i| cycle(i) + if i % 97 == 0 { i as u64 } else { 0 })), 0, "{len} adım, kesmeli");
    }
    // Değerlerin çoğu aynıysa aradaki sapmalar da sayılmaz.
    assert_eq!(measured((0..).map(|i| if i % 5 == 0 { noise[i % 61] } else { 1000 })), 0, "baskın değer");
}

#[test]
fn noisy_clock_earns_bounded_entropy() {
    // Gerçek bir ölçüme benzer: taban süre + küçük gürültü (kararlı LCG)
    let mut x = 1u64;
    let noise = std::iter::from_fn(|| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        Some(2000 + (x >> 58))
    });
    let bits = measured(noise);
    assert!((800..=10_000 / JitterMeter::SAMPLES_PER_BIT).contains(&bits), "{bits}");
}

/// TSC'si büyük adımlarla ilerleyen işlemci (AMD): süreler birkaç değere toplanır
/// ama hangisinin geleceği yine bilinmez. Eskiden hiç sayılmıyor, /dev/random
/// böyle makinede açılmıyordu. Adım büyüdükçe sayılan bit azalmalı.
#[test]
fn coarse_clock_still_earns_entropy() {
    let earned = |step: u64| {
        let mut x = 1u64;
        measured(std::iter::from_fn(move || {
            // Altı küçük gürültünün toplamı: çan biçimli, 500 ± 60 kadar
            let sum: u64 = (0..6)
                .map(|_| {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    x >> 58
                })
                .sum();
            Some((300 + sum) / step * step)
        }))
    };
    let bits: Vec<u32> = [1, 20, 40, 80].map(earned).to_vec();
    assert!(bits.iter().all(|&b| b >= 256), "{bits:?}");
    assert!(bits.windows(2).all(|w| w[0] > w[1]), "{bits:?}");
    // Neredeyse hep aynı değer: yetersiz
    assert_eq!(earned(400), 0);
}

/// Kesme biriktiricisi tersinir: farklı geçmişler aynı olaylarla birleşmez.
#[test]
fn fast_mix_keeps_history_distinct() {
    let mut states = HashSet::new();
    for first in 0..1000u64 {
        let mut s = [0u64; 4];
        fast_mix(&mut s, first, 0);
        for _ in 0..50 {
            fast_mix(&mut s, 0, 0);
        }
        states.insert(s);
    }
    assert_eq!(states.len(), 1000);
}
