//! Kriptografik rastgele sayı üreteci: /dev/random ve çekirdek içi kullanım.
//!
//! Üretecin kendisi [`csprng`] içinde; burası onu donanıma bağlar:
//!
//! - İşlemcinin RDSEED/RDRAND'ı, bellek+hesap süresinin TSC'deki titreşimi,
//!   tarih, bütün kesmelerin geliş anları ve kalıcı kökte saklanan tohum
//!   havuza özetle katılır. Hiçbirine tek başına güvenilmez: biri bozuk ya da
//!   saldırganın elinde olsa da sonuç geri kalanlar kadar iyidir.
//! - Çekirdek içi üretim (`fill_bytes`, `random_u64`) hiç beklemez ve kesme
//!   bağlamından çağrılabilir; kilit üretimde tek bir ChaCha20 bloğu, katkı ve
//!   tazelemede birkaç SHA-256 bloğu boyunca tutulur. Üreteç hazır değilken
//!   havuzdan ayrı, zayıf olabilen erken anahtar kullanılır. /dev/random ise
//!   hazır olana dek bekler (`wait_ready`).
//! - "rastgele" görevi havuzu ve anahtarı düzenli olarak tazeler.

#[path = "../../../userspace/liblarp/src/crypto/chacha20poly1305.rs"]
mod chacha20poly1305;
mod csprng;
#[path = "../../../userspace/liblarp/src/crypto/sha2.rs"]
mod sha2;

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use larp_abi::errno::*;
use log::{debug, info, warn};

use crate::arch::{cpu, interrupts::vector, rdtsc};
use crate::fs::{FileType, Inode, KResult};
use crate::smp::{self, MAX_CPUS};
use crate::sync::{IrqMutex, WaitQueue};
use csprng::{Generator, JitterMeter, Source};
use sha2::{Sha256, sha256};

static GENERATOR: IrqMutex<Generator> = IrqMutex::new(Generator::new());
static READY: AtomicBool = AtomicBool::new(false);
static READY_WAIT: WaitQueue = WaitQueue::new();

// ───────────────────────────── Üretim ─────────────────────────────

/// `out`'u rastgele baytlarla doldurur. Gizli anahtar üretecek kod önce
/// `ready` olduğunu denetlemeli ya da `wait_ready` ile beklemelidir.
pub fn fill_bytes(out: &mut [u8]) {
    csprng::fill(|| GENERATOR.lock().next(), out);
}

pub fn random_u64() -> u64 {
    let mut b = [0u8; 8];
    fill_bytes(&mut b);
    u64::from_le_bytes(b)
}

pub fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// Üretecin yeterli entropi toplamasını bekler. Pratikte açılıştaki toplama
/// yeter; işlemci üreteci, saklanan tohumu ve titreşen saati olmayan makinede
/// kesmelerden birikmesi beklenir.
pub fn wait_ready(nonblock: bool) -> KResult<()> {
    if ready() {
        Ok(())
    } else if nonblock {
        Err(EAGAIN)
    } else if READY_WAIT.wait_until(ready) {
        Ok(())
    } else {
        Err(EINTR)
    }
}

pub fn ready_queue() -> &'static WaitQueue {
    &READY_WAIT
}

/// /dev/random'a yazılan veri: havuza katılır ama entropi sayılmaz.
pub fn add_user_data(data: &[u8]) {
    // Uzun veri kilit dışında özetlenir.
    let d = sha256(data);
    GENERATOR.lock().mix(Source::User, &d, 0);
}

// ───────────────────────────── Kaynaklar ─────────────────────────────

fn rdrand() -> Option<u64> {
    // Intel'in önerisi: en çok 10 deneme.
    for _ in 0..10 {
        let (v, ok): (u64, u8);
        unsafe { core::arch::asm!("rdrand {}", "setc {}", out(reg) v, out(reg_byte) ok, options(nomem, nostack)) };
        if ok != 0 {
            return Some(v);
        }
    }
    None
}

fn rdseed() -> Option<u64> {
    // Kaynağı RDRAND'dan yavaş dolar; başarısızlık olağandır.
    for _ in 0..100 {
        let (v, ok): (u64, u8);
        unsafe { core::arch::asm!("rdseed {}", "setc {}", out(reg) v, out(reg_byte) ok, options(nomem, nostack)) };
        if ok != 0 {
            return Some(v);
        }
        core::hint::spin_loop();
    }
    None
}

