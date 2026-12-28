//! SSH aktarım katmanı (RFC 4253): sürüm satırı, anahtar değişimi, şifreli
//! paketler. Soket bilmez: gelen baytlar `feed` ile verilir, gidecekler
//! `out` tamponunda birikir. İstemci ve sunucu aynı koddur.
//!
//! Terrapin'e karşı "strict kex" uygulanır; veri çoğaldıkça ya da karşı taraf
//! isteyince anahtarlar kendiliğinden yenilenir.

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::keys::{self, Private};
use super::wire::{Reader, Writer};
use crate::crypto::aes_gcm::{Aes, AesGcm};
use crate::crypto::chacha20poly1305::{chacha20_block, chacha20_xor, poly1305};
use crate::crypto::constant_time_eq;
use crate::crypto::ecdsa::{self, Curve};
use crate::crypto::hmac::hmac;
use crate::crypto::sha2::{Hash, Sha256, Sha384, Sha512};
use crate::crypto::x25519;

/// Rastgele bayt kaynağı
pub type Random = fn(&mut [u8]);

pub mod msg {
    pub const DISCONNECT: u8 = 1;
    pub const IGNORE: u8 = 2;
    pub const UNIMPLEMENTED: u8 = 3;
    pub const DEBUG: u8 = 4;
    pub const SERVICE_REQUEST: u8 = 5;
    pub const SERVICE_ACCEPT: u8 = 6;
    pub const EXT_INFO: u8 = 7;
    pub const KEXINIT: u8 = 20;
    pub const NEWKEYS: u8 = 21;
    pub const KEX_INIT: u8 = 30;
    pub const KEX_REPLY: u8 = 31;
}

const KEX: [&str; 4] = ["curve25519-sha256", "curve25519-sha256@libssh.org", "ecdh-sha2-nistp256", "ecdh-sha2-nistp384"];
pub const CIPHERS: [&str; 5] = ["chacha20-poly1305@openssh.com", "aes256-gcm@openssh.com", "aes128-gcm@openssh.com", "aes256-ctr", "aes128-ctr"];
const MACS: [&str; 4] = ["hmac-sha2-256-etm@openssh.com", "hmac-sha2-512-etm@openssh.com", "hmac-sha2-256", "hmac-sha2-512"];

