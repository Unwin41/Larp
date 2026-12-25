//! Rastgele sayı üretecinin donanımdan bağımsız çekirdeği.
//!
//! - Çıktı: ChaCha20, "hızlı anahtar silme" ile. Her istek anahtar akışının
//!   ilk 32 baytını yeni anahtar yapar; eski anahtar kalmadığından, durum
//!   sonradan ele geçse bile önceki çıktılar geri hesaplanamaz.
//! - Havuz: SHA-256 zinciri. Her katkı `havuz = H(havuz ‖ kaynak ‖ veri)` ile
//!   girer; saldırganın seçtiği veri de önceki içeriği götüremez.
//! - Tazeleme: yeni anahtar eski anahtarın *ve* havuzun özetidir: ikisinden
//!   biri bilinmiyorsa sonuç da bilinmez.
//!
//! Kilit, kesme ve aygıtlarla ilgili her şey `rng/mod.rs`'dedir; bu dosya
//! `tools/hosttest` içinde olduğu gibi derlenip sınanır.

use super::chacha20poly1305::chacha20_block;
use super::sha2::Sha256;

/// Üretecin "hazır" sayılması için gereken tahmini entropi (bit).
pub const READY_BITS: u32 = 256;
/// Tek istekte üretilen en çok bayt; daha uzunları parçalanır (her parça ayrı anahtar).
pub const MAX_REQUEST: usize = 4096;

/// Entropi kaynağı
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Source {
    /// RDSEED/RDRAND
    Hardware,
    /// Bellek ve hesap süresindeki titreşim (TSC)
    Jitter,
    /// Kesmelerin geliş anı
    Interrupt,
    /// Önceki oturumdan saklanan tohum
    SeedFile,
    /// Tarih, açılış sayacı: makineleri ayırır, gizli değildir
    Clock,
    /// /dev/random'a yazılanlar
    User,
}

impl Source {
    const COUNT: usize = 6;

    /// Kaynağa hazır olma hesabında en çok bu kadar bit yazılır. İçi görülemeyen
    /// kaynaklar (işlemci, disk) tek başına yetmez; saat ve kullanıcı hiç sayılmaz.
    const fn cap(self) -> u32 {
        match self {
            Source::Hardware | Source::SeedFile => READY_BITS / 2,
            Source::Jitter | Source::Interrupt => READY_BITS,
            Source::Clock | Source::User => 0,
        }
    }
}

/// Gizli baytları siler (derleyici eleyemesin diye volatile).
pub fn wipe(b: &mut [u8]) {
    for x in b {
        unsafe { core::ptr::write_volatile(x, 0) };
    }
}

pub struct Generator {
    key: [u8; 32],
    pool: [u8; 32],
    credit: [u32; Source::COUNT],
    seeded: bool,
    ready: bool,
}

impl Generator {
    pub const fn new() -> Self {
        Generator { key: [0; 32], pool: [0; 32], credit: [0; Source::COUNT], seeded: false, ready: false }
    }

    #[cfg(test)]
    pub fn with_state(key: [u8; 32], pool: [u8; 32]) -> Self {
        Generator { key, pool, seeded: true, ..Self::new() }
    }

    #[cfg(test)]
    pub fn key(&self) -> [u8; 32] {
        self.key
    }

    /// Veriyi havuza katar; çıktıya bir sonraki `reseed` ile yansır. `bits`:
    /// verideki tahmini entropi (kaynağın tavanıyla sınırlanır).
    pub fn mix(&mut self, src: Source, data: &[u8], bits: u32) {
        let mut h = Sha256::new();
        h.update(b"larp-rng havuz");
        h.update(&self.pool);
        h.update(&[src as u8]);
        h.update(&(data.len() as u64).to_le_bytes());
        h.update(data);
        self.pool = h.finalize();
        self.add_credit(src, bits);
    }

    /// Daha önce katılmış veri için entropi yazar.
    pub fn add_credit(&mut self, src: Source, bits: u32) {
        let c = &mut self.credit[src as usize];
        *c = c.saturating_add(bits).min(src.cap());
    }

    /// Anahtarı havuzla tazeler. Havuz da ilerler: aynı içerik iki kez kullanılmaz.
    pub fn reseed(&mut self) {
        let derive = |label: &[u8]| {
            let mut h = Sha256::new();
            h.update(label);
            h.update(&self.key);
            h.update(&self.pool);
            h.finalize()
        };
        let (key, pool) = (derive(b"larp-rng yeni anahtar"), derive(b"larp-rng yeni havuz"));
        self.key = key;
        self.pool = pool;
        self.seeded = true;
        self.ready |= self.credit_bits() >= READY_BITS;
    }

