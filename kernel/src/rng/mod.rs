//! Kriptografik rastgele sayı üreteci: /dev/random ve çekirdek içi kullanım.
//!
//! Üretecin kendisi [`csprng`] içinde; burası onu donanıma bağlar:
//!
//! - İşlemcinin RDSEED/RDRAND'ı, bellek+hesap süresinin TSC'deki titreşimi,
//!   tarih, bütün kesmelerin geliş anları ve kalıcı kökte saklanan tohum
//!   havuza özetle katılır. Hiçbirine tek başına güvenilmez: biri bozuk ya da
//!   saldırganın elinde olsa da sonuç geri kalanlar kadar iyidir.
//! - Çekirdek içi üretim (`fill_bytes`, `random_u64`) hiç beklemez ve kesme
//!   bağlamından çağrılabilir; kilit tek bir ChaCha20 bloğu boyunca tutulur.
//!   /dev/random ise üreteç hazır olana dek bekler (`wait_ready`).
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

/// `out`'u rastgele baytlarla doldurur.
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
/// yeter; yalnızca RDRAND'ı olmayan ve saati titreşmeyen makinede bekletir.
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

/// İşlemcinin üreteçlerini havuza katar. Şüpheli çıktı da katılır (zararı
/// olmaz) ama entropi sayılmaz. Çalışan kaynakların adını döner.
fn add_hardware() -> &'static str {
    static WARNED: AtomicBool = AtomicBool::new(false);
    let f = cpu::features();
    let mut read = |name: &str, present: bool, get: fn() -> Option<u64>| {
        if !present {
            return false;
        }
        let words: [Option<u64>; 4] = core::array::from_fn(|_| get());
        let mut raw = [0u64; 4];
        let mut n = 0;
        for w in words.into_iter().flatten() {
            raw[n] = w;
            n += 1;
        }
        let ok = n == raw.len() && csprng::words_ok(&raw);
        let mut b = [0u8; 32];
        for (d, w) in b.chunks_exact_mut(8).zip(raw) {
            d.copy_from_slice(&w.to_le_bytes());
        }
        GENERATOR.lock().mix(Source::Hardware, &b, if ok { 128 } else { 0 });
        csprng::wipe(&mut b);
        // Eksik sözcük geçici olabilir; dolu ama kusurlu çıktı donanım hatasıdır.
        if !ok && n == raw.len() && !WARNED.swap(true, Ordering::Relaxed) {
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
/// ölçümle dolunca ya da deneme sınırında durur; sayılan biti döner.
fn add_jitter(bits: u32) -> u32 {
    const WORDS: usize = 4096;
    let mut mem: Vec<u64> = Vec::new();
    // Düzenli tazeleme bellek tükenmişken paniğe yol açmasın.
    if mem.try_reserve_exact(WORDS).is_err() {
        return 0;
    }
    mem.resize(WORDS, 0);
    let mut meter = JitterMeter::default();
    let mut h = Sha256::new();
    let mut at = 0usize;
    for _ in 0..bits * JitterMeter::SAMPLES_PER_BIT * 8 {
        let t = rdtsc();
        meter.sample(t);
        if meter.bits() >= bits {
            break;
        }
        for i in 0..32 {
            at = (at + 509 + (t as usize >> (i % 8) & 63)) % WORDS;
            mem[at] = mem[at].rotate_left(7) ^ t;
        }
        // Tam bir SHA-256 bloğu: her turun işi aynı kalsın.
        let mut b = [0u8; 64];
        b[..8].copy_from_slice(&t.to_le_bytes());
        b[8..16].copy_from_slice(&mem[at].to_le_bytes());
        h.update(&b);
    }
    let got = meter.bits().min(bits);
    GENERATOR.lock().mix(Source::Jitter, &h.finalize(), got);
    got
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

/// Anahtarı havuzdan tazeler; üreteç bununla hazır olduysa bekleyenleri uyandırır.
fn reseed() {
    let ok = {
        let mut g = GENERATOR.lock();
        g.reseed();
        g.ready()
    };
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
            crate::task::sleep_ms(if was_ready { wait } else { 100 });
            refresh(csprng::READY_BITS / 2);
            if was_ready {
                wait = (wait * 2).min(60_000);
            } else if ready() {
                info!("Rastgele üreteç hazır");
            }
        }
    });
}