/// En büyük paket (RFC 35000 ister; OpenSSH 256 KiB'a izin verir)
const MAX_PACKET: usize = 256 * 1024;
/// Bu kadar bayttan sonra anahtarlar yenilenir
const REKEY_BYTES: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Karşı taraf SSH konuşmuyor ya da bozuk veri
    Protocol(&'static str),
    /// Ortak algoritma yok: hangi tür ve karşının önerileri
    NoCommon(&'static str, String),
    /// Sunucunun imzası ya da bir paketin doğrulaması tutmadı
    Integrity,
    /// Karşı taraf bağlantıyı bitirdi
    Disconnected(u32, String),
}

#[derive(Debug)]
pub enum Event {
    /// Sunucu kimliğini kanıtladı: anahtarının güvenilirliğine uygulama karar verir
    HostKey(Vec<u8>),
    /// Anahtar değişimi bitti (ilki), kimlik doğrulama başlayabilir
    Ready,
    Packet(Vec<u8>),
}

enum Cipher {
    Plain,
    ChaCha { main: [u8; 32], head: [u8; 32] },
    Gcm { key: AesGcm, iv: [u8; 12] },
    Ctr { aes: Aes, n: u128, mac: Mac },
}

struct Mac {
    key: Vec<u8>,
    wide: bool,
    /// Önce şifrele, sonra doğrula
    etm: bool,
}

impl Mac {
    fn len(&self) -> usize {
        if self.wide { 64 } else { 32 }
    }

    fn tag(&self, seq: u32, data: &[u8]) -> Vec<u8> {
        let all = [&seq.to_be_bytes(), data].concat();
        if self.wide { hmac::<Sha512>(&self.key, &all) } else { hmac::<Sha256>(&self.key, &all) }
    }
}

fn ctr(aes: &Aes, n: &mut u128, data: &mut [u8]) {
    for c in data.chunks_mut(16) {
        let mut b = n.to_be_bytes();
        aes.encrypt_block(&mut b);
        c.iter_mut().zip(b).for_each(|(a, b)| *a ^= b);
        *n = n.wrapping_add(1);
    }
}

fn nonce(seq: u32) -> [u8; 12] {
    let mut n = [0; 12];
    n[8..].copy_from_slice(&seq.to_be_bytes());
    n
}

/// Tek yönün durumu
struct Way {
    cipher: Cipher,
    seq: u32,
    bytes: u64,
    /// Okurken: çözülmüş ilk blok (`aes-ctr`, şifrele-ve-doğrula)
    head: Option<Vec<u8>>,
}

impl Way {
    fn new() -> Way {
        Way { cipher: Cipher::Plain, seq: 0, bytes: 0, head: None }
    }

    fn step(&mut self, n: usize) {
        self.seq = self.seq.wrapping_add(1);
        self.bytes += n as u64;
    }

    fn seal(&mut self, payload: &[u8], random: Random, out: &mut Vec<u8>) {
        // Uzunluk alanı şifre bloğuna katılmıyorsa dolgu onsuz hesaplanır
        let (block, open) = match &self.cipher {
            Cipher::Plain => (8, false),
            Cipher::ChaCha { .. } => (8, true),
            Cipher::Gcm { .. } => (16, true),
            Cipher::Ctr { mac, .. } => (16, mac.etm),
        };
        let used = payload.len() + 1 + if open { 0 } else { 4 };
        let mut pad = block - used % block;
        if pad < 4 {
            pad += block;
        }
        let mut p = Vec::with_capacity(used + pad + 4);
        p.put_u32((1 + payload.len() + pad) as u32);
        p.push(pad as u8);
        p.extend_from_slice(payload);
        let at = p.len();
        p.resize(at + pad, 0);
        random(&mut p[at..]);
        let seq = self.seq;
        match &mut self.cipher {
            Cipher::Plain => {}
            Cipher::ChaCha { main, head } => {
                let n = nonce(seq);
                chacha20_xor(head, 0, &n, &mut p[..4]);
                chacha20_xor(main, 1, &n, &mut p[4..]);
                let one: [u8; 32] = chacha20_block(main, 0, &n)[..32].try_into().unwrap();
                let tag = poly1305(&one, &p);
                p.extend_from_slice(&tag);
            }
            Cipher::Gcm { key, iv } => {
                let sealed = key.seal(iv, &p[..4], &p[4..]);
                p.truncate(4);
                p.extend_from_slice(&sealed);
                bump(iv);
            }
            Cipher::Ctr { aes, n, mac } => {
                if mac.etm {
                    ctr(aes, n, &mut p[4..]);
                    let t = mac.tag(seq, &p);
                    p.extend_from_slice(&t);
                } else {
                    let t = mac.tag(seq, &p);
                    ctr(aes, n, &mut p);
                    p.extend_from_slice(&t);
                }
            }
        }
        self.step(p.len());
        out.extend_from_slice(&p);
    }

    /// Tampondaki ilk paketi açar: (yük, tüketilen bayt). None: veri eksik
    fn open(&mut self, b: &[u8]) -> Result<Option<(Vec<u8>, usize)>, Error> {
        let seq = self.seq;
        let first = if matches!(&self.cipher, Cipher::Ctr { mac, .. } if !mac.etm) { 16 } else { 4 };
        if b.len() < first {
            return Ok(None);
        }
        let mut head: [u8; 4] = b[..4].try_into().unwrap();
        match &mut self.cipher {
            Cipher::ChaCha { head: k, .. } => chacha20_xor(k, 0, &nonce(seq), &mut head),
            Cipher::Ctr { aes, n, mac } if !mac.etm => {
                let h = self.head.get_or_insert_with(|| {
                    let mut h = b[..16].to_vec();
                    ctr(aes, n, &mut h);
                    h
                });
                head.copy_from_slice(&h[..4]);
            }
            _ => {}
        }
        let len = u32::from_be_bytes(head) as usize;
        if !(5..=MAX_PACKET).contains(&len) {
            return Err(Error::Protocol("packet length"));
        }
        let tag = match &self.cipher {
            Cipher::Plain => 0,
            Cipher::ChaCha { .. } | Cipher::Gcm { .. } => 16,
            Cipher::Ctr { mac, .. } => mac.len(),
        };
        let all = 4 + len + tag;
        if b.len() < all {
            return Ok(None);
        }
        let (body, t) = (&b[..4 + len], &b[4 + len..all]);
        let p = match &mut self.cipher {
            Cipher::Plain => body[4..].to_vec(),
            Cipher::ChaCha { main, .. } => {
                let n = nonce(seq);
                let one: [u8; 32] = chacha20_block(main, 0, &n)[..32].try_into().unwrap();
                if !constant_time_eq(&poly1305(&one, body), t) {
                    return Err(Error::Integrity);
                }
                let mut p = body[4..].to_vec();
                chacha20_xor(main, 1, &n, &mut p);
                p
            }
            Cipher::Gcm { key, iv } => {
                let p = key.open(iv, &body[..4], &b[4..all]).ok_or(Error::Integrity)?;
                bump(iv);
                p
            }
            Cipher::Ctr { aes, n, mac } => {
                if mac.etm {
                    if !constant_time_eq(&mac.tag(seq, body), t) {
                        return Err(Error::Integrity);
                    }
                    let mut p = body[4..].to_vec();
                    ctr(aes, n, &mut p);
                    p
                } else {
                    if (4 + len) % 16 != 0 {
                        return Err(Error::Protocol("packet length"));
                    }
                    let mut p = self.head.take().unwrap_or_default();
                    p.extend_from_slice(&body[16..]);
                    ctr(aes, n, &mut p[16..]);
                    if !constant_time_eq(&mac.tag(seq, &p), t) {
                        return Err(Error::Integrity);
                    }
                    p.split_off(4)
                }
            }
        };
        let pad = p[0] as usize;
        if pad < 4 || pad + 1 >= p.len() {
            return Err(Error::Protocol("padding"));
        }
        let payload = p[1..p.len() - pad].to_vec();
        self.step(all);
        Ok(Some((payload, all)))
    }
}

/// GCM'in sayacı: son 8 bayt her pakette artar
fn bump(iv: &mut [u8; 12]) {
    let n = u64::from_be_bytes(iv[4..].try_into().unwrap()).wrapping_add(1);
    iv[4..].copy_from_slice(&n.to_be_bytes());
}

#[derive(Clone, Copy, PartialEq)]
enum Exchange {
    X25519,
    Nist(Curve),
}

/// Anlaşılan algoritmalar
#[derive(Clone, Debug)]
pub struct Agreed {
    pub kex: &'static str,
    pub host: &'static str,
    /// (istemciden sunucuya, sunucudan istemciye)
    pub cipher: (&'static str, &'static str),
    mac: (&'static str, &'static str),
}

enum Stage {
    /// Sürüm satırı bekleniyor
    Banner,
    /// Karşının KEXINIT'i bekleniyor
    Init,
    /// Anahtar değişimi: istemcide gizli değer
    Shared { secret: Vec<u8>, public: Vec<u8> },
    /// Yeni anahtarlar hazır, NEWKEYS bekleniyor
    Keys(Way),
    Open,
}

pub struct Transport {
    server: bool,
    random: Random,
    /// Sunucunun kimlik anahtarları
    host_keys: Vec<Private>,
    input: Vec<u8>,
    /// Sokete yazılacaklar
    pub out: Vec<u8>,
    read: Way,
    write: Way,
    stage: Stage,
    /// Anahtar değişimi sürerken bekleyen iletiler
    held: Vec<Vec<u8>>,
    events: VecDeque<Event>,
    version: String,
    pub peer_version: String,
    init: Vec<u8>,
    peer_init: Vec<u8>,
    sent_init: bool,
    strict: bool,
    first: bool,
    guess_wrong: bool,
    pub session_id: Vec<u8>,
    pub host_key: Vec<u8>,
    pub agreed: Option<Agreed>,
    /// Sunucunun tercih ettiği kimlik anahtarı türleri (`known_hosts`tan)
    pub prefer: Vec<String>,
    pub ciphers: Vec<&'static str>,
    pub macs: Vec<&'static str>,
    pub kex: Vec<&'static str>,
    /// Karşının kabul ettiği imza türleri (RFC 8308)
    pub signatures: Vec<String>,
    /// Bu kadar bayttan sonra anahtar yenileme (sınama için değiştirilebilir)
    pub rekey_bytes: u64,
}

fn hash(kex: &str, parts: &[u8]) -> Vec<u8> {
    if kex.ends_with("nistp384") { Sha384::digest(parts) } else { Sha256::digest(parts) }
}

impl Transport {
    pub fn client(random: Random) -> Transport {
        Self::new(false, random, Vec::new())
    }

    pub fn server(random: Random, host_keys: Vec<Private>) -> Transport {
        Self::new(true, random, host_keys)
    }

    fn new(server: bool, random: Random, host_keys: Vec<Private>) -> Transport {
        let version = "SSH-2.0-Larp_1".to_string();
        let mut out = version.clone().into_bytes();
        out.extend_from_slice(b"\r\n");
        Transport {
            server,
            random,
            host_keys,
            input: Vec::new(),
            out,
            read: Way::new(),
            write: Way::new(),
            stage: Stage::Banner,
            held: Vec::new(),
            events: VecDeque::new(),
            version,
            peer_version: String::new(),
            init: Vec::new(),
            peer_init: Vec::new(),
            sent_init: false,
            strict: false,
            first: true,
            guess_wrong: false,
            session_id: Vec::new(),
            host_key: Vec::new(),
            agreed: None,
            prefer: Vec::new(),
            ciphers: CIPHERS.to_vec(),
            macs: MACS.to_vec(),
            kex: KEX.to_vec(),
            signatures: Vec::new(),
            rekey_bytes: REKEY_BYTES,
        }
    }

    /// Soketten gelen baytlar
    pub fn feed(&mut self, data: &[u8]) {
        self.input.extend_from_slice(data);
    }

    /// Sıradaki olay; None: daha çok veri gerekiyor
    pub fn next(&mut self) -> Result<Option<Event>, Error> {
        loop {
            if let Some(e) = self.events.pop_front() {
                return Ok(Some(e));
            }
            if matches!(self.stage, Stage::Banner) {
                if !self.banner()? {
                    return Ok(None);
                }
                continue;
            }
            let Some((p, used)) = self.read.open(&self.input)? else { return Ok(None) };
            self.input.drain(..used);
            self.packet(p)?;
        }
    }

    /// Bir iletiyi şifreleyip gönderim tamponuna koyar.
    pub fn send(&mut self, payload: &[u8]) {
        if !matches!(self.stage, Stage::Open) || self.sent_init {
            self.held.push(payload.to_vec());
            return;
        }
        self.write.seal(payload, self.random, &mut self.out);
        if self.write.bytes.max(self.read.bytes) > self.rekey_bytes {
            self.start_kex();
        }
    }

    fn raw(&mut self, payload: &[u8]) {
        self.write.seal(payload, self.random, &mut self.out);
    }

    /// Karşıya bağlantının neden bittiğini söyler.
    pub fn disconnect(&mut self, code: u32, text: &str) {
        let mut p = alloc::vec![msg::DISCONNECT];
        p.put_u32(code);
        p.put_bytes(text.as_bytes());
        p.put_bytes(b"");
        self.raw(&p);
    }

    /// Anahtar değişimi sürüyor mu
    pub fn busy(&self) -> bool {
        !matches!(self.stage, Stage::Open) || self.sent_init
    }

    fn banner(&mut self) -> Result<bool, Error> {
        // Sunucu sürüm satırından önce başka satırlar gönderebilir
        while let Some(i) = self.input.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.input.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string();
            if line.starts_with("SSH-") {
                if !line.starts_with("SSH-2.0-") && !line.starts_with("SSH-1.99-") {
                    return Err(Error::Protocol("SSH version"));
                }
                self.peer_version = line;
                self.stage = Stage::Init;
                self.start_kex();
                return Ok(true);
            }
            if self.server || line.len() > 1024 {
                return Err(Error::Protocol("SSH version"));
            }
        }
        if self.input.len() > 8192 {
            return Err(Error::Protocol("SSH version"));
        }
        Ok(false)
    }

    fn start_kex(&mut self) {
        if self.sent_init {
            return;
        }
        self.sent_init = true;
        let mut cookie = [0; 16];
        (self.random)(&mut cookie);
        let mut p = alloc::vec![msg::KEXINIT];
        p.extend_from_slice(&cookie);
        let mut kex = self.kex.clone();
        if self.first {
            if self.server {
                kex.push("kex-strict-s-v00@openssh.com");
            } else {
                kex.extend(["ext-info-c", "kex-strict-c-v00@openssh.com"]);
            }
        }
        let mut host: Vec<&str> = if self.server { self.host_keys.iter().flat_map(|k| k.algorithms()).copied().collect() } else { keys::SIGNATURES.to_vec() };
        host.sort_by_key(|h| self.prefer.iter().position(|p| p == h).unwrap_or(usize::MAX));
        let list = |l: &[&str]| l.join(",");
        for l in [list(&kex), list(&host), list(&self.ciphers), list(&self.ciphers), list(&self.macs), list(&self.macs), "none".into(), "none".into(), "".into(), "".into()] {
            p.put_bytes(l.as_bytes());
        }
        p.push(0);
        p.put_u32(0);
        self.init = p.clone();
        self.raw(&p);
    }

    fn packet(&mut self, p: Vec<u8>) -> Result<(), Error> {
        let bad = Error::Protocol("message");
        match p[0] {
            msg::DISCONNECT => {
                let mut r = Reader(&p[1..]);
                return Err(Error::Disconnected(r.u32().unwrap_or(0), r.text().unwrap_or_default()));
            }
            // İlk değişimde araya ileti sokulması bağlantıyı bitirir (strict kex)
            msg::IGNORE | msg::UNIMPLEMENTED | msg::DEBUG if self.first && self.strict => return Err(bad),
            msg::IGNORE | msg::UNIMPLEMENTED | msg::DEBUG => return Ok(()),
            msg::KEXINIT if matches!(self.stage, Stage::Init | Stage::Open) => return self.negotiate(p),
            _ => {}
        }
        match core::mem::replace(&mut self.stage, Stage::Open) {
            Stage::Shared { secret, public } => {
                if core::mem::take(&mut self.guess_wrong) {
                    self.stage = Stage::Shared { secret, public };
                    return Ok(());
                }
                if self.server && p[0] == msg::KEX_INIT {
                    self.answer(&p[1..])
                } else if !self.server && p[0] == msg::KEX_REPLY {
                    self.conclude(&p[1..], &secret, &public)
                } else {
                    Err(bad)
                }
            }
            Stage::Keys(way) => {
                if p[0] != msg::NEWKEYS {
                    return Err(bad);
                }
                let seq = self.read.seq;
                self.read = way;
                self.read.seq = if self.strict { 0 } else { seq };
                self.sent_init = false;
                if core::mem::take(&mut self.first) {
                    if self.server {
                        let mut e = alloc::vec![msg::EXT_INFO];
                        e.put_u32(1);
                        e.put_bytes(b"server-sig-algs");
                        e.put_bytes(keys::SIGNATURES.join(",").as_bytes());
                        self.raw(&e);
                    }
                    self.events.push_back(Event::Ready);
                }
                for h in core::mem::take(&mut self.held) {
                    self.send(&h);
                }
                Ok(())
            }
            Stage::Open => {
                match p[0] {
                    msg::EXT_INFO => self.extensions(&p[1..]),
                    0..=49 if !matches!(p[0], msg::SERVICE_REQUEST | msg::SERVICE_ACCEPT) => return Err(bad),
                    _ => self.events.push_back(Event::Packet(p)),
                }
                Ok(())
            }
            _ => Err(bad),
        }
    }

    fn extensions(&mut self, p: &[u8]) {
        let mut r = Reader(p);
        for _ in 0..r.u32().unwrap_or(0).min(64) {
            let (Some(k), Some(v)) = (r.text(), r.text()) else { return };
            if k == "server-sig-algs" {
                self.signatures = v.split(',').map(|s| s.to_string()).collect();
            }
        }
    }

    fn negotiate(&mut self, p: Vec<u8>) -> Result<(), Error> {
        self.start_kex();
        let bad = Error::Protocol("KEXINIT");
        let mut r = Reader(p.get(17..).ok_or(bad.clone())?);
        let mut theirs: Vec<Vec<String>> = Vec::new();
        for _ in 0..10 {
            theirs.push(r.text().ok_or(bad.clone())?.split(',').map(|s| s.to_string()).collect());
        }
        let follows = r.bool().ok_or(bad)?;
        if self.first {
            let mark = if self.server { "kex-strict-c-v00@openssh.com" } else { "kex-strict-s-v00@openssh.com" };
            self.strict = theirs[0].iter().any(|k| k == mark);
            if self.strict && self.read.seq != 1 {
                return Err(Error::Protocol("strict key exchange"));
            }
        }
        let server = self.server;
        // İstemcinin tercih sırası geçerlidir
        let pick = |what: &'static str, ours: &[&'static str], l: &[String]| {
            let r = if server { l.iter().find_map(|t| ours.iter().find(|o| *o == t)) } else { ours.iter().find(|o| l.iter().any(|t| t == *o)) };
            r.copied().ok_or_else(|| Error::NoCommon(what, l.join(",")))
        };
        let mut host: Vec<&'static str> = if server { self.host_keys.iter().flat_map(|k| k.algorithms()).copied().collect() } else { keys::SIGNATURES.to_vec() };
        host.sort_by_key(|h| self.prefer.iter().position(|p| p == h).unwrap_or(usize::MAX));
        let cipher = (pick("cipher", &self.ciphers, &theirs[2])?, pick("cipher", &self.ciphers, &theirs[3])?);
        let mac = |c: &str, l: &[String]| if c.ends_with("-ctr") { pick("MAC", &self.macs, l) } else { Ok("") };
        let a = Agreed { kex: pick("key exchange", &self.kex, &theirs[0])?, host: pick("host key", &host, &theirs[1])?, cipher, mac: (mac(cipher.0, &theirs[4])?, mac(cipher.1, &theirs[5])?) };
        self.guess_wrong = follows && (theirs[0].first().map(|s| s.as_str()) != Some(a.kex) || theirs[1].first().map(|s| s.as_str()) != Some(a.host));
        self.peer_init = p;
        let mut secret = Vec::new();
        let mut public = Vec::new();
        if !server {
            (secret, public) = self.ephemeral(a.kex);
            let mut m = alloc::vec![msg::KEX_INIT];
            m.put_bytes(&public);
            self.raw(&m);
        }
        self.agreed = Some(a);
        self.stage = Stage::Shared { secret, public };
        Ok(())
    }

    fn exchange(kex: &str) -> Exchange {
        match kex {
            "ecdh-sha2-nistp256" => Exchange::Nist(Curve::P256),
            "ecdh-sha2-nistp384" => Exchange::Nist(Curve::P384),
            _ => Exchange::X25519,
        }
    }

    /// Tek kullanımlık (gizli, açık) çift
    fn ephemeral(&self, kex: &str) -> (Vec<u8>, Vec<u8>) {
        let mut seed = [0; 64];
        (self.random)(&mut seed);
        match Self::exchange(kex) {
            Exchange::X25519 => {
                let s: [u8; 32] = seed[..32].try_into().unwrap();
                (s.to_vec(), x25519::public_key(&s).to_vec())
            }
            Exchange::Nist(c) => {
                let s = ecdsa::ecdh_secret(c, &seed[..c.size() + 16]).expect("skaler");
                let p = ecdsa::ecdh_public(c, &s).expect("nokta");
                (s, p)
            }
        }
    }

    fn shared(kex: &str, secret: &[u8], peer: &[u8]) -> Option<Vec<u8>> {
        match Self::exchange(kex) {
            Exchange::X25519 => {
                let k = x25519::x25519(secret.try_into().ok()?, peer.try_into().ok()?);
                (k != [0; 32]).then(|| k.to_vec())
            }
            Exchange::Nist(c) => ecdsa::ecdh_shared(c, secret, peer),
        }
    }

    /// Değişimin özeti H
    fn transcript(&self, kex: &str, host: &[u8], client: &[u8], server: &[u8], k: &[u8]) -> Vec<u8> {
        let (mine, peer) = (self.version.as_bytes(), self.peer_version.as_bytes());
        let mut t = Vec::new();
        let l: [&[u8]; 4] = if self.server { [peer, mine, &self.peer_init, &self.init] } else { [mine, peer, &self.init, &self.peer_init] };
        for x in l.into_iter().chain([host, client, server]) {
            t.put_bytes(x);
        }
        t.put_mpint(k);
        hash(kex, &t)
    }

    /// Sunucu: istemcinin açık değerine yanıt
    fn answer(&mut self, p: &[u8]) -> Result<(), Error> {
        let bad = Error::Protocol("key exchange");
        let a = self.agreed.clone().ok_or(bad.clone())?;
        let theirs = Reader(p).bytes().ok_or(bad.clone())?;
        let (secret, public) = self.ephemeral(a.kex);
        let k = Self::shared(a.kex, &secret, theirs).ok_or(bad.clone())?;
        let key = self.host_keys.iter().find(|k| k.algorithms().contains(&a.host)).ok_or(bad.clone())?;
        let h = self.transcript(a.kex, &key.blob, theirs, &public, &k);
        let sig = key.sign(a.host, &h).ok_or(bad)?;
        let mut m = alloc::vec![msg::KEX_REPLY];
        m.put_bytes(&key.blob);
        m.put_bytes(&public);
        m.put_bytes(&sig);
        self.raw(&m);
        self.derive(&a, &k, &h);
        Ok(())
    }

    /// İstemci: sunucunun yanıtı
    fn conclude(&mut self, p: &[u8], secret: &[u8], public: &[u8]) -> Result<(), Error> {
        let bad = Error::Protocol("key exchange");
        let a = self.agreed.clone().ok_or(bad.clone())?;
        let mut r = Reader(p);
        let (Some(host), Some(theirs), Some(sig)) = (r.bytes(), r.bytes(), r.bytes()) else { return Err(bad) };
        let k = Self::shared(a.kex, secret, theirs).ok_or(bad)?;
        let h = self.transcript(a.kex, host, public, theirs, &k);
        if !keys::matches(host, a.host) || !keys::verify(host, a.host, sig, &h) {
            return Err(Error::Integrity);
        }
        if self.host_key.is_empty() {
            self.host_key = host.to_vec();
            self.events.push_back(Event::HostKey(host.to_vec()));
        } else if self.host_key != host {
            return Err(Error::Integrity);
        }
        self.derive(&a, &k, &h);
        Ok(())
    }

    fn derive(&mut self, a: &Agreed, k: &[u8], h: &[u8]) {
        if self.session_id.is_empty() {
            self.session_id = h.to_vec();
        }
        let mut base = Vec::new();
        base.put_mpint(k);
        base.extend_from_slice(h);
        let key = |letter: u8, len: usize| {
            let mut out = hash(a.kex, &[&base[..], &[letter], &self.session_id].concat());
            while out.len() < len {
                let more = hash(a.kex, &[&base[..], &out].concat());
                out.extend_from_slice(&more);
            }
            out.truncate(len);
            out
        };
        // Harfler: IV, anahtar, doğrulama; büyük sayı istemciden sunucuya
        let way = |up: bool| {
            let (iv, enc, mac) = if up { (b'A', b'C', b'E') } else { (b'B', b'D', b'F') };
            let (cipher, m) = if up { (a.cipher.0, a.mac.0) } else { (a.cipher.1, a.mac.1) };
            let size = if cipher.contains("128") { 16 } else { 32 };
            let cipher = if cipher.starts_with("chacha") {
                let k = key(enc, 64);
                Cipher::ChaCha { main: k[..32].try_into().unwrap(), head: k[32..].try_into().unwrap() }
            } else if cipher.contains("gcm") {
                Cipher::Gcm { key: AesGcm::new(&key(enc, size)), iv: key(iv, 12).try_into().unwrap() }
            } else {
                let wide = m.contains("512");
                let mac = Mac { key: key(mac, if wide { 64 } else { 32 }), wide, etm: m.contains("etm") };
                Cipher::Ctr { aes: Aes::new(&key(enc, size)), n: u128::from_be_bytes(key(iv, 16).try_into().unwrap()), mac }
            };
            Way { cipher, seq: 0, bytes: 0, head: None }
        };
        let (up, down) = (way(true), way(false));
        let (read, write) = if self.server { (up, down) } else { (down, up) };
        self.raw(&[msg::NEWKEYS]);
        let seq = self.write.seq;
        self.write = write;
        self.write.seq = if self.strict { 0 } else { seq };
        self.stage = Stage::Keys(read);
    }
}
