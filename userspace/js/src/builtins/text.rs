//! String, RegExp, Number, Boolean ve genel metin işlevleri.

use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::array::Joiner;
use crate::heap::*;
use crate::lexer::a;
use crate::num;
use crate::regexp::{Caps, Regex};
use crate::str::{JsStr, View};
use crate::unicode::{Tables, normalize};
use crate::vm::*;

impl Vm {
    pub fn this_num(&mut self, a: &Args) -> Res<f64> {
        if let Value::Num(x) = a.this {
            return Ok(x);
        }
        if let Value::Obj(o) = a.this
            && let Kind::Wrap(Value::Num(x)) = self.heap.get(o).kind
        {
            return Ok(x);
        }
        Err(self.type_error("Number method called on a non-number"))
    }

    fn arg_str(&mut self, a: &Args, i: usize) -> Res<JsStr> {
        self.to_str(&a.get(i))
    }

    /// Düzenli ifade olmayan arama metni
    fn plain_arg(&mut self, a: &Args) -> Res<JsStr> {
        if is_regexp(self, &a.get(0))? {
            return Err(self.type_error("first argument must not be a regular expression"));
        }
        self.arg_str(a, 0)
    }

    pub fn compile_regexp(&mut self, src: &JsStr, flags: &JsStr) -> Res<Rc<Regex>> {
        Regex::new(src, flags).map(Rc::new).map_err(|e| {
            let m = format!("invalid regular expression: /{src}/: {e}");
            self.error(self.p.syntax_error, &m)
        })
    }
}

fn is_regexp(vm: &mut Vm, v: &Value) -> Res<bool> {
    let Value::Obj(o) = v else { return Ok(false) };
    let m = vm.get(*o, Key::sym(6))?;
    Ok(if m.is_undefined() { matches!(vm.heap.get(*o).kind, Kind::RegExp(..)) } else { m.truthy() })
}

pub fn case(s: &JsStr, upper: bool) -> JsStr {
    let v = s.view();
    if let View::L(b) = v
        && b.is_ascii()
    {
        return JsStr::latin1(if upper { b.to_ascii_uppercase() } else { b.to_ascii_lowercase() });
    }
    let mut out = Joiner::default();
    let mut i = 0;
    let mut buf = [0u16; 2];
    while i < v.len() {
        let (c, n) = v.code_point(i);
        match char::from_u32(c) {
            None => out.unit(c as u16),
            Some('Σ') if !upper => {
                // Sözcük sonundaki sigma
                let cased = |c: char| c.is_lowercase() || c.is_uppercase();
                let skip = |c: char| matches!(c, '\'' | '.' | ':' | '^' | '`' | '\u{AD}' | '\u{B7}' | '\u{2019}' | '\u{300}'..='\u{36F}' | '\u{180E}');
                let mut j = i;
                let mut before = false;
                while j > 0 {
                    j -= 1;
                    let c = if j > 0 && (0xDC00..0xE000).contains(&v.at(j)) {
                        j -= 1;
                        v.code_point(j).0
                    } else {
                        v.at(j) as u32
                    };
                    let c = char::from_u32(c).unwrap_or('\0');
                    if !skip(c) {
                        before = cased(c);
                        break;
                    }
                }
                let mut j = i + n;
                let mut after = false;
                while j < v.len() {
                    let (c, n) = v.code_point(j);
                    let c = char::from_u32(c).unwrap_or('\0');
                    if !skip(c) {
                        after = cased(c);
                        break;
                    }
                    j += n;
                }
                out.unit(if before && !after { 0x3C2 } else { 0x3C3 });
            }
            Some(ch) => {
                let mut put = |c: char| c.encode_utf16(&mut buf).iter().for_each(|&u| out.unit(u));
                if upper { ch.to_uppercase().for_each(&mut put) } else { ch.to_lowercase().for_each(&mut put) }
            }
        }
        i += n;
    }
    out.into_str()
}

fn pad(vm: &mut Vm, a: &Args, start: bool) -> Res<Value> {
    let s = vm.wrap_str(a)?;
    let n = vm.to_length(&a.get(0))?;
    let f = if a.get(1).is_undefined() { " ".into() } else { vm.arg_str(a, 1)? };
    if n <= s.len() || f.is_empty() {
        return Ok(s.into());
    }
    if n > 1 << 28 {
        return Err(vm.range_error("invalid string length"));
    }
    let mut out = Joiner::default();
    if !start {
        out.push(&s);
    }
    for i in 0..n - s.len() {
        out.unit(f.at(i % f.len()));
    }
    if start {
        out.push(&s);
    }
    Ok(out.finish(vm).into())
}

