//! Masaüstü pencere protokolü.
//!
//! Her uygulama penceresi masaüstü sunucusuna (`masa`) [`SOCKET`] adlı yerel
//! soketle bağlanır; bir bağlantı bir penceredir. İletiler küçük ikili
//! çerçevelerdir: `[u32 uzunluk][u16 tür][yük]` (küçük sonlu; uzunluk tür +
//! yükü kapsar). Dizgiler `[u16 uzunluk][UTF-8]` biçimindedir.
//!
//! Pencere içeriği paylaşılan bellekte durur: istemci `w × h` boyutunda
//! 0xRRGGBB piksellerden oluşan bir bellek dosyası (`memfd`) açar, onu soket
//! üzerinden gönderir ([`larp::local::Stream::send_fd`]) ve hemen ardından
//! [`Msg::Attach`] yollar. Çizdikten sonra değişen bölgeyi [`Msg::Damage`]
//! ile bildirir; sunucu o bölgeyi kendi pencere tamponuna kopyalar.
//!
//! Akış:
//! 1. istemci → `Create` (istenen boyut, en küçük boyut, simge, başlık)
//! 2. sunucu → `Welcome` (ekran boyutu), `Configure` (gerçek istemci alanı)
//! 3. istemci → tamponu gönderir, `Attach`, çizer, `Damage`
//! 4. kullanıcı pencereyi boyutlandırınca sunucu → `Configure`; istemci yeni
//!    boyutta yeni bir tampon bağlar
//! 5. girdi: sunucu → `Key`, `Mouse`, `Focus`; kapat düğmesi → `CloseRequest`
//!
//! Bağlantı kapanınca pencere kapanır; pencere kapatılınca istemci soketin
//! kapandığını görür ve çıkar.

use alloc::string::String;
use alloc::vec::Vec;

/// Masaüstü sunucusunun yerel soket adı
pub const SOCKET: &str = "masa";
/// Protokol sürümü (`Create` içinde gönderilir)
pub const VERSION: u16 = 1;
/// Bir iletinin en büyük boyutu
pub const MAX_MSG: usize = 64 * 1024;

pub mod flags {
    /// Kullanıcı boyutlandıramaz
    pub const FIXED_SIZE: u8 = 1;
    /// Her `Damage` ekrana çizilince sunucu `Frame` göndersin (oyunlar,
    /// videolar: kare hızı ekrana uyar, görüntü yırtılmaz)
    pub const FRAME_ACK: u8 = 2;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    // ───────────── istemci → sunucu ─────────────
    Create { version: u16, w: i32, h: i32, min_w: i32, min_h: i32, icon: u8, flags: u8, title: String },
    /// Az önce gönderilen bellek dosyası, `w × h` piksellik yeni tampon
    Attach { w: i32, h: i32 },
    Damage { x: i32, y: i32, w: i32, h: i32 },
    Title(String),
    /// Pencereyi kapat (istemci çıkmadan önce)
    Close,
    /// Komutu yeni terminal penceresinde çalıştır
    Run { hold: bool, title: String, cmd: String },
    /// Masaüstü uygulamasını aç (program adı)
    Open(String),
    ClipSet(String),
    ClipGet,
    Notify { title: String, body: String },
    /// Masaüstü ayarını değiştir (sunucu uygular ve kalıcı yapar)
    Setting { key: String, value: String },
    /// Masaüstü ayarlarını iste (yanıt: `Settings`)
    GetSettings,
    /// Ekran görüntüsü al: `mode` 0 tüm ekran, 1 etkin pencere, 2 seçilen
    /// bölge; `delay` saniye. Yanıt: `Captured`
    Capture { mode: u8, delay: u8 },
    /// Programı bağımsız değişkenle başlat (`args` boşlukla ayrılmaz, tek
    /// değişkendir: genellikle bir dosya yolu)
    Launch { program: String, arg: String },
    /// Sürükleme başladı (fare düğmesi basılıyken): `data` bırakılan
    /// pencereye `Drop` ile iletilir
    DragStart { kind: String, data: String, label: String },
    /// Tam ekrana geç / pencereye dön (yanıt: `Configure`)
    Fullscreen(bool),
    /// Fareyi yakala: imleç gizlenir, hareketler `MouseRel` olarak gelir.
    /// Pencere odakta değilken etkisizdir, odak dönünce sürer.
    GrabMouse(bool),

