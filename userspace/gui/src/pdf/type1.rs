//! Type 1 yazı tipleri: açık bölümdeki kodlama ve matris, `eexec` ile
//! şifrelenmiş bölümdeki harf programları.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::object::{Lexer, Tok, find, is_space};
use super::tablo;
use crate::cff::Pen;

pub struct Type1 {
    chars: BTreeMap<Rc<str>, Vec<u8>>,
    subrs: Vec<Vec<u8>>,
    /// Dosyadaki sırasıyla glif adları (`.notdef` başta); birleşik yazı tipleri numara kullanır
    order: Vec<Rc<str>>,
    m: [f32; 6],
    /// Yazı tipinin kendi kodlaması (boşsa StandardEncoding)
    pub encoding: BTreeMap<u8, Rc<str>>,
}

fn decrypt(d: &[u8], mut r: u16, skip: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(d.len());
    for &c in d {
        out.push(c ^ (r >> 8) as u8);
        r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
    }
    out.drain(..skip.min(out.len()));
    out
}

impl Type1 {
    pub fn parse(mut d: Vec<u8>) -> Option<Type1> {
        // PFB bölütleri
        if d.first() == Some(&0x80) {
            let mut out = Vec::new();
            let mut p = 0;
            while p + 6 <= d.len() && d[p] == 0x80 && d[p + 1] != 3 {
                let n = u32::from_le_bytes(d[p + 2..p + 6].try_into().unwrap()) as usize;
                out.extend_from_slice(&d[p + 6..(p + 6).saturating_add(n).min(d.len())]);
                p = (p + 6).saturating_add(n);
            }
            d = out;
        }
        let cut = find(&d, b"eexec", 0);
        let clear = &d[..cut.unwrap_or(d.len())];
        let mut f = Type1 { chars: BTreeMap::new(), subrs: Vec::new(), order: Vec::new(), m: [0.001, 0.0, 0.0, 0.001, 0.0, 0.0], encoding: BTreeMap::new() };
        if let Some(p) = find(clear, b"/FontMatrix", 0) {
            let mut l = Lexer::new(clear, p + 11);
            if let Tok::Open | Tok::Word(..) = l.token() {
                let v: Vec<f32> = (0..6).map_while(|_| if let Tok::Num(v) = l.token() { Some(v as f32) } else { None }).collect();
                if let Ok(m) = <[f32; 6]>::try_from(v)
                    && m[0] != 0.0
                {
                    f.m = m;
                }
            }
        }
        if let Some(p) = find(clear, b"/Encoding", 0) {
            let mut l = Lexer::new(clear, p + 9);
            // dup 65 /A put … def
            let mut last = None;
            loop {
                match l.token() {
                    Tok::Num(v) => last = Some(v),
                    Tok::Name(n) => {
                        if let Some(v @ 0.0..=255.0) = last.take()
                            && &*n != ".notdef"
                        {
                            f.encoding.insert(v as u8, n);
                        }
                    }
                    Tok::Word(a, b) if matches!(&clear[a..b], b"def" | b"readonly" | b"StandardEncoding") => break,
                    Tok::End => break,
                    _ => {}
                }
            }
        }
        let body = match cut {
            Some(p) => {
                let mut p = p + 5;
                while d.get(p).is_some_and(|c| is_space(*c)) {
                    p += 1;
                }
                let v = &d[p..];
                // Onaltılık da olabilir
                if v.len() >= 8 && v[..8].iter().all(|c| c.is_ascii_hexdigit() || is_space(*c)) {
                    let h: Vec<u8> = v.iter().filter_map(|c| (*c as char).to_digit(16)).map(|v| v as u8).collect();
                    decrypt(&h.chunks_exact(2).map(|c| c[0] << 4 | c[1]).collect::<Vec<_>>(), 55665, 4)
                } else {
                    decrypt(v, 55665, 4)
                }
            }
            None => d.clone(),
        };
        f.private(&body);
        (!f.chars.is_empty()).then_some(f)
    }

