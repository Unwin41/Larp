//! WebSocket iletileri (RFC 6455): çerçeveleri kurma ve ayrıştırma. Ağdan
//! bağımsızdır; bağlantı [`crate::webnet::Net::websocket`]'tedir.

use alloc::string::String;
use alloc::vec::Vec;

use crate::crypto::sha1::Sha1;
use crate::crypto::sha2::Hash;
use crate::ssh::wire::base64;

/// Parçaları birleşmiş bir iletinin en büyük boyu
pub const MAX_MESSAGE: usize = 64 << 20;

const CONT: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// Kapanış nedenleri
pub const NORMAL: u16 = 1000;
pub const PROTOCOL: u16 = 1002;
/// Kapanış çerçevesinde neden yoktu
pub const NO_STATUS: u16 = 1005;
/// Kapanış çerçevesi gelmeden koptu
pub const ABNORMAL: u16 = 1006;
pub const BAD_DATA: u16 = 1007;
pub const TOO_BIG: u16 = 1009;

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16, String),
}

/// Sunucunun `Sec-WebSocket-Accept` yanıtı ne olmalı
pub fn accept(key: &str) -> String {
    let mut h = Sha1::new();
    h.update(key.as_bytes());
    h.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64(&h.finish())
}

/// İletiyi tek çerçeve olarak yazar. İstemciden giden her çerçeve
/// maskelenir; sunucudan gelenler maskesizdir.
pub fn encode(m: &Message, mask: Option<[u8; 4]>) -> Vec<u8> {
    let close;
    let (op, data): (u8, &[u8]) = match m {
        Message::Text(s) => (TEXT, s.as_bytes()),
        Message::Binary(b) => (BINARY, b),
        Message::Ping(b) => (PING, b),
        Message::Pong(b) => (PONG, b),
        Message::Close(NO_STATUS, _) => (CLOSE, &[]),
        Message::Close(code, why) => {
            // Denetim çerçeveleri en çok 125 bayttır
            let why = &why[..why.floor_char_boundary(123)];
            close = [&code.to_be_bytes(), why.as_bytes()].concat();
            (CLOSE, &close)
        }
    };
    let mut o = Vec::with_capacity(data.len() + 14);
    let bit = if mask.is_some() { 0x80 } else { 0 };
    o.push(0x80 | op);
    match data.len() {
        n if n < 126 => o.push(bit | n as u8),
        n if n < 65536 => {
            o.push(bit | 126);
            o.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            o.push(bit | 127);
            o.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    match mask {
        Some(k) => {
            o.extend_from_slice(&k);
            o.extend(data.iter().zip(k.iter().cycle()).map(|(b, k)| b ^ k));
        }
        None => o.extend_from_slice(data),
    }
    o
}

/// Gelen baytları iletilere çevirir.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
    /// `buf` içinde buraya dek okundu
    at: usize,
    /// Süren parçalı ileti: (metin mi, şimdiye dek gelenler)
    parts: Option<(bool, Vec<u8>)>,
}

impl Decoder {
    pub fn feed(&mut self, b: &[u8]) {
        self.buf.drain(..self.at);
        self.at = 0;
        self.buf.extend_from_slice(b);
    }

    /// Tamamlanan sıradaki ileti. Hata, bağlantının hangi nedenle
    /// kapatılacağıdır.
    pub fn next(&mut self) -> Result<Option<Message>, u16> {
        loop {
            let b = &self.buf[self.at..];
            let [first, second, ..] = *b else { return Ok(None) };
            // Uzantı anlaşılmadı: ayrılmış bitler boş olmalı. Sunucu maskelemez.
            if first & 0x70 != 0 || second & 0x80 != 0 {
                return Err(PROTOCOL);
            }
            let (fin, op) = (first & 0x80 != 0, first & 15);
            let (head, len) = match second {
                126 => match b.get(2..4) {
                    Some(l) => (4, u16::from_be_bytes([l[0], l[1]]) as u64),
                    None => return Ok(None),
                },
                127 => match b.get(2..10) {
                    Some(l) => (10, u64::from_be_bytes(l.try_into().unwrap())),
                    None => return Ok(None),
                },
                n => (2, n as u64),
            };
            let control = op & 8 != 0;
            if control && (!fin || len > 125) {
                return Err(PROTOCOL);
            }
            let had = self.parts.as_ref().map_or(0, |p| p.1.len());
            if len > (MAX_MESSAGE - had.min(MAX_MESSAGE)) as u64 {
                return Err(TOO_BIG);
            }
            let Some(data) = b.get(head..head + len as usize) else { return Ok(None) };
            self.at += head + data.len();
            match op {
                TEXT | BINARY if self.parts.is_none() => {
                    if fin {
                        return finish(op == TEXT, data.to_vec()).map(Some);
                    }
                    self.parts = Some((op == TEXT, data.to_vec()));
                }
                CONT => {
                    let Some((_, all)) = &mut self.parts else { return Err(PROTOCOL) };
                    all.extend_from_slice(data);
                    if fin {
                        let (text, all) = self.parts.take().unwrap();
                        return finish(text, all).map(Some);
                    }
                }
                PING => return Ok(Some(Message::Ping(data.to_vec()))),
                PONG => return Ok(Some(Message::Pong(data.to_vec()))),
                CLOSE => {
                    let Some((code, why)) = data.split_at_checked(2) else {
                        return if data.is_empty() { Ok(Some(Message::Close(NO_STATUS, String::new()))) } else { Err(PROTOCOL) };
                    };
                    let code = u16::from_be_bytes([code[0], code[1]]);
                    if !matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) {
                        return Err(PROTOCOL);
                    }
                    let why = core::str::from_utf8(why).map_err(|_| BAD_DATA)?;
                    return Ok(Some(Message::Close(code, why.into())));
                }
                _ => return Err(PROTOCOL),
            }
        }
    }
}

fn finish(text: bool, data: Vec<u8>) -> Result<Message, u16> {
    if text { String::from_utf8(data).map(Message::Text).map_err(|_| BAD_DATA) } else { Ok(Message::Binary(data)) }
}
