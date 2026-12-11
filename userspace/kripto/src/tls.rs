//! TLS 1.3 istemcisi (RFC 8446).
//!
//! Desteklenenler: TLS_AES_128_GCM_SHA256, TLS_AES_256_GCM_SHA384,
//! TLS_CHACHA20_POLY1305_SHA256; anahtar değişimi X25519 (sunucu isterse
//! HelloRetryRequest ile P-256); sunucu imzası ECDSA P-256/P-384 ve RSA-PSS;
//! sertifika zinciri ve ad doğrulama; ALPN; KeyUpdate; NewSessionTicket
//! yok sayılır. Oturum sürdürme (PSK) ve 0-RTT yoktur.

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::aes::AesGcm;
use crate::chacha;
use crate::ec::Curve;
use crate::hmac::{expand_label, hkdf_extract, hmac};
use crate::sha2::{AnyHash, HashAlg};
use crate::util::{Rng, ct_eq, wipe};
use crate::x509::{self, Certificate, PubKey, RootStore, SigAlg};
use crate::x25519;

/// Alttaki bağlantı (TCP soketi)
pub trait Transport {
    /// 0: bağlantı kapandı
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, String>;
    fn write_all(&mut self, data: &[u8]) -> Result<(), String>;
}

const CT_CCS: u8 = 20;
const CT_ALERT: u8 = 21;
const CT_HANDSHAKE: u8 = 22;
const CT_APP: u8 = 23;

const HS_CLIENT_HELLO: u8 = 1;
const HS_SERVER_HELLO: u8 = 2;
const HS_NEW_SESSION_TICKET: u8 = 4;
const HS_ENCRYPTED_EXTENSIONS: u8 = 8;
const HS_CERTIFICATE: u8 = 11;
const HS_CERTIFICATE_REQUEST: u8 = 13;
const HS_CERTIFICATE_VERIFY: u8 = 15;
const HS_FINISHED: u8 = 20;
const HS_KEY_UPDATE: u8 = 24;
const HS_MESSAGE_HASH: u8 = 254;

const GROUP_P256: u16 = 0x0017;
const GROUP_X25519: u16 = 0x001d;

/// HelloRetryRequest'in özel "random" değeri
const HRR_RANDOM: [u8; 32] = [
    0xcf, 0x21, 0xad, 0x74, 0xe5, 0x9a, 0x61, 0x11, 0xbe, 0x1d, 0x8c, 0x02, 0x1e, 0x65, 0xb8, 0x91, 0xc2, 0xa2, 0x11,
    0x16, 0x7a, 0xbb, 0x8c, 0x5e, 0x07, 0x9e, 0x09, 0xe2, 0xc8, 0xa8, 0x33, 0x9c,
];

const SIG_SCHEMES: [u16; 8] = [0x0403, 0x0503, 0x0804, 0x0805, 0x0806, 0x0401, 0x0501, 0x0601];

/// Bağlantı ayarları
pub struct Config<'a> {
    /// Sunucu adı (SNI ve sertifika denetimi)
    pub host: &'a str,
    pub roots: &'a RootStore,
    /// Şimdiki Unix zamanı (sertifika geçerliliği)
    pub now: i64,
    /// Sertifikayı denetleme (yalnız sınama için)
    pub insecure: bool,
    /// ALPN önerileri (ör. "http/1.1")
    pub alpn: &'a [&'a str],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Suite {
    Aes128GcmSha256,
    Aes256GcmSha384,
    Chacha20Poly1305Sha256,
}

impl Suite {
    fn from_id(id: u16) -> Option<Suite> {
        match id {
            0x1301 => Some(Suite::Aes128GcmSha256),
            0x1302 => Some(Suite::Aes256GcmSha384),
            0x1303 => Some(Suite::Chacha20Poly1305Sha256),
            _ => None,
        }
    }
    fn hash(self) -> HashAlg {
        if self == Suite::Aes256GcmSha384 { HashAlg::Sha384 } else { HashAlg::Sha256 }
    }
    fn key_len(self) -> usize {
        if self == Suite::Aes128GcmSha256 { 16 } else { 32 }
    }
    pub fn name(self) -> &'static str {
        match self {
            Suite::Aes128GcmSha256 => "TLS_AES_128_GCM_SHA256",
            Suite::Aes256GcmSha384 => "TLS_AES_256_GCM_SHA384",
            Suite::Chacha20Poly1305Sha256 => "TLS_CHACHA20_POLY1305_SHA256",
        }
    }
}