    fn private(&mut self, d: &[u8]) {
        let mut skip = 4usize;
        if let Some(p) = find(d, b"/lenIV", 0)
            && let Tok::Num(v) = Lexer::new(d, p + 6).token()
        {
            skip = if v < 0.0 { usize::MAX } else { v as usize };
        }
        let open = |v: &[u8]| if skip == usize::MAX { v.to_vec() } else { decrypt(v, 4330, skip) };
        let start = find(d, b"/CharStrings", 0).unwrap_or(d.len());
        // dup 5 23 RD <23 bayt> NP
        if let Some(p) = find(d, b"/Subrs", 0) {
            let mut l = Lexer::new(d, p + 6);
            l.token();
            loop {
                let Tok::Word(a, b) = l.token() else {
                    if l.p >= d.len() || l.p > start && p < start {
                        break;
                    }
                    continue;
                };
                if l.p > start && p < start {
                    break;
                }
                if &d[a..b] != b"dup" {
                    if matches!(&d[a..b], b"ND" | b"|-" | b"def") {
                        break;
                    }
                    continue;
                }
                let (Tok::Num(i), Tok::Num(n), Tok::Word(..)) = (l.token(), l.token(), l.token()) else { continue };
                let (i, n) = (i as usize, n as usize);
                let Some(v) = d.get(l.p + 1..(l.p + 1).saturating_add(n)) else { break };
                if i < 65536 {
                    if self.subrs.len() <= i {
                        self.subrs.resize(i + 1, Vec::new());
                    }
                    // Yazı tipi iki çözünürlük için iki takım taşıyabilir: ilki geçerlidir
                    if self.subrs[i].is_empty() {
                        self.subrs[i] = open(v);
                    }
                }
                l.p += 1 + n;
            }
        }
        let mut l = Lexer::new(d, start + 12);
        loop {
            match l.token() {
                Tok::Name(name) => {
                    let (Tok::Num(n), Tok::Word(..)) = (l.token(), l.token()) else { continue };
                    let Some(v) = d.get(l.p + 1..(l.p + 1).saturating_add(n as usize)) else { break };
                    if !self.chars.contains_key(&name) {
                        self.order.push(name.clone());
                        self.chars.insert(name, open(v));
                    }
                    l.p += 1 + n as usize;
                }
                Tok::Word(a, b) if &d[a..b] == b"end" && !self.chars.is_empty() => break,
                Tok::End => break,
                _ => {}
            }
        }
        if let Some(i) = self.order.iter().position(|n| &**n == ".notdef") {
            self.order.swap(0, i);
        }
    }

    pub fn nth(&self, i: usize) -> Option<&str> {
        self.order.get(i).map(|n| &**n)
    }

    pub fn has(&self, name: &str) -> bool {
        self.chars.contains_key(name)
    }

    /// Dış hatlar; 1.0 = em
    pub fn outline(&self, name: &str) -> Vec<Vec<(f32, f32)>> {
        let mut pen = Pen::default();
        self.run(name, &mut pen, 0, (0.0, 0.0));
        let m = &self.m;
        for p in pen.out.iter_mut().flatten() {
            *p = (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5]);
        }
        pen.out
    }

    fn run(&self, name: &str, pen: &mut Pen, depth: u32, at: (f32, f32)) {
        let Some(d) = self.chars.get(name) else { return };
        let mut m = Machine { f: self, s: Vec::new(), ps: Vec::new(), pen, flex: None, fuel: 100_000, seac: None, start: at, side: 0.0 };
        m.exec(d, 0);
        let (seac, side) = (m.seac, m.side);
        if let Some([asb, adx, ady, a, b]) = seac
            && depth == 0
        {
            let name = |c: f32| -> Option<String> { tablo::STANDARD.split(' ').nth(c as usize).map(String::from) };
            if let Some(n) = name(a) {
                self.run(&n, pen, 1, at);
            }
            if let Some(n) = name(b) {
                // Aksanın sol payı sıfırlanıp yerine konur
                self.run(&n, pen, 1, (at.0 + side - asb + adx, at.1 + ady));
            }
        }
    }
}

struct Machine<'a> {
    f: &'a Type1,
    s: Vec<f32>,
    ps: Vec<f32>,
    pen: &'a mut Pen,
    /// Esnek eğrinin biriken noktaları
    flex: Option<Vec<(f32, f32)>>,
    fuel: u32,
    seac: Option<[f32; 5]>,
    start: (f32, f32),
    side: f32,
}