    // ───────────── sunucu → istemci ─────────────
    Welcome { screen_w: i32, screen_h: i32 },
    Configure { w: i32, h: i32 },
    Key { code: u16, ch: u32, mods: u8, pressed: bool },
    Mouse { x: i32, y: i32, kind: u8, button: u8, double: bool, wheel: i32 },
    Focus(bool),
    CloseRequest,
    Clip(String),
    /// "anahtar=değer" satırları
    Settings(String),
    /// Kaydedilen ekran görüntüsünün yolu (boş: iptal edildi / başarısız)
    Captured(String),
    /// Pencerenin üzerine bir şey bırakıldı
    Drop { x: i32, y: i32, kind: String, data: String },
    /// Yakalanmış farenin göreli hareketi (ivmesiz)
    MouseRel { dx: i32, dy: i32 },
    /// Son `Damage` ekrana çizildi (bkz. `flags::FRAME_ACK`)
    Frame,
}

/// `Mouse.kind` değerleri
pub mod mouse {
    pub const DOWN: u8 = 0;
    pub const UP: u8 = 1;
    pub const MOVE: u8 = 2;
    pub const WHEEL: u8 = 3;
}

mod t {
    pub const CREATE: u16 = 1;
    pub const ATTACH: u16 = 2;
    pub const DAMAGE: u16 = 3;
    pub const TITLE: u16 = 4;
    pub const CLOSE: u16 = 5;
    pub const RUN: u16 = 6;
    pub const OPEN: u16 = 7;
    pub const CLIP_SET: u16 = 8;
    pub const CLIP_GET: u16 = 9;
    pub const NOTIFY: u16 = 10;
    pub const SETTING: u16 = 11;
    pub const GET_SETTINGS: u16 = 12;
    pub const CAPTURE: u16 = 13;
    pub const LAUNCH: u16 = 14;
    pub const DRAG_START: u16 = 15;
    pub const FULLSCREEN: u16 = 16;
    pub const GRAB_MOUSE: u16 = 17;
    pub const WELCOME: u16 = 101;
    pub const CONFIGURE: u16 = 102;
    pub const KEY: u16 = 103;
    pub const MOUSE: u16 = 104;
    pub const FOCUS: u16 = 105;
    pub const CLOSE_REQ: u16 = 106;
    pub const CLIP: u16 = 107;
    pub const SETTINGS: u16 = 108;
    pub const CAPTURED: u16 = 109;
    pub const DROP: u16 = 110;
    pub const MOUSE_REL: u16 = 111;
    pub const FRAME: u16 = 112;
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        // Sınırı aşan dizgi karakter sınırında kesilir.
        let mut n = s.len().min(16 * 1024);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.u16(n as u16);
        self.0.extend_from_slice(&s.as_bytes()[..n]);
    }
}

struct R<'a>(&'a [u8]);

impl R<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }
    fn str(&mut self) -> Option<String> {
        let n = self.u16()? as usize;
        let b = self.take(n)?;
        Some(String::from(core::str::from_utf8(b).ok()?))
    }
}

