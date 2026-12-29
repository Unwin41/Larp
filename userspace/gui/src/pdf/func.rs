//! PDF işlevleri: örneklenmiş (0), üstel (2), birleştirilmiş (3) ve
//! PostScript hesaplayıcı (4).

use alloc::vec;
use alloc::vec::Vec;

use super::filter;
use super::object::{File, Lexer, Obj, Tok};

pub enum Func {
    Same,
    /// Çıktıları yan yana koyulan tek çıktılı işlevler
    Many(Vec<Func>),
    Sampled {
        domain: Vec<f32>,
        range: Vec<f32>,
        size: Vec<usize>,
        encode: Vec<f32>,
        table: Vec<f32>,
    },
    Power {
        domain: Vec<f32>,
        range: Vec<f32>,
        c0: Vec<f32>,
        c1: Vec<f32>,
        n: f32,
    },
    Stitch {
        domain: Vec<f32>,
        parts: Vec<Func>,
        bounds: Vec<f32>,
        encode: Vec<f32>,
    },
    Script {
        domain: Vec<f32>,
        range: Vec<f32>,
        code: Vec<Op>,
    },
}

#[derive(Clone, Debug)]
pub enum Op {
    Push(f32),
    Do(Word),
    If(Vec<Op>),
    IfElse(Vec<Op>, Vec<Op>),
}

#[derive(Clone, Copy, Debug)]
pub enum Word {
    Abs,
    Add,
    Atan,
    Ceiling,
    Cos,
    Cvi,
    Cvr,
    Div,
    Exp,
    Floor,
    Idiv,
    Ln,
    Log,
    Mod,
    Mul,
    Neg,
    Round,
    Sin,
    Sqrt,
    Sub,
    Truncate,
    And,
    Bitshift,
    Eq,
    False,
    Ge,
    Gt,
    Le,
    Lt,
    Ne,
    Not,
    Or,
    True,
    Xor,
    Copy,
    Dup,
    Exch,
    Index,
    Pop,
    Roll,
}

const WORDS: [(&str, Word); 40] = {
    use Word::*;
    [
        ("abs", Abs),
        ("add", Add),
        ("atan", Atan),
        ("ceiling", Ceiling),
        ("cos", Cos),
        ("cvi", Cvi),
        ("cvr", Cvr),
        ("div", Div),
        ("exp", Exp),
        ("floor", Floor),
        ("idiv", Idiv),
        ("ln", Ln),
        ("log", Log),
        ("mod", Mod),
        ("mul", Mul),
        ("neg", Neg),
        ("round", Round),
        ("sin", Sin),
        ("sqrt", Sqrt),
        ("sub", Sub),
        ("truncate", Truncate),
        ("and", And),
        ("bitshift", Bitshift),
        ("eq", Eq),
        ("false", False),
        ("ge", Ge),
        ("gt", Gt),
        ("le", Le),
        ("lt", Lt),
        ("ne", Ne),
        ("not", Not),
        ("or", Or),
        ("true", True),
        ("xor", Xor),
        ("copy", Copy),
        ("dup", Dup),
        ("exch", Exch),
        ("index", Index),
        ("pop", Pop),
        ("roll", Roll),
    ]
};

fn limit(v: f32, r: &[f32], i: usize) -> f32 {
    match (r.get(i * 2), r.get(i * 2 + 1)) {
        (Some(a), Some(b)) if a <= b => v.max(*a).min(*b),
        _ => v,
    }
}

fn map(v: f32, a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    if a1 == a0 { b0 } else { b0 + (v - a0) * (b1 - b0) / (a1 - a0) }
}

impl Func {
    pub fn new(f: &File, o: &Obj) -> Option<Func> {
        Func::build(f, o, 0)
    }

