//! JavaScript dizgeleri: UTF-16 birimleri dizisi. Bütün birimleri 256'dan
//! küçük olanlar bayt olarak saklanır; birleştirme tembeldir (halat), böylece
//! döngüde `s += x` karesel sürmez.

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell};
use core::cmp::Ordering;

enum Flat {
    /// Latin-1
    L(Box<[u8]>),
    W(Box<[u16]>),
}

struct Inner {
    len: usize,
    flat: OnceCell<Flat>,
    cat: Cell<Option<(JsStr, JsStr)>>,
    /// Özellik adı olarak kullanıldıysa numarası + 1
    atom: Cell<u32>,
}

#[derive(Clone)]
pub struct JsStr(Rc<Inner>);

/// Düzleştirilmiş içerik
#[derive(Clone, Copy)]
pub enum View<'a> {
    L(&'a [u8]),
    W(&'a [u16]),
}

/// Bundan kısa birleşimler hemen kopyalanır.
const ROPE_MIN: usize = 48;

impl Drop for Inner {
    fn drop(&mut self) {
        // Derin halatlar özyinelemeyle bırakılırsa yığın taşar.
        let Some((a, b)) = self.cat.take() else {
            return;
        };
        let mut todo = Vec::from([a, b]);
        while let Some(s) = todo.pop() {
            if let Some(i) = Rc::into_inner(s.0)
                && let Some((a, b)) = i.cat.take()
            {
                todo.push(a);
                todo.push(b);
            }
        }
    }
}

impl View<'_> {
    pub fn len(&self) -> usize {
        match self {
            View::L(a) => a.len(),
            View::W(a) => a.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn at(&self, i: usize) -> u16 {
        match self {
            View::L(a) => a[i] as u16,
            View::W(a) => a[i],
        }
    }

    pub fn get(&self, i: usize) -> Option<u16> {
        match self {
            View::L(a) => a.get(i).map(|&b| b as u16),
            View::W(a) => a.get(i).copied(),
        }
    }

    /// `i`deki kod noktası ve kapladığı birim
    pub fn code_point(&self, i: usize) -> (u32, usize) {
        let a = self.at(i) as u32;
        if (0xD800..0xDC00).contains(&a)
            && let Some(b) = self.get(i + 1)
            && (0xDC00..0xE000).contains(&b)
        {
            return (0x10000 + ((a - 0xD800) << 10) + (b as u32 - 0xDC00), 2);
        }
        (a, 1)
    }

    pub fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.len()).map(|i| self.at(i))
    }

    pub fn find(&self, needle: View, from: usize) -> Option<usize> {
        let (n, m) = (self.len(), needle.len());
        if m == 0 {
            return (from <= n).then_some(from);
        }
        if m > n {
            return None;
        }
        let first = needle.at(0);
        (from..=n - m).find(|&i| self.at(i) == first && (1..m).all(|j| self.at(i + j) == needle.at(j)))
    }

    pub fn rfind(&self, needle: View, from: usize) -> Option<usize> {
        let (n, m) = (self.len(), needle.len());
        if m > n {
            return None;
        }
        (0..=from.min(n - m)).rev().find(|&i| (0..m).all(|j| self.at(i + j) == needle.at(j)))
    }

    pub fn starts_with(&self, p: View, at: usize) -> bool {
        at + p.len() <= self.len() && (0..p.len()).all(|j| self.at(at + j) == p.at(j))
    }
}

impl JsStr {
    fn flat(f: Flat) -> JsStr {
        let len = match &f {
            Flat::L(a) => a.len(),
            Flat::W(a) => a.len(),
        };
        JsStr(Rc::new(Inner { len, flat: OnceCell::from(f), cat: Cell::new(None), atom: Cell::new(0) }))
    }

    pub fn latin1(b: Vec<u8>) -> JsStr {
        Self::flat(Flat::L(b.into_boxed_slice()))
    }

    pub fn units(u: Vec<u16>) -> JsStr {
        if u.iter().all(|&c| c < 256) { Self::latin1(u.iter().map(|&c| c as u8).collect()) } else { Self::flat(Flat::W(u.into_boxed_slice())) }
    }

    pub fn new(s: &str) -> JsStr {
        if s.is_ascii() { Self::latin1(s.as_bytes().to_vec()) } else { Self::units(s.encode_utf16().collect()) }
    }

    pub fn empty() -> JsStr {
        Self::latin1(Vec::new())
    }

    pub fn from_unit(c: u16) -> JsStr {
        if c < 256 { Self::latin1(Vec::from([c as u8])) } else { Self::flat(Flat::W(Box::new([c]))) }
    }

    /// Eşsiz vekil içermiyor mu
    pub fn is_well_formed(&self) -> bool {
        let v = self.view();
        let mut i = 0;
        while i < v.len() {
            let (c, n) = v.code_point(i);
            if (0xD800..0xE000).contains(&c) {
                return false;
            }
            i += n;
        }
        true
    }