fn string(vm: &mut Vm, n: Obj) {
    let p = vm.add(vm.p.object, Kind::Wrap("".into()));
    vm.p.string = p;
    let c = vm.class("String", 1, p, |vm, a| {
        let s = match a.args.first() {
            None => JsStr::empty(),
            Some(Value::Sym(s)) if !a.is_new() => vm.key_text(Key::sym(*s)).into(),
            Some(v) => vm.to_str(v)?,
        };
        if !a.is_new() {
            return Ok(s.into());
        }
        let p = vm.proto_from(&a.new_target, vm.p.string)?;
        Ok(vm.add(p, Kind::Wrap(s.into())).into())
    });
    vm.method(c, "fromCharCode", 1, |vm, a| {
        let mut out = Joiner::default();
        for v in &a.args {
            out.unit(vm.to_i32(v)? as u16);
        }
        Ok(out.into_str().into())
    });
    vm.method(c, "fromCodePoint", 1, |vm, a| {
        let mut out = Joiner::default();
        for v in &a.args {
            let x = vm.to_num(v)?;
            if x != x as u32 as f64 || x > 1114111.0 {
                return Err(vm.range_error("invalid code point"));
            }
            out.push(&JsStr::from_code_point(x as u32));
        }
        Ok(out.into_str().into())
    });
    vm.method(c, "raw", 1, |vm, a| {
        let o = vm.to_object(&a.get(0))?;
        let r = vm.get(o, Key::atom(a::RAW))?;
        let r = vm.to_object(&r)?;
        let n = vm.length_of(r)?;
        let mut out = Joiner::default();
        for i in 0..n {
            let v = vm.at(r, i)?;
            out.push(&vm.to_str(&v)?);
            if i + 1 < n
                && let Some(v) = a.args.get(i + 1)
            {
                out.push(&vm.to_str(v)?);
            }
            vm.spend()?;
        }
        Ok(out.into_str().into())
    });
    let this_value: NativeFn = |vm, a| {
        if let Value::Str(_) = a.this {
            return Ok(a.this.clone());
        }
        if let Value::Obj(o) = a.this
            && let Kind::Wrap(v @ Value::Str(_)) = &vm.heap.get(o).kind
        {
            return Ok(v.clone());
        }
        Err(vm.type_error("not a string"))
    };
    vm.method(p, "toString", 0, this_value);
    vm.method(p, "valueOf", 0, this_value);
    vm.method(p, "at", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let i = vm.to_integer(&a.get(0))?;
        let i = if i < 0.0 { i + s.len() as f64 } else { i };
        Ok(if i < 0.0 || i >= s.len() as f64 { Value::Undefined } else { JsStr::from_unit(s.at(i as usize)).into() })
    });
    vm.method(p, "charAt", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let i = vm.to_integer(&a.get(0))?;
        Ok(if i < 0.0 || i >= s.len() as f64 { "".into() } else { JsStr::from_unit(s.at(i as usize)).into() })
    });
    vm.method(p, "charCodeAt", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let i = vm.to_integer(&a.get(0))?;
        Ok(Value::Num(if i < 0.0 || i >= s.len() as f64 { f64::NAN } else { s.at(i as usize) as f64 }))
    });
    vm.method(p, "codePointAt", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let i = vm.to_integer(&a.get(0))?;
        Ok(if i < 0.0 || i >= s.len() as f64 { Value::Undefined } else { Value::Num(s.view().code_point(i as usize).0 as f64) })
    });
    vm.method(p, "concat", 1, |vm, a| {
        let mut s = vm.wrap_str(a)?;
        for v in &a.args {
            let t = vm.to_str(v)?;
            s = vm.concat(&s, &t)?;
        }
        Ok(s.into())
    });
    vm.method(p, "includes", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let t = vm.plain_arg(a)?;
        let i = vm.to_integer(&a.get(1))?.clamp(0.0, s.len() as f64) as usize;
        Ok(s.view().find(t.view(), i).is_some().into())
    });
    vm.method(p, "startsWith", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let t = vm.plain_arg(a)?;
        let i = vm.to_integer(&a.get(1))?.clamp(0.0, s.len() as f64) as usize;
        Ok(s.view().starts_with(t.view(), i).into())
    });
    vm.method(p, "endsWith", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let t = vm.plain_arg(a)?;
        let e = if a.get(1).is_undefined() { s.len() } else { vm.to_integer(&a.get(1))?.clamp(0.0, s.len() as f64) as usize };
        Ok((t.len() <= e && s.view().starts_with(t.view(), e - t.len())).into())
    });
    vm.method(p, "indexOf", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let t = vm.arg_str(a, 0)?;
        let i = vm.to_integer(&a.get(1))?.clamp(0.0, s.len() as f64) as usize;
        Ok(s.view().find(t.view(), i).map_or(Value::Num(-1.0), Value::from))
    });
    vm.method(p, "lastIndexOf", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let t = vm.arg_str(a, 0)?;
        let x = vm.to_num(&a.get(1))?;
        let i = if x.is_nan() { s.len() } else { x.clamp(0.0, s.len() as f64) as usize };
        Ok(s.view().rfind(t.view(), i).map_or(Value::Num(-1.0), Value::from))
    });
    vm.method(p, "localeCompare", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let t = vm.arg_str(a, 0)?;
        let u = vm.unicode();
        Ok(Value::Num(compare(&u, &s, &t) as i32 as f64))
    });
    vm.method(p, "normalize", 0, |vm, a| {
        let s = vm.wrap_str(a)?;
        let f = if a.get(0).is_undefined() { "NFC".into() } else { vm.arg_str(a, 0)? };
        let f = format!("{f}");
        if !matches!(&*f, "NFC" | "NFD" | "NFKC" | "NFKD") {
            return Err(vm.range_error("the normalization form should be one of NFC, NFD, NFKC, NFKD"));
        }
        let u = vm.unicode();
        Ok(crate::unicode::normalize(&u, &s, f.contains('K'), f.ends_with('C')).into())
    });
    vm.method(p, "padStart", 1, |vm, a| pad(vm, a, true));
    vm.method(p, "padEnd", 1, |vm, a| pad(vm, a, false));
    vm.method(p, "repeat", 1, |vm, a| {
        let s = vm.wrap_str(a)?;
        let n = vm.to_integer(&a.get(0))?;
        if n < 0.0 || n.is_infinite() {
            return Err(vm.range_error("invalid count value"));
        }
        if s.is_empty() {
            return Ok(s.into());
        }
        if n * s.len() as f64 > (1 << 28) as f64 {
            return Err(vm.range_error("invalid string length"));
        }
        let mut out = Joiner::default();
        for _ in 0..n as usize {
            out.push(&s);
        }
        Ok(out.finish(vm).into())
    });
    vm.method(p, "slice", 2, |vm, a| {
        let s = vm.wrap_str(a)?;
        let x = vm.to_relative(&a.get(0), s.len(), 0)?;
        let y = vm.to_relative(&a.get(1), s.len(), s.len())?;
        Ok(if x < y { s.slice(x, y).into() } else { "".into() })
    });
    vm.method(p, "substring", 2, |vm, a| {
        let s = vm.wrap_str(a)?;
        let n = s.len() as f64;
        let x = vm.to_integer(&a.get(0))?.clamp(0.0, n) as usize;
        let y = if a.get(1).is_undefined() { s.len() } else { vm.to_integer(&a.get(1))?.clamp(0.0, n) as usize };
        Ok(s.slice(x.min(y), x.max(y)).into())
    });
    vm.method(p, "substr", 2, |vm, a| {
        let s = vm.wrap_str(a)?;
        let x = vm.to_relative(&a.get(0), s.len(), 0)?;
        let n = if a.get(1).is_undefined() { s.len() } else { vm.to_integer(&a.get(1))?.clamp(0.0, s.len() as f64) as usize };
        Ok(s.slice(x, (x + n).min(s.len())).into())
    });
    vm.method(p, "toLowerCase", 0, |vm, a| Ok(case(&vm.wrap_str(a)?, false).into()));
    vm.method(p, "toUpperCase", 0, |vm, a| Ok(case(&vm.wrap_str(a)?, true).into()));
    vm.method(p, "toLocaleLowerCase", 0, |vm, a| locale_case(vm, a, false));
    vm.method(p, "toLocaleUpperCase", 0, |vm, a| locale_case(vm, a, true));
    vm.method(p, "trim", 0, |vm, a| {
        let s = vm.wrap_str(a)?;
        let (x, y) = num::trim(s.view());
        Ok(s.slice(x, y).into())
    });
    let f = vm.method(p, "trimStart", 0, |vm, a| {
        let s = vm.wrap_str(a)?;
        let (x, _) = num::trim(s.view());
        Ok(s.slice(x, s.len()).into())
    });
    vm.def_hidden(p, "trimLeft", f);
    let f = vm.method(p, "trimEnd", 0, |vm, a| {
        let s = vm.wrap_str(a)?;
        let (x, y) = num::trim(s.view());
        Ok(s.slice(0, if x == y { 0 } else { y }).into())
    });
    vm.def_hidden(p, "trimRight", f);
    vm.method(p, "isWellFormed", 0, |vm, a| {
        let s = vm.wrap_str(a)?;
        Ok(well_formed(&s).same(&s).into())
    });
    vm.method(p, "toWellFormed", 0, |vm, a| Ok(well_formed(&vm.wrap_str(a)?).into()));
    let it = vm.add(vm.p.iterator, Kind::Plain);
    vm.p.string_iterator = it;
    vm.tag(it, "String Iterator");
    vm.method(it, "next", 0, |vm, a| {
        let o = vm.need_obj(&a.this, "String Iterator")?;
        let Kind::StrWalker(s, i) = &mut vm.heap.get_mut(o).kind else {
            return Err(vm.type_error("not a String Iterator"));
        };
        if *i >= s.len() {
            return Ok(vm.iter_result(Value::Undefined, true));
        }
        let n = s.view().code_point(*i).1;
        let c = s.slice(*i, *i + n);
        *i += n;
        Ok(vm.iter_result(c.into(), false))
    });
    vm.method(p, "@@iterator", 0, |vm, a| {
        let s = vm.wrap_str(a)?;
        Ok(vm.add(vm.p.string_iterator, Kind::StrWalker(s, 0)).into())
    });
    // Metni ayırıcıyla böler; ayırıcı metindir
    vm.method(n, "splitText", 3, |vm, a| {
        let (Value::Str(s), Value::Str(t)) = (a.get(0), a.get(1)) else {
            return Ok(Value::Undefined);
        };
        let Value::Num(lim) = a.get(2) else {
            return Ok(Value::Undefined);
        };
        let lim = lim as usize;
        let mut out = Vec::new();
        if t.is_empty() {
            for i in 0..s.len().min(lim) {
                out.push(JsStr::from_unit(s.at(i)).into());
            }
        } else {
            let mut i = 0;
            while out.len() < lim {
                let Some(j) = s.view().find(t.view(), i) else {
                    out.push(s.slice(i, s.len()).into());
                    break;
                };
                out.push(s.slice(i, j).into());
                i = j + t.len();
            }
        }
        vm.heap.fresh += s.len() + out.len() * 48;
        Ok(vm.array(out).into())
    });
    // GetSubstitution(eşleşen, metin, yer, yakalananlar, adlar, kalıp)
    vm.method(n, "substitute", 6, |vm, a| {
        let (Value::Str(m), Value::Str(s), Value::Num(at), Value::Str(r)) = (a.get(0), a.get(1), a.get(2), a.get(5)) else {
            return Ok(Value::Undefined);
        };
        let caps = if a.get(3).is_undefined() { Vec::new() } else { vm.list_from(&a.get(3))? };
        let mut out = Joiner::default();
        substitute(vm, &mut out, &r, &s, at as usize, &m, &caps, &a.get(4))?;
        Ok(out.finish(vm).into())
    });
}

