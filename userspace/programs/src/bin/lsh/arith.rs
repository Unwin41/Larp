//! `$((...))` aritmetik genişletmesi: 64 bit tamsayılar.
//!
//! İşleçler (öncelik sırasıyla, düşükten yükseğe): `?:`, `||`, `&&`, `|`,
//! `^`, `&`, `==` `!=`, `<` `<=` `>` `>=`, `<<` `>>`, `+` `-`, `*` `/` `%`,
//! tekli `-` `+` `!` `~`, parantez. Değişken adları (`x` ya da `$x`) değerine
//! çevrilir; tanımsız ya da sayı olmayan değişken 0 sayılır.

use alloc::string::String;
use alloc::vec::Vec;

use crate::parse::Vars;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(i64),
    Name(String),
    Op(&'static str),
    LParen,
    RParen,
}

const OPS: &[&str] = &[
    "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "**", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "!", "~",
    "?", ":",
];

fn lex(s: &str) -> Result<Vec<Tok>, &'static str> {
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < c.len() {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
        } else if ch.is_ascii_digit() {
            let start = i;
            while i < c.len() && c[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let t: String = c[start..i].iter().collect();
            let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                i64::from_str_radix(h, 16)
            } else if t.len() > 1 && t.starts_with('0') {
                i64::from_str_radix(&t[1..], 8)
            } else {
                t.parse()
            };
            out.push(Tok::Num(v.map_err(|_| "geçersiz sayı")?));
        } else if ch == '$' || ch.is_alphabetic() || ch == '_' {
            if ch == '$' {
                i += 1;
            }
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            if start == i {
                return Err("`$` sonrasında ad bekleniyordu");
            }
            out.push(Tok::Name(c[start..i].iter().collect()));
        } else if ch == '(' {
            out.push(Tok::LParen);
            i += 1;
        } else if ch == ')' {
            out.push(Tok::RParen);
            i += 1;
        } else {
            // En uzun eşleşen işleç
            let two: String = c[i..(i + 2).min(c.len())].iter().collect();
            let op = OPS.iter().find(|o| o.len() == 2 && **o == two).or_else(|| {
                let one: String = c[i..i + 1].iter().collect();
                OPS.iter().find(|o| o.len() == 1 && **o == one)
            });
            match op {
                Some(o) => {
                    out.push(Tok::Op(o));
                    i += o.len();
                }
                None => return Err("bilinmeyen işleç"),
            }
        }
    }
    Ok(out)
}

struct P<'a, V: Vars> {
    toks: Vec<Tok>,
    i: usize,
    vars: &'a V,
}

/// İkili işleçlerin önceliği (yüksek = sıkı bağlanır)
fn prec(op: &str) -> Option<u8> {
    Some(match op {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "^" => 4,
        "&" => 5,
        "==" | "!=" => 6,
        "<" | "<=" | ">" | ">=" => 7,
        "<<" | ">>" => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        "**" => 11,
        _ => return None,
    })
}

impl<V: Vars> P<'_, V> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.i)
    }

    fn ternary(&mut self) -> Result<i64, &'static str> {
        let c = self.binary(1)?;
        if self.peek() == Some(&Tok::Op("?")) {
            self.i += 1;
            let a = self.ternary()?;
            if self.peek() != Some(&Tok::Op(":")) {
                return Err("`?` için `:` bekleniyordu");
            }
            self.i += 1;
            let b = self.ternary()?;
            return Ok(if c != 0 { a } else { b });
        }
        Ok(c)
    }

    fn binary(&mut self, min: u8) -> Result<i64, &'static str> {
        let mut lhs = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(o)) => *o,
                _ => break,
            };
            let Some(p) = prec(op) else { break };
            if p < min {
                break;
            }
            self.i += 1;
            // `**` sağdan birleşir
            let rhs = self.binary(if op == "**" { p } else { p + 1 })?;
            lhs = apply(op, lhs, rhs)?;
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<i64, &'static str> {
        match self.peek().cloned() {
            Some(Tok::Op("-")) => {
                self.i += 1;
                Ok(self.unary()?.wrapping_neg())
            }
            Some(Tok::Op("+")) => {
                self.i += 1;
                self.unary()
            }
            Some(Tok::Op("!")) => {
                self.i += 1;
                Ok((self.unary()? == 0) as i64)
            }
            Some(Tok::Op("~")) => {
                self.i += 1;
                Ok(!self.unary()?)
            }
            Some(Tok::LParen) => {
                self.i += 1;
                let v = self.ternary()?;
                if self.peek() != Some(&Tok::RParen) {
                    return Err("`)` bekleniyordu");
                }
                self.i += 1;
                Ok(v)
            }
            Some(Tok::Num(n)) => {
                self.i += 1;
                Ok(n)
            }
            Some(Tok::Name(n)) => {
                self.i += 1;
                Ok(self.vars.get(&n).and_then(|v| v.trim().parse().ok()).unwrap_or(0))
            }
            _ => Err("ifade eksik"),
        }
    }
}

fn apply(op: &str, a: i64, b: i64) -> Result<i64, &'static str> {
    Ok(match op {
        "+" => a.wrapping_add(b),
        "-" => a.wrapping_sub(b),
        "*" => a.wrapping_mul(b),
        "/" | "%" if b == 0 => return Err("sıfıra bölme"),
        "/" => a.wrapping_div(b),
        "%" => a.wrapping_rem(b),
        "**" if b < 0 => return Err("negatif üs"),
        "**" => a.wrapping_pow(b.min(u32::MAX as i64) as u32),
        "<<" => a.wrapping_shl(b as u32),
        ">>" => a.wrapping_shr(b as u32),
        "<" => (a < b) as i64,
        "<=" => (a <= b) as i64,
        ">" => (a > b) as i64,
        ">=" => (a >= b) as i64,
        "==" => (a == b) as i64,
        "!=" => (a != b) as i64,
        "&" => a & b,
        "|" => a | b,
        "^" => a ^ b,
        "&&" => (a != 0 && b != 0) as i64,
        "||" => (a != 0 || b != 0) as i64,
        _ => return Err("bilinmeyen işleç"),
    })
}

/// Aritmetik ifadeyi değerlendirir.
pub fn eval(expr: &str, vars: &impl Vars) -> Result<i64, &'static str> {
    let toks = lex(expr)?;
    if toks.is_empty() {
        return Ok(0);
    }
    let mut p = P { toks, i: 0, vars };
    let v = p.ternary()?;
    if p.i != p.toks.len() {
        return Err("ifadenin sonunda fazla öğe");
    }
    Ok(v)
}