    fn build(f: &File, o: &Obj, depth: u32) -> Option<Func> {
        if depth > 8 {
            return None;
        }
        let o = f.get(o);
        if o.is_name("Identity") {
            return Some(Func::Same);
        }
        if let Obj::Arr(a) = &o {
            return a.iter().map(|x| Func::build(f, x, depth + 1)).collect::<Option<Vec<_>>>().map(Func::Many);
        }
        let d = o.dict()?;
        let nums = |k: &str| f.nums(d.get(k));
        let (domain, range) = (nums("Domain"), nums("Range"));
        Some(match f.of(d, "FunctionType").int()? {
            0 => {
                let size: Vec<usize> = nums("Size").iter().map(|v| (*v as usize).max(1)).collect();
                let bits = f.of(d, "BitsPerSample").int()?.clamp(1, 32) as usize;
                let (m, n) = (domain.len() / 2, range.len() / 2);
                if m == 0 || n == 0 || size.len() < m || m > 8 {
                    return None;
                }
                let total = size[..m].iter().try_fold(n, |a, b| a.checked_mul(*b))?;
                if total > 1 << 22 {
                    return None;
                }
                let raw = filter::data(f, o.stream()?, false);
                let mut decode = nums("Decode");
                if decode.len() < n * 2 {
                    decode = range.clone();
                }
                let mut encode = nums("Encode");
                if encode.len() < m * 2 {
                    encode = size.iter().flat_map(|s| [0.0, (*s - 1) as f32]).collect();
                }
                let top = ((1u64 << bits) - 1) as f32;
                let table = (0..total)
                    .map(|i| {
                        let mut v = 0u64;
                        for b in i * bits..(i + 1) * bits {
                            v = v << 1 | (raw.get(b / 8).copied().unwrap_or(0) >> (7 - b % 8) & 1) as u64;
                        }
                        let k = i % n;
                        decode[k * 2] + v as f32 / top * (decode[k * 2 + 1] - decode[k * 2])
                    })
                    .collect();
                Func::Sampled { domain, range, size, encode, table }
            }
            2 => {
                let or = |v: Vec<f32>, d: f32| if v.is_empty() { vec![d] } else { v };
                Func::Power { domain, range, c0: or(nums("C0"), 0.0), c1: or(nums("C1"), 1.0), n: f.of(d, "N").num().unwrap_or(1.0) }
            }
            3 => {
                let list = f.of(d, "Functions");
                let parts = list.arr().iter().map(|x| Func::build(f, x, depth + 1)).collect::<Option<Vec<_>>>()?;
                let (bounds, encode) = (nums("Bounds"), nums("Encode"));
                if parts.is_empty() || bounds.len() + 1 < parts.len() || encode.len() < parts.len() * 2 || domain.len() < 2 {
                    return None;
                }
                Func::Stitch { domain, parts, bounds, encode }
            }
            4 => {
                let raw = filter::data(f, o.stream()?, false);
                let mut l = Lexer::new(&raw, 0);
                loop {
                    match l.token() {
                        Tok::Word(a, b) if &raw[a..b] == b"{" => break,
                        Tok::End => return None,
                        _ => {}
                    }
                }
                Func::Script { domain, range, code: script(&mut l, 0)? }
            }
            _ => return None,
        })
    }

    pub fn call(&self, x: &[f32]) -> Vec<f32> {
        match self {
            Func::Same => x.to_vec(),
            Func::Many(v) => v.iter().flat_map(|f| f.call(x)).collect(),
            Func::Sampled { domain, range, size, encode, table, .. } => {
                let (m, n) = (domain.len() / 2, range.len() / 2);
                let mut at = [(0usize, 0f32); 8];
                for i in 0..m {
                    let v = limit(x.get(i).copied().unwrap_or(0.0), domain, i);
                    let e = map(v, domain[i * 2], domain[i * 2 + 1], encode[i * 2], encode[i * 2 + 1]);
                    let top = (size[i] - 1) as f32;
                    let e = if e.is_finite() { e.clamp(0.0, top) } else { 0.0 };
                    let k = (e as usize).min(size[i].saturating_sub(2));
                    at[i] = (k, e - k as f32);
                }
                let mut out = vec![0f32; n];
                for c in 0..1usize << m {
                    let (mut w, mut idx, mut step) = (1f32, 0, 1);
                    for i in 0..m {
                        let hi = c >> i & 1;
                        w *= if hi == 1 { at[i].1 } else { 1.0 - at[i].1 };
                        idx += (at[i].0 + hi).min(size[i] - 1) * step;
                        step *= size[i];
                    }
                    if w > 0.0 {
                        for (k, o) in out.iter_mut().enumerate() {
                            *o += w * table[idx * n + k];
                        }
                    }
                }
                out.iter().enumerate().map(|(i, v)| limit(*v, range, i)).collect()
            }
            Func::Power { domain, range, c0, c1, n } => {
                let v = limit(x.first().copied().unwrap_or(0.0), domain, 0);
                let k = if *n == 1.0 { v } else { libm::powf(v, *n) };
                c0.iter().enumerate().map(|(i, a)| limit(a + k * (c1.get(i).copied().unwrap_or(0.0) - a), range, i)).collect()
            }
            Func::Stitch { domain, parts, bounds, encode } => {
                let v = limit(x.first().copied().unwrap_or(0.0), domain, 0);
                let k = bounds[..parts.len() - 1].iter().take_while(|b| v >= **b).count();
                let a = if k == 0 { domain[0] } else { bounds[k - 1] };
                let b = if k == parts.len() - 1 { domain[1] } else { bounds[k] };
                parts[k].call(&[map(v, a, b, encode[k * 2], encode[k * 2 + 1])])
            }
            Func::Script { domain, range, code } => {
                let mut s: Vec<f32> = x.iter().enumerate().map(|(i, v)| limit(*v, domain, i)).collect();
                let mut fuel = 10_000;
                exec(code, &mut s, &mut fuel);
                let n = range.len() / 2;
                while s.len() < n {
                    s.insert(0, 0.0);
                }
                s[s.len() - n..].iter().enumerate().map(|(i, v)| limit(*v, range, i)).collect()
            }
        }
    }
}