/// Aksan ve büyük-küçük ayrımı en sona kalan sıralama
pub fn compare(u: &Tables, x: &JsStr, y: &JsStr) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    let (x, y) = (normalize(u, x, false, true), normalize(u, y, false, true));
    let key = |s: &JsStr, level: u8| -> Vec<u32> {
        let t = if level < 2 { normalize(u, s, false, false) } else { s.clone() };
        let v = t.view();
        let mut out = Vec::new();
        let mut i = 0;
        while i < v.len() {
            let (c, n) = v.code_point(i);
            i += n;
            if level == 0 && (0x300..0x370).contains(&c) {
                continue;
            }
            let ch = char::from_u32(c).unwrap_or('\u{FFFD}');
            let low = if level < 2 { ch.to_lowercase().next().unwrap_or(ch) } else { ch };
            // Boşluk < noktalama < rakam < harf; küçük harf büyükten önce
            let class = if low.is_whitespace() {
                0
            } else if low.is_alphabetic() {
                3
            } else if low.is_numeric() {
                2
            } else {
                1
            };
            out.push(class << 24 | if level == 2 { !(low as u32) & 0xFF_FFFF } else { low as u32 });
        }
        out
    };
    (0..3).map(|l| key(&x, l).cmp(&key(&y, l))).find(|o| *o != Ordering::Equal).unwrap_or(Ordering::Equal)
}

fn locale_case(vm: &mut Vm, a: &Args, upper: bool) -> Res<Value> {
    let mut s = vm.wrap_str(a)?;
    let mut l = a.get(0);
    if let Value::Obj(o) = l {
        l = vm.at(o, 0)?;
    }
    if let Value::Str(l) = l
        && matches!(format!("{l}").split('-').next(), Some("tr" | "az"))
    {
        let v = s.view();
        let mut out = Joiner::default();
        for c in v.iter() {
            out.unit(match (upper, c) {
                (true, 0x69) => 0x130,
                (true, 0x131) => 0x49,
                (false, 0x49) => 0x131,
                (false, 0x130) => 0x69,
                _ => c,
            });
        }
        s = out.into_str();
    }
    Ok(case(&s, upper).into())
}