impl Machine<'_> {
    fn go(&mut self, dx: f32, dy: f32) {
        if let Some(f) = &mut self.flex {
            self.pen.at = (self.pen.at.0 + dx, self.pen.at.1 + dy);
            f.push(self.pen.at);
        } else {
            self.pen.move_by(dx, dy);
        }
    }

    fn exec(&mut self, d: &[u8], depth: u32) -> bool {
        let mut p = 0;
        while p < d.len() {
            if self.fuel == 0 || self.s.len() > 200 {
                return true;
            }
            self.fuel -= 1;
            let b = d[p];
            p += 1;
            let next = |i: usize| d.get(p + i).copied().unwrap_or(0);
            match b {
                32..=246 => {
                    self.s.push(b as f32 - 139.0);
                    continue;
                }
                247..=250 => {
                    self.s.push((b as f32 - 247.0) * 256.0 + next(0) as f32 + 108.0);
                    p += 1;
                    continue;
                }
                251..=254 => {
                    self.s.push(-(b as f32 - 251.0) * 256.0 - next(0) as f32 - 108.0);
                    p += 1;
                    continue;
                }
                255 => {
                    self.s.push(i32::from_be_bytes([next(0), next(1), next(2), next(3)]) as f32);
                    p += 4;
                    continue;
                }
                _ => {}
            }
            let v = |i: usize| self.s.get(i).copied().unwrap_or(0.0);
            match b {
                13 => {
                    self.side = v(0);
                    self.pen.at = (self.start.0 + v(0), self.start.1);
                }
                4 => {
                    let y = v(0);
                    self.go(0.0, y);
                }
                21 => {
                    let (x, y) = (v(0), v(1));
                    self.go(x, y);
                }
                22 => {
                    let x = v(0);
                    self.go(x, 0.0);
                }
                5 => self.pen.line_by(v(0), v(1)),
                6 => self.pen.line_by(v(0), 0.0),
                7 => self.pen.line_by(0.0, v(0)),
                8 => self.pen.curve_by([v(0), v(1), v(2), v(3), v(4), v(5)]),
                30 => self.pen.curve_by([0.0, v(0), v(1), v(2), v(3), 0.0]),
                31 => self.pen.curve_by([v(0), 0.0, v(1), v(2), 0.0, v(3)]),
                10 => {
                    let i = self.s.pop().unwrap_or(-1.0);
                    let f = self.f;
                    if i >= 0.0
                        && let Some(sub) = f.subrs.get(i as usize)
                        && depth < 12
                        && self.exec(sub, depth + 1)
                    {
                        return true;
                    }
                    continue;
                }
                11 => return false,
                14 => return true,
                12 => {
                    let op = next(0);
                    p += 1;
                    match op {
                        6 => {
                            self.seac = Some([v(0), v(1), v(2), v(3), v(4)]);
                            return true;
                        }
                        7 => {
                            self.side = v(0);
                            self.pen.at = (self.start.0 + v(0), self.start.1 + v(1));
                        }
                        12 => {
                            let b = self.s.pop().unwrap_or(1.0);
                            let a = self.s.pop().unwrap_or(0.0);
                            self.s.push(if b == 0.0 { 0.0 } else { a / b });
                            continue;
                        }
                        16 => {
                            self.other();
                            continue;
                        }
                        17 => {
                            let v = self.ps.pop().unwrap_or(0.0);
                            self.s.push(v);
                            continue;
                        }
                        33 => {
                            // Esnek eğriden sonra kalem zaten yerindedir
                            if self.flex.is_none() && self.pen.out.is_empty() {
                                self.pen.at = (self.start.0 + v(0), self.start.1 + v(1));
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            self.s.clear();
        }
        false
    }

    fn other(&mut self) {
        let k = self.s.pop().unwrap_or(0.0) as i32;
        let n = (self.s.pop().unwrap_or(0.0).max(0.0) as usize).min(self.s.len());
        let args = self.s.split_off(self.s.len() - n);
        match k {
            1 => self.flex = Some(vec![]),
            2 => {}
            0 => {
                if let Some(f) = self.flex.take()
                    && f.len() >= 7
                {
                    // İlk nokta başvuru noktasıdır
                    let from = self.pen.out.last().and_then(|c| c.last()).copied().unwrap_or(f[0]);
                    self.pen.at = from;
                    for c in [[f[1], f[2], f[3]], [f[4], f[5], f[6]]] {
                        let a = self.pen.at;
                        self.pen.curve_by([c[0].0 - a.0, c[0].1 - a.1, c[1].0 - c[0].0, c[1].1 - c[0].1, c[2].0 - c[1].0, c[2].1 - c[1].1]);
                    }
                }
                self.ps = vec![self.pen.at.1, self.pen.at.0];
            }
            3 => self.ps = vec![3.0],
            _ => self.ps = args.into_iter().rev().collect(),
        }
    }
}