impl Msg {
    /// Çerçevelenmiş ikili biçim
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::with_capacity(32));
        w.u32(0);
        match self {
            Msg::Create { version, w: cw, h, min_w, min_h, icon, flags, title } => {
                w.u16(t::CREATE);
                w.u16(*version);
                w.i32(*cw);
                w.i32(*h);
                w.i32(*min_w);
                w.i32(*min_h);
                w.u8(*icon);
                w.u8(*flags);
                w.str(title);
            }
            Msg::Attach { w: aw, h } => {
                w.u16(t::ATTACH);
                w.i32(*aw);
                w.i32(*h);
            }
            Msg::Damage { x, y, w: dw, h } => {
                w.u16(t::DAMAGE);
                w.i32(*x);
                w.i32(*y);
                w.i32(*dw);
                w.i32(*h);
            }
            Msg::Title(s) => {
                w.u16(t::TITLE);
                w.str(s);
            }
            Msg::Close => w.u16(t::CLOSE),
            Msg::Run { hold, title, cmd } => {
                w.u16(t::RUN);
                w.u8(*hold as u8);
                w.str(title);
                w.str(cmd);
            }
            Msg::Open(p) => {
                w.u16(t::OPEN);
                w.str(p);
            }
            Msg::ClipSet(s) => {
                w.u16(t::CLIP_SET);
                w.str(s);
            }
            Msg::ClipGet => w.u16(t::CLIP_GET),
            Msg::Notify { title, body } => {
                w.u16(t::NOTIFY);
                w.str(title);
                w.str(body);
            }
            Msg::Welcome { screen_w, screen_h } => {
                w.u16(t::WELCOME);
                w.i32(*screen_w);
                w.i32(*screen_h);
            }
            Msg::Configure { w: cw, h } => {
                w.u16(t::CONFIGURE);
                w.i32(*cw);
                w.i32(*h);
            }
            Msg::Key { code, ch, mods, pressed } => {
                w.u16(t::KEY);
                w.u16(*code);
                w.u32(*ch);
                w.u8(*mods);
                w.u8(*pressed as u8);
            }
            Msg::Mouse { x, y, kind, button, double, wheel } => {
                w.u16(t::MOUSE);
                w.i32(*x);
                w.i32(*y);
                w.u8(*kind);
                w.u8(*button);
                w.u8(*double as u8);
                w.i32(*wheel);
            }
            Msg::Focus(on) => {
                w.u16(t::FOCUS);
                w.u8(*on as u8);
            }
            Msg::CloseRequest => w.u16(t::CLOSE_REQ),
            Msg::Clip(s) => {
                w.u16(t::CLIP);
                w.str(s);
            }
            Msg::Setting { key, value } => {
                w.u16(t::SETTING);
                w.str(key);
                w.str(value);
            }
            Msg::GetSettings => w.u16(t::GET_SETTINGS),
            Msg::Capture { mode, delay } => {
                w.u16(t::CAPTURE);
                w.u8(*mode);
                w.u8(*delay);
            }
            Msg::Launch { program, arg } => {
                w.u16(t::LAUNCH);
                w.str(program);
                w.str(arg);
            }
            Msg::DragStart { kind, data, label } => {
                w.u16(t::DRAG_START);
                w.str(kind);
                w.str(data);
                w.str(label);
            }
            Msg::Fullscreen(on) => {
                w.u16(t::FULLSCREEN);
                w.u8(*on as u8);
            }
            Msg::GrabMouse(on) => {
                w.u16(t::GRAB_MOUSE);
                w.u8(*on as u8);
            }
            Msg::MouseRel { dx, dy } => {
                w.u16(t::MOUSE_REL);
                w.i32(*dx);
                w.i32(*dy);
            }
            Msg::Frame => w.u16(t::FRAME),
            Msg::Settings(s) => {
                w.u16(t::SETTINGS);
                w.str(s);
            }
            Msg::Captured(s) => {
                w.u16(t::CAPTURED);
                w.str(s);
            }
            Msg::Drop { x, y, kind, data } => {
                w.u16(t::DROP);
                w.i32(*x);
                w.i32(*y);
                w.str(kind);
                w.str(data);
            }
        }
        let len = (w.0.len() - 4) as u32;
        w.0[..4].copy_from_slice(&len.to_le_bytes());
        w.0
    }

    /// Tek bir iletinin gövdesini (tür + yük) çözer.
    fn decode_body(body: &[u8]) -> Option<Msg> {
        let mut r = R(body);
        let ty = r.u16()?;
        Some(match ty {
            t::CREATE => Msg::Create {
                version: r.u16()?,
                w: r.i32()?,
                h: r.i32()?,
                min_w: r.i32()?,
                min_h: r.i32()?,
                icon: r.u8()?,
                flags: r.u8()?,
                title: r.str()?,
            },
            t::ATTACH => Msg::Attach { w: r.i32()?, h: r.i32()? },
            t::DAMAGE => Msg::Damage { x: r.i32()?, y: r.i32()?, w: r.i32()?, h: r.i32()? },
            t::TITLE => Msg::Title(r.str()?),
            t::CLOSE => Msg::Close,
            t::RUN => Msg::Run { hold: r.u8()? != 0, title: r.str()?, cmd: r.str()? },
            t::OPEN => Msg::Open(r.str()?),
            t::CLIP_SET => Msg::ClipSet(r.str()?),
            t::CLIP_GET => Msg::ClipGet,
            t::NOTIFY => Msg::Notify { title: r.str()?, body: r.str()? },
            t::WELCOME => Msg::Welcome { screen_w: r.i32()?, screen_h: r.i32()? },
            t::CONFIGURE => Msg::Configure { w: r.i32()?, h: r.i32()? },
            t::KEY => Msg::Key { code: r.u16()?, ch: r.u32()?, mods: r.u8()?, pressed: r.u8()? != 0 },
            t::MOUSE => Msg::Mouse {
                x: r.i32()?,
                y: r.i32()?,
                kind: r.u8()?,
                button: r.u8()?,
                double: r.u8()? != 0,
                wheel: r.i32()?,
            },
            t::FOCUS => Msg::Focus(r.u8()? != 0),
            t::CLOSE_REQ => Msg::CloseRequest,
            t::CLIP => Msg::Clip(r.str()?),
            t::SETTING => Msg::Setting { key: r.str()?, value: r.str()? },
            t::GET_SETTINGS => Msg::GetSettings,
            t::CAPTURE => Msg::Capture { mode: r.u8()?, delay: r.u8()? },
            t::LAUNCH => Msg::Launch { program: r.str()?, arg: r.str()? },
            t::DRAG_START => Msg::DragStart { kind: r.str()?, data: r.str()?, label: r.str()? },
            t::FULLSCREEN => Msg::Fullscreen(r.u8()? != 0),
            t::GRAB_MOUSE => Msg::GrabMouse(r.u8()? != 0),
            t::MOUSE_REL => Msg::MouseRel { dx: r.i32()?, dy: r.i32()? },
            t::FRAME => Msg::Frame,
            t::SETTINGS => Msg::Settings(r.str()?),
            t::CAPTURED => Msg::Captured(r.str()?),
            t::DROP => Msg::Drop { x: r.i32()?, y: r.i32()?, kind: r.str()?, data: r.str()? },
            _ => return None,
        })
    }
}

/// Akıştan gelen baytları iletilere ayıran tampon.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
    /// Bozuk ya da çok büyük ileti görüldü: bağlantı kapatılmalı
    pub broken: bool,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Sıradaki tam ileti. Tanınmayan tür atlanır; bozuk çerçevede `broken`.
    pub fn next(&mut self) -> Option<Msg> {
        loop {
            if self.broken || self.buf.len() < 4 {
                return None;
            }
            let len = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
            if !(2..=MAX_MSG).contains(&len) {
                self.broken = true;
                return None;
            }
            if self.buf.len() < 4 + len {
                return None;
            }
            let msg = Msg::decode_body(&self.buf[4..4 + len]);
            self.buf.drain(..4 + len);
            if msg.is_some() {
                return msg;
            }
        }
    }
}