fn well_formed(s: &JsStr) -> JsStr {
    let v = s.view();
    let View::W(_) = v else { return s.clone() };
    let mut out = Joiner::default();
    let mut bad = false;
    let mut i = 0;
    while i < v.len() {
        let (c, n) = v.code_point(i);
        if (0xD800..0xE000).contains(&c) {
            bad = true;
            out.unit(0xFFFD);
        } else {
            (i..i + n).for_each(|j| out.unit(v.at(j)));
        }
        i += n;
    }
    if bad { out.into_str() } else { s.clone() }
}

#[allow(clippy::too_many_arguments)]
fn substitute(vm: &mut Vm, out: &mut Joiner, r: &JsStr, s: &JsStr, at: usize, m: &JsStr, caps: &[Value], groups: &Value) -> Res<()> {
    let v = r.view();
    let mut i = 0;
    while i < v.len() {
        let c = v.at(i);
        i += 1;
        if c != 36 || i >= v.len() {
            out.unit(c);
            continue;
        }
        let digit = |i: usize| v.get(i).filter(|c| (48..58).contains(c)).map(|c| c as usize - 48);
        match v.at(i) as u8 as char {
            '$' => out.unit(36),
            '&' => out.push(m),
            '`' => out.push(&s.slice(0, at)),
            '\'' => out.push(&s.slice((at + m.len()).min(s.len()), s.len())),
            '0'..='9' if v.at(i) < 128 => {
                let d = digit(i).unwrap_or(0);
                let (n, len) = match digit(i + 1).map(|e| d * 10 + e) {
                    Some(n) if n >= 1 && n <= caps.len() => (n, 2),
                    _ => (d, 1),
                };
                if n == 0 || n > caps.len() {
                    out.unit(36);
                    continue;
                }
                if !caps[n - 1].is_undefined() {
                    let t = vm.to_str(&caps[n - 1])?;
                    out.push(&t);
                }
                i += len;
                continue;
            }
            '<' if groups.obj().is_some() => {
                let Some(e) = (i..v.len()).find(|&j| v.at(j) == 62) else {
                    out.unit(36);
                    continue;
                };
                let k = vm.key_str(&r.slice(i + 1, e));
                let g = vm.get_v(groups, k)?;
                if !g.is_undefined() {
                    let t = vm.to_str(&g)?;
                    out.push(&t);
                }
                i = e;
            }
            _ => {
                out.unit(36);
                continue;
            }
        }
        i += 1;
    }
    Ok(())
}

// ───────────────────────────── RegExp ─────────────────────────────

fn this_regexp(vm: &mut Vm, v: &Value) -> Res<(Obj, Rc<Regex>, JsStr, JsStr)> {
    if let Value::Obj(o) = v
        && let Kind::RegExp(r, s, f) = &vm.heap.get(*o).kind
    {
        return Ok((*o, r.clone(), s.clone(), f.clone()));
    }
    Err(vm.type_error("not a regular expression"))
}

/// `exec`in dizi kurmayan hali: `lastIndex` kurallarıyla
fn exec_raw(vm: &mut Vm, o: Obj, re: &Regex, s: &JsStr) -> Res<Option<Caps>> {
    let k = Key::atom(a::LAST_INDEX);
    let last = vm.get(o, k)?;
    let last = vm.to_length(&last)?;
    let uses = re.global || re.sticky;
    let start = if uses { last } else { 0 };
    let r = if start > s.len() { None } else { re.exec(s.view(), start, re.sticky) };
    vm.spend()?;
    match &r {
        None if uses => vm.put(o, k, Value::Num(0.0))?,
        Some(c) if uses => {
            let e = c[0].map_or(0, |x| x.1);
            vm.put(o, k, e.into())?;
        }
        _ => {}
    }
    Ok(r)
}

fn match_array(vm: &mut Vm, re: &Regex, s: &JsStr, c: &Caps) -> Obj {
    let part = |x: &Option<(usize, usize)>| x.map_or(Value::Undefined, |(x, y)| s.slice(x, y).into());
    let list: Vec<Value> = c.iter().map(part).collect();
    let named = |vm: &mut Vm, get: &dyn Fn(&mut Vm, usize) -> Value| {
        if re.names.is_empty() {
            return Value::Undefined;
        }
        let g = vm.object();
        vm.heap.get_mut(g).proto = None;
        for (n, i) in &re.names {
            let v = get(vm, *i as usize);
            let k = vm.key_str(n);
            // Yinelenen adlarda eşleşen kalır
            if !v.is_undefined() || vm.own(g, k).is_none() {
                vm.def(g, k, v, ALL);
            }
        }
        g.into()
    };
    let g = named(vm, &|_, i| part(&c[i]));
    vm.heap.fresh += 100 + s.len().min(400);
    let r = vm.array(list);
    let p = &mut vm.heap.get_mut(r).props;
    p.push(Key::atom(a::INDEX), c[0].map_or(0, |x| x.0).into(), ALL);
    p.push(Key::atom(a::INPUT), s.clone().into(), ALL);
    p.push(Key::atom(a::GROUPS), g, ALL);
    if re.indices {
        let pair = |vm: &mut Vm, i: usize| c[i].map_or(Value::Undefined, |(x, y)| vm.array(Vec::from([x.into(), y.into()])).into());
        let l = (0..c.len()).map(|i| pair(vm, i)).collect();
        let l = vm.array(l);
        let g = named(vm, &pair);
        vm.def(l, Key::atom(a::GROUPS), g, ALL);
        vm.def(r, Key::atom(a::INDICES), l.into(), ALL);
    }
    r
}

/// Kullanıcı `exec`i değiştirmiş olabilir.
fn exec_any(vm: &mut Vm, r: Obj, s: &JsStr) -> Res<Value> {
    let f = vm.get(r, Key::atom(a::EXEC))?;
    if vm.callable(&f) && f.obj() != Some(vm.p.regexp_exec) {
        let v = vm.call(&f, r.into(), &[s.clone().into()])?;
        return if matches!(v, Value::Null | Value::Obj(_)) { Ok(v) } else { Err(vm.type_error("exec result must be an object or null")) };
    }
    let (o, re, ..) = this_regexp(vm, &r.into())?;
    Ok(exec_raw(vm, o, &re, s)?.map_or(Value::Null, |c| match_array(vm, &re, s, &c).into()))
}