    pub fn credit_bits(&self) -> u32 {
        self.credit.iter().sum()
    }

    /// Yeterince entropi toplandı mı? Bir kez hazır olan üreteç hazır kalır.
    pub fn ready(&self) -> bool {
        self.ready
    }

    /// Tek kullanımlık 32 bayt üretir ve anahtarı değiştirir. Kilit altında
    /// yalnızca bu çağrılır; istenen uzunluğa `expand` kilitsiz genişletir.
    pub fn next(&mut self) -> [u8; 32] {
        // Tohumlanmamış üretecin çıktısı sabittir: sessizce vermektense dur.
        assert!(self.seeded, "rastgele üreteç tohumlanmadan kullanıldı");
        let mut b = chacha20_block(&self.key, 0, &[0; 12]);
        let mut out = [0u8; 32];
        self.key.copy_from_slice(&b[..32]);
        out.copy_from_slice(&b[32..]);
        wipe(&mut b);
        out
    }
}

/// `next` çıktısını `out`'a yayar: 32 bayta kadar olduğu gibi, fazlası için
/// ChaCha20 anahtarı olarak.
fn expand(mut seed: [u8; 32], out: &mut [u8]) {
    if out.len() <= 32 {
        out.copy_from_slice(&seed[..out.len()]);
    } else {
        for (i, chunk) in out.chunks_mut(64).enumerate() {
            let mut b = chacha20_block(&seed, i as u32, &[0; 12]);
            chunk.copy_from_slice(&b[..chunk.len()]);
            wipe(&mut b);
        }
    }
    wipe(&mut seed);
}

/// `out`'u doldurur; `next` her parça için bir kez çağrılır (kilidi o alır).
pub fn fill(mut next: impl FnMut() -> [u8; 32], out: &mut [u8]) {
    for part in out.chunks_mut(MAX_REQUEST) {
        expand(next(), part);
    }
}

/// İşlemcinin verdiği sözcükler rastgeleye benziyor mu? Bozuk üreteçlerin
/// bilinen hâlleri: hep aynı değer, hep 0 ya da hep 1 bitleri (başarı
/// bildirerek!). Sağlam kaynağı yanlışlıkla eleme olasılığı ~2^-60.
pub fn words_ok(w: &[u64]) -> bool {
    !w.is_empty() && w.iter().enumerate().all(|(i, &x)| x != 0 && x != u64::MAX && !w[..i].contains(&x))
}

/// Zaman ölçümlerinden hangilerinin titreşim taşıdığını sayar. Sabit, düzgün
/// artan ya da kısa döngüyle (≤ 4) yinelenen aralıklar sayılmaz.
#[derive(Default)]
pub struct JitterMeter {
    last: u64,
    recent: [u64; 4],
    last_step: u64,
    n: u32,
    good: u32,
}

impl JitterMeter {
    /// Bir bit için gereken iyi ölçüm (tahmin bilerek düşük tutulur).
    pub const SAMPLES_PER_BIT: u32 = 8;

    pub fn sample(&mut self, t: u64) {
        let d = t.wrapping_sub(self.last);
        let step = d.wrapping_sub(self.recent[self.n as usize % 4]);
        // İlk ölçümler karşılaştırılacak geçmişi doldurur.
        if self.n > 5 && d != 0 && !self.recent.contains(&d) && step != self.last_step {
            self.good += 1;
        }
        self.last = t;
        self.last_step = step;
        self.n = self.n.wrapping_add(1);
        self.recent[self.n as usize % 4] = d;
    }

    pub fn bits(&self) -> u32 {
        self.good / Self::SAMPLES_PER_BIT
    }
}

/// Kesme anlarını biriktiren küçük karıştırıcı (bir SipHash turu). Tur tersinir
/// olduğundan eski içerik kaybolmaz; kriptografik iş havuza katılırken yapılır.
pub fn fast_mix(s: &mut [u64; 4], a: u64, b: u64) {
    for m in [a, b] {
        s[3] ^= m;
        s[0] = s[0].wrapping_add(s[1]);
        s[1] = s[1].rotate_left(13) ^ s[0];
        s[0] = s[0].rotate_left(32);
        s[2] = s[2].wrapping_add(s[3]);
        s[3] = s[3].rotate_left(16) ^ s[2];
        s[0] = s[0].wrapping_add(s[3]);
        s[3] = s[3].rotate_left(21) ^ s[0];
        s[2] = s[2].wrapping_add(s[1]);
        s[1] = s[1].rotate_left(17) ^ s[2];
        s[2] = s[2].rotate_left(32);
        s[0] ^= m;
    }
}
