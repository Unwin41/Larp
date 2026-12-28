//! Kimlik doğrulama (RFC 4252, 4256) ve kanallar (RFC 4254). Aktarım katmanı
//! gibi soket bilmez; istemci ve sunucu aynı `Link`i kullanır.

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::keys::{self, Private};
use super::transport::{Error, Event, Transport, msg};
use super::wire::{Reader, Writer};

mod num {
    pub const AUTH_REQUEST: u8 = 50;
    pub const AUTH_FAILURE: u8 = 51;
    pub const AUTH_SUCCESS: u8 = 52;
    pub const AUTH_BANNER: u8 = 53;
    /// Yönteme göre: anahtar kabul edildi, parola değiştirilmeli, sorular
    pub const AUTH_60: u8 = 60;
    pub const AUTH_ANSWERS: u8 = 61;
    pub const GLOBAL_REQUEST: u8 = 80;
    pub const REQUEST_SUCCESS: u8 = 81;
    pub const REQUEST_FAILURE: u8 = 82;
    pub const OPEN: u8 = 90;
    pub const OPEN_OK: u8 = 91;
    pub const OPEN_FAILED: u8 = 92;
    pub const WINDOW: u8 = 93;
    pub const DATA: u8 = 94;
    pub const EXTENDED: u8 = 95;
    pub const EOF: u8 = 96;
    pub const CLOSE: u8 = 97;
    pub const REQUEST: u8 = 98;
    pub const SUCCESS: u8 = 99;
    pub const FAILURE: u8 = 100;
}

/// Kanal başına alım penceresi ve en büyük veri parçası
const WINDOW: u32 = 2 * 1024 * 1024;
const PACKET: u32 = 32 * 1024;
/// Sunucuda aynı anda açık kanal sınırı
const MAX_CHANNELS: usize = 16;

/// İstemcinin kimlik kanıtı (sunucu görür)
#[derive(Debug, Clone, PartialEq)]
pub enum Proof {
    None,
    Password(String),
    /// Bu anahtar kabul edilir mi? (imzasız yoklama)
    Offer(Vec<u8>),
    /// İmzası doğrulanmış anahtar
    Key(Vec<u8>),
}

#[derive(Debug)]
pub enum Item {
    HostKey(Vec<u8>),
    /// İstemci: kimlik doğrulama başlayabilir
    Ready,
    Banner(String),
    /// İstemci: yöntem reddedildi; denenebilecek yöntemler, kısmî başarı
    Denied(Vec<String>, bool),
    Welcome,
    /// İstemci: önerilen anahtar kabul edildi, imza bekleniyor
    KeyOk,
    /// İstemci: sunucunun soruları (başlık, [(soru, yankı)])
    Questions(String, Vec<(String, bool)>),
    /// Sunucu: giriş denemesi; `accept` ya da `reject` beklenir
    Login { user: String, proof: Proof },
    /// Sunucu: istemci kanal açmak istiyor (yalnızca `session` kabul edilir)
    Opened(u32),
    OpenFailed(u32, String),
    Data(u32, Vec<u8>),
    /// Hata çıktısı
    Extra(u32, Vec<u8>),
    Eof(u32),
    Closed(u32),
    /// Kanal isteği: tür, içerik; `reply` istenmişse `answer` beklenir
    Request { id: u32, kind: String, reply: bool, body: Vec<u8> },
    /// Kendi isteğimizin sonucu
    Answer(u32, bool),
}

struct Channel {
    id: u32,
    peer: u32,
    /// Karşının alabileceği bayt
    room: u32,
    packet: u32,
    /// Bizim alabileceğimiz
    window: u32,
    /// Pencere beklediği için gönderilemeyen (veri, hata çıktısı mı)
    queue: VecDeque<(Vec<u8>, bool)>,
    queued: usize,
    open: bool,
    eof: bool,
    eof_sent: bool,
    closing: bool,
    close_sent: bool,
}

pub struct Link {
    pub t: Transport,
    server: bool,
    channels: Vec<Channel>,
    next_id: u32,
    items: VecDeque<Item>,
    user: String,
    trying: &'static str,
    pub authenticated: bool,
    /// Sunucu: bekleyen deneme
    offer: Option<(String, Vec<u8>)>,
    ready: bool,
}

