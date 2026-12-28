//! Date.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::heap::*;
use crate::vm::*;

const DAY: f64 = 86_400_000.0;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// 1970'ten beri gün → (yıl, ay 0-11, gün)
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 2 } else { mp - 10 };
    (yoe + era * 400 + (m <= 1) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}

fn day_from(y: i64, m: i64) -> i64 {
    let (y, m) = (y + m.div_euclid(12), m.rem_euclid(12));
    let y = if m <= 1 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 10) % 12) + 2) / 5;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Bölünmüş zaman: yıl, ay, gün, saat, dakika, saniye, milisaniye, haftanın günü
fn split(t: f64) -> [f64; 8] {
    let days = libm::floor(t / DAY);
    let ms = t - days * DAY;
    let (y, m, d) = civil(days as i64);
    let i = |x: f64| libm::floor(x);
    [y as f64, m as f64, d as f64, i(ms / 3_600_000.0), i(ms / 60_000.0) % 60.0, i(ms / 1000.0) % 60.0, ms % 1000.0, (days as i64 + 4).rem_euclid(7) as f64]
}

fn join(f: &[f64; 8]) -> f64 {
    if f[..7].iter().any(|x| !x.is_finite()) {
        return f64::NAN;
    }
    let i = |x: f64| libm::trunc(x);
    let (y, m) = (i(f[0]), i(f[1]));
    if y.abs() > 400_000.0 || m.abs() > 5_000_000.0 {
        return f64::NAN;
    }
    let day = day_from(y as i64, m as i64) as f64 + i(f[2]) - 1.0;
    day * DAY + (i(f[3]) * 3_600_000.0 + i(f[4]) * 60_000.0 + i(f[5]) * 1000.0 + i(f[6]))
}

fn clip(t: f64) -> f64 {
    if t.abs() <= 8.64e15 { libm::trunc(t) + 0.0 } else { f64::NAN }
}

impl Vm {
    fn local(&self, t: f64) -> f64 {
        t + self.host.offset(t) * 60_000.0
    }

    fn utc(&self, t: f64) -> f64 {
        if !t.is_finite() {
            return t;
        }
        let guess = t - self.host.offset(t) * 60_000.0;
        t - self.host.offset(guess) * 60_000.0
    }

    pub fn date_of(&mut self, v: &Value) -> Res<f64> {
        if let Value::Obj(o) = v
            && let Kind::Date(t) = self.heap.get(*o).kind
        {
            return Ok(t);
        }
        Err(self.type_error("this is not a Date object"))
    }
}

fn year(y: f64) -> String {
    if y < 0.0 { format!("-{:06}", -y as i64) } else { format!("{:04}", y as i64) }
}

fn date_part(f: &[f64; 8]) -> String {
    format!("{} {} {:02} {}", DAYS[f[7] as usize], MONTHS[f[1] as usize], f[2] as i64, year(f[0]))
}

fn time_part(vm: &Vm, t: f64, f: &[f64; 8]) -> String {
    let o = vm.host.offset(t) as i64;
    format!("{:02}:{:02}:{:02} GMT{}{:02}{:02}", f[3] as i64, f[4] as i64, f[5] as i64, if o < 0 { '-' } else { '+' }, o.abs() / 60, o.abs() % 60)
}

fn show(vm: &mut Vm, a: &Args, what: u8) -> Res<Value> {
    let t = vm.date_of(&a.this)?;
    if t.is_nan() {
        return Ok("Invalid Date".into());
    }
    let f = split(vm.local(t));
    let s = match what {
        0 => format!("{} {}", date_part(&f), time_part(vm, t, &f)),
        1 => date_part(&f),
        _ => time_part(vm, t, &f),
    };
    Ok(s.as_str().into())
}

fn iso(t: f64) -> String {
    let f = split(t);
    let y = f[0] as i64;
    let y = if (0..=9999).contains(&y) { format!("{y:04}") } else { format!("{}{:06}", if y < 0 { '-' } else { '+' }, y.abs()) };
    format!("{y}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", f[1] as i64 + 1, f[2] as i64, f[3] as i64, f[4] as i64, f[5] as i64, f[6] as i64)
}