// ───────────────────────────── Saklanan tohum ─────────────────────────────

/// Kalıcı kökte `/etc` altındaki tohum dosyası (`kur` da yazar)
const SEED_NAME: &str = "rastgele-tohum";
const SEED_LEN: usize = 32;

/// Tohumu okur; ikinci değer içeriğine güvenilip güvenilemeyeceğidir.
fn read_seed(root: &Arc<dyn Inode>) -> Option<([u8; SEED_LEN], bool)> {
    let node = root.lookup("etc").ok()?.lookup(SEED_NAME).ok()?;
    let st = node.stat();
    if node.kind() != FileType::File {
        return None;
    }
    let mut b = [0u8; SEED_LEN];
    let n = node.read_at(0, &mut b, false).ok()?;
    // Başkasının okuyabildiği ya da yarım yazılmış tohum gizli sayılmaz.
    let private = st.uid == 0 && st.mode & 0o077 == 0;
    Some((b, private && n == SEED_LEN && b != [0; SEED_LEN]))
}

/// Yeni bir tohum üretip eskisinin üzerine yazar ve diske indirir.
fn write_seed(root: &Arc<dyn Inode>) -> KResult<()> {
    let etc = root.lookup("etc")?;
    let node = match etc.lookup(SEED_NAME) {
        Ok(n) if n.kind() == FileType::File => n,
        Ok(_) => return Err(EINVAL),
        Err(ENOENT) => etc.create(SEED_NAME, FileType::File)?,
        Err(e) => return Err(e),
    };
    // İzinler içerikten önce: tohum hiçbir an başkasına açık olmasın.
    node.set_attr(Some(0o600), Some(0), Some(0))?;
    let mut seed = [0u8; SEED_LEN];
    fill_bytes(&mut seed);
    // Yerinde yazılır: eski tohum boş bloklarda kalmaz, kesinti dosyayı boş bırakmaz.
    let r = node.write_at(0, &seed);
    csprng::wipe(&mut seed);
    if r? != SEED_LEN {
        return Err(EIO);
    }
    if node.stat().size != SEED_LEN as u64 {
        node.truncate(SEED_LEN as u64)?;
    }
    crate::fs::sync_all();
    // ext2 sayfaları blok önbelleğinden sonra yazılır: aygıtı bir daha boşalt.
    crate::block::sync_all();
    Ok(())
}

/// Kalıcı kök bağlanınca: saklanan tohumu katar ve dosyayı hemen yenisiyle
/// değiştirir. Değiştirilemeyen tohum bir sonraki açılışta yinelenebilir;
/// bu yüzden ancak yenisi yazıldıktan sonra entropi sayılır.
pub fn load_seed(root: &Arc<dyn Inode>) {
    let old = read_seed(root);
    if let Some((mut b, _)) = old {
        GENERATOR.lock().mix(Source::SeedFile, &b, 0);
        csprng::wipe(&mut b);
        reseed();
    }
    match write_seed(root) {
        Ok(()) => {
            if let Some((_, true)) = old {
                GENERATOR.lock().add_credit(Source::SeedFile, 128);
                reseed();
                debug!("Saklanan rastgele tohum yüklendi ve yenilendi");
            }
        }
        Err(e) => warn!("Rastgele tohum yazılamadı: {}", larp_abi::errno::describe(e)),
    }
}

/// Temiz kapanışta: oturum boyunca biriken entropiyi sonraki açılışa taşır.
pub fn save_seed(root: &Arc<dyn Inode>) {
    refresh(csprng::READY_BITS / 2);
    if let Err(e) = write_seed(root) {
        warn!("Rastgele tohum yazılamadı: {}", larp_abi::errno::describe(e));
    }
}
