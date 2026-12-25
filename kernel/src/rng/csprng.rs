//! Rastgele sayı üretecinin donanımdan bağımsız çekirdeği.
//!
//! - Çıktı: ChaCha20, "hızlı anahtar silme" ile. Her istek anahtar akışının
//!   ilk 32 baytını yeni anahtar yapar; eski anahtar durumdan silindiği için
//!   durum sonradan ele geçse bile önceki çıktılar ondan geri hesaplanamaz.
//! - Havuz: SHA-256 zinciri. Her katkı `havuz = H(havuz ‖ kaynak ‖ veri)` ile
//!   girer; saldırganın seçtiği veri de önceki içeriği götüremez.
//! - Tazeleme: yeni anahtar eski anahtarın *ve* havuzun özetidir: ikisinden
//!   biri bilinmiyorsa sonuç da bilinmez.
//! - Hazır olmadan önce: havuz 256 bite ulaşana dek çıktıya hiç yansımaz.
//!   O zamana kadarki istekler ayrı bir "erken" anahtardan karşılanır. Havuz
//!   parça parça yansısaydı, çıktıyı gören biri her adımda birkaç biti
//!   deneyerek durumu izler, toplam 256 bit de işe yaramazdı.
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
    /// kaynaklar (işlemci, disk) tek başına yetmez; saat ve kullanıcı hiç
    /// sayılmaz. Titreşim başka kaynak yoksa tek başına yetmelidir; işlemci ya da
    /// tohum varken kalan 128 biti tamamlar.
    const fn cap(self) -> u32 {
        match self {
            Source::Hardware | Source::SeedFile => READY_BITS / 2,
            Source::Jitter | Source::Interrupt => READY_BITS,
            Source::Clock | Source::User => 0,
        }
    }
}

/// Verilen tamponu siler (derleyici eleyemesin diye volatile). Yalnızca bu
/// kopyayı siler: ChaCha20/SHA-256 işlevlerinin yığında bıraktığı ara değerler
/// ve değer olarak geçirilen kopyalar kalabilir.
pub fn wipe(b: &mut [u8]) {
    for x in b {
        unsafe { core::ptr::write_volatile(x, 0) };
    }
}

pub struct Generator {
    /// Çıktı anahtarı (hazır olunca)
    key: [u8; 32],
    pool: [u8; 32],
    /// Hazır olmadan önceki istekler için; havuzdan bağımsız tohumlanır
    early: [u8; 32],
    credit: [u32; Source::COUNT],
    seeded: bool,
    ready: bool,
}

impl Generator {
    pub const fn new() -> Self {
        Generator {
            key: [0; 32],
            pool: [0; 32],
            early: [0; 32],
            credit: [0; Source::COUNT],
            seeded: false,
            ready: false,
        }
    }

    /// Verilen durumdaki hazır üreteç
    #[cfg(test)]
    pub fn with_state(key: [u8; 32], pool: [u8; 32]) -> Self {
        Generator { key, pool, seeded: true, ready: true, ..Self::new() }
    }

    #[cfg(test)]
    pub fn key(&self) -> [u8; 32] {
        self.key
    }