impl Link {
    pub fn new(t: Transport, server: bool, user: &str) -> Link {
        Link { t, server, channels: Vec::new(), next_id: 0, items: VecDeque::new(), user: user.to_string(), trying: "", authenticated: false, offer: None, ready: false }
    }

    pub fn next(&mut self) -> Result<Option<Item>, Error> {
        loop {
            if let Some(i) = self.items.pop_front() {
                return Ok(Some(i));
            }
            match self.t.next()? {
                None => return Ok(None),
                Some(Event::HostKey(k)) => return Ok(Some(Item::HostKey(k))),
                Some(Event::Ready) => {
                    if !self.server {
                        let mut p = alloc::vec![msg::SERVICE_REQUEST];
                        p.put_bytes(b"ssh-userauth");
                        self.t.send(&p);
                    }
                }
                Some(Event::Packet(p)) => self.packet(&p).ok_or(Error::Protocol("message"))??,
            }
        }
    }

    // --- Kimlik doğrulama: istemci ---

    fn request(&mut self, method: &'static str, rest: &[u8]) {
        let mut p = alloc::vec![num::AUTH_REQUEST];
        p.put_bytes(self.user.as_bytes());
        p.put_bytes(b"ssh-connection");
        p.put_bytes(method.as_bytes());
        p.extend_from_slice(rest);
        self.trying = method;
        self.t.send(&p);
    }

    /// Yöntem listesini öğrenmek için
    pub fn try_none(&mut self) {
        self.request("none", &[]);
    }

    pub fn try_password(&mut self, password: &str) {
        let mut p = alloc::vec![0];
        p.put_bytes(password.as_bytes());
        self.request("password", &p);
    }

    pub fn try_interactive(&mut self) {
        let mut p = Vec::new();
        p.put_bytes(b"");
        p.put_bytes(b"");
        self.request("keyboard-interactive", &p);
    }

    pub fn answers(&mut self, l: &[String]) {
        let mut p = alloc::vec![num::AUTH_ANSWERS];
        p.put_u32(l.len() as u32);
        l.iter().for_each(|a| p.put_bytes(a.as_bytes()));
        self.t.send(&p);
    }

    fn algorithm(&self, blob: &[u8]) -> String {
        let l = keys::SIGNATURES.iter().filter(|a| keys::matches(blob, a));
        let known = &self.t.signatures;
        l.clone().find(|a| known.iter().any(|k| k == *a)).or(l.clone().next()).map(|s| s.to_string()).unwrap_or_else(|| keys::kind(blob))
    }

    /// Anahtarı imzasız önerir (parolalı anahtarı boşuna açmamak için).
    pub fn offer_key(&mut self, blob: &[u8]) {
        let mut p = alloc::vec![0];
        p.put_bytes(self.algorithm(blob).as_bytes());
        p.put_bytes(blob);
        self.request("publickey", &p);
    }

    pub fn try_key(&mut self, key: &Private) -> bool {
        let alg = self.algorithm(&key.blob);
        let mut p = alloc::vec![1];
        p.put_bytes(alg.as_bytes());
        p.put_bytes(&key.blob);
        let signed = signed_data(&self.t.session_id, &self.user, &p);
        let Some(sig) = key.sign(&alg, &signed) else { return false };
        p.put_bytes(&sig);
        self.request("publickey", &p);
        true
    }

    // --- Kimlik doğrulama: sunucu ---

    pub fn accept(&mut self) {
        // Yoklamaya yanıt: anahtar uygun, şimdi imzala
        if let Some((alg, blob)) = self.offer.take() {
            let mut p = alloc::vec![num::AUTH_60];
            p.put_bytes(alg.as_bytes());
            p.put_bytes(&blob);
            return self.t.send(&p);
        }
        self.authenticated = true;
        self.t.send(&[num::AUTH_SUCCESS]);
    }

    pub fn reject(&mut self, methods: &str) {
        self.offer = None;
        let mut p = alloc::vec![num::AUTH_FAILURE];
        p.put_bytes(methods.as_bytes());
        p.push(0);
        self.t.send(&p);
    }