/// Dört sözcük okur: (baytlar, okunan sözcük sayısı, sağlam görünüyor mu)
fn read_words(get: fn() -> Option<u64>) -> ([u8; 32], usize, bool) {
    let mut raw = [0u64; 4];
    let mut n = 0;
    for _ in 0..raw.len() {
        if let Some(w) = get() {
            raw[n] = w;
            n += 1;
        }
    }
    let mut b = [0u8; 32];
    for (d, w) in b.chunks_exact_mut(8).zip(raw) {
        d.copy_from_slice(&w.to_le_bytes());
    }
    (b, n, n == raw.len() && csprng::words_ok(&raw))
}

/// İşlemcinin üreteçlerini havuza katar. Şüpheli çıktı da katılır (zararı
/// olmaz) ama entropi sayılmaz. Çalışan kaynakların adını döner.
fn add_hardware() -> &'static str {
    static WARNED: AtomicBool = AtomicBool::new(false);
    let f = cpu::features();
    let read = |name: &str, present: bool, get: fn() -> Option<u64>| {
        if !present {
            return false;
        }
        let (mut b, n, ok) = read_words(get);
        GENERATOR.lock().mix(Source::Hardware, &b, if ok { 128 } else { 0 });
        csprng::wipe(&mut b);
        // Eksik sözcük geçici olabilir; dolu ama kusurlu çıktı donanım hatasıdır.
        if !ok && n == 4 && !WARNED.swap(true, Ordering::Relaxed) {
            warn!("İşlemcinin {name} çıktısı bozuk; güvenilmeyecek");
        }
        ok
    };
    match (read("RDSEED", f.rdseed, rdseed), read("RDRAND", f.rdrand, rdrand)) {
        (true, true) => "RDSEED, RDRAND",
        (true, false) => "RDSEED",
        (false, true) => "RDRAND",
        (false, false) => "işlemci üreteci yok",
    }
}

/// Belleğe ve hesaba bağlı bir işin süresini tekrar tekrar ölçer; önbellek,
/// kesme ve saat alanları arasındaki oynamalar TSC'ye yansır. `bits` iyi
/// ölçümle dolunca ya da deneme sınırında durur; ölçümlerin özetini ve sayılan
/// biti döner (sayımın sınırları: `JitterMeter`).
fn measure_jitter(bits: u32) -> ([u8; 32], u32) {
    const WORDS: usize = 4096;
    let mut mem: Vec<u64> = Vec::new();
    // Düzenli tazeleme bellek tükenmişken paniğe yol açmasın.
    if mem.try_reserve_exact(WORDS).is_err() {
        return ([0; 32], 0);
    }
    mem.resize(WORDS, 0);
    let mut meter = JitterMeter::default();
    let mut h = Sha256::new();
    let mut at = 0usize;
    for _ in 0..bits * JitterMeter::SAMPLES_PER_BIT * 8 {
        // Ölçülen bölümde komut sayısı sabittir (adresler değişir, dallanma yok);
        // `meter`'in kendisi veriye bağlı dallandığından dışarıda kalır.
        let t = rdtsc();
        for i in 0..32 {
            at = (at + 509 + (t as usize >> (i % 8) & 63)) % WORDS;
            mem[at] = mem[at].rotate_left(7) ^ t;
        }
        // Tam bir SHA-256 bloğu: her turun işi aynı kalsın.
        let mut b = [0u8; 64];
        b[..8].copy_from_slice(&t.to_le_bytes());
        b[8..16].copy_from_slice(&mem[at].to_le_bytes());
        h.update(&b);
        meter.sample(rdtsc().wrapping_sub(t));
        if meter.bits() >= bits {
            break;
        }
    }
    (h.finalize(), meter.bits().min(bits))
}

fn add_jitter(bits: u32) -> u32 {
    let (d, got) = measure_jitter(bits);
    GENERATOR.lock().mix(Source::Jitter, &d, got);
    got
}

/// Hazır olmadan önceki isteklerin anahtarını tohumlar. Ölçümler havuza
/// girenlerden ayrıdır: erken çıktılar havuz hakkında bir şey söylemesin.
fn seed_early() {
    let f = cpu::features();
    let mut h = Sha256::new();
    if f.rdseed {
        h.update(&read_words(rdseed).0);
    }
    if f.rdrand {
        h.update(&read_words(rdrand).0);
    }
    h.update(&measure_jitter(64).0);
    h.update(&crate::time::now_unix_ns().to_le_bytes());
    h.update(&rdtsc().to_le_bytes());
    GENERATOR.lock().seed_early(&h.finalize());
}