    /// Hazır olmadan önce kullanılacak anahtarı tohumlar. Aynı veri havuza da
    /// verilmemeli: erken çıktılardan bulunabilir, entropisi harcanmış sayılır.
    pub fn seed_early(&mut self, data: &[u8]) {
        let mut h = Sha256::new();
        h.update(b"larp-rng erken");
        h.update(&self.early);
        h.update(data);
        self.early = h.finalize();
        self.seeded = true;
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

    fn derive(&self, label: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(label);
        h.update(&self.key);
        h.update(&self.pool);
        h.finalize()
    }

    /// Anahtarı havuzla tazeler. Havuz da ilerler: aynı içerik iki kez
    /// kullanılmaz. Hazır olmaya yetecek entropi birikmediyse hiçbir şey yapmaz
    /// (havuz birikmeyi sürdürür). Üretecin hazır olup olmadığını döner.
    pub fn reseed(&mut self) -> bool {
        self.ready |= self.credit_bits() >= READY_BITS;
        if self.ready {
            let (key, pool) = (self.derive(b"larp-rng yeni anahtar"), self.derive(b"larp-rng yeni havuz"));
            self.key = key;
            self.pool = pool;
            self.seeded = true;
            wipe(&mut self.early);
        }
        self.ready
    }

    /// Diskte saklanacak tohum. Hazır olunmasa da havuzdaki her şeyi (varsa
    /// önceki tohumu) taşır; erken anahtardan üretilseydi bu kaybolurdu.
    pub fn saved_seed(&mut self) -> [u8; 32] {
        let (seed, pool) = (self.derive(b"larp-rng saklanan tohum"), self.derive(b"larp-rng tohum sonrasi havuz"));
        self.pool = pool;
        seed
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
        let key = if self.ready { &mut self.key } else { &mut self.early };
        let mut b = chacha20_block(key, 0, &[0; 12]);
        let mut out = [0u8; 32];
        key.copy_from_slice(&b[..32]);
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

/// Hep aynı komut sayısıyla yapılan bir işin ölçülen sürelerinde ne kadar
/// titreşim olduğunu kabaca sayar. Komut sayısı veriye bağlı kod ölçülmemelidir:
/// süresi, saat hiç titreşmese de gürültü gibi görünür.
///
/// Her ölçümü bir dizi basit kural önceden kestirmeye çalışır: `k` ölçüm önceki
/// değer (`k` ≤ `LAGS`), aynı şey sabit eğimle, üçüncü dereceye kadar düzgün
/// değişim ve bloğun en sık değeri. Bloğun en başarılı kuralının *yanıldığı* her
/// sekiz ölçüme bir bit yazılır. Böylece birkaç değere toplanan süreler de hakkı
/// kadar sayılır: TSC'si onlarca birimlik adımlarla ilerleyen (AMD) işlemcide
/// değerlerin rastlantıyla yinelenmesi kestirilebilirlik değildir.
///
/// Bu bir ölçüm değil, sezgisel bir alt tahmindir. Yakalayamadıkları: `LAGS`'tan
/// uzun döngüler ve gürültüye benzeyen ama kestirilebilir (ör. öykünücünün
/// ürettiği) diziler. Bu yüzden pay düşük tutulur ve varsa başka kaynaklar da
/// istenir.
pub struct JitterMeter {
    /// Son süre ve onun 1., 2., 3. farkları
    diffs: [u64; 4],
    /// Bloktaki süreler; önceki bloğun sonu geçmiş olarak durur
    block: [u64; Self::LAGS + 1 + Self::BLOCK],
    /// `k + 1` ölçüm öncesine bakan kuralların bu bloktaki isabetleri: aynı
    /// değer, aynı artış
    lag_hits: [[u32; 2]; Self::LAGS],
    /// 1., 2., 3. farkın değişmediğini varsayan kuralların isabetleri
    diff_hits: [u32; 3],
    n: usize,
    bits: u32,
}

impl Default for JitterMeter {
    fn default() -> Self {
        JitterMeter {
            diffs: [0; 4],
            block: [0; Self::LAGS + 1 + Self::BLOCK],
            lag_hits: [[0; 2]; Self::LAGS],
            diff_hits: [0; 3],
            n: 0,
            bits: 0,
        }
    }
}

impl JitterMeter {
    /// Bir bit için kestirilememesi gereken ölçüm (tahmin bilerek düşük tutulur).
    pub const SAMPLES_PER_BIT: u32 = 8;
    /// Aranan en uzun döngü
    pub const LAGS: usize = 64;
    /// Karar bir blok ölçüm için topluca verilir.
    const BLOCK: usize = 256;
    /// Blok başlamadan önceki ölçümler (artış için bir fazlası gerekir)
    const PAST: usize = Self::LAGS + 1;

    /// `d`: işin bu kez sürdüğü zaman
    pub fn sample(&mut self, d: u64) {
        let prev = self.diffs;
        let mut x = d;
        for (d, p) in self.diffs.iter_mut().zip(prev) {
            *d = x;
            x = x.wrapping_sub(p);
        }
        for (h, (d, p)) in self.diff_hits.iter_mut().zip(self.diffs.iter().zip(prev).skip(1)) {
            *h += (*d == p) as u32;
        }
        let at = Self::PAST + self.n % Self::BLOCK;
        self.block[at] = d;
        for (k, h) in self.lag_hits.iter_mut().enumerate() {
            let (old, older) = (self.block[at - k - 1], self.block[at - k - 2]);
            h[0] += (old == d) as u32;
            h[1] += (old.wrapping_sub(older) == self.diffs[1]) as u32;
        }
        self.n += 1;
        if self.n % Self::BLOCK == 0 {
            self.finish_block();
        }
    }

    fn finish_block(&mut self) {
        let mut sorted = [0u64; Self::BLOCK];
        sorted.copy_from_slice(&self.block[Self::PAST..]);
        sorted.sort_unstable();
        let common = sorted.chunk_by(|a, b| a == b).map(|run| run.len() as u32).max().unwrap_or(0);
        let best = self.lag_hits.iter().flatten().chain(&self.diff_hits).fold(common, |a, &b| a.max(b));
        // Dörtte üçünü bir kural biliyorsa kalanı da (kesme gibi) seyrek bozulmadır:
        // blok hiç sayılmaz. İlk bloğun geçmişi yoktur, yalnızca geçmiş olur.
        if self.n > Self::BLOCK && best <= Self::BLOCK as u32 * 3 / 4 {
            self.bits += (Self::BLOCK as u32 - best) / Self::SAMPLES_PER_BIT;
        }
        self.block.copy_within(Self::BLOCK.., 0);
        self.lag_hits = [[0; 2]; Self::LAGS];
        self.diff_hits = [0; 3];
    }

    pub fn bits(&self) -> u32 {
        self.bits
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
