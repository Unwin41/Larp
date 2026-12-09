//! Intel High Definition Audio (HDA) ses sürücüsü.
//!
//! Denetleyici CORB/RIRB halkalarıyla codec'lere komut (verb) gönderir. Açılışta
//! her codec'in ses işlev grubunda (AFG) çıkış pinleri bulunur, her pinden bir
//! DAC'a giden yol (karıştırıcı/seçici üzerinden) kurulur ve yükselteçler
//! açılır. Çalma tek bir çıkış akışıyla yapılır: 48 kHz, 16 bit, stereo.
//!
//! Akış 64 KiB'lık döngüsel bir arabellekten (16 × 4 KiB BDL girdisi) okur.
//! `hda` görevi donanımın okuma konumunu (LPIB) izler, çalınmış bölgeyi sıfırlar
//! ve yazanları uyandırır. Böylece arabellekte "çalınacak veri dışında her yer
//! sessizlik"tir; birden çok süreç aynı anda yazarsa örnekler doymalı toplamayla
//! karışır (basit bir mikser). Kullanıcı alanı `/dev/dsp`'ye yazar.
//!
//! Kulaklık algılama: hem hoparlör hem de varlık algılamalı kulaklık pini
//! varsa `hda-jak` görevi kulaklık takılınca hoparlörü kapatır. HDMI/DP
//! pinleri sayısal dönüştürücüleri etkinleştirilerek ek çıkış olarak kurulur.
//! Codec dökümü /proc/codec'tedir (gerçek donanımdan geri bildirim için).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use larp_abi::errno::*;
use larp_abi::{Stat, ioctl};
use log::{debug, info, warn};

use crate::fs::{Inode, KResult, alloc_inode_number};
use crate::mm::{self, frame};
use crate::sync::{IrqMutex, WaitQueue};

// ─────────────────────────── Denetleyici yazmaçları ───────────────────────────

const GCAP: usize = 0x00;
const VMIN: usize = 0x02;
const VMAJ: usize = 0x03;
const GCTL: usize = 0x08;
const STATESTS: usize = 0x0E;
const INTCTL: usize = 0x20;
const CORBLBASE: usize = 0x40;
const CORBUBASE: usize = 0x44;
const CORBWP: usize = 0x48;
const CORBRP: usize = 0x4A;
const CORBCTL: usize = 0x4C;
const CORBSIZE: usize = 0x4E;
const RIRBLBASE: usize = 0x50;
const RIRBUBASE: usize = 0x54;
const RIRBWP: usize = 0x58;
const RINTCNT: usize = 0x5A;
const RIRBCTL: usize = 0x5C;
const RIRBSTS: usize = 0x5D;
const RIRBSIZE: usize = 0x5E;

// Akış tanımlayıcısı (SDn) içindeki konumlar
const SD_CTL: usize = 0x00;
const SD_STS: usize = 0x03;
const SD_LPIB: usize = 0x04;
const SD_CBL: usize = 0x08;
const SD_LVI: usize = 0x0C;
const SD_FMT: usize = 0x12;
const SD_BDPL: usize = 0x18;
const SD_BDPU: usize = 0x1C;

const SD_CTL_SRST: u8 = 1 << 0;
const SD_CTL_RUN: u8 = 1 << 1;

// ─────────────────────────────── Codec komutları ───────────────────────────────

const GET_PARAM: u32 = 0xF00;
const GET_CONN_LIST: u32 = 0xF02;
const GET_CONFIG_DEFAULT: u32 = 0xF1C;
const SET_CONN_SELECT: u32 = 0x701;
const SET_POWER_STATE: u32 = 0x705;
const SET_CHANNEL_STREAM: u32 = 0x706;
const SET_PIN_CTL: u32 = 0x707;
const SET_EAPD: u32 = 0x70C;
const SET_DIGI_CONVERT: u32 = 0x70D;
const SET_CVT_CHANNELS: u32 = 0x72D;
const GET_PIN_SENSE: u32 = 0xF09;
const GET_SUBSYSTEM: u32 = 0xF20;
const SET_FORMAT: u32 = 0x2; // 4 bit komut, 16 bit veri
const SET_AMP: u32 = 0x3; // 4 bit komut, 16 bit veri

const P_VENDOR: u32 = 0x00;
const P_NODE_COUNT: u32 = 0x04;
const P_FG_TYPE: u32 = 0x05;
const P_WIDGET_CAPS: u32 = 0x09;
const P_PIN_CAPS: u32 = 0x0C;
const P_IN_AMP: u32 = 0x0D;
const P_CONN_LEN: u32 = 0x0E;
const P_OUT_AMP: u32 = 0x12;