enum Aead {
    Aes(AesGcm),
    Chacha([u8; 32]),
}

/// Bir yönün kayıt anahtarları
struct Keys {
    aead: Aead,
    iv: [u8; 12],
    seq: u64,
    secret: Vec<u8>,
}

impl Keys {
    fn new(suite: Suite, secret: &[u8]) -> Keys {
        let h = suite.hash();
        let mut key = expand_label(h, secret, "key", &[], suite.key_len());
        let iv: [u8; 12] = expand_label(h, secret, "iv", &[], 12).try_into().unwrap();
        let aead = match suite {
            Suite::Chacha20Poly1305Sha256 => Aead::Chacha(key.clone().try_into().unwrap()),
            _ => Aead::Aes(AesGcm::new(&key)),
        };
        wipe(&mut key);
        Keys { aead, iv, seq: 0, secret: secret.to_vec() }
    }

    fn nonce(&self) -> [u8; 12] {
        let mut n = self.iv;
        for (i, b) in self.seq.to_be_bytes().iter().enumerate() {
            n[4 + i] ^= b;
        }
        n
    }

    fn seal(&mut self, aad: &[u8], pt: &[u8]) -> Vec<u8> {
        let n = self.nonce();
        self.seq += 1;
        match &self.aead {
            Aead::Aes(g) => g.seal(&n, aad, pt),
            Aead::Chacha(k) => chacha::seal(k, &n, aad, pt),
        }
    }

    fn open(&mut self, aad: &[u8], ct: &[u8]) -> Option<Vec<u8>> {
        let n = self.nonce();
        self.seq += 1;
        match &self.aead {
            Aead::Aes(g) => g.open(&n, aad, ct),
            Aead::Chacha(k) => chacha::open(k, &n, aad, ct),
        }
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        wipe(&mut self.secret);
        if let Aead::Chacha(k) = &mut self.aead {
            wipe(k);
        }
    }
}

/// Bağlantı hakkında bilgi
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub suite: &'static str,
    pub group: &'static str,
    pub alpn: Option<String>,
    pub subject: String,
    pub issuer: String,
    pub not_after: i64,
    pub verified: bool,
}

/// Bağlı TLS istemcisi
pub struct Client<T: Transport> {
    t: T,
    suite: Suite,
    rx: Option<Keys>,
    tx: Option<Keys>,
    rbuf: Vec<u8>,
    /// Çözülmüş uygulama verisi
    app: Vec<u8>,
    app_pos: usize,
    /// Parçalı el sıkışma iletileri
    hs_buf: Vec<u8>,
    closed: bool,
    pub info: Info,
}

fn put_u16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn put_u24(v: &mut Vec<u8>, x: usize) {
    v.extend_from_slice(&[(x >> 16) as u8, (x >> 8) as u8, x as u8]);
}

/// 2 bayt uzunluk önekli blok
fn vec16(v: &mut Vec<u8>, body: &[u8]) {
    put_u16(v, body.len() as u16);
    v.extend_from_slice(body);
}

fn ext(v: &mut Vec<u8>, ty: u16, body: &[u8]) {
    put_u16(v, ty);
    vec16(v, body);
}

/// Basit bayt okuyucu
struct Rd<'a> {
    d: &'a [u8],
}