fn parse(vm: &Vm, s: &str) -> f64 {
    parse_iso(vm, s).or_else(|| parse_loose(vm, s)).map_or(f64::NAN, clip)
}

fn parse_iso(vm: &Vm, s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize, n: usize| -> Option<f64> {
        let t = b.get(*i..*i + n)?;
        *i += n;
        t.iter().all(u8::is_ascii_digit).then(|| t.iter().fold(0.0, |x, d| x * 10.0 + (d - 48) as f64))
    };
    let eat = |i: &mut usize, c: u8| {
        let ok = b.get(*i) == Some(&c);
        *i += ok as usize;
        ok
    };
    let mut f = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    f[0] = match b.first()? {
        c @ (b'+' | b'-') => {
            i = 1;
            let y = digits(&mut i, 6)?;
            if *c == b'-' && y == 0.0 {
                return None;
            }
            if *c == b'-' { -y } else { y }
        }
        _ => digits(&mut i, 4)?,
    };
    if eat(&mut i, b'-') {
        f[1] = digits(&mut i, 2)? - 1.0;
        if eat(&mut i, b'-') {
            f[2] = digits(&mut i, 2)?;
        }
    }
    let mut zone = None;
    if matches!(b.get(i), Some(b'T' | b't' | b' ')) && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        f[3] = digits(&mut i, 2)?;
        if !eat(&mut i, b':') {
            return None;
        }
        f[4] = digits(&mut i, 2)?;
        if eat(&mut i, b':') {
            f[5] = digits(&mut i, 2)?;
            if eat(&mut i, b'.') || eat(&mut i, b',') {
                let s = i;
                let mut k = 100.0;
                while let Some(d) = b.get(i).filter(|c| c.is_ascii_digit()) {
                    f[6] += libm::trunc((d - 48) as f64 * k);
                    k /= 10.0;
                    i += 1;
                }
                if s == i {
                    return None;
                }
            }
        }
        if eat(&mut i, b'Z') || eat(&mut i, b'z') {
            zone = Some(0.0);
        } else if matches!(b.get(i), Some(b'+' | b'-')) {
            let neg = b[i] == b'-';
            i += 1;
            let h = digits(&mut i, 2)?;
            eat(&mut i, b':');
            let m = digits(&mut i, 2)?;
            zone = Some((h * 60.0 + m) * if neg { -1.0 } else { 1.0 });
        } else {
            zone = Some(f64::NAN);
        }
    }
    let last = day_from(f[0] as i64, f[1] as i64 + 1) - day_from(f[0] as i64, f[1] as i64);
    let ok = i == b.len()
        && (0.0..12.0).contains(&f[1])
        && f[2] >= 1.0
        && f[2] <= last as f64
        && f[4] < 60.0
        && f[5] < 60.0
        && (f[3] < 24.0 || f[3] == 24.0 && f[4] + f[5] + f[6] == 0.0);
    if !ok {
        return None;
    }
    let t = join(&f);
    Some(match zone {
        Some(z) if z.is_nan() => vm.utc(t),
        Some(z) => t - z * 60_000.0,
        None => t,
    })
}