const W_OUTPUT: u32 = 0;
const W_MIXER: u32 = 2;
const W_SELECTOR: u32 = 3;
const W_PIN: u32 = 4;

/// Kulaklık algılama için izlenen pinler
struct Jacks {
    /// (codec, pin, normal pin denetimi)
    speakers: Vec<(u8, u8, u32)>,
    /// (codec, pin) — varlık algılamalı kulaklık pinleri
    headphones: Vec<(u8, u8)>,
    plugged: bool,
}

static JACKS: IrqMutex<Jacks> = IrqMutex::new(Jacks { speakers: Vec::new(), headphones: Vec::new(), plugged: false });
/// /proc/codec
static CODEC_DUMP: IrqMutex<String> = IrqMutex::new(String::new());

fn widget_type(kind: u32) -> &'static str {
    match kind {
        0 => "çıkış (DAC)",
        1 => "giriş (ADC)",
        2 => "karıştırıcı",
        3 => "seçici",
        4 => "pin",
        5 => "güç",
        6 => "ses düzeyi düğmesi",
        7 => "bip",
        0xF => "üreticiye özel",
        _ => "?",
    }
}

fn pin_device(dev: u32) -> &'static str {
    match dev {
        0 => "hat çıkışı",
        1 => "hoparlör",
        2 => "kulaklık",
        3 => "CD",
        4 => "S/PDIF çıkış",
        5 => "sayısal çıkış (HDMI/DP)",
        6 => "modem hat",
        7 => "modem el",
        8 => "hat girişi",
        9 => "AUX",
        0xA => "mikrofon",
        0xB => "telefon",
        0xC => "S/PDIF giriş",
        0xD => "sayısal giriş",
        _ => "diğer",
    }
}

/// 48 kHz, 16 bit, 2 kanal
const FORMAT: u16 = 0x0011;
pub const RATE: u32 = 48_000;
const TAG: u8 = 1;

const PERIOD: usize = 4096;
const PERIODS: usize = 16;
const RING: usize = PERIOD * PERIODS;
/// Yazılan veri donanımın okuma konumunun en az bu kadar önünde başlar
/// (FIFO'nun önden okuduğu bölgeye yazılmasın).
const LEAD: u64 = 1024;
/// Yazanlar, halkanın bu kadarını boş bırakır.
const GUARD: u64 = PERIOD as u64;

struct Mmio(u64);

impl Mmio {
    fn r8(&self, o: usize) -> u8 {
        unsafe { read_volatile((self.0 + o as u64) as *const u8) }
    }
    fn r16(&self, o: usize) -> u16 {
        unsafe { read_volatile((self.0 + o as u64) as *const u16) }
    }
    fn r32(&self, o: usize) -> u32 {
        unsafe { read_volatile((self.0 + o as u64) as *const u32) }
    }
    fn w8(&self, o: usize, v: u8) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u8, v) }
    }
    fn w16(&self, o: usize, v: u16) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u16, v) }
    }
    fn w32(&self, o: usize, v: u32) {
        unsafe { write_volatile((self.0 + o as u64) as *mut u32, v) }
    }
}

fn wait_for(mut cond: impl FnMut() -> bool, ms: u64) -> bool {
    let start = crate::time::uptime_ms();
    loop {
        if cond() {
            return true;
        }
        if crate::time::uptime_ms() - start > ms {
            return false;
        }
        core::hint::spin_loop();
    }
}

/// CORB/RIRB komut halkaları.
struct Cmd {
    corb: *mut u32,
    rirb: *mut u64,
    corb_n: usize,
    rirb_n: usize,
    rirb_rp: usize,
}

unsafe impl Send for Cmd {}

struct Hda {
    regs: Mmio,
    cmd: IrqMutex<Cmd>,
    /// Çıkış akışı tanımlayıcısının yazmaç konumu
    sd: usize,
    ring: *mut u8,
    name: String,
}

unsafe impl Send for Hda {}
unsafe impl Sync for Hda {}

impl Hda {
    /// Codec'e komut gönderir, yanıtı döner.
    fn verb(&self, cad: u8, nid: u8, verb: u32, payload: u32) -> Option<u32> {
        let word = if verb <= 0xF {
            ((cad as u32) << 28) | ((nid as u32) << 20) | (verb << 16) | (payload & 0xFFFF)
        } else {
            ((cad as u32) << 28) | ((nid as u32) << 20) | (verb << 8) | (payload & 0xFF)
        };
        let mut c = self.cmd.lock();
        let wp = (self.regs.r16(CORBWP) as usize + 1) % c.corb_n;
        unsafe { write_volatile(c.corb.add(wp), word) };
        self.regs.w16(CORBWP, wp as u16);
        let start = crate::time::uptime_ms();
        loop {
            let hw = self.regs.r16(RIRBWP) as usize % c.rirb_n;
            if hw != c.rirb_rp {
                c.rirb_rp = (c.rirb_rp + 1) % c.rirb_n;
                let e = unsafe { read_volatile(c.rirb.add(c.rirb_rp)) };
                self.regs.w8(RIRBSTS, 0x05);
                // Kendiliğinden gelen yanıtları (bit 36) atla.
                if e & (1 << 36) != 0 {
                    continue;
                }
                return Some(e as u32);
            }
            if crate::time::uptime_ms() - start > 50 {
                return None;
            }
            core::hint::spin_loop();
        }
    }