    fn login(&mut self, p: &[u8]) -> Option<Result<(), Error>> {
        let mut r = Reader(p);
        let (user, service, method) = (r.text()?, r.bytes()?, r.text()?);
        if service != b"ssh-connection" {
            return Some(Err(Error::Protocol("service")));
        }
        let rest = r.0;
        let proof = match method.as_str() {
            "password" => {
                let change = r.bool()?;
                let pw = r.text()?;
                if change { Proof::None } else { Proof::Password(pw) }
            }
            "publickey" => {
                let signed = r.bool()?;
                let (alg, blob) = (r.text()?, r.bytes()?.to_vec());
                let good = keys::SIGNATURES.contains(&alg.as_str()) && keys::matches(&blob, &alg) && keys::is_valid(&blob);
                if !good {
                    Proof::None
                } else if signed {
                    let body = &rest[..rest.len() - r.0.len()];
                    let sig = r.bytes()?;
                    let data = signed_data(&self.t.session_id, &user, body);
                    if keys::verify(&blob, &alg, sig, &data) { Proof::Key(blob) } else { Proof::None }
                } else {
                    self.offer = Some((alg, blob.clone()));
                    Proof::Offer(blob)
                }
            }
            _ => Proof::None,
        };
        self.items.push_back(Item::Login { user, proof });
        Some(Ok(()))
    }

    // --- Kanallar ---

    /// Oturum kanalı açar; `Opened` ya da `OpenFailed` gelir.
    pub fn open_session(&mut self) -> u32 {
        let id = self.add(0, 0, 0, false);
        let mut p = alloc::vec![num::OPEN];
        p.put_bytes(b"session");
        p.put_u32(id);
        p.put_u32(WINDOW);
        p.put_u32(PACKET);
        self.t.send(&p);
        id
    }

    /// Karşının ağından `host:port`a TCP bağlantısı (`-L`)
    pub fn open_tcp(&mut self, host: &str, port: u16) -> u32 {
        let id = self.add(0, 0, 0, false);
        let mut p = alloc::vec![num::OPEN];
        p.put_bytes(b"direct-tcpip");
        p.put_u32(id);
        p.put_u32(WINDOW);
        p.put_u32(PACKET);
        p.put_bytes(host.as_bytes());
        p.put_u32(port as u32);
        p.put_bytes(b"127.0.0.1");
        p.put_u32(0);
        self.t.send(&p);
        id
    }