fn script(l: &mut Lexer, depth: u32) -> Option<Vec<Op>> {
    if depth > 20 {
        return None;
    }
    let mut out = Vec::new();
    let mut blocks: Vec<Vec<Op>> = Vec::new();
    loop {
        match l.token() {
            Tok::Num(v) => out.push(Op::Push(v as f32)),
            Tok::Word(a, b) => match &l.d[a..b] {
                b"{" => blocks.push(script(l, depth + 1)?),
                b"}" => return Some(out),
                b"if" => out.push(Op::If(blocks.pop()?)),
                b"ifelse" => {
                    let n = blocks.pop()?;
                    out.push(Op::IfElse(blocks.pop()?, n));
                }
                w => out.push(Op::Do(WORDS.iter().find(|x| x.0.as_bytes() == w)?.1)),
            },
            _ => return None,
        }
    }
}

fn exec(code: &[Op], s: &mut Vec<f32>, fuel: &mut u32) {
    use Word::*;
    for op in code {
        if *fuel == 0 || s.len() > 200 {
            return;
        }
        *fuel -= 1;
        let w = match op {
            Op::Push(v) => {
                s.push(*v);
                continue;
            }
            Op::If(a) => {
                if s.pop().unwrap_or(0.0) != 0.0 {
                    exec(a, s, fuel);
                }
                continue;
            }
            Op::IfElse(a, b) => {
                let c = s.pop().unwrap_or(0.0) != 0.0;
                exec(if c { a } else { b }, s, fuel);
                continue;
            }
            Op::Do(w) => *w,
        };
        let deg = |v: f32| v.to_radians();
        let bool = |b: bool| b as u32 as f32;
        match w {
            Add | Sub | Mul | Div | Idiv | Mod | Exp | Atan | And | Or | Xor | Bitshift | Eq | Ne | Ge | Gt | Le | Lt => {
                let b = s.pop().unwrap_or(0.0);
                let a = s.pop().unwrap_or(0.0);
                let (i, j) = (a as i32, b as i32);
                s.push(match w {
                    Add => a + b,
                    Sub => a - b,
                    Mul => a * b,
                    Div => {
                        if b == 0.0 {
                            0.0
                        } else {
                            a / b
                        }
                    }
                    Idiv => i.checked_div(j).unwrap_or(0) as f32,
                    Mod => i.checked_rem(j).unwrap_or(0) as f32,
                    Exp => libm::powf(a, b),
                    Atan => {
                        let v = libm::atan2f(a, b).to_degrees();
                        if v < 0.0 { v + 360.0 } else { v }
                    }
                    And => (i & j) as f32,
                    Or => (i | j) as f32,
                    Xor => (i ^ j) as f32,
                    Bitshift => if j >= 0 { i.checked_shl(j as u32) } else { i.checked_shr(j.unsigned_abs()) }.unwrap_or(0) as f32,
                    Eq => bool(a == b),
                    Ne => bool(a != b),
                    Ge => bool(a >= b),
                    Gt => bool(a > b),
                    Le => bool(a <= b),
                    _ => bool(a < b),
                });
            }
            Abs | Ceiling | Cos | Cvi | Cvr | Floor | Ln | Log | Neg | Round | Sin | Sqrt | Truncate | Not => {
                let a = s.pop().unwrap_or(0.0);
                s.push(match w {
                    Abs => libm::fabsf(a),
                    Ceiling => libm::ceilf(a),
                    Cos => libm::cosf(deg(a)),
                    Sin => libm::sinf(deg(a)),
                    Cvi | Truncate => libm::truncf(a),
                    Floor => libm::floorf(a),
                    Ln => libm::logf(a),
                    Log => libm::log10f(a),
                    Neg => -a,
                    Round => libm::floorf(a + 0.5),
                    Sqrt => libm::sqrtf(a.max(0.0)),
                    Not => {
                        if a == 0.0 || a == 1.0 {
                            1.0 - a
                        } else {
                            !(a as i32) as f32
                        }
                    }
                    _ => a,
                });
            }
            True => s.push(1.0),
            False => s.push(0.0),
            Pop => {
                s.pop();
            }
            Dup => {
                let v = s.last().copied().unwrap_or(0.0);
                s.push(v);
            }
            Exch => {
                let n = s.len();
                if n > 1 {
                    s.swap(n - 1, n - 2);
                }
            }
            Copy => {
                let n = (s.pop().unwrap_or(0.0).max(0.0) as usize).min(s.len()).min(100);
                s.extend_from_within(s.len() - n..);
            }
            Index => {
                let n = s.pop().unwrap_or(0.0).max(0.0) as usize;
                let v = if n < s.len() { s[s.len() - 1 - n] } else { 0.0 };
                s.push(v);
            }
            Roll => {
                let j = s.pop().unwrap_or(0.0) as i64;
                let n = s.pop().unwrap_or(0.0).max(0.0) as usize;
                if n > 0 && n <= s.len() {
                    let at = s.len() - n;
                    s[at..].rotate_right(j.rem_euclid(n as i64) as usize);
                }
            }
        }
    }
}