    fn param(&self, cad: u8, nid: u8, p: u32) -> u32 {
        self.verb(cad, nid, GET_PARAM, p).unwrap_or(0)
    }

    fn sd_r8(&self, o: usize) -> u8 {
        self.regs.r8(self.sd + o)
    }
    fn sd_w8(&self, o: usize, v: u8) {
        self.regs.w8(self.sd + o, v)
    }
}

// ─────────────────────────────── Codec keşfi ───────────────────────────────

#[derive(Clone)]
struct Widget {
    nid: u8,
    kind: u32,
    caps: u32,
    conns: Vec<u8>,
}

fn connections(h: &Hda, cad: u8, nid: u8) -> Vec<u8> {
    let len = h.param(cad, nid, P_CONN_LEN);
    let long = len & 0x80 != 0;
    let n = (len & 0x7F) as usize;
    let mut out = Vec::new();
    let per = if long { 2 } else { 4 };
    let mut i = 0;
    while i < n {
        let r = h.verb(cad, nid, GET_CONN_LIST, i as u32).unwrap_or(0);
        for k in 0..per {
            if i + k >= n {
                break;
            }
            let (v, range) = if long {
                let e = (r >> (16 * k)) & 0xFFFF;
                (e & 0x7FFF, e & 0x8000 != 0)
            } else {
                let e = (r >> (8 * k)) & 0xFF;
                (e & 0x7F, e & 0x80 != 0)
            };
            // Aralık girdisi: önceki değerden bu değere kadar
            if range && let Some(&prev) = out.last() {
                for x in (prev as u32 + 1)..=v {
                    out.push(x as u8);
                }
            } else {
                out.push(v as u8);
            }
        }
        i += per;
    }
    out
}

/// Pinden bir DAC'a giden yolu derinlik öncelikli arar (pin hariç, DAC dahil).
fn find_path(ws: &BTreeMap<u8, Widget>, from: u8, depth: usize, path: &mut Vec<(u8, usize)>) -> Option<u8> {
    if depth > 6 {
        return None;
    }
    let w = ws.get(&from)?;
    for (i, &c) in w.conns.iter().enumerate() {
        let Some(t) = ws.get(&c) else { continue };
        if path.iter().any(|(n, _)| *n == c) {
            continue;
        }
        path.push((from, i));
        if t.kind == W_OUTPUT {
            path.push((c, 0));
            return Some(c);
        }
        if (t.kind == W_MIXER || t.kind == W_SELECTOR)
            && let Some(dac) = find_path(ws, c, depth + 1, path)
        {
            return Some(dac);
        }
        path.pop();
    }
    None
}

/// Yükselteçleri 0 dB'ye getirir ve sesi açar (varsa).
fn unmute(h: &Hda, cad: u8, w: &Widget, input_index: Option<usize>) {
    const AMP_OUT_PRESENT: u32 = 1 << 2;
    const AMP_IN_PRESENT: u32 = 1 << 1;
    const AMP_OVERRIDE: u32 = 1 << 3;
    let caps = w.caps;
    if caps & AMP_OUT_PRESENT != 0 {
        let ac = if caps & AMP_OVERRIDE != 0 { h.param(cad, w.nid, P_OUT_AMP) } else { h.param(cad, 0x01, P_OUT_AMP) };
        let gain = ac & 0x7F; // ofset = 0 dB
        let _ = h.verb(cad, w.nid, SET_AMP, 0xB000 | gain);
    }
    if caps & AMP_IN_PRESENT != 0 {
        let ac = if caps & AMP_OVERRIDE != 0 { h.param(cad, w.nid, P_IN_AMP) } else { h.param(cad, 0x01, P_IN_AMP) };
        let gain = ac & 0x7F;
        match input_index {
            Some(i) => {
                let _ = h.verb(cad, w.nid, SET_AMP, 0x7000 | ((i as u32 & 0xF) << 8) | gain);
            }
            None => {
                for i in 0..w.conns.len().min(16) {
                    let _ = h.verb(cad, w.nid, SET_AMP, 0x7000 | ((i as u32) << 8) | gain);
                }
            }
        }
    }
}