impl<'a> Rd<'a> {
    fn u8(&mut self) -> Result<u8, String> {
        let (&b, rest) = self.d.split_first().ok_or("kısa ileti")?;
        self.d = rest;
        Ok(b)
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(((self.u8()? as u16) << 8) | self.u8()? as u16)
    }
    fn u24(&mut self) -> Result<usize, String> {
        Ok(((self.u8()? as usize) << 16) | ((self.u8()? as usize) << 8) | self.u8()? as usize)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.d.len() < n {
            return Err("kısa ileti".to_string());
        }
        let (a, b) = self.d.split_at(n);
        self.d = b;
        Ok(a)
    }
    fn vec8(&mut self) -> Result<&'a [u8], String> {
        let n = self.u8()? as usize;
        self.take(n)
    }
    fn vec16(&mut self) -> Result<&'a [u8], String> {
        let n = self.u16()? as usize;
        self.take(n)
    }
    fn vec24(&mut self) -> Result<&'a [u8], String> {
        let n = self.u24()?;
        self.take(n)
    }
}

fn alert_text(code: u8) -> &'static str {
    match code {
        0 => "bağlantı kapatıldı",
        10 => "beklenmeyen ileti",
        20 => "hatalı kayıt doğrulaması",
        40 => "el sıkışma başarısız",
        42 => "hatalı sertifika",
        43 => "desteklenmeyen sertifika",
        44 => "sertifika iptal edilmiş",
        45 => "sertifika süresi dolmuş",
        46 => "bilinmeyen sertifika sorunu",
        47 => "geçersiz parametre",
        48 => "bilinmeyen sertifika yetkilisi",
        50 => "çözümleme hatası",
        51 => "şifre çözme hatası",
        70 => "protokol sürümü desteklenmiyor",
        71 => "yetersiz güvenlik",
        80 => "sunucu iç hatası",
        109 => "eksik uzantı",
        110 => "desteklenmeyen uzantı",
        112 => "bilinmeyen sunucu adı",
        116 => "sertifika gerekli",
        120 => "uygulama protokolü yok",
        _ => "bilinmeyen uyarı",
    }
}

/// İstemcinin anahtar paylaşımı
enum Share {
    X25519([u8; 32]),
    P256(Vec<u8>),
}

impl Share {
    fn new(group: u16, rng: &mut dyn Rng) -> Share {
        if group == GROUP_P256 {
            // [1, n-1] aralığında skaler: 32 rastgele bayt (üst bit temizlenmiş) yeterince düzgün
            let mut k = [0u8; 32];
            rng.fill(&mut k);
            k[0] &= 0x7f;
            k[31] |= 1;
            Share::P256(k.to_vec())
        } else {
            let mut k = [0u8; 32];
            rng.fill(&mut k);
            Share::X25519(k)
        }
    }
    fn group(&self) -> u16 {
        match self {
            Share::X25519(_) => GROUP_X25519,
            Share::P256(_) => GROUP_P256,
        }
    }
    fn public(&self) -> Vec<u8> {
        match self {
            Share::X25519(k) => x25519::public_key(k).to_vec(),
            Share::P256(k) => Curve::P256.public_key(k).unwrap_or_default(),
        }
    }
    fn shared(&self, peer: &[u8]) -> Result<Vec<u8>, String> {
        match self {
            Share::X25519(k) => {
                let p: [u8; 32] = peer.try_into().map_err(|_| "hatalı X25519 anahtarı")?;
                let s = x25519::x25519(k, &p);
                if s.iter().all(|&b| b == 0) {
                    return Err("hatalı X25519 anahtarı".to_string());
                }
                Ok(s.to_vec())
            }
            Share::P256(k) => Curve::P256.ecdh(k, peer).ok_or_else(|| "hatalı P-256 anahtarı".to_string()),
        }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        match self {
            Share::X25519(k) => wipe(k),
            Share::P256(k) => wipe(k),
        }
    }
}