    fn add(&mut self, peer: u32, room: u32, packet: u32, open: bool) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        self.channels.push(Channel { id, peer, room, packet, window: WINDOW, queue: VecDeque::new(), queued: 0, open, eof: false, eof_sent: false, closing: false, close_sent: false });
        id
    }

    fn channel(&mut self, id: u32) -> Option<&mut Channel> {
        self.channels.iter_mut().find(|c| c.id == id)
    }

    /// Kanal isteği gönderir (`pty-req`, `exec`, `exit-status`…).
    pub fn ask(&mut self, id: u32, kind: &str, reply: bool, body: &[u8]) {
        let Some(peer) = self.channel(id).map(|c| c.peer) else { return };
        let mut p = alloc::vec![num::REQUEST];
        p.put_u32(peer);
        p.put_bytes(kind.as_bytes());
        p.push(reply as u8);
        p.extend_from_slice(body);
        self.t.send(&p);
    }

    /// Karşının isteğini yanıtlar.
    pub fn answer(&mut self, id: u32, ok: bool) {
        self.simple(if ok { num::SUCCESS } else { num::FAILURE }, id);
    }

    fn simple(&mut self, kind: u8, id: u32) {
        let Some(peer) = self.channel(id).map(|c| c.peer) else { return };
        let mut p = alloc::vec![kind];
        p.put_u32(peer);
        self.t.send(&p);
    }

    pub fn write(&mut self, id: u32, data: &[u8]) {
        self.queue(id, data, false);
    }

    /// Hata çıktısı
    pub fn write_extra(&mut self, id: u32, data: &[u8]) {
        self.queue(id, data, true);
    }

    fn queue(&mut self, id: u32, data: &[u8], extra: bool) {
        if let Some(c) = self.channel(id).filter(|c| !data.is_empty() && !c.eof_sent && !c.closing) {
            c.queue.push_back((data.to_vec(), extra));
            c.queued += data.len();
            self.pump(id);
        }
    }

    /// Gönderilmeyi bekleyen bayt: çoksa kaynağı okumayı bırakın
    pub fn backlog(&self, id: u32) -> usize {
        self.channels.iter().find(|c| c.id == id).map_or(0, |c| c.queued) + self.t.out.len()
    }

    /// Kuyruktakileri gönderdikten sonra veri sonunu bildirir.
    pub fn finish(&mut self, id: u32) {
        if let Some(c) = self.channel(id) {
            c.eof = true;
            self.pump(id);
        }
    }

    pub fn close(&mut self, id: u32) {
        if let Some(c) = self.channel(id) {
            c.closing = true;
            self.pump(id);
        }
    }

    fn pump(&mut self, id: u32) {
        let Some(i) = self.channels.iter().position(|c| c.id == id) else { return };
        loop {
            let c = &mut self.channels[i];
            if !c.open || c.close_sent {
                return;
            }
            let Some((data, extra)) = c.queue.front_mut() else { break };
            let n = data.len().min(c.room as usize).min(c.packet as usize).min(PACKET as usize);
            if n == 0 {
                return;
            }
            let extra = *extra;
            let part: Vec<u8> = data.drain(..n).collect();
            if data.is_empty() {
                c.queue.pop_front();
            }
            c.room -= n as u32;
            c.queued -= n;
            let mut p = Vec::with_capacity(n + 13);
            p.push(if extra { num::EXTENDED } else { num::DATA });
            p.put_u32(c.peer);
            if extra {
                p.put_u32(1);
            }
            p.put_bytes(&part);
            self.t.send(&p);
        }
        let c = &mut self.channels[i];
        let (eof, close) = ((c.eof || c.closing) && !c.eof_sent, c.closing);
        c.eof_sent |= eof;
        c.close_sent |= close;
        if eof {
            self.simple(num::EOF, id);
        }
        if close {
            self.simple(num::CLOSE, id);
        }
    }

    /// Uygulama veriyi tüketti: pencere yarının altındaysa büyütülür.
    fn consumed(&mut self, id: u32, n: usize) -> Option<()> {
        let c = self.channel(id)?;
        c.window = c.window.checked_sub(n as u32)?;
        if c.window < WINDOW / 2 {
            let more = WINDOW - c.window;
            c.window = WINDOW;
            let mut p = alloc::vec![num::WINDOW];
            p.put_u32(c.peer);
            p.put_u32(more);
            self.t.send(&p);
        }
        Some(())
    }

    /// Bağlantı ayakta mı yoklaması
    pub fn keepalive(&mut self) {
        let mut p = alloc::vec![num::GLOBAL_REQUEST];
        p.put_bytes(b"keepalive@openssh.com");
        p.push(1);
        self.t.send(&p);
    }

    fn packet(&mut self, p: &[u8]) -> Option<Result<(), Error>> {
        let mut r = Reader(&p[1..]);
        let item = match (p[0], self.server) {
            (msg::SERVICE_ACCEPT, false) => Item::Ready,
            (msg::SERVICE_REQUEST, true) => {
                let name = r.bytes()?;
                if name != b"ssh-userauth" {
                    return Some(Err(Error::Protocol("service")));
                }
                self.ready = true;
                let mut a = alloc::vec![msg::SERVICE_ACCEPT];
                a.put_bytes(name);
                self.t.send(&a);
                return Some(Ok(()));
            }
            (num::AUTH_BANNER, false) => Item::Banner(r.text()?),
            (num::AUTH_FAILURE, false) => Item::Denied(r.text()?.split(',').map(|s| s.to_string()).collect(), r.bool()?),
            (num::AUTH_SUCCESS, false) => {
                self.authenticated = true;
                Item::Welcome
            }
            (num::AUTH_60, false) => match self.trying {
                "publickey" => Item::KeyOk,
                "keyboard-interactive" => {
                    let (name, text) = (r.text()?, r.text()?);
                    r.bytes()?;
                    let n = r.u32()?;
                    let mut l = Vec::new();
                    for _ in 0..n.min(32) {
                        l.push((r.text()?, r.bool()?));
                    }
                    let title = [name, text].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
                    Item::Questions(title, l)
                }
                // Parola değiştirme isteği: reddedilmiş say
                _ => Item::Denied(Vec::new(), false),
            },
            // Doğrulamadan sonraki istekler sessizce atlanır
            (num::AUTH_REQUEST, true) if self.authenticated => return Some(Ok(())),
            (num::AUTH_REQUEST, true) if self.ready => return self.login(&p[1..]),
            _ if !self.authenticated => return None,
            (num::GLOBAL_REQUEST, _) => {
                let (kind, reply) = (r.text()?, r.bool()?);
                let _ = kind;
                if reply {
                    self.t.send(&[num::REQUEST_FAILURE]);
                }
                return Some(Ok(()));
            }
            (num::REQUEST_SUCCESS | num::REQUEST_FAILURE, _) => return Some(Ok(())),
            (num::OPEN, _) => {
                let (kind, peer, room, packet) = (r.bytes()?, r.u32()?, r.u32()?, r.u32()?);
                if !self.server || kind != b"session" || self.channels.len() >= MAX_CHANNELS || packet == 0 {
                    let mut a = alloc::vec![num::OPEN_FAILED];
                    a.put_u32(peer);
                    a.put_u32(if self.server && kind == b"session" { 4 } else { 1 });
                    a.put_bytes(b"not available");
                    a.put_bytes(b"");
                    self.t.send(&a);
                    return Some(Ok(()));
                }
                let id = self.add(peer, room, packet, true);
                let mut a = alloc::vec![num::OPEN_OK];
                a.put_u32(peer);
                a.put_u32(id);
                a.put_u32(WINDOW);
                a.put_u32(PACKET);
                self.t.send(&a);
                Item::Opened(id)
            }
            (kind @ num::OPEN_OK..=num::FAILURE, _) => return self.channel_packet(kind, r),
            _ => {
                let mut a = alloc::vec![msg::UNIMPLEMENTED];
                a.put_u32(0);
                self.t.send(&a);
                return Some(Ok(()));
            }
        };
        self.items.push_back(item);
        Some(Ok(()))
    }

    fn channel_packet(&mut self, kind: u8, mut r: Reader) -> Option<Result<(), Error>> {
        let id = r.u32()?;
        let c = self.channel(id)?;
        let item = match kind {
            num::OPEN_OK if !c.open => {
                (c.peer, c.room, c.packet) = (r.u32()?, r.u32()?, r.u32()?.max(1));
                c.open = true;
                self.pump(id);
                Item::Opened(id)
            }
            num::OPEN_FAILED if !c.open => {
                r.u32()?;
                self.channels.retain(|c| c.id != id);
                Item::OpenFailed(id, r.text()?)
            }
            _ if !c.open => return None,
            num::WINDOW => {
                c.room = c.room.saturating_add(r.u32()?);
                self.pump(id);
                return Some(Ok(()));
            }
            num::DATA => {
                let d = r.bytes()?.to_vec();
                self.consumed(id, d.len())?;
                Item::Data(id, d)
            }
            num::EXTENDED => {
                r.u32()?;
                let d = r.bytes()?.to_vec();
                self.consumed(id, d.len())?;
                Item::Extra(id, d)
            }
            num::EOF => Item::Eof(id),
            num::CLOSE => {
                c.closing = true;
                c.queue.clear();
                self.pump(id);
                self.channels.retain(|c| c.id != id);
                Item::Closed(id)
            }
            num::REQUEST => Item::Request { id, kind: r.text()?, reply: r.bool()?, body: r.0.to_vec() },
            num::SUCCESS => Item::Answer(id, true),
            num::FAILURE => Item::Answer(id, false),
            _ => return None,
        };
        self.items.push_back(item);
        Some(Ok(()))
    }
}

/// Açık anahtar kanıtında imzalanan veri
fn signed_data(session: &[u8], user: &str, rest: &[u8]) -> Vec<u8> {
    let mut d = Vec::new();
    d.put_bytes(session);
    d.push(num::AUTH_REQUEST);
    d.put_bytes(user.as_bytes());
    d.put_bytes(b"ssh-connection");
    d.put_bytes(b"publickey");
    d.extend_from_slice(rest);
    d
}

/// `pty-req` içeriği
pub fn pty_request(term: &str, cols: usize, rows: usize) -> Vec<u8> {
    let mut p = Vec::new();
    p.put_bytes(term.as_bytes());
    p.extend_from_slice(&window_change(cols, rows));
    p.put_bytes(&[0]);
    p
}

/// `window-change` içeriği
pub fn window_change(cols: usize, rows: usize) -> Vec<u8> {
    let mut p = Vec::new();
    [cols, rows, 0, 0].iter().for_each(|v| p.put_u32(*v as u32));
    p
}

/// Tek metin taşıyan istek içeriği (`exec`, `subsystem`)
pub fn text(s: &str) -> Vec<u8> {
    let mut p = Vec::new();
    p.put_bytes(s.as_bytes());
    p
}