fn regexp(vm: &mut Vm, n: Obj) {
    let p = vm.plain();
    vm.p.regexp = p;
    let c = vm.class("RegExp", 2, p, |vm, a| {
        let (pat, fl) = (a.get(0), a.get(1));
        let like = is_regexp(vm, &pat)?;
        if !a.is_new()
            && like
            && fl.is_undefined()
            && let Value::Obj(o) = pat
        {
            let c = vm.get(o, Key::atom(a::CONSTRUCTOR))?;
            if c.strict_eq(&a.func.into()) {
                return Ok(pat);
            }
        }
        let (src, flags) = if let Value::Obj(o) = pat
            && let Kind::RegExp(_, s, f) = &vm.heap.get(o).kind
        {
            let (s, f) = (s.clone(), f.clone());
            (Value::Str(s), if fl.is_undefined() { f.into() } else { fl })
        } else if like && let Value::Obj(o) = pat {
            let s = vm.get(o, Key::atom(a::SOURCE))?;
            (s, if fl.is_undefined() { vm.get(o, Key::atom(a::FLAGS))? } else { fl })
        } else {
            (pat, fl)
        };
        let nt = if a.is_new() { a.new_target.clone() } else { a.func.into() };
        let proto = vm.proto_from(&nt, vm.p.regexp)?;
        let src = if src.is_undefined() { JsStr::empty() } else { vm.to_str(&src)? };
        let flags = if flags.is_undefined() { JsStr::empty() } else { vm.to_str(&flags)? };
        let re = vm.compile_regexp(&src, &flags)?;
        let o = vm.regexp(re, src, flags);
        vm.heap.get_mut(o).proto = Some(proto);
        Ok(o.into())
    });
    vm.getter(c, "@@species", |_, a| Ok(a.this.clone()));
    vm.method(p, "compile", 2, |vm, a| {
        let (o, ..) = this_regexp(vm, &a.this)?;
        let (src, flags) = match a.get(0) {
            Value::Obj(x) if matches!(vm.heap.get(x).kind, Kind::RegExp(..)) => {
                if !a.get(1).is_undefined() {
                    return Err(vm.type_error("flags must be undefined when compiling from a regular expression"));
                }
                let (_, _, s, f) = this_regexp(vm, &x.into())?;
                (s, f)
            }
            v => {
                let s = if v.is_undefined() { JsStr::empty() } else { vm.to_str(&v)? };
                (s, if a.get(1).is_undefined() { JsStr::empty() } else { vm.arg_str(a, 1)? })
            }
        };
        let re = vm.compile_regexp(&src, &flags)?;
        vm.heap.get_mut(o).kind = Kind::RegExp(re, src, flags);
        vm.put(o, Key::atom(a::LAST_INDEX), Value::Num(0.0))?;
        Ok(o.into())
    });
    vm.p.regexp_exec = vm.method(p, "exec", 1, |vm, a| {
        let (o, re, ..) = this_regexp(vm, &a.this)?;
        let s = vm.arg_str(a, 0)?;
        Ok(exec_raw(vm, o, &re, &s)?.map_or(Value::Null, |c| match_array(vm, &re, &s, &c).into()))
    });
    vm.method(p, "test", 1, |vm, a| {
        let o = vm.need_obj(&a.this, "RegExp.prototype.test receiver")?;
        let s = vm.arg_str(a, 0)?;
        let f = vm.get(o, Key::atom(a::EXEC))?;
        if f.obj() == Some(vm.p.regexp_exec)
            && let Ok((o, re, ..)) = this_regexp(vm, &a.this)
        {
            return Ok(exec_raw(vm, o, &re, &s)?.is_some().into());
        }
        Ok((!matches!(exec_any(vm, o, &s)?, Value::Null)).into())
    });
    vm.method(p, "toString", 0, |vm, a| {
        let o = vm.need_obj(&a.this, "RegExp.prototype.toString receiver")?;
        let s = vm.get(o, Key::atom(a::SOURCE))?;
        let s = vm.to_str(&s)?;
        let f = vm.get(o, Key::atom(a::FLAGS))?;
        let f = vm.to_str(&f)?;
        Ok(JsStr::new("/").concat(&s).concat(&"/".into()).concat(&f).into())
    });
    vm.getter(p, "source", |vm, a| {
        if a.this.obj() == Some(vm.p.regexp) {
            return Ok("(?:)".into());
        }
        let (_, _, s, _) = this_regexp(vm, &a.this)?;
        if s.is_empty() {
            return Ok("(?:)".into());
        }
        let v = s.view();
        let mut out = Joiner::default();
        let (mut class, mut esc) = (false, false);
        for c in v.iter() {
            match c {
                47 if !class && !esc => out.text("\\/"),
                10 => out.text(if esc { "n" } else { "\\n" }),
                13 => out.text(if esc { "r" } else { "\\r" }),
                0x2028 => out.text(if esc { "u2028" } else { "\\u2028" }),
                0x2029 => out.text(if esc { "u2029" } else { "\\u2029" }),
                c => out.unit(c),
            }
            if esc {
                esc = false;
            } else {
                match c {
                    92 => esc = true,
                    91 => class = true,
                    93 => class = false,
                    _ => {}
                }
            }
        }
        Ok(out.into_str().into())
    });
    vm.getter(p, "flags", |vm, a| {
        let o = vm.need_obj(&a.this, "RegExp.prototype.flags receiver")?;
        let mut s = String::new();
        for (n, c) in [("hasIndices", 'd'), ("global", 'g'), ("ignoreCase", 'i'), ("multiline", 'm'), ("dotAll", 's'), ("unicode", 'u'), ("unicodeSets", 'v'), ("sticky", 'y')] {
            if vm.get_name(o, n)?.truthy() {
                s.push(c);
            }
        }
        Ok(s.as_str().into())
    });
    macro_rules! flags {
        ($($n:literal $c:literal)*) => {
            $(vm.getter(p, $n, |vm, a| {
                if a.this.obj() == Some(vm.p.regexp) {
                    return Ok(Value::Undefined);
                }
                let (.., f) = this_regexp(vm, &a.this)?;
                Ok(f.view().iter().any(|c| c == $c as u16).into())
            });)*
        };
    }
    flags!("hasIndices" 'd' "global" 'g' "ignoreCase" 'i' "multiline" 'm' "dotAll" 's' "unicode" 'u' "unicodeSets" 'v' "sticky" 'y');

    vm.method(n, "exec", 2, |vm, a| {
        let (Value::Obj(r), Value::Str(s)) = (a.get(0), a.get(1)) else {
            return Ok(Value::Undefined);
        };
        exec_any(vm, r, &s)
    });
    vm.method(n, "isRegExp", 1, |vm, a| Ok(is_regexp(vm, &a.get(0))?.into()));
    // Sıradaki arama yeri: boş eşleşmeler ilerler
    vm.method(n, "advance", 3, |_, a| {
        let (Value::Str(s), Value::Num(i)) = (a.get(0), a.get(1)) else {
            return Ok(Value::Undefined);
        };
        let step = if a.get(2).truthy() && i < s.len() as f64 { s.view().code_point(i as usize).1 } else { 1 };
        Ok(Value::Num(i + step as f64))
    });
    // Kimsenin değiştirmediği ifadede metinle değiştirme; olmazsa tanımsız
    vm.method(n, "replaceFast", 3, |vm, a| {
        let (Value::Str(s), Value::Str(r)) = (a.get(1), a.get(2)) else {
            return Ok(Value::Undefined);
        };
        let Some((o, re)) = pristine(vm, &a.get(0)) else {
            return Ok(Value::Undefined);
        };
        let mut out = Joiner::default();
        let mut at = 0;
        let mut last = if re.sticky { vm.own(o, Key::atom(a::LAST_INDEX)).and_then(|e| if let Value::Num(x) = e.value { Some(x as usize) } else { None }).unwrap_or(0) } else { 0 };
        if re.global {
            last = 0;
        }
        let plain = !r.view().iter().any(|c| c == 36);
        let mut end = 0;
        while last <= s.len() {
            vm.spend()?;
            let Some(c) = re.exec(s.view(), last, re.sticky) else {
                end = 0;
                break;
            };
            let (x, y) = c[0].unwrap_or((0, 0));
            end = y;
            out.push(&s.slice(at, x));
            if plain {
                out.push(&r);
            } else {
                let m = match_array(vm, &re, &s, &c);
                let g = vm.own(m, Key::atom(a::GROUPS)).map_or(Value::Undefined, |e| e.value);
                let caps: Vec<Value> = c[1..].iter().map(|x| x.map_or(Value::Undefined, |(x, y)| s.slice(x, y).into())).collect();
                substitute(vm, &mut out, &r, &s, x, &s.slice(x, y), &caps, &g)?;
            }
            at = y;
            last = if y > x { y } else { y + if re.unicode && y < s.len() { s.view().code_point(y).1 } else { 1 } };
            if !re.global {
                break;
            }
        }
        if re.global || re.sticky {
            let v = if re.global { 0 } else { end };
            vm.put(o, Key::atom(a::LAST_INDEX), v.into())?;
        }
        if at == 0 && out.len() == 0 {
            return Ok(s.into());
        }
        out.push(&s.slice(at, s.len()));
        Ok(out.finish(vm).into())
    });
    // Aynı koşulda `match` (genel) ve `split`
    vm.method(n, "matchFast", 2, |vm, a| {
        let Value::Str(s) = a.get(1) else {
            return Ok(Value::Undefined);
        };
        let Some((o, re)) = pristine(vm, &a.get(0)) else {
            return Ok(Value::Undefined);
        };
        if !re.global {
            return Ok(Value::Undefined);
        }
        let mut out = Vec::new();
        let mut last = 0;
        while last <= s.len() {
            vm.spend()?;
            let Some(c) = re.exec(s.view(), last, re.sticky) else {
                break;
            };
            let (x, y) = c[0].unwrap_or((0, 0));
            out.push(s.slice(x, y).into());
            last = if y > x { y } else { y + if re.unicode && y < s.len() { s.view().code_point(y).1 } else { 1 } };
        }
        vm.put(o, Key::atom(a::LAST_INDEX), Value::Num(0.0))?;
        Ok(if out.is_empty() { Value::Null } else { vm.array(out).into() })
    });
    vm.method(n, "splitFast", 3, |vm, a| {
        let (Value::Str(s), Value::Num(lim)) = (a.get(1), a.get(2)) else {
            return Ok(Value::Undefined);
        };
        let Some((_, re)) = pristine(vm, &a.get(0)) else {
            return Ok(Value::Undefined);
        };
        let lim = lim as usize;
        let mut out: Vec<Value> = Vec::new();
        if lim == 0 {
            return Ok(vm.array(out).into());
        }
        if s.is_empty() {
            if re.exec(s.view(), 0, true).is_none() {
                out.push(s.into());
            }
            return Ok(vm.array(out).into());
        }
        let (mut p, mut q) = (0, 0);
        while q < s.len() {
            vm.spend()?;
            let Some(c) = re.exec(s.view(), q, re.sticky) else {
                if re.sticky {
                    q += 1;
                    continue;
                }
                break;
            };
            let (x, y) = c[0].unwrap_or((0, 0));
            if x >= s.len() {
                break;
            }
            if y == p || y == x && x == p {
                q = x.max(q) + if re.unicode { s.view().code_point(x.max(q)).1 } else { 1 };
                continue;
            }
            out.push(s.slice(p, x).into());
            for c in &c[1..] {
                if out.len() < lim {
                    out.push(c.map_or(Value::Undefined, |(x, y)| s.slice(x, y).into()));
                }
            }
            if out.len() >= lim {
                out.truncate(lim);
                return Ok(vm.array(out).into());
            }
            p = y;
            q = if y > x { y } else { y + if re.unicode && y < s.len() { s.view().code_point(y).1 } else { 1 } };
        }
        out.push(s.slice(p, s.len()).into());
        Ok(vm.array(out).into())
    });
    let it = vm.add(vm.p.iterator, Kind::Plain);
    vm.tag(it, "RegExp String Iterator");
    vm.def_name(n, "regexpIterator", it);
}