fn add_clock() {
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&crate::time::now_unix_ns().to_le_bytes());
    b[8..].copy_from_slice(&rdtsc().to_le_bytes());
    GENERATOR.lock().mix(Source::Clock, &b, 0);
}

/// İşlemci başına kesme biriktiricisi. Yalnızca sahibi yazar (kesmeler
/// kapalıyken), başkaları okuyabilir; bu yüzden kilitsizdir.
#[repr(align(64))]
struct IrqPool {
    s: [AtomicU64; 4],
    /// Aygıt kesmesi sayısı (zamanlayıcı ve işlemciler arası kesmeler hariç)
    events: AtomicU32,
}

static IRQ_POOLS: [IrqPool; MAX_CPUS] =
    [const { IrqPool { s: [const { AtomicU64::new(0) }; 4], events: AtomicU32::new(0) } }; MAX_CPUS];

/// Her donanım kesmesinin başında çağrılır: geliş anını biriktirir.
#[inline]
pub fn on_interrupt(v: u8, rip: u64) {
    let i = if smp::percpu_ready() { smp::percpu().index } else { 0 };
    let p = &IRQ_POOLS[i];
    let mut s: [u64; 4] = core::array::from_fn(|k| p.s[k].load(Ordering::Relaxed));
    csprng::fast_mix(&mut s, rdtsc(), rip.rotate_left(16) ^ v as u64);
    for (a, x) in p.s.iter().zip(s) {
        a.store(x, Ordering::Relaxed);
    }
    if v != vector::TIMER && v < vector::IPI_RESCHEDULE {
        p.events.store(p.events.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
    }
}

/// Biriken kesme anlarını havuza katar. Ağdan gelen kesmelerin zamanını
/// saldırgan da kestirebilir: 64 kesmeye bir bit yazılır.
fn add_interrupts() {
    static COUNTED: AtomicU64 = AtomicU64::new(0);
    let mut h = Sha256::new();
    let mut total = 0u64;
    for p in &IRQ_POOLS[..smp::cpu_count().clamp(1, MAX_CPUS)] {
        for w in &p.s {
            h.update(&w.load(Ordering::Relaxed).to_le_bytes());
        }
        total += p.events.load(Ordering::Relaxed) as u64;
    }
    let units = total / 64;
    let fresh = units.saturating_sub(COUNTED.fetch_max(units, Ordering::Relaxed));
    GENERATOR.lock().mix(Source::Interrupt, &h.finalize(), fresh.min(256) as u32);
}

/// Anahtarı havuzdan tazeler (yeterli entropi varsa); üreteç bununla hazır
/// olduysa bekleyenleri uyandırır.
fn reseed() {
    let ok = GENERATOR.lock().reseed();
    if ok && !READY.swap(true, Ordering::AcqRel) {
        READY_WAIT.wake_all();
    }
}

/// Bütün kaynaklardan taze veri toplayıp anahtarı yeniler (görev bağlamında).
fn refresh(jitter_bits: u32) -> (&'static str, u32) {
    let hw = add_hardware();
    add_clock();
    add_interrupts();
    let jitter = add_jitter(jitter_bits);
    reseed();
    (hw, jitter)
}

/// Açılışta, rastgele sayı isteyen ilk koddan önce çağrılır (saat ve görevler
/// kurulmuş, kesmeler açık olmalı).
pub fn init() {
    let t0 = crate::time::uptime_ms();
    seed_early();
    let (hw, jitter) = refresh(csprng::READY_BITS);
    info!("Rastgele     : ChaCha20; {hw}; saat titreşimi {jitter} bit, {} ms", crate::time::uptime_ms() - t0);
    if !ready() {
        warn!("Rastgele üreteç henüz hazır değil: yeterli entropi toplanamadı");
    }
    crate::task::spawn("rastgele", || {
        // Açılışta kesmeler yeni birikirken sık, sonra dakikada bir.
        let mut wait = 1000;
        loop {
            let was_ready = ready();
            crate::task::sleep_ms(if was_ready { wait } else { 1000 });
            // Saati titreşmeyen makinede ölçüm hep deneme sınırına dayanır: kısa tut.
            refresh(if was_ready { csprng::READY_BITS / 2 } else { 32 });
            if was_ready {
                wait = (wait * 2).min(60_000);
            } else if ready() {
                info!("Rastgele üreteç hazır");
            }
        }
    });
}

// ───────────────────────────── Saklanan tohum ─────────────────────────────

/// Kalıcı kökte `/etc` altındaki tohum dosyası (`kur` da yazar): 32 bayt tohum
/// ve bir bayt işaret.
const SEED_NAME: &str = "rastgele-tohum";
const SEED_LEN: usize = 32;
/// İşaret: tohum hazır (yeterli entropili) bir üreteçten çıktı. Başka her değer
/// tohumun katılacağı ama entropi sayılmayacağı anlamına gelir.
const SEED_TRUSTED: u8 = 1;

/// Yalnızca kökün okuyabildiği düz dosya mı?
fn is_private(node: &Arc<dyn Inode>) -> bool {
    let st = node.stat();
    node.kind() == FileType::File && st.uid == 0 && st.mode & 0o077 == 0
}

/// Tohumu okur; ikinci değer entropi sayılıp sayılamayacağıdır.
fn read_seed(root: &Arc<dyn Inode>) -> Option<([u8; SEED_LEN], bool)> {
    let node = root.lookup("etc").ok()?.lookup(SEED_NAME).ok()?;
    if node.kind() != FileType::File {
        return None;
    }
    let mut b = [0u8; SEED_LEN + 1];
    let n = node.read_at(0, &mut b, false).ok()?;
    let mut seed = [0u8; SEED_LEN];
    seed.copy_from_slice(&b[..SEED_LEN]);
    csprng::wipe(&mut b[..SEED_LEN]);
    // Başkasının okuyabildiği ya da yarım yazılmış tohum gizli sayılmaz.
    let trusted = is_private(&node) && n == b.len() && b[SEED_LEN] == SEED_TRUSTED && seed != [0; SEED_LEN];
    Some((seed, trusted))
}

/// Yeni bir tohum üretip eskisinin üzerine yazar. Yalnızca aygıt yazmayı ve
/// boşaltmayı onayladıysa başarılıdır.
fn write_seed(root: &Arc<dyn Inode>) -> KResult<()> {
    let etc = root.lookup("etc")?;
    let node = match etc.lookup(SEED_NAME) {
        Ok(n) if is_private(&n) => n,
        // İzinleri gevşek dosya daraltılmaz, yenisiyle değiştirilir: önceden
        // açmış olan eski dosyada kalır.
        Ok(_) => {
            etc.unlink(SEED_NAME)?;
            etc.create_private(SEED_NAME)?
        }
        Err(ENOENT) => etc.create_private(SEED_NAME)?,
        Err(e) => return Err(e),
    };
    if node.stat().uid != 0 {
        node.set_attr(None, Some(0), Some(0))?;
    }
    let mut b = [0u8; SEED_LEN + 1];
    let mut seed = GENERATOR.lock().saved_seed();
    b[..SEED_LEN].copy_from_slice(&seed);
    b[SEED_LEN] = if ready() { SEED_TRUSTED } else { 0 };
    // Yerinde yazılır: eski tohum boş bloklarda kalmaz, kesinti dosyayı boş bırakmaz.
    let r = node.write_at(0, &b);
    csprng::wipe(&mut seed);
    csprng::wipe(&mut b);
    if r? != b.len() {
        return Err(EIO);
    }
    if node.stat().size != b.len() as u64 {
        node.truncate(b.len() as u64)?;
    }
    node.sync()
}

/// Kalıcı kök bağlanınca: saklanan tohumu katar ve dosyayı hemen yenisiyle
/// değiştirir. Değiştirilemeyen tohum bir sonraki açılışta yinelenebilir;
/// bu yüzden ancak yenisi diske indikten sonra entropi sayılır.
pub fn load_seed(root: &Arc<dyn Inode>) {
    let mut trusted = false;
    if let Some((mut seed, t)) = read_seed(root) {
        GENERATOR.lock().mix(Source::SeedFile, &seed, 0);
        csprng::wipe(&mut seed);
        trusted = t;
    }
    match write_seed(root) {
        Ok(()) if trusted => {
            GENERATOR.lock().add_credit(Source::SeedFile, 128);
            debug!("Saklanan rastgele tohum yüklendi ve yenilendi");
        }
        Ok(()) => debug!("Rastgele tohum yazıldı (önceki yok ya da entropi sayılmadı)"),
        Err(e) => warn!("Rastgele tohum yazılamadı: {}", larp_abi::errno::describe(e)),
    }
    reseed();
}

/// Temiz kapanışta: oturum boyunca biriken entropiyi sonraki açılışa taşır.
pub fn save_seed(root: &Arc<dyn Inode>) {
    refresh(csprng::READY_BITS / 2);
    if let Err(e) = write_seed(root) {
        warn!("Rastgele tohum yazılamadı: {}", larp_abi::errno::describe(e));
    }
}