fn client_hello(cfg: &Config, random: &[u8; 32], session_id: &[u8; 32], share: &Share, cookie: Option<&[u8]>) -> Vec<u8> {
    let mut b = Vec::new();
    put_u16(&mut b, 0x0303);
    b.extend_from_slice(random);
    b.push(32);
    b.extend_from_slice(session_id);
    vec16(&mut b, &[0x13, 0x01, 0x13, 0x03, 0x13, 0x02]);
    b.extend_from_slice(&[1, 0]); // sıkıştırma: yok

    let mut exts = Vec::new();
    // server_name (IP adresi için gönderilmez)
    let is_ip = cfg.host.split('.').count() == 4 && cfg.host.split('.').all(|p| p.parse::<u8>().is_ok());
    if !is_ip && !cfg.host.is_empty() {
        let mut list = vec![0u8];
        vec16(&mut list, cfg.host.as_bytes());
        let mut sn = Vec::new();
        vec16(&mut sn, &list);
        ext(&mut exts, 0, &sn);
    }
    // supported_groups
    let mut g = Vec::new();
    vec16(&mut g, &[0x00, 0x1d, 0x00, 0x17]);
    ext(&mut exts, 10, &g);
    // signature_algorithms
    let mut sa = Vec::new();
    for s in SIG_SCHEMES {
        put_u16(&mut sa, s);
    }
    let mut sab = Vec::new();
    vec16(&mut sab, &sa);
    ext(&mut exts, 13, &sab);
    // ALPN
    if !cfg.alpn.is_empty() {
        let mut l = Vec::new();
        for p in cfg.alpn {
            l.push(p.len() as u8);
            l.extend_from_slice(p.as_bytes());
        }
        let mut a = Vec::new();
        vec16(&mut a, &l);
        ext(&mut exts, 16, &a);
    }
    // supported_versions: yalnız TLS 1.3
    ext(&mut exts, 43, &[2, 0x03, 0x04]);
    // psk_key_exchange_modes (bazı sunucular bekler)
    ext(&mut exts, 45, &[1, 1]);
    // cookie (HelloRetryRequest'ten)
    if let Some(c) = cookie {
        let mut cb = Vec::new();
        vec16(&mut cb, c);
        ext(&mut exts, 44, &cb);
    }
    // key_share
    let mut ks = Vec::new();
    put_u16(&mut ks, share.group());
    vec16(&mut ks, &share.public());
    let mut ksl = Vec::new();
    vec16(&mut ksl, &ks);
    ext(&mut exts, 51, &ksl);

    vec16(&mut b, &exts);
    let mut msg = vec![HS_CLIENT_HELLO];
    put_u24(&mut msg, b.len());
    msg.extend_from_slice(&b);
    msg
}

impl<T: Transport> Client<T> {
    /// El sıkışmayı yapar; başarılıysa uygulama verisine hazır istemci döner
    pub fn connect(t: T, cfg: &Config, rng: &mut dyn Rng) -> Result<Client<T>, String> {
        let mut c = Client {
            t,
            suite: Suite::Aes128GcmSha256,
            rx: None,
            tx: None,
            rbuf: Vec::new(),
            app: Vec::new(),
            app_pos: 0,
            hs_buf: Vec::new(),
            closed: false,
            info: Info::default(),
        };
        c.handshake(cfg, rng)?;
        Ok(c)
    }

    fn send_record(&mut self, ty: u8, data: &[u8]) -> Result<(), String> {
        for chunk in data.chunks(16384).chain(if data.is_empty() { Some(&[][..]) } else { None }) {
            let rec = match &mut self.tx {
                None => {
                    let mut r = vec![ty, 3, if ty == CT_HANDSHAKE { 1 } else { 3 }];
                    put_u16(&mut r, chunk.len() as u16);
                    r.extend_from_slice(chunk);
                    r
                }
                Some(k) => {
                    let mut inner = chunk.to_vec();
                    inner.push(ty);
                    let len = inner.len() + 16;
                    let hdr = [CT_APP, 3, 3, (len >> 8) as u8, len as u8];
                    let ct = k.seal(&hdr, &inner);
                    let mut r = hdr.to_vec();
                    r.extend_from_slice(&ct);
                    r
                }
            };
            self.t.write_all(&rec)?;
        }
        Ok(())
    }