/// Yerleşik davranışı değiştirilmemiş düzenli ifade
fn pristine(vm: &mut Vm, v: &Value) -> Option<(Obj, Rc<Regex>)> {
    let o = v.obj()?;
    let ob = vm.heap.get(o);
    let Kind::RegExp(re, ..) = &ob.kind else {
        return None;
    };
    let re = re.clone();
    if ob.proto != Some(vm.p.regexp) || ob.props.len() != 1 || !matches!(ob.props.iter().next(), Some(Entry { value: Value::Num(_), flags: W, .. })) {
        return None;
    }
    let p = vm.p.regexp;
    let ok = vm.own(p, Key::atom(a::EXEC)).is_some_and(|e| e.value.obj() == Some(vm.p.regexp_exec))
        && vm.own(p, Key::atom(a::FLAGS)).is_some_and(|e| matches!(e.value, Value::Pair(..)));
    let c = vm.own(p, Key::atom(a::CONSTRUCTOR))?.value.obj()?;
    let g = vm.names.str("RegExp");
    let same = vm.own(vm.global, Key::atom(g)).is_some_and(|e| e.value.obj() == Some(c)) && vm.own(c, Key::sym(SYM_SPECIES)).is_some_and(|e| matches!(e.value, Value::Pair(..)));
    (ok && same).then_some((o, re))
}