/// Codec'i yapılandırır; kurulan DAC'ları döner.
fn setup_codec(h: &Hda, cad: u8) -> Vec<u8> {
    use core::fmt::Write;
    let vendor = h.param(cad, 0, P_VENDOR);
    let mut dump = String::new();
    let _ = writeln!(dump, "Codec {cad}: üretici {:04x}:{:04x}, sürüm {:#x}", vendor >> 16, vendor & 0xFFFF, h.param(cad, 0, 0x02));
    let nc = h.param(cad, 0, P_NODE_COUNT);
    let (start, count) = (((nc >> 16) & 0xFF) as u8, (nc & 0xFF) as u8);
    let mut dacs = Vec::new();
    for fg in start..start.saturating_add(count) {
        if h.param(cad, fg, P_FG_TYPE) & 0xFF != 0x01 {
            continue; // ses işlev grubu değil
        }
        let _ = h.verb(cad, fg, SET_POWER_STATE, 0);
        crate::time::busy_wait_ms(10);
        let subsys = h.verb(cad, fg, GET_SUBSYSTEM, 0).unwrap_or(0);
        let _ = writeln!(dump, "  ses işlev grubu {fg:#x}, alt sistem {subsys:08x}");
        let wc = h.param(cad, fg, P_NODE_COUNT);
        let (ws_start, ws_count) = (((wc >> 16) & 0xFF) as u8, (wc & 0xFF) as u8);
        let mut ws = BTreeMap::new();
        for nid in ws_start..ws_start.saturating_add(ws_count) {
            let caps = h.param(cad, nid, P_WIDGET_CAPS);
            let kind = (caps >> 20) & 0xF;
            let conns = if caps & (1 << 8) != 0 { connections(h, cad, nid) } else { Vec::new() };
            let _ = write!(dump, "  {nid:#04x} {:<20} yetenek {caps:08x}", widget_type(kind));
            if kind == W_PIN {
                let cfg = h.verb(cad, nid, GET_CONFIG_DEFAULT, 0).unwrap_or(0);
                let pc = h.param(cad, nid, P_PIN_CAPS);
                let _ = write!(
                    dump,
                    " pin {pc:08x} yapılandırma {cfg:08x} ({}, {})",
                    pin_device((cfg >> 20) & 0xF),
                    ["jak", "yok", "dahili", "jak+dahili"][(cfg >> 30) as usize]
                );
            }
            if !conns.is_empty() {
                let _ = write!(dump, " ← {:x?}", conns);
            }
            dump.push('\n');
            ws.insert(nid, Widget { nid, kind, caps, conns });
        }
        // Çıkış pinleri: bağlı olanlar, hoparlör/kulaklık/hat çıkışı önce,
        // sonra HDMI/DP. BIOS bütün pinleri "bağlantı yok" diye işaretlemişse
        // (bazı kartlarda olur) yapılandırmaya bakılmadan çıkış pinleri denenir.
        let collect = |ignore_config: bool| {
            let mut pins: Vec<(u32, u8, u32)> = Vec::new();
            for w in ws.values().filter(|w| w.kind == W_PIN) {
                let pc = h.param(cad, w.nid, P_PIN_CAPS);
                if pc & (1 << 4) == 0 {
                    continue; // çıkış yapamaz
                }
                let cfg = h.verb(cad, w.nid, GET_CONFIG_DEFAULT, 0).unwrap_or(0);
                let conn = cfg >> 30;
                let dev = (cfg >> 20) & 0xF;
                if conn == 1 && !ignore_config {
                    continue; // fiziksel bağlantı yok
                }
                let digital = pc & ((1 << 7) | (1 << 24)) != 0; // HDMI ya da DP
                let prio = match dev {
                    _ if digital => 4,
                    1 => 0, // hoparlör
                    2 => 1, // kulaklık
                    0 => 2, // hat çıkışı
                    _ if ignore_config => 3,
                    _ => 5,
                };
                if prio < 5 {
                    pins.push((prio, w.nid, pc));
                }
            }
            pins.sort();
            pins
        };
        let mut pins = collect(false);
        if pins.is_empty() {
            pins = collect(true);
            if !pins.is_empty() {
                warn!("HDA codec {cad}: pin yapılandırması boş, tüm çıkış pinleri deneniyor");
            }
        }
        for (prio, pin, pc) in pins {
            let mut path = Vec::new();
            let Some(dac) = find_path(&ws, pin, 0, &mut path) else { continue };
            // Yol boyunca bağlantıları seç ve sesi aç.
            for &(nid, idx) in &path {
                let w = &ws[&nid];
                let _ = h.verb(cad, nid, SET_POWER_STATE, 0);
                if w.kind == W_SELECTOR || (w.kind == W_PIN && w.conns.len() > 1) {
                    let _ = h.verb(cad, nid, SET_CONN_SELECT, idx as u32);
                }
                let input = if w.kind == W_MIXER { Some(idx) } else { None };
                unmute(h, cad, w, input);
            }
            let pw = &ws[&pin];
            let hp = if pc & (1 << 3) != 0 && prio == 1 { 0x80 } else { 0 };
            let ctl = 0x40 | hp;
            let _ = h.verb(cad, pin, SET_PIN_CTL, ctl);
            match prio {
                0 => JACKS.lock().speakers.push((cad, pin, ctl)),
                1 if pc & (1 << 2) != 0 => JACKS.lock().headphones.push((cad, pin)),
                _ => {}
            }
            if prio == 4 {
                // Sayısal (HDMI/DP) dönüştürücü: etkinleştir, 2 kanal.
                let _ = h.verb(cad, dac, SET_DIGI_CONVERT, 0x01);
                let _ = h.verb(cad, dac, SET_CVT_CHANNELS, 1);
            }
            if pc & (1 << 16) != 0 {
                let _ = h.verb(cad, pin, SET_EAPD, 0x02);
            }
            unmute(h, cad, pw, None);
            debug!("HDA codec {cad}: pin {pin:#x} → DAC {dac:#x} (yol {:?})", path);
            if !dacs.contains(&dac) {
                dacs.push(dac);
            }
        }
        for &dac in &dacs {
            let _ = h.verb(cad, dac, SET_CHANNEL_STREAM, (TAG as u32) << 4);
            let _ = h.verb(cad, dac, SET_FORMAT, FORMAT as u32);
        }
    }
    if !dacs.is_empty() {
        info!("HDA codec {cad}: {:04x}:{:04x}, {} çıkış", vendor >> 16, vendor & 0xFFFF, dacs.len());
    }
    CODEC_DUMP.lock().push_str(&dump);
    dacs
}

