//! Kabuk aritmetiği: `$(( … ))`, `(( … ))`, `let`, `for (( … ))`.
//!
//! 64 bit tamsayılar; C işleç önceliği: `,` `= += -= *= /= %= <<= >>= &= ^= |=`
//! `?:` `||` `&&` `|` `^` `&` `== !=` `< <= > >=` `<< >>` `+ -` `* / %` `**`
//! tekli `! ~ + - ++ --`, sonek `++ --`. Sayılar: `42`, `0x2a`, `052`, `2#101010`.
//! Değişkenler adla (`x`) ya da `$x` ile kullanılır; boş ya da tanımsız 0'dır.

use larp::dil;
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use larp::format;

pub trait Env {
    fn get(&mut self, name: &str) -> Option<String>;
    fn set(&mut self, name: &str, value: i64);
}

#[derive(Debug, Clone, PartialEq)]
enum T {
    Num(i64),
    Name(String),
    Op(&'static str),
}

#[derive(Debug)]
enum Expr {
    Num(i64),
    Var(String),
    Unary(&'static str, Box<Expr>),
    /// `++x`, `--x` (önek) ve `x++`, `x--` (sonek: `true`)
    Incr(String, i64, bool),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Assign(&'static str, String, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Logic(bool, Box<Expr>, Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
}

const OPS: &[&str] = &[
    "<<=", ">>=", "**", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=", "-=", "*=", "/=", "%=",
    "&=", "^=", "|=", "+", "-", "*", "/", "%", "<", ">", "!", "~", "&", "^", "|", "?", ":", "=", "(", ")", ",",
];

fn parse_number(s: &str) -> Result<i64, String> {
    let bad = || dil!(format!("{s}: geçersiz sayı" => "{s}: invalid number"));
    if let Some((base, digits)) = s.split_once('#') {
        let b: u32 = base.parse().map_err(|_| bad())?;
        if !(2..=36).contains(&b) {
            return Err(bad());
        }
        return i64::from_str_radix(digits, b).map_err(|_| bad());
    }
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return i64::from_str_radix(h, 16).map_err(|_| bad());
    }
    if s.len() > 1 && s.starts_with('0') {
        return i64::from_str_radix(&s[1..], 8).map_err(|_| bad());
    }
    s.parse().map_err(|_| bad())
}

fn lex(src: &str) -> Result<Vec<T>, String> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '#') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            out.push(T::Num(parse_number(&s)?));
            continue;
        }
        if c == '$' {
            // $x, ${x}, $1, $#
            i += 1;
            if chars.get(i) == Some(&'{') {
                let start = i + 1;
                while i < chars.len() && chars[i] != '}' {
                    i += 1;
                }
                out.push(T::Name(chars[start..i.min(chars.len())].iter().collect()));
                i += 1;
                continue;
            }
            if chars.get(i).is_some_and(|c| matches!(c, '#' | '?' | '$' | '!') || c.is_ascii_digit()) {
                out.push(T::Name(String::from(chars[i])));
                i += 1;
                continue;
            }
            if !chars.get(i).is_some_and(|&c| c.is_alphabetic() || c == '_') {
                return Err(String::from(dil!("`$` sonrasında ad bekleniyordu", "name expected after `$`")));
            }
        }
        if c.is_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(T::Name(chars[start..i].iter().collect()));
            continue;
        }
        let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
        match OPS.iter().find(|op| rest.starts_with(**op)) {
            Some(op) => {
                out.push(T::Op(op));
                i += op.chars().count();
            }
            None => return Err(dil!(format!("`{c}`: beklenmeyen karakter" => "`{c}`: unexpected character"))),
        }
    }
    Ok(out)
}

struct P {
    t: Vec<T>,
    i: usize,
}

fn binary_prec(op: &str) -> Option<u8> {
    Some(match op {
        "|" => 4,
        "^" => 5,
        "&" => 6,
        "==" | "!=" => 7,
        "<" | "<=" | ">" | ">=" => 8,
        "<<" | ">>" => 9,
        "+" | "-" => 10,
        "*" | "/" | "%" => 11,
        _ => return None,
    })
}

