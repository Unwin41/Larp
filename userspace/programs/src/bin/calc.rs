//! /bin/calc — hesap makinesi. `calc "2*(3+4)"` ya da etkileşimli.
//!
//! İşleçler: + - * / % ^ ( ), sabitler: pi, e, ans; işlevler: sqrt abs floor ceil round

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;

use larp::{env, io, print, println};

larp::main!(main);

struct P<'a> {
    s: &'a [u8],
    i: usize,
    ans: f64,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }
    fn expr(&mut self) -> Result<f64, &'static str> {
        let mut v = self.term()?;
        while let Some(c @ (b'+' | b'-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            v = if c == b'+' { v + r } else { v - r };
        }
        Ok(v)
    }
    fn term(&mut self) -> Result<f64, &'static str> {
        let mut v = self.power()?;
        while let Some(c @ (b'*' | b'/' | b'%')) = self.peek() {
            self.i += 1;
            let r = self.power()?;
            v = match c {
                b'*' => v * r,
                b'/' if r == 0.0 => return Err("sıfıra bölme"),
                b'/' => v / r,
                _ if r == 0.0 => return Err("sıfıra bölme"),
                _ => v % r,
            };
        }
        Ok(v)
    }
    fn power(&mut self) -> Result<f64, &'static str> {
        let b = self.unary()?;
        if self.peek() == Some(b'^') {
            self.i += 1;
            let e = self.power()?;
            return Ok(powf(b, e));
        }
        Ok(b)
    }
    fn unary(&mut self) -> Result<f64, &'static str> {
        match self.peek() {
            Some(b'-') => {
                self.i += 1;
                Ok(-self.unary()?)
            }
            Some(b'+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.atom(),
        }
    }
    fn atom(&mut self) -> Result<f64, &'static str> {
        match self.peek() {
            Some(b'(') => {
                self.i += 1;
                let v = self.expr()?;
                if self.peek() != Some(b')') {
                    return Err("')' eksik");
                }
                self.i += 1;
                Ok(v)
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => {
                let start = self.i;
                while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
                    self.i += 1;
                }
                core::str::from_utf8(&self.s[start..self.i]).unwrap().parse().map_err(|_| "geçersiz sayı")
            }
            Some(c) if c.is_ascii_alphabetic() => {
                let start = self.i;
                while self.i < self.s.len() && self.s[self.i].is_ascii_alphanumeric() {
                    self.i += 1;
                }
                let name = core::str::from_utf8(&self.s[start..self.i]).unwrap();
                match name {
                    "pi" => Ok(core::f64::consts::PI),
                    "e" => Ok(core::f64::consts::E),
                    "ans" => Ok(self.ans),
                    f => {
                        let v = self.atom()?;
                        Ok(match f {
                            "sqrt" => sqrt(v),
                            "abs" => v.abs(),
                            "floor" => floor(v),
                            "ceil" => -floor(-v),
                            "round" => floor(v + 0.5),
                            _ => return Err("bilinmeyen işlev"),
                        })
                    }
                }
            }
            _ => Err("ifade bekleniyordu"),
        }
    }
}

fn floor(v: f64) -> f64 {
    let t = v as i64 as f64;
    if t > v { t - 1.0 } else { t }
}

fn sqrt(v: f64) -> f64 {
    if v <= 0.0 {
        return 0.0;
    }
    let mut x = v;
    for _ in 0..60 {
        x = 0.5 * (x + v / x);
    }
    x
}

fn powf(b: f64, e: f64) -> f64 {
    if e == floor(e) && e.abs() < 1e6 {
        let mut r = 1.0;
        for _ in 0..(e.abs() as u64) {
            r *= b;
        }
        return if e < 0.0 { 1.0 / r } else { r };
    }
    // b^e = exp(e ln b)
    exp(e * ln(b))
}

fn ln(x: f64) -> f64 {
    if x <= 0.0 {
        return f64::NAN;
    }
    let (mut m, mut k) = (x, 0i32);
    while m > 2.0 {
        m /= 2.0;
        k += 1;
    }
    while m < 1.0 {
        m *= 2.0;
        k -= 1;
    }
    let y = (m - 1.0) / (m + 1.0);
    let (mut s, mut t) = (0.0, y);
    for n in 0..40 {
        s += t / (2 * n + 1) as f64;
        t *= y * y;
    }
    2.0 * s + k as f64 * core::f64::consts::LN_2
}

fn exp(x: f64) -> f64 {
    let (mut s, mut t) = (1.0, 1.0);
    for n in 1..60 {
        t *= x / n as f64;
        s += t;
    }
    s
}

fn fmt(v: f64) -> alloc::string::String {
    if v == floor(v) && v.abs() < 1e15 {
        alloc::format!("{}", v as i64)
    } else {
        let s = alloc::format!("{v:.10}");
        alloc::string::String::from(s.trim_end_matches('0').trim_end_matches('.'))
    }
}

fn eval(line: &str, ans: f64) -> Result<f64, &'static str> {
    let mut p = P { s: line.as_bytes(), i: 0, ans };
    let v = p.expr()?;
    if p.peek().is_some() {
        return Err("fazladan karakter");
    }
    Ok(v)
}

fn main() -> i32 {
    let args: Vec<&str> = env::args()[1..].to_vec();
    if !args.is_empty() {
        return match eval(&args.join(" "), 0.0) {
            Ok(v) => {
                println!("{}", fmt(v));
                0
            }
            Err(e) => {
                larp::eprintln!("calc: {e}");
                1
            }
        };
    }
    println!("calc — çıkmak için boş satır ya da Ctrl+D. Örnek: 2^10, sqrt(2)*pi, ans/3");
    let mut ans = 0.0;
    loop {
        print!("\x1b[1;36m›\x1b[0m ");
        let Some(line) = io::read_line() else { break };
        if line.trim().is_empty() {
            break;
        }
        match eval(&line, ans) {
            Ok(v) => {
                ans = v;
                println!("= \x1b[1m{}\x1b[0m", fmt(v));
            }
            Err(e) => println!("\x1b[31mhata: {e}\x1b[0m"),
        }
    }
    0
}