    pub fn from_code_point(c: u32) -> JsStr {
        if c < 0x10000 { Self::from_unit(c as u16) } else { Self::flat(Flat::W(Box::new([0xD800 + ((c - 0x10000) >> 10) as u16, 0xDC00 + ((c - 0x10000) & 0x3FF) as u16]))) }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.0.len
    }

    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    pub fn view(&self) -> View<'_> {
        let f = self.0.flat.get_or_init(|| self.flatten());
        match f {
            Flat::L(a) => View::L(a),
            Flat::W(a) => View::W(a),
        }
    }

    fn flatten(&self) -> Flat {
        let Some((a, b)) = self.0.cat.take() else {
            return Flat::L(Box::new([]));
        };
        let mut latin: Vec<u8> = Vec::with_capacity(self.0.len);
        let mut wide: Vec<u16> = Vec::new();
        let mut is_wide = false;
        let mut todo = Vec::from([b, a]);
        while let Some(s) = todo.pop() {
            if s.0.flat.get().is_none() {
                // Başkasının da gördüğü ara halatlar bozulmamalı.
                if let Some((a, b)) = s.0.cat.take() {
                    s.0.cat.set(Some((a.clone(), b.clone())));
                    todo.push(b);
                    todo.push(a);
                }
                continue;
            }
            match s.view() {
                View::L(v) if !is_wide => latin.extend_from_slice(v),
                View::L(v) => wide.extend(v.iter().map(|&c| c as u16)),
                View::W(v) => {
                    if !is_wide {
                        is_wide = true;
                        wide = Vec::with_capacity(self.0.len);
                        wide.extend(latin.iter().map(|&c| c as u16));
                        latin = Vec::new();
                    }
                    wide.extend_from_slice(v);
                }
            }
        }
        if is_wide { Flat::W(wide.into_boxed_slice()) } else { Flat::L(latin.into_boxed_slice()) }
    }

    pub fn concat(&self, o: &JsStr) -> JsStr {
        if o.is_empty() {
            return self.clone();
        }
        if self.is_empty() {
            return o.clone();
        }
        let len = self.len() + o.len();
        if len >= ROPE_MIN {
            return JsStr(Rc::new(Inner { len, flat: OnceCell::new(), cat: Cell::new(Some((self.clone(), o.clone()))), atom: Cell::new(0) }));
        }
        match (self.view(), o.view()) {
            (View::L(a), View::L(b)) => Self::latin1([a, b].concat()),
            (a, b) => Self::flat(Flat::W(a.iter().chain(b.iter()).collect())),
        }
    }

    pub fn slice(&self, a: usize, b: usize) -> JsStr {
        if a == 0 && b == self.len() {
            return self.clone();
        }
        match self.view() {
            View::L(v) => Self::latin1(v[a..b].to_vec()),
            View::W(v) => Self::units(v[a..b].to_vec()),
        }
    }

    #[inline]
    pub fn at(&self, i: usize) -> u16 {
        self.view().at(i)
    }

    pub fn atom(&self) -> Option<u32> {
        self.0.atom.get().checked_sub(1)
    }

    pub fn set_atom(&self, a: u32) {
        self.0.atom.set(a + 1);
    }

    pub fn same(&self, o: &JsStr) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }

    pub fn hash(&self) -> u32 {
        let mut h = 0x811C_9DC5u32;
        let v = self.view();
        for i in 0..v.len() {
            h = (h ^ v.at(i) as u32).wrapping_mul(0x0100_0193);
        }
        h ^ (h >> 15)
    }

    /// Dizi sırası (kurallı onluk yazım, 2³²−2'ye kadar) ise değeri
    pub fn index(&self) -> Option<u32> {
        if self.len() == 0 || self.len() > 10 {
            return None;
        }
        let View::L(v) = self.view() else { return None };
        if v[0] == b'0' {
            return (v.len() == 1).then_some(0);
        }
        let mut n = 0u64;
        for &c in v {
            if !c.is_ascii_digit() {
                return None;
            }
            n = n * 10 + (c - b'0') as u64;
        }
        (n < u32::MAX as u64).then_some(n as u32)
    }

    pub fn cmp(&self, o: &JsStr) -> Ordering {
        match (self.view(), o.view()) {
            (View::L(a), View::L(b)) => a.cmp(b),
            (a, b) => a.iter().cmp(b.iter()),
        }
    }

    pub fn eq_str(&self, s: &str) -> bool {
        match self.view() {
            View::L(v) if s.is_ascii() => v == s.as_bytes(),
            v => v.iter().eq(s.encode_utf16()),
        }
    }
}

impl PartialEq for JsStr {
    fn eq(&self, o: &JsStr) -> bool {
        if self.same(o) {
            return true;
        }
        if self.len() != o.len() {
            return false;
        }
        match (self.view(), o.view()) {
            (View::L(a), View::L(b)) => a == b,
            (View::W(a), View::W(b)) => a == b,
            // Geniş biçim yalnızca gerektiğinde kullanılır; yine de karşılaştır.
            (a, b) => a.iter().eq(b.iter()),
        }
    }
}

impl core::fmt::Display for JsStr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        use core::fmt::Write;
        match self.view() {
            View::L(v) if v.is_ascii() => f.write_str(core::str::from_utf8(v).unwrap_or_default()),
            v => core::char::decode_utf16(v.iter()).try_for_each(|c| f.write_char(c.unwrap_or('\u{FFFD}'))),
        }
    }
}

impl core::fmt::Debug for JsStr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", alloc::format!("{self}"))
    }
}

impl From<&str> for JsStr {
    fn from(s: &str) -> JsStr {
        JsStr::new(s)
    }
}

impl From<String> for JsStr {
    fn from(s: String) -> JsStr {
        if s.is_ascii() { JsStr::latin1(s.into_bytes()) } else { JsStr::new(&s) }
    }
}