// ───────────────────────────── Number ve ötekiler ─────────────────────────────

fn number(vm: &mut Vm) {
    let p = vm.add(vm.p.object, Kind::Wrap(Value::Num(0.0)));
    vm.p.number = p;
    let c = vm.class("Number", 1, p, |vm, a| {
        let x = if a.args.is_empty() { 0.0 } else { vm.to_num(&a.get(0))? };
        if !a.is_new() {
            return Ok(Value::Num(x));
        }
        let p = vm.proto_from(&a.new_target, vm.p.number)?;
        Ok(vm.add(p, Kind::Wrap(Value::Num(x))).into())
    });
    for (n, x) in [
        ("MAX_SAFE_INTEGER", 9007199254740991.0),
        ("MIN_SAFE_INTEGER", -9007199254740991.0),
        ("MAX_VALUE", f64::MAX),
        ("MIN_VALUE", 5e-324),
        ("EPSILON", f64::EPSILON),
        ("NaN", f64::NAN),
        ("POSITIVE_INFINITY", f64::INFINITY),
        ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
    ] {
        vm.constant(c, n, x);
    }
    fn whole(v: &Value) -> bool {
        matches!(v, Value::Num(x) if x.is_finite() && libm::trunc(*x) == *x)
    }
    vm.method(c, "isInteger", 1, |_, a| Ok(whole(&a.get(0)).into()));
    vm.method(c, "isSafeInteger", 1, |_, a| Ok((whole(&a.get(0)) && matches!(a.get(0), Value::Num(x) if x.abs() <= 9007199254740991.0)).into()));
    vm.method(c, "isFinite", 1, |_, a| Ok(matches!(a.get(0), Value::Num(x) if x.is_finite()).into()));
    vm.method(c, "isNaN", 1, |_, a| Ok(matches!(a.get(0), Value::Num(x) if x.is_nan()).into()));
    vm.method(p, "valueOf", 0, |vm, a| vm.this_num(a).map(Value::Num));
    vm.method(p, "toString", 1, |vm, a| {
        let x = vm.this_num(a)?;
        let r = if a.get(0).is_undefined() { 10.0 } else { vm.to_integer(&a.get(0))? };
        if !(2.0..=36.0).contains(&r) {
            return Err(vm.range_error("toString() radix must be between 2 and 36"));
        }
        Ok(Value::Str(if r == 10.0 { num::to_js(x) } else { num::to_radix(x, r as u32).into() }))
    });
    vm.method(p, "toFixed", 1, |vm, a| {
        let x = vm.this_num(a)?;
        let f = vm.to_integer(&a.get(0))?;
        if !(0.0..=100.0).contains(&f) {
            return Err(vm.range_error("toFixed() digits argument must be between 0 and 100"));
        }
        Ok(Value::Str(if x.abs() >= 1e21 || !x.is_finite() { num::to_js(x) } else { num::to_fixed(x, f as usize).into() }))
    });
    vm.method(p, "toExponential", 1, |vm, a| {
        let x = vm.this_num(a)?;
        let f = vm.to_integer(&a.get(0))?;
        if !x.is_finite() {
            return Ok(num::to_js(x).into());
        }
        if !(0.0..=100.0).contains(&f) {
            return Err(vm.range_error("toExponential() argument must be between 0 and 100"));
        }
        Ok(Value::Str(num::to_exponential(x, (!a.get(0).is_undefined()).then_some(f as usize)).into()))
    });
    vm.method(p, "toPrecision", 1, |vm, a| {
        let x = vm.this_num(a)?;
        if a.get(0).is_undefined() {
            return Ok(num::to_js(x).into());
        }
        let f = vm.to_integer(&a.get(0))?;
        if !x.is_finite() {
            return Ok(num::to_js(x).into());
        }
        if !(1.0..=100.0).contains(&f) {
            return Err(vm.range_error("toPrecision() argument must be between 1 and 100"));
        }
        Ok(Value::Str(num::to_precision(x, f as usize).into()))
    });

    let g = vm.global;
    let f = vm.method(g, "parseInt", 2, |vm, a| {
        let s = vm.arg_str(a, 0)?;
        let r = vm.to_i32(&a.get(1))?;
        let v = s.view();
        let (mut i, e) = num::trim(v);
        let neg = i < e && v.at(i) == 45;
        if i < e && matches!(v.at(i), 43 | 45) {
            i += 1;
        }
        let mut r = r;
        if r != 0 && !(2..=36).contains(&r) {
            return Ok(Value::Num(f64::NAN));
        }
        if (r == 0 || r == 16) && i + 1 < e && v.at(i) == 48 && v.at(i + 1) | 32 == 120 {
            i += 2;
            r = 16;
        }
        if r == 0 {
            r = 10;
        }
        let d: Vec<u32> = (i..e).map_while(|i| char::from_u32(v.at(i) as u32).filter(char::is_ascii)?.to_digit(r as u32)).collect();
        if d.is_empty() {
            return Ok(Value::Num(f64::NAN));
        }
        let x = if r == 10 && d.len() > 15 {
            d.iter().map(|d| (b'0' + *d as u8) as char).collect::<String>().parse().unwrap_or(f64::NAN)
        } else {
            num::from_digits(d.into_iter(), r as u32)
        };
        Ok(Value::Num(if neg { -x } else { x }))
    });
    vm.def_hidden(c, "parseInt", f);
    let f = vm.method(g, "parseFloat", 1, |vm, a| {
        let s = vm.arg_str(a, 0)?;
        let v = s.view();
        let (i, e) = num::trim(v);
        let t: Vec<u8> = (i..e).map_while(|i| (v.at(i) < 128).then_some(v.at(i) as u8)).collect();
        Ok(Value::Num(num::prefix(&t).map_or(f64::NAN, |x| x.0)))
    });
    vm.def_hidden(c, "parseFloat", f);
    vm.method(g, "isNaN", 1, |vm, a| Ok(vm.to_num(&a.get(0))?.is_nan().into()));
    vm.method(g, "isFinite", 1, |vm, a| Ok(vm.to_num(&a.get(0))?.is_finite().into()));

    let p = vm.add(vm.p.object, Kind::Wrap(Value::Bool(false)));
    vm.p.boolean = p;
    vm.class("Boolean", 1, p, |vm, a| {
        let b = a.get(0).truthy();
        if !a.is_new() {
            return Ok(b.into());
        }
        let p = vm.proto_from(&a.new_target, vm.p.boolean)?;
        Ok(vm.add(p, Kind::Wrap(b.into())).into())
    });
    fn this_bool(vm: &mut Vm, a: &Args) -> Res<bool> {
        match a.this {
            Value::Bool(b) => return Ok(b),
            Value::Obj(o) => {
                if let Kind::Wrap(Value::Bool(b)) = vm.heap.get(o).kind {
                    return Ok(b);
                }
            }
            _ => {}
        }
        Err(vm.type_error("not a boolean"))
    }
    vm.method(p, "toString", 0, |vm, a| Ok(this_bool(vm, a)?.to_string().as_str().into()));
    vm.method(p, "valueOf", 0, |vm, a| Ok(this_bool(vm, a)?.into()));
}