impl P {
    fn peek_op(&self) -> Option<&'static str> {
        match self.t.get(self.i) {
            Some(T::Op(o)) => Some(o),
            _ => None,
        }
    }

    fn eat(&mut self, op: &str) -> bool {
        if self.peek_op() == Some(op) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn comma(&mut self) -> Result<Expr, String> {
        let mut e = self.assign()?;
        while self.eat(",") {
            let r = self.assign()?;
            e = Expr::Comma(Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn assign(&mut self) -> Result<Expr, String> {
        if let (Some(T::Name(n)), Some(T::Op(op))) = (self.t.get(self.i), self.t.get(self.i + 1))
            && matches!(*op, "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<<=" | ">>=" | "&=" | "^=" | "|=")
        {
            let (n, op) = (n.clone(), *op);
            self.i += 2;
            let v = self.assign()?;
            return Ok(Expr::Assign(op, n, Box::new(v)));
        }
        self.cond()
    }

    fn cond(&mut self) -> Result<Expr, String> {
        let c = self.logic_or()?;
        if self.eat("?") {
            let a = self.assign()?;
            if !self.eat(":") {
                return Err(String::from(dil!("`?` için `:` bekleniyordu", "`:` expected for `?`")));
            }
            let b = self.assign()?;
            return Ok(Expr::Cond(Box::new(c), Box::new(a), Box::new(b)));
        }
        Ok(c)
    }

    fn logic_or(&mut self) -> Result<Expr, String> {
        let mut e = self.logic_and()?;
        while self.eat("||") {
            let r = self.logic_and()?;
            e = Expr::Logic(false, Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn logic_and(&mut self) -> Result<Expr, String> {
        let mut e = self.binary(0)?;
        while self.eat("&&") {
            let r = self.binary(0)?;
            e = Expr::Logic(true, Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn binary(&mut self, min: u8) -> Result<Expr, String> {
        let mut lhs = self.power()?;
        while let Some(op) = self.peek_op() {
            let Some(p) = binary_prec(op) else { break };
            if p < min {
                break;
            }
            self.i += 1;
            let rhs = self.binary(p + 1)?;
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn power(&mut self) -> Result<Expr, String> {
        let base = self.unary()?;
        if self.eat("**") {
            // Sağdan birleşir
            let exp = self.power()?;
            return Ok(Expr::Binary("**", Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if let Some(op) = self.peek_op() {
            match op {
                "!" | "~" | "-" | "+" => {
                    self.i += 1;
                    let e = self.unary()?;
                    return Ok(Expr::Unary(op, Box::new(e)));
                }
                "++" | "--" => {
                    self.i += 1;
                    let Some(T::Name(n)) = self.t.get(self.i).cloned() else {
                        return Err(dil!(format!("`{op}` sonrasında değişken bekleniyordu" => "variable expected after `{op}`")));
                    };
                    self.i += 1;
                    return Ok(Expr::Incr(n, if op == "++" { 1 } else { -1 }, false));
                }
                _ => {}
            }
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        match self.t.get(self.i).cloned() {
            Some(T::Num(n)) => {
                self.i += 1;
                Ok(Expr::Num(n))
            }
            Some(T::Name(n)) => {
                self.i += 1;
                if self.eat("++") {
                    return Ok(Expr::Incr(n, 1, true));
                }
                if self.eat("--") {
                    return Ok(Expr::Incr(n, -1, true));
                }
                Ok(Expr::Var(n))
            }
            Some(T::Op("(")) => {
                self.i += 1;
                let e = self.comma()?;
                if !self.eat(")") {
                    return Err(String::from(dil!("`)` bekleniyordu", "`)` expected")));
                }
                Ok(e)
            }
            Some(T::Op(o)) => Err(dil!(format!("beklenmeyen `{o}`" => "unexpected `{o}`"))),
            None => Err(String::from(dil!("ifade eksik", "expression missing"))),
        }
    }
}

fn var_value(env: &mut dyn Env, name: &str, depth: u32) -> Result<i64, String> {
    let v = env.get(name).unwrap_or_default();
    let v = v.trim();
    if v.is_empty() {
        return Ok(0);
    }
    if let Ok(n) = parse_number(v) {
        return Ok(n);
    }
    // Değer bir ifade olabilir (x=y+1): sınırlı derinlikte değerlendirilir.
    if depth > 8 {
        return Err(dil!(format!("{name}: ifade çok derin" => "{name}: expression too deep")));
    }
    eval_depth(v, env, depth + 1)
}

fn run(e: &Expr, env: &mut dyn Env, depth: u32) -> Result<i64, String> {
    Ok(match e {
        Expr::Num(n) => *n,
        Expr::Var(n) => var_value(env, n, depth)?,
        Expr::Unary(op, e) => {
            let v = run(e, env, depth)?;
            match *op {
                "!" => (v == 0) as i64,
                "~" => !v,
                "-" => v.wrapping_neg(),
                _ => v,
            }
        }
        Expr::Incr(n, d, post) => {
            let old = var_value(env, n, depth)?;
            let new = old.wrapping_add(*d);
            env.set(n, new);
            if *post { old } else { new }
        }
        Expr::Binary(op, a, b) => {
            let x = run(a, env, depth)?;
            let y = run(b, env, depth)?;
            binop(op, x, y)?
        }
        Expr::Assign(op, n, e) => {
            let v = run(e, env, depth)?;
            let v = if *op == "=" {
                v
            } else {
                let cur = var_value(env, n, depth)?;
                binop(&op[..op.len() - 1], cur, v)?
            };
            env.set(n, v);
            v
        }
        Expr::Cond(c, a, b) => {
            if run(c, env, depth)? != 0 {
                run(a, env, depth)?
            } else {
                run(b, env, depth)?
            }
        }
        Expr::Logic(and, a, b) => {
            let x = run(a, env, depth)? != 0;
            if *and {
                (x && run(b, env, depth)? != 0) as i64
            } else {
                (x || run(b, env, depth)? != 0) as i64
            }
        }
        Expr::Comma(a, b) => {
            run(a, env, depth)?;
            run(b, env, depth)?
        }
    })
}

fn binop(op: &str, x: i64, y: i64) -> Result<i64, String> {
    Ok(match op {
        "+" => x.wrapping_add(y),
        "-" => x.wrapping_sub(y),
        "*" => x.wrapping_mul(y),
        "/" | "%" if y == 0 => return Err(String::from(dil!("sıfıra bölme", "division by zero"))),
        "/" => x.wrapping_div(y),
        "%" => x.wrapping_rem(y),
        "**" => {
            if y < 0 {
                return Err(String::from(dil!("negatif üs", "negative exponent")));
            }
            x.wrapping_pow(y.min(u32::MAX as i64) as u32)
        }
        "<<" => x.wrapping_shl(y as u32),
        ">>" => x.wrapping_shr(y as u32),
        "<" => (x < y) as i64,
        "<=" => (x <= y) as i64,
        ">" => (x > y) as i64,
        ">=" => (x >= y) as i64,
        "==" => (x == y) as i64,
        "!=" => (x != y) as i64,
        "&" => x & y,
        "^" => x ^ y,
        "|" => x | y,
        _ => return Err(dil!(format!("`{op}`: bilinmeyen işleç" => "`{op}`: unknown operator"))),
    })
}

fn eval_depth(src: &str, env: &mut dyn Env, depth: u32) -> Result<i64, String> {
    let toks = lex(src)?;
    if toks.is_empty() {
        return Ok(0);
    }
    let mut p = P { t: toks, i: 0 };
    let e = p.comma()?;
    if p.i < p.t.len() {
        let rest = match &p.t[p.i] {
            T::Num(n) => n.to_string(),
            T::Name(n) => n.clone(),
            T::Op(o) => String::from(*o),
        };
        return Err(dil!(format!("beklenmeyen `{rest}`" => "unexpected `{rest}`")));
    }
    run(&e, env, depth)
}

/// Bir ifadeyi değerlendirir.
pub fn eval(src: &str, env: &mut dyn Env) -> Result<i64, String> {
    eval_depth(src, env, 0)
}