    /// Bir kayıt okur: (içerik türü, düz metin)
    fn read_record(&mut self) -> Result<(u8, Vec<u8>), String> {
        loop {
            if self.rbuf.len() >= 5 {
                let len = ((self.rbuf[3] as usize) << 8) | self.rbuf[4] as usize;
                if len > 16384 + 256 {
                    return Err("çok büyük TLS kaydı".to_string());
                }
                if self.rbuf.len() >= 5 + len {
                    let hdr: [u8; 5] = self.rbuf[..5].try_into().unwrap();
                    let body: Vec<u8> = self.rbuf[5..5 + len].to_vec();
                    self.rbuf.drain(..5 + len);
                    let ty = hdr[0];
                    if ty == CT_CCS {
                        continue; // uyumluluk için gönderilir, yok sayılır
                    }
                    if ty == CT_APP
                        && let Some(k) = &mut self.rx
                    {
                        let mut pt = k.open(&hdr, &body).ok_or("TLS kaydı doğrulanamadı (bozuk veri)")?;
                        while pt.last() == Some(&0) {
                            pt.pop();
                        }
                        let inner = pt.pop().ok_or("boş TLS kaydı")?;
                        return Ok((inner, pt));
                    }
                    if self.rx.is_some() && ty != CT_ALERT {
                        return Err("şifresiz kayıt beklenmiyordu".to_string());
                    }
                    return Ok((ty, body));
                }
            }
            let mut buf = [0u8; 8192];
            let n = self.t.read(&mut buf)?;
            if n == 0 {
                return Err("sunucu bağlantıyı kapattı".to_string());
            }
            self.rbuf.extend_from_slice(&buf[..n]);
        }
    }

    /// Bir el sıkışma iletisi (tür, gövde, tam ileti)
    fn read_handshake(&mut self) -> Result<(u8, Vec<u8>, Vec<u8>), String> {
        loop {
            if self.hs_buf.len() >= 4 {
                let len = ((self.hs_buf[1] as usize) << 16) | ((self.hs_buf[2] as usize) << 8) | self.hs_buf[3] as usize;
                if len > 1 << 20 {
                    return Err("çok büyük el sıkışma iletisi".to_string());
                }
                if self.hs_buf.len() >= 4 + len {
                    let full: Vec<u8> = self.hs_buf.drain(..4 + len).collect();
                    return Ok((full[0], full[4..].to_vec(), full));
                }
            }
            let (ty, data) = self.read_record()?;
            match ty {
                CT_HANDSHAKE => self.hs_buf.extend_from_slice(&data),
                CT_ALERT => return Err(alert_err(&data)),
                _ => return Err("el sıkışma sırasında beklenmeyen kayıt".to_string()),
            }
        }
    }