const URI_MARKS: &[u8] = b"-_.!~*'()";
const URI_RESERVED: &[u8] = b";/?:@&=+$,#";

fn uri_encode(vm: &mut Vm, a: &Args, keep: &[u8]) -> Res<Value> {
    let s = vm.arg_str(a, 0)?;
    let v = s.view();
    let mut out = Joiner::default();
    let mut i = 0;
    while i < v.len() {
        let (c, n) = v.code_point(i);
        i += n;
        if c < 128 && ((c as u8).is_ascii_alphanumeric() || URI_MARKS.contains(&(c as u8)) || keep.contains(&(c as u8))) {
            out.unit(c as u16);
            continue;
        }
        let Some(c) = char::from_u32(c) else {
            return Err(vm.error(vm.p.uri_error, "URI malformed"));
        };
        for b in c.encode_utf8(&mut [0; 4]).bytes() {
            out.text(&format!("%{b:02X}"));
        }
    }
    Ok(out.finish(vm).into())
}

fn uri_decode(vm: &mut Vm, a: &Args, keep: &[u8]) -> Res<Value> {
    let s = vm.arg_str(a, 0)?;
    let v = s.view();
    let mut out = Joiner::default();
    let byte = |i: usize| -> Option<u8> {
        if v.get(i)? != 37 {
            return None;
        }
        let d = |i: usize| char::from_u32(v.get(i)? as u32)?.to_digit(16);
        Some((d(i + 1)? * 16 + d(i + 2)?) as u8)
    };
    let mut i = 0;
    while i < v.len() {
        if v.at(i) != 37 {
            out.unit(v.at(i));
            i += 1;
            continue;
        }
        let r = (|| {
            let b = byte(i)?;
            let n = match b {
                0..0x80 => 1,
                0xC2..0xE0 => 2,
                0xE0..0xF0 => 3,
                0xF0..0xF5 => 4,
                _ => return None,
            };
            let mut t = Vec::from([b]);
            for j in 1..n {
                t.push(byte(i + j * 3)?);
            }
            Some((core::str::from_utf8(&t).ok()?.chars().next()?, n))
        })();
        let Some((c, n)) = r else {
            return Err(vm.error(vm.p.uri_error, "URI malformed"));
        };
        if n == 1 && keep.contains(&(c as u8)) {
            out.push(&s.slice(i, i + 3));
        } else {
            out.push(&JsStr::from_code_point(c as u32));
        }
        i += n * 3;
    }
    Ok(out.finish(vm).into())
}

pub fn install(vm: &mut Vm, n: Obj) {
    string(vm, n);
    regexp(vm, n);
    number(vm);
    let g = vm.global;
    vm.method(g, "encodeURIComponent", 1, |vm, a| uri_encode(vm, a, b""));
    vm.method(g, "encodeURI", 1, |vm, a| uri_encode(vm, a, URI_RESERVED));
    vm.method(g, "decodeURIComponent", 1, |vm, a| uri_decode(vm, a, b""));
    vm.method(g, "decodeURI", 1, |vm, a| uri_decode(vm, a, URI_RESERVED));
    vm.method(g, "escape", 1, |vm, a| {
        let s = vm.arg_str(a, 0)?;
        let mut out = Joiner::default();
        for c in s.view().iter() {
            if c < 128 && ((c as u8).is_ascii_alphanumeric() || b"@*_+-./".contains(&(c as u8))) {
                out.unit(c);
            } else if c < 256 {
                out.text(&format!("%{c:02X}"));
            } else {
                out.text(&format!("%u{c:04X}"));
            }
        }
        Ok(out.finish(vm).into())
    });
    vm.method(g, "unescape", 1, |vm, a| {
        let s = vm.arg_str(a, 0)?;
        let v = s.view();
        let mut out = Joiner::default();
        let hex = |i: usize, n: usize| (i..i + n).try_fold(0u32, |x, i| Some(x * 16 + char::from_u32(v.get(i)? as u32)?.to_digit(16)?));
        let mut i = 0;
        while i < v.len() {
            if v.at(i) == 37 {
                if v.get(i + 1) == Some(117)
                    && let Some(x) = hex(i + 2, 4)
                {
                    out.unit(x as u16);
                    i += 6;
                    continue;
                }
                if let Some(x) = hex(i + 1, 2) {
                    out.unit(x as u16);
                    i += 3;
                    continue;
                }
            }
            out.unit(v.at(i));
            i += 1;
        }
        Ok(out.finish(vm).into())
    });
}