/// "Mar 1, 2024 10:00", "1 March 2024", "3/1/2024", "Fri Mar 01 2024 … GMT+0300 (…)"
fn parse_loose(vm: &Vm, s: &str) -> Option<f64> {
    let mut words: Vec<String> = Vec::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth > 0 => {}
            c if c.is_ascii_alphanumeric() || matches!(c, ':' | '+' | '.') => {
                let split = words.last().and_then(|w| w.chars().last()).is_some_and(|l| l.is_ascii_alphabetic() != c.is_ascii_alphabetic() && c != ':' && c != '.' || c == '+');
                match words.last_mut() {
                    Some(w) if !w.is_empty() && !split => w.push(c),
                    _ => words.push(c.into()),
                }
            }
            '-' if words.last().is_some_and(|w| w.contains(':') || matches!(w.to_ascii_uppercase().as_str(), "GMT" | "UTC")) => words.push("-".into()),
            _ => words.push(String::new()),
        }
    }
    let mut f = [f64::NAN, f64::NAN, f64::NAN, 0.0, 0.0, 0.0, 0.0, 0.0];
    let mut nums: Vec<(f64, usize)> = Vec::new();
    let mut zone = None;
    let mut time = false;
    for w in words.iter().filter(|w| !w.is_empty()) {
        let u = w.to_ascii_lowercase();
        if let Some(z) = u.strip_prefix(['+', '-']) {
            let d: String = z.chars().filter(char::is_ascii_digit).collect();
            let n: f64 = d.parse().ok()?;
            let m = if d.len() <= 2 { n * 60.0 } else { libm::floor(n / 100.0) * 60.0 + n % 100.0 };
            zone = Some(if u.starts_with('-') { -m } else { m });
        } else if u.contains(':') {
            for (i, p) in u.split(':').enumerate() {
                let x: f64 = p.parse().ok()?;
                *f.get_mut(3 + i).filter(|_| i < 3)? = libm::trunc(x);
                if i == 2 {
                    f[6] = libm::trunc((x - libm::trunc(x)) * 1000.0 + 1e-6);
                }
            }
            time = true;
        } else if u.as_bytes()[0].is_ascii_digit() {
            nums.push((u.trim_end_matches('.').parse().ok()?, w.len()));
        } else {
            match &*u {
                "am" if time && f[3] == 12.0 => f[3] = 0.0,
                "pm" if time && f[3] < 12.0 => f[3] += 12.0,
                "am" | "pm" | "t" | "th" | "st" | "nd" | "rd" | "of" | "at" => {}
                "gmt" | "utc" | "z" | "ut" => zone = zone.or(Some(0.0)),
                "est" => zone = Some(-300.0),
                "edt" | "cst" if u == "edt" => zone = Some(-240.0),
                "cst" => zone = Some(-360.0),
                "cdt" => zone = Some(-300.0),
                "mst" => zone = Some(-420.0),
                "mdt" => zone = Some(-360.0),
                "pst" => zone = Some(-480.0),
                "pdt" => zone = Some(-420.0),
                u if u.len() >= 3 => match MONTHS.iter().position(|m| u.starts_with(&m.to_ascii_lowercase())) {
                    Some(m) => f[1] = m as f64,
                    None if DAYS.iter().any(|d| u.starts_with(&d.to_ascii_lowercase())) => {}
                    None => return None,
                },
                _ => return None,
            }
        }
    }
    let mut it = nums.into_iter();
    if f[1].is_nan() {
        let a = it.next()?;
        let b = it.next()?;
        let c = it.next()?;
        // yıl/ay/gün ya da ay/gün/yıl
        let (y, m, d) = if a.1 >= 3 { (a, b, c) } else { (c, a, b) };
        (f[0], f[1], f[2]) = (y.0, m.0 - 1.0, d.0);
    } else {
        let a = it.next()?;
        match it.next() {
            Some(b) if a.1 >= 3 => (f[0], f[2]) = (a.0, b.0),
            Some(b) => (f[2], f[0]) = (a.0, b.0),
            None if a.1 >= 3 => (f[0], f[2]) = (a.0, 1.0),
            None => (f[0], f[2]) = (2001.0, a.0),
        }
    }
    if f[0] < 50.0 {
        f[0] += 2000.0;
    } else if f[0] < 100.0 {
        f[0] += 1900.0;
    }
    if !(0.0..12.0).contains(&f[1]) || !(1.0..32.0).contains(&f[2]) || f[3] > 24.0 || f[4] > 59.0 || f[5] > 59.0 {
        return None;
    }
    let t = join(&f);
    Some(match zone {
        Some(z) => t - z * 60_000.0,
        None => vm.utc(t),
    })
}