    fn handshake(&mut self, cfg: &Config, rng: &mut dyn Rng) -> Result<(), String> {
        let mut random = [0u8; 32];
        rng.fill(&mut random);
        let mut sid = [0u8; 32];
        rng.fill(&mut sid);
        let mut share = Share::new(GROUP_X25519, rng);
        let ch = client_hello(cfg, &random, &sid, &share, None);
        self.send_record(CT_HANDSHAKE, &ch)?;
        let mut transcript_msgs: Vec<Vec<u8>> = vec![ch];
        let mut retried = false;

        // ServerHello (ya da HelloRetryRequest)
        let (server_key, suite) = loop {
            let (ty, body, full) = self.read_handshake()?;
            if ty != HS_SERVER_HELLO {
                return Err("ServerHello bekleniyordu".to_string());
            }
            let mut r = Rd { d: &body };
            let ver = r.u16()?;
            let srandom = r.take(32)?;
            let echo = r.vec8()?;
            let suite_id = r.u16()?;
            let _comp = r.u8()?;
            let exts = r.vec16()?;
            if ver != 0x0303 || echo != sid {
                return Err("hatalı ServerHello".to_string());
            }
            let suite = Suite::from_id(suite_id).ok_or("sunucu desteklenmeyen şifre takımı seçti")?;
            let mut version = 0u16;
            let mut key: Option<(u16, Vec<u8>)> = None;
            let mut cookie: Option<Vec<u8>> = None;
            let mut sel_group: Option<u16> = None;
            let is_hrr = srandom == HRR_RANDOM;
            let mut e = Rd { d: exts };
            while !e.d.is_empty() {
                let et = e.u16()?;
                let ed = e.vec16()?;
                let mut x = Rd { d: ed };
                match et {
                    43 => version = x.u16()?,
                    51 if is_hrr => sel_group = Some(x.u16()?),
                    51 => {
                        let g = x.u16()?;
                        key = Some((g, x.vec16()?.to_vec()));
                    }
                    44 => cookie = Some(x.vec16()?.to_vec()),
                    _ => {}
                }
            }
            if version != 0x0304 {
                return Err("sunucu TLS 1.3 desteklemiyor".to_string());
            }
            if is_hrr {
                if retried {
                    return Err("ikinci HelloRetryRequest".to_string());
                }
                retried = true;
                let g = sel_group.unwrap_or(GROUP_X25519);
                if g != GROUP_X25519 && g != GROUP_P256 {
                    return Err("sunucu desteklenmeyen anahtar grubu istedi".to_string());
                }
                // Döküm: ilk ClientHello'nun özeti "message_hash" iletisiyle değiştirilir
                let h0 = suite.hash().digest(&transcript_msgs[0]);
                let mut mh = vec![HS_MESSAGE_HASH, 0, 0, h0.len() as u8];
                mh.extend_from_slice(&h0);
                transcript_msgs = vec![mh, full];
                share = Share::new(g, rng);
                let ch2 = client_hello(cfg, &random, &sid, &share, cookie.as_deref());
                self.send_record(CT_HANDSHAKE, &ch2)?;
                transcript_msgs.push(ch2);
                continue;
            }
            transcript_msgs.push(full);
            let (g, k) = key.ok_or("sunucu anahtar paylaşımı göndermedi")?;
            if g != share.group() {
                return Err("sunucu önerilmeyen grubu kullandı".to_string());
            }
            break (k, suite);
        };
        self.suite = suite;
        let h = suite.hash();
        let mut th = AnyHash::new(h);
        for m in &transcript_msgs {
            th.update(m);
        }
        self.info.suite = suite.name();
        self.info.group = if share.group() == GROUP_X25519 { "x25519" } else { "secp256r1" };

        // Anahtar takvimi
        let hl = h.len();
        let zero = vec![0u8; hl];
        let mut shared = share.shared(&server_key)?;
        let early = hkdf_extract(h, &[], &zero);
        let derived = expand_label(h, &early, "derived", &h.digest(&[]), hl);
        let hs_secret = hkdf_extract(h, &derived, &shared);
        wipe(&mut shared);
        let hello_hash = th.current();
        let c_hs = expand_label(h, &hs_secret, "c hs traffic", &hello_hash, hl);
        let s_hs = expand_label(h, &hs_secret, "s hs traffic", &hello_hash, hl);
        self.rx = Some(Keys::new(suite, &s_hs));

        // Şifreli el sıkışma: EncryptedExtensions, [CertificateRequest], Certificate, CertificateVerify, Finished
        let mut chain: Vec<Certificate> = Vec::new();
        let mut cert_requested = false;
        let mut cert_request_ctx: Vec<u8> = Vec::new();
        let mut got_ee = false;
        let mut verified_sig = false;
        loop {
            let (ty, body, full) = self.read_handshake()?;
            match ty {
                HS_ENCRYPTED_EXTENSIONS => {
                    let mut r = Rd { d: &body };
                    let mut e = Rd { d: r.vec16()? };
                    while !e.d.is_empty() {
                        let et = e.u16()?;
                        let ed = e.vec16()?;
                        if et == 16 {
                            let mut x = Rd { d: ed };
                            let mut l = Rd { d: x.vec16()? };
                            let p = l.vec8()?;
                            self.info.alpn = Some(String::from_utf8_lossy(p).into_owned());
                        }
                    }
                    got_ee = true;
                    th.update(&full);
                }
                HS_CERTIFICATE_REQUEST => {
                    let mut r = Rd { d: &body };
                    cert_request_ctx = r.vec8()?.to_vec();
                    cert_requested = true;
                    th.update(&full);
                }
                HS_CERTIFICATE => {
                    if !got_ee {
                        return Err("EncryptedExtensions bekleniyordu".to_string());
                    }
                    let mut r = Rd { d: &body };
                    r.vec8()?;
                    let mut list = Rd { d: r.vec24()? };
                    while !list.d.is_empty() {
                        let der = list.vec24()?;
                        list.vec16()?; // sertifika uzantıları
                        match Certificate::from_der(der) {
                            Some(c) => chain.push(c),
                            None if chain.is_empty() => return Err("sunucu sertifikası okunamadı".to_string()),
                            None => {} // anlaşılmayan ara sertifika: atla
                        }
                    }
                    let leaf = chain.first().ok_or("sunucu sertifika göndermedi")?;
                    self.info.subject = leaf.subject_cn.clone();
                    self.info.issuer = leaf.issuer_cn.clone();
                    self.info.not_after = leaf.not_after;
                    if !cfg.insecure {
                        x509::verify_chain(&chain, cfg.roots, cfg.host, cfg.now)?;
                        self.info.verified = true;
                    }
                    th.update(&full);
                }
                HS_CERTIFICATE_VERIFY => {
                    let leaf = chain.first().ok_or("sertifikasız CertificateVerify")?;
                    let mut r = Rd { d: &body };
                    let scheme = r.u16()?;
                    let sig = r.vec16()?;
                    let alg = match scheme {
                        0x0403 => SigAlg::Ecdsa(HashAlg::Sha256),
                        0x0503 => SigAlg::Ecdsa(HashAlg::Sha384),
                        0x0804 => SigAlg::RsaPss(HashAlg::Sha256),
                        0x0805 => SigAlg::RsaPss(HashAlg::Sha384),
                        0x0806 => SigAlg::RsaPss(HashAlg::Sha512),
                        _ => return Err("sunucu desteklenmeyen imza türü kullandı".to_string()),
                    };
                    // ECDSA şemaları eğriye bağlıdır
                    match (&leaf.key, scheme) {
                        (Some(PubKey::Ec(crate::ec::Curve::P256, _)), 0x0403)
                        | (Some(PubKey::Ec(crate::ec::Curve::P384, _)), 0x0503)
                        | (Some(PubKey::Rsa(_)), 0x0804..=0x0806) => {}
                        _ => return Err("imza türü sertifika anahtarıyla uyuşmuyor".to_string()),
                    }
                    let mut content = vec![0x20u8; 64];
                    content.extend_from_slice(b"TLS 1.3, server CertificateVerify\0");
                    content.extend_from_slice(&th.current());
                    let key = leaf.key.as_ref().ok_or("sertifika anahtarı desteklenmiyor")?;
                    if !x509::verify_signature(key, Some(alg), &content, sig) {
                        return Err("sunucu imzası doğrulanamadı".to_string());
                    }
                    verified_sig = true;
                    th.update(&full);
                }
                HS_FINISHED => {
                    if !verified_sig {
                        return Err("sunucu kimliğini kanıtlamadı".to_string());
                    }
                    let fk = expand_label(h, &s_hs, "finished", &[], hl);
                    let expect = hmac(h, &fk, &th.current());
                    if !ct_eq(&expect, &body) {
                        return Err("sunucu Finished doğrulanamadı".to_string());
                    }
                    th.update(&full);
                    break;
                }
                _ => return Err("beklenmeyen el sıkışma iletisi".to_string()),
            }
        }

        // Uygulama anahtarları (sunucu Finished'e kadarki döküm)
        let fin_hash = th.current();
        let derived2 = expand_label(h, &hs_secret, "derived", &h.digest(&[]), hl);
        let master = hkdf_extract(h, &derived2, &zero);
        let c_ap = expand_label(h, &master, "c ap traffic", &fin_hash, hl);
        let s_ap = expand_label(h, &master, "s ap traffic", &fin_hash, hl);

        // İstemci: uyumluluk CCS, (istenmişse boş Certificate), Finished
        self.t.write_all(&[CT_CCS, 3, 3, 0, 1, 1])?;
        self.tx = Some(Keys::new(suite, &c_hs));
        if cert_requested {
            let mut body = Vec::new();
            body.push(cert_request_ctx.len() as u8);
            body.extend_from_slice(&cert_request_ctx);
            put_u24(&mut body, 0);
            let mut m = vec![HS_CERTIFICATE];
            put_u24(&mut m, body.len());
            m.extend_from_slice(&body);
            th.update(&m);
            self.send_record(CT_HANDSHAKE, &m)?;
        }
        let fk = expand_label(h, &c_hs, "finished", &[], hl);
        let vd = hmac(h, &fk, &th.current());
        let mut fin = vec![HS_FINISHED];
        put_u24(&mut fin, vd.len());
        fin.extend_from_slice(&vd);
        self.send_record(CT_HANDSHAKE, &fin)?;

        self.tx = Some(Keys::new(suite, &c_ap));
        self.rx = Some(Keys::new(suite, &s_ap));
        Ok(())
    }