// ─────────────────────────────── Çalma durumu ───────────────────────────────

struct Play {
    /// Donanımın okuduğu toplam bayt (tekdüze artar)
    played: u64,
    last_lpib: u32,
    /// Süreç başına yazma konumu (toplam bayt cinsinden)
    clients: BTreeMap<u64, u64>,
    running: bool,
    idle_since: u64,
}

static DEV: spin::Once<Hda> = spin::Once::new();
static PLAY: IrqMutex<Play> = IrqMutex::new(Play {
    played: 0,
    last_lpib: 0,
    clients: BTreeMap::new(),
    running: false,
    idle_since: 0,
});
static WQ: WaitQueue = WaitQueue::new();
static KICK: WaitQueue = WaitQueue::new();
static KICKED: AtomicBool = AtomicBool::new(false);
/// 0-100
static VOLUME: AtomicU32 = AtomicU32::new(80);

fn ring_slice() -> &'static mut [u8] {
    let h = DEV.get().unwrap();
    unsafe { core::slice::from_raw_parts_mut(h.ring, RING) }
}

/// Toplam bayt konumundan başlayarak halkanın bir bölgesini sıfırlar.
fn zero(from: u64, len: u64) {
    let ring = ring_slice();
    let mut off = (from % RING as u64) as usize;
    let mut left = len.min(RING as u64) as usize;
    while left > 0 {
        let n = left.min(RING - off);
        ring[off..off + n].fill(0);
        left -= n;
        off = (off + n) % RING;
    }
}

fn set_run(on: bool) {
    let h = DEV.get().unwrap();
    let ctl = h.sd_r8(SD_CTL);
    h.sd_w8(SD_CTL, if on { ctl | SD_CTL_RUN } else { ctl & !SD_CTL_RUN });
}

/// Donanım konumunu ilerletir, çalınan bölgeyi sıfırlar.
fn advance(p: &mut Play) {
    let h = DEV.get().unwrap();
    let lpib = h.regs.r32(h.sd + SD_LPIB) % RING as u32;
    let delta = (lpib + RING as u32 - p.last_lpib) % RING as u32;
    p.last_lpib = lpib;
    if delta > 0 {
        zero(p.played, delta as u64);
        p.played += delta as u64;
    }
}

fn pending(p: &Play) -> u64 {
    p.clients.values().map(|&w| w.saturating_sub(p.played)).max().unwrap_or(0)
}

fn task() {
    loop {
        let running = PLAY.lock().running;
        if !running {
            KICK.wait_until_uninterruptible(|| KICKED.swap(false, Ordering::AcqRel));
            continue;
        }
        crate::task::sleep_ns(5_000_000);
        let now = crate::time::uptime_ms();
        let stop = {
            let mut p = PLAY.lock();
            advance(&mut p);
            let played = p.played;
            p.clients.retain(|_, w| *w + RING as u64 > played);
            if pending(&p) > 0 {
                p.idle_since = now;
                false
            } else if now - p.idle_since > 500 {
                p.running = false;
                true
            } else {
                false
            }
        };
        if stop {
            set_run(false);
        }
        WQ.wake_all();
    }
}