fn fields(vm: &mut Vm, a: &Args) -> Res<f64> {
    let mut f = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    for (i, v) in a.args.iter().take(7).enumerate() {
        f[i] = vm.to_num(v)?;
    }
    let y = libm::trunc(f[0]);
    if (0.0..=99.0).contains(&y) {
        f[0] = 1900.0 + y;
    }
    Ok(join(&f))
}

fn setter(vm: &mut Vm, a: &Args, first: usize, count: usize, utc: bool) -> Res<Value> {
    let t = vm.date_of(&a.this)?;
    let mut vals = [f64::NAN; 4];
    let n = a.args.len().clamp(1, count);
    for (i, v) in vals.iter_mut().enumerate().take(n) {
        *v = vm.to_num(&a.get(i))?;
    }
    let base = if t.is_nan() && first == 0 {
        0.0
    } else if utc || t.is_nan() {
        t
    } else {
        vm.local(t)
    };
    let mut r = f64::NAN;
    if !base.is_nan() {
        let mut f = split(base);
        f[first..first + n].copy_from_slice(&vals[..n]);
        r = join(&f);
        r = clip(if utc { r } else { vm.utc(r) });
    }
    if let Value::Obj(o) = a.this {
        vm.heap.get_mut(o).kind = Kind::Date(r);
    }
    Ok(Value::Num(r))
}