    fn next_secret(&self, secret: &[u8]) -> Vec<u8> {
        let h = self.suite.hash();
        expand_label(h, secret, "traffic upd", &[], h.len())
    }

    /// Uygulama verisi okur; 0 bağlantının kapandığı anlamına gelir
    pub fn read(&mut self, out: &mut [u8]) -> Result<usize, String> {
        loop {
            if self.app_pos < self.app.len() {
                let n = (self.app.len() - self.app_pos).min(out.len());
                out[..n].copy_from_slice(&self.app[self.app_pos..self.app_pos + n]);
                self.app_pos += n;
                return Ok(n);
            }
            if self.closed {
                return Ok(0);
            }
            let (ty, data) = match self.read_record() {
                Ok(r) => r,
                // close_notify'sız kapanış: çoğu HTTP sunucusu böyle yapar
                Err(e) if e == "sunucu bağlantıyı kapattı" => {
                    self.closed = true;
                    return Ok(0);
                }
                Err(e) => return Err(e),
            };
            match ty {
                CT_APP => {
                    self.app = data;
                    self.app_pos = 0;
                }
                CT_ALERT => {
                    if data.len() >= 2 && data[1] == 0 {
                        self.closed = true;
                        return Ok(0);
                    }
                    return Err(alert_err(&data));
                }
                CT_HANDSHAKE => {
                    self.hs_buf.extend_from_slice(&data);
                    while self.hs_buf.len() >= 4 {
                        let len =
                            ((self.hs_buf[1] as usize) << 16) | ((self.hs_buf[2] as usize) << 8) | self.hs_buf[3] as usize;
                        if self.hs_buf.len() < 4 + len {
                            break;
                        }
                        let msg: Vec<u8> = self.hs_buf.drain(..4 + len).collect();
                        match msg[0] {
                            HS_NEW_SESSION_TICKET => {}
                            HS_KEY_UPDATE => {
                                let requested = msg.get(4).copied() == Some(1);
                                let rx = self.rx.as_ref().ok_or("anahtar yok")?;
                                let ns = self.next_secret(&rx.secret);
                                self.rx = Some(Keys::new(self.suite, &ns));
                                if requested {
                                    self.send_record(CT_HANDSHAKE, &[HS_KEY_UPDATE, 0, 0, 1, 0])?;
                                    let tx = self.tx.as_ref().ok_or("anahtar yok")?;
                                    let ns = self.next_secret(&tx.secret);
                                    self.tx = Some(Keys::new(self.suite, &ns));
                                }
                            }
                            _ => return Err("bağlantı sonrası beklenmeyen el sıkışma iletisi".to_string()),
                        }
                    }
                }
                _ => return Err("beklenmeyen kayıt türü".to_string()),
            }
        }
    }

    pub fn write(&mut self, data: &[u8]) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        self.send_record(CT_APP, data)
    }

    /// close_notify gönderir
    pub fn close(&mut self) {
        let _ = self.send_record(CT_ALERT, &[1, 0]);
    }

    pub fn transport(&mut self) -> &mut T {
        &mut self.t
    }
}

fn alert_err(d: &[u8]) -> String {
    let code = d.get(1).copied().unwrap_or(255);
    alloc::format!("sunucu uyarısı: {} ({code})", alert_text(code))
}