fn pid() -> u64 {
    crate::proc::current().map(|p| p.pid).unwrap_or(0)
}

/// Örnekleri (16 bit stereo, küçük sonlu) çalmak üzere halkaya ekler.
fn write(data: &[u8], nonblock: bool) -> KResult<usize> {
    let me = pid();
    let mut done = 0;
    let vol = VOLUME.load(Ordering::Relaxed);
    let gain = vol * vol * 256 / 10_000; // algısal eğri, 256 = 1.0
    let mut tmp = Vec::new();
    while done + 4 <= data.len() {
        // Yer açılana dek bekle.
        let mut room = 0u64;
        let ok = WQ.wait_until(|| {
            let p = PLAY.lock();
            let w = p.clients.get(&me).copied().unwrap_or(0).max(p.played + LEAD);
            room = (p.played + RING as u64 - GUARD).saturating_sub(w);
            room >= 4 || nonblock
        });
        if room < 4 {
            if done > 0 {
                return Ok(done);
            }
            return Err(if !ok { EINTR } else { EAGAIN });
        }
        let n = ((data.len() - done) as u64).min(room).min(PERIOD as u64) as usize & !3;
        // Kullanıcı belleğini kilit dışında kopyala.
        tmp.clear();
        tmp.extend_from_slice(&data[done..done + n]);
        let start_run = {
            let mut p = PLAY.lock();
            advance(&mut p);
            let w = p.clients.get(&me).copied().unwrap_or(0).max(p.played + LEAD);
            let ring = ring_slice();
            let mut off = (w % RING as u64) as usize;
            for s in tmp.chunks_exact(2) {
                let v = i16::from_le_bytes([s[0], s[1]]) as i32 * gain as i32 / 256;
                let old = i16::from_le_bytes([ring[off], ring[off + 1]]) as i32;
                let mixed = (old + v).clamp(-32768, 32767) as i16;
                ring[off..off + 2].copy_from_slice(&mixed.to_le_bytes());
                off = (off + 2) % RING;
            }
            p.clients.insert(me, w + n as u64);
            p.idle_since = crate::time::uptime_ms();
            let start = !p.running;
            p.running = true;
            start
        };
        if start_run {
            set_run(true);
            KICKED.store(true, Ordering::Release);
            KICK.wake_all();
        }
        done += n;
    }
    Ok(done)
}

fn drain() -> KResult<usize> {
    let me = pid();
    let ok = WQ.wait_until(|| {
        let p = PLAY.lock();
        p.clients.get(&me).is_none_or(|&w| w <= p.played)
    });
    if ok { Ok(0) } else { Err(EINTR) }
}

pub struct Dsp {
    ino: u64,
}

impl Inode for Dsp {
    fn stat(&self) -> Stat {
        crate::fs::devfs::char_stat(self.ino)
    }

    fn write_at(&self, _: u64, buf: &[u8]) -> KResult<usize> {
        write(buf, false)
    }

    fn read_at(&self, _: u64, _: &mut [u8], _: bool) -> KResult<usize> {
        Err(EINVAL)
    }

    fn ioctl(&self, cmd: usize, arg: usize) -> KResult<usize> {
        match cmd {
            ioctl::SOUND_SET_VOLUME => {
                VOLUME.store(arg.min(100) as u32, Ordering::Relaxed);
                Ok(0)
            }
            ioctl::SOUND_GET_VOLUME => Ok(VOLUME.load(Ordering::Relaxed) as usize),
            ioctl::SOUND_DRAIN => drain(),
            ioctl::SOUND_PENDING => {
                let me = pid();
                let p = PLAY.lock();
                Ok(p.clients.get(&me).map(|&w| w.saturating_sub(p.played)).unwrap_or(0) as usize)
            }
            _ => Err(ENOTTY),
        }
    }

    fn poll(&self) -> u16 {
        let me = pid();
        let p = PLAY.lock();
        let w = p.clients.get(&me).copied().unwrap_or(0).max(p.played + LEAD);
        if p.played + RING as u64 - GUARD > w + 4 { larp_abi::POLL_OUT } else { 0 }
    }

    fn wait_queue(&self) -> Option<&WaitQueue> {
        Some(&WQ)
    }