pub fn install(vm: &mut Vm) {
    let p = vm.plain();
    vm.p.date = p;
    let c = vm.class("Date", 7, p, |vm, a| {
        if !a.is_new() {
            let t = libm::floor(vm.host.now());
            let f = split(vm.local(t));
            return Ok(format!("{} {}", date_part(&f), time_part(vm, t, &f)).as_str().into());
        }
        let t = match a.args.len() {
            0 => libm::floor(vm.host.now()),
            1 => {
                let v = a.get(0);
                if let Ok(t) = vm.date_of(&v) {
                    t
                } else {
                    match vm.to_primitive(&v, 0)? {
                        Value::Str(s) => parse(vm, &format!("{s}")),
                        v => clip(vm.to_num(&v)?),
                    }
                }
            }
            _ => {
                let t = fields(vm, a)?;
                clip(vm.utc(t))
            }
        };
        let p = vm.proto_from(&a.new_target, vm.p.date)?;
        Ok(vm.add(p, Kind::Date(t)).into())
    });
    vm.method(c, "now", 0, |vm, _| Ok(Value::Num(libm::floor(vm.host.now()))));
    vm.method(c, "parse", 1, |vm, a| {
        let s = vm.to_str(&a.get(0))?;
        Ok(Value::Num(parse(vm, &format!("{s}"))))
    });
    vm.method(c, "UTC", 7, |vm, a| Ok(Value::Num(clip(fields(vm, a)?))));

    macro_rules! parts {
        ($($n:literal $i:literal)*) => {
            $(vm.method(p, concat!("get", $n), 0, |vm, a| {
                let t = vm.date_of(&a.this)?;
                Ok(Value::Num(if t.is_nan() { t } else { split(vm.local(t))[$i] }))
            });
            vm.method(p, concat!("getUTC", $n), 0, |vm, a| {
                let t = vm.date_of(&a.this)?;
                Ok(Value::Num(if t.is_nan() { t } else { split(t)[$i] }))
            });)*
        };
    }
    parts!("FullYear" 0 "Month" 1 "Date" 2 "Hours" 3 "Minutes" 4 "Seconds" 5 "Milliseconds" 6 "Day" 7);
    macro_rules! set {
        ($($n:literal $i:literal $c:literal)*) => {
            $(vm.method(p, concat!("set", $n), $c, |vm, a| setter(vm, a, $i, $c, false));
            vm.method(p, concat!("setUTC", $n), $c, |vm, a| setter(vm, a, $i, $c, true));)*
        };
    }
    set!("FullYear" 0 3 "Month" 1 2 "Date" 2 1 "Hours" 3 4 "Minutes" 4 3 "Seconds" 5 2 "Milliseconds" 6 1);
    for n in ["getTime", "valueOf"] {
        vm.method(p, n, 0, |vm, a| vm.date_of(&a.this).map(Value::Num));
    }
    vm.method(p, "setTime", 1, |vm, a| {
        vm.date_of(&a.this)?;
        let t = clip(vm.to_num(&a.get(0))?);
        if let Value::Obj(o) = a.this {
            vm.heap.get_mut(o).kind = Kind::Date(t);
        }
        Ok(Value::Num(t))
    });
    vm.method(p, "getTimezoneOffset", 0, |vm, a| {
        let t = vm.date_of(&a.this)?;
        Ok(Value::Num(if t.is_nan() { t } else { 0.0 - vm.host.offset(t) }))
    });
    vm.method(p, "getYear", 0, |vm, a| {
        let t = vm.date_of(&a.this)?;
        Ok(Value::Num(if t.is_nan() { t } else { split(vm.local(t))[0] - 1900.0 }))
    });
    vm.method(p, "setYear", 1, |vm, a| {
        let t = vm.date_of(&a.this)?;
        let y = vm.to_num(&a.get(0))?;
        let mut f = split(if t.is_nan() { 0.0 } else { vm.local(t) });
        let i = libm::trunc(y);
        f[0] = if (0.0..=99.0).contains(&i) { i + 1900.0 } else { y };
        let r = clip(vm.utc(join(&f)));
        if let Value::Obj(o) = a.this {
            vm.heap.get_mut(o).kind = Kind::Date(r);
        }
        Ok(Value::Num(r))
    });
    vm.method(p, "toString", 0, |vm, a| show(vm, a, 0));
    vm.method(p, "toDateString", 0, |vm, a| show(vm, a, 1));
    vm.method(p, "toTimeString", 0, |vm, a| show(vm, a, 2));
    vm.method(p, "toISOString", 0, |vm, a| {
        let t = vm.date_of(&a.this)?;
        if t.is_nan() {
            return Err(vm.range_error("invalid time value"));
        }
        Ok(iso(t).as_str().into())
    });
    let f = vm.method(p, "toUTCString", 0, |vm, a| {
        let t = vm.date_of(&a.this)?;
        if t.is_nan() {
            return Ok("Invalid Date".into());
        }
        let f = split(t);
        Ok(format!("{}, {:02} {} {} {:02}:{:02}:{:02} GMT", DAYS[f[7] as usize], f[2] as i64, MONTHS[f[1] as usize], year(f[0]), f[3] as i64, f[4] as i64, f[5] as i64)
            .as_str()
            .into())
    });
    vm.def_hidden(p, "toGMTString", f);
    vm.method(p, "toJSON", 1, |vm, a| {
        let o = vm.to_object(&a.this)?;
        if matches!(vm.to_primitive(&o.into(), 2)?, Value::Num(x) if !x.is_finite()) {
            return Ok(Value::Null);
        }
        let f = vm.get_name(o, "toISOString")?;
        vm.call(&f, o.into(), &[])
    });
    let f = vm.native_fn("[Symbol.toPrimitive]", 1, false, Value::Undefined, |vm, a| {
        let o = vm.need_obj(&a.this, "Date.prototype[Symbol.toPrimitive] receiver")?;
        let order = match a.get(0) {
            Value::Str(s) if s.eq_str("string") || s.eq_str("default") => ["toString", "valueOf"],
            Value::Str(s) if s.eq_str("number") => ["valueOf", "toString"],
            _ => return Err(vm.type_error("invalid hint")),
        };
        for n in order {
            let f = vm.get_name(o, n)?;
            if vm.callable(&f) {
                let v = vm.call(&f, o.into(), &[])?;
                if v.obj().is_none() {
                    return Ok(v);
                }
            }
        }
        Err(vm.type_error("cannot convert object to primitive value"))
    });
    vm.def(p, Key::sym(SYM_TO_PRIMITIVE), f.into(), C);
}