    fn is_seekable(&self) -> bool {
        false
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Ses aygıtı var mı
pub fn present() -> bool {
    DEV.get().is_some()
}

/// /proc/codec: codec'lerin bileşen dökümü.
pub fn describe_codecs() -> String {
    let d = CODEC_DUMP.lock().clone();
    if d.is_empty() { String::from("codec yok\n") } else { d }
}

/// Kulaklık takılı mı? Takılıysa hoparlörler susturulur.
fn jack_task() {
    let h = DEV.get().unwrap();
    loop {
        crate::task::sleep_ms(500);
        let (hps, spks, was) = {
            let j = JACKS.lock();
            (j.headphones.clone(), j.speakers.clone(), j.plugged)
        };
        let plugged = hps.iter().any(|&(cad, pin)| h.verb(cad, pin, GET_PIN_SENSE, 0).is_some_and(|v| v & (1 << 31) != 0));
        if plugged == was {
            continue;
        }
        JACKS.lock().plugged = plugged;
        for &(cad, pin, ctl) in &spks {
            let _ = h.verb(cad, pin, SET_PIN_CTL, if plugged { 0 } else { ctl });
        }
        info!("Ses: kulaklık {}", if plugged { "takıldı, hoparlör kapatıldı" } else { "çıkarıldı, hoparlör açıldı" });
    }
}

/// Kulaklık takılı mı (/proc/sound için)
fn headphones_plugged() -> Option<bool> {
    let j = JACKS.lock();
    if j.headphones.is_empty() { None } else { Some(j.plugged) }
}

pub fn describe() -> String {
    match DEV.get() {
        Some(h) => alloc::format!(
            "{} · 48 kHz 16 bit stereo · ses düzeyi %{}{}\n",
            h.name,
            VOLUME.load(Ordering::Relaxed),
            match headphones_plugged() {
                Some(true) => " · kulaklık takılı",
                Some(false) => " · kulaklık takılı değil",
                None => "",
            }
        ),
        None => String::from("ses aygıtı yok\n"),
    }
}

// ─────────────────────────────── Başlatma ───────────────────────────────

fn init_controller(dev: &crate::drivers::pci::Device) -> Option<Hda> {
    dev.enable();
    if dev.vendor == 0x8086 {
        // TCSEL: trafik sınıfı 0 (bazı Intel yonga setlerinde ses takılmasını önler).
        let v = crate::drivers::pci::read8(dev.addr, 0x44);
        crate::drivers::pci::write8(dev.addr, 0x44, v & !0x07);
    }
    let (base, _) = dev.map_bar(0)?;
    let regs = Mmio(base as u64);

    // Denetleyiciyi sıfırla.
    regs.w8(CORBCTL, 0);
    regs.w8(RIRBCTL, 0);
    regs.w32(GCTL, regs.r32(GCTL) & !1);
    if !wait_for(|| regs.r32(GCTL) & 1 == 0, 100) {
        warn!("HDA {}: sıfırlama başarısız", dev.addr);
        return None;
    }
    crate::time::busy_wait_ms(1);
    regs.w32(GCTL, regs.r32(GCTL) | 1);
    if !wait_for(|| regs.r32(GCTL) & 1 != 0, 100) {
        warn!("HDA {}: sıfırlamadan çıkılamadı", dev.addr);
        return None;
    }
    // Codec'lerin kendini tanıtması için bekle.
    crate::time::busy_wait_ms(5);
    let codecs = regs.r16(STATESTS);
    regs.w16(STATESTS, codecs);
    let gcap = regs.r16(GCAP);
    let iss = ((gcap >> 8) & 0xF) as usize;
    let oss = ((gcap >> 12) & 0xF) as usize;
    if oss == 0 || codecs == 0 {
        info!("HDA {}: {} (çıkış akışı ya da codec yok)", dev.addr, if codecs == 0 { "codec yok" } else { "akış yok" });
        return None;
    }
    regs.w32(INTCTL, 0);

    // CORB (1 KiB) ve RIRB (2 KiB) aynı sayfada.
    let page = frame::alloc_zeroed()?;
    let virt = mm::phys_to_virt(page);
    let size_bits = |cap: u8| -> (u8, usize) {
        if cap & 0x40 != 0 {
            (2, 256)
        } else if cap & 0x20 != 0 {
            (1, 16)
        } else {
            (0, 2)
        }
    };
    let (cb, corb_n) = size_bits(regs.r8(CORBSIZE));
    let (rb, rirb_n) = size_bits(regs.r8(RIRBSIZE));
    regs.w8(CORBSIZE, (regs.r8(CORBSIZE) & !3) | cb);
    regs.w32(CORBLBASE, page as u32);
    regs.w32(CORBUBASE, (page >> 32) as u32);
    regs.w16(CORBRP, 1 << 15);
    // Bazı denetleyiciler sıfırlama bitini geri okutmaz; zaman aşımı sorun değil.
    wait_for(|| regs.r16(CORBRP) & (1 << 15) != 0, 10);
    regs.w16(CORBRP, 0);
    wait_for(|| regs.r16(CORBRP) & (1 << 15) == 0, 10);
    regs.w16(CORBWP, 0);
    let rirb_phys = page + 2048;
    regs.w8(RIRBSIZE, (regs.r8(RIRBSIZE) & !3) | rb);
    regs.w32(RIRBLBASE, rirb_phys as u32);
    regs.w32(RIRBUBASE, (rirb_phys >> 32) as u32);
    regs.w16(RIRBWP, 1 << 15);
    regs.w16(RINTCNT, 1);
    // Yanıt kesmesi de açık olmalı: bazı denetleyiciler (QEMU) RINTCNT yanıttan
    // sonra RIRBSTS temizlenene dek durur; GIE kapalı olduğundan kesme gelmez.
    regs.w8(RIRBCTL, 0x03);
    regs.w8(CORBCTL, 0x02);
    crate::time::busy_wait_ms(1);

    // İlk çıkış akışı (giriş akışlarından sonra gelir).
    let sd = 0x80 + iss * 0x20;
    // Döngüsel arabellek (64 KiB, bitişik) ve BDL.
    let ring_phys = frame::alloc_order(frame::order_for_bytes(RING))?;
    let ring = mm::phys_to_virt(ring_phys) as *mut u8;
    unsafe { core::ptr::write_bytes(ring, 0, RING) };
    let bdl_phys = frame::alloc_zeroed()?;
    let bdl = mm::phys_to_virt(bdl_phys) as *mut u32;
    for i in 0..PERIODS {
        let addr = ring_phys + (i * PERIOD) as u64;
        unsafe {
            write_volatile(bdl.add(i * 4), addr as u32);
            write_volatile(bdl.add(i * 4 + 1), (addr >> 32) as u32);
            write_volatile(bdl.add(i * 4 + 2), PERIOD as u32);
            write_volatile(bdl.add(i * 4 + 3), 0);
        }
    }

    let vmaj = regs.r8(VMAJ);
    let vmin = regs.r8(VMIN);
    let h = Hda {
        regs,
        cmd: IrqMutex::new(Cmd {
            corb: virt as *mut u32,
            rirb: (virt + 2048) as *mut u64,
            corb_n,
            rirb_n,
            rirb_rp: 0,
        }),
        sd,
        ring,
        name: alloc::format!("Intel HDA {} (sürüm {vmaj}.{vmin})", dev.addr),
    };

    // Akışı sıfırla ve yapılandır.
    h.sd_w8(SD_CTL, 0);
    wait_for(|| h.sd_r8(SD_CTL) & SD_CTL_RUN == 0, 10);
    h.sd_w8(SD_CTL, SD_CTL_SRST);
    wait_for(|| h.sd_r8(SD_CTL) & SD_CTL_SRST != 0, 10);
    h.sd_w8(SD_CTL, 0);
    wait_for(|| h.sd_r8(SD_CTL) & SD_CTL_SRST == 0, 10);
    h.sd_w8(SD_STS, 0x1C);
    h.sd_w8(SD_CTL + 2, TAG << 4);
    h.regs.w32(sd + SD_CBL, RING as u32);
    h.regs.w16(sd + SD_LVI, (PERIODS - 1) as u16);
    h.regs.w16(sd + SD_FMT, FORMAT);
    h.regs.w32(sd + SD_BDPL, bdl_phys as u32);
    h.regs.w32(sd + SD_BDPU, (bdl_phys >> 32) as u32);

    // Codec'ler
    let mut outputs = 0;
    for cad in 0..15u8 {
        if codecs & (1 << cad) != 0 {
            outputs += setup_codec(&h, cad).len();
        }
    }
    if outputs == 0 {
        warn!("HDA {}: kullanılabilir ses çıkışı bulunamadı", dev.addr);
        return None;
    }
    info!("{:<13}: {}, {} çıkış akışı, {} codec", "Ses", h.name, oss, codecs.count_ones());
    Some(h)
}

pub fn init() {
    for dev in crate::drivers::pci::devices() {
        if dev.class != 0x04 || dev.subclass != 0x03 {
            continue;
        }
        if let Some(h) = init_controller(dev) {
            DEV.call_once(|| h);
            crate::fs::devfs::register("dsp", Arc::new(Dsp { ino: alloc_inode_number() }));
            crate::task::spawn("hda", task);
            {
                let j = JACKS.lock();
                if !j.headphones.is_empty() && !j.speakers.is_empty() {
                    crate::task::spawn("hda-jak", jack_task);
                }
            }
            return;
        }
    }
}
