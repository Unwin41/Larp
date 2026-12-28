//! Tür dönüşümleri ve işleçler.

use alloc::boxed::Box;
use core::cmp::Ordering;

use crate::ast::Bin;
use crate::heap::*;
use crate::lexer::a;
use crate::num;
use crate::str::JsStr;
use crate::vm::{Res, SYM_HAS_INSTANCE, SYM_TO_PRIMITIVE, Vm};

impl Vm {
    /// `hint`: 0 öntanımlı, 1 dize, 2 sayı
    pub fn to_primitive(&mut self, v: &Value, hint: u8) -> Res<Value> {
        let Value::Obj(o) = v else {
            return Ok(v.clone());
        };
        if let Some(f) = self.method_of(v, Key::sym(SYM_TO_PRIMITIVE))? {
            let h = ["default", "string", "number"][hint as usize];
            let r = self.call(&f, v.clone(), &[h.into()])?;
            return if r.obj().is_some() { Err(self.type_error("cannot convert object to primitive value")) } else { Ok(r) };
        }
        let order = if hint == 1 { [a::TO_STRING, a::VALUE_OF] } else { [a::VALUE_OF, a::TO_STRING] };
        for n in order {
            let f = self.get(*o, Key::atom(n))?;
            if self.callable(&f) {
                let r = self.call(&f, v.clone(), &[])?;
                if r.obj().is_none() {
                    return Ok(r);
                }
            }
        }
        Err(self.type_error("cannot convert object to primitive value"))
    }

    pub fn to_num(&mut self, v: &Value) -> Res<f64> {
        Ok(match v {
            Value::Num(x) => *x,
            Value::Undefined => f64::NAN,
            Value::Null => 0.0,
            Value::Bool(b) => *b as u8 as f64,
            Value::Str(s) => num::parse(s),
            Value::Sym(_) => {
                return Err(self.type_error("cannot convert a Symbol value to a number"));
            }
            Value::Obj(_) => {
                let p = self.to_primitive(v, 2)?;
                return self.to_num(&p);
            }
            _ => f64::NAN,
        })
    }

    pub fn to_i32(&mut self, v: &Value) -> Res<i32> {
        Ok(num::to_int32(self.to_num(v)?))
    }

    /// Tamsayıya (sonsuz olabilir)
    pub fn to_integer(&mut self, v: &Value) -> Res<f64> {
        let x = self.to_num(v)?;
        Ok(if x.is_nan() { 0.0 } else { libm::trunc(x) + 0.0 })
    }

    pub fn to_length(&mut self, v: &Value) -> Res<usize> {
        Ok(self.to_integer(v)?.clamp(0.0, 9007199254740991.0) as usize)
    }

    /// `slice` benzeri göreli sıra: eksi sondan sayar
    pub fn to_relative(&mut self, v: &Value, len: usize, default: usize) -> Res<usize> {
        if v.is_undefined() {
            return Ok(default);
        }
        let x = self.to_integer(v)?;
        Ok(if x < 0.0 { (len as f64 + x).max(0.0) } else { x.min(len as f64) } as usize)
    }

    pub fn to_str(&mut self, v: &Value) -> Res<JsStr> {
        Ok(match v {
            Value::Str(s) => s.clone(),
            Value::Num(x) => {
                // Küçük tamsayılar önbellekten
                if *x >= 0.0 && *x < 256.0 && *x == *x as u8 as f64 {
                    let i = *x as usize;
                    if self.small.len() <= i {
                        for j in self.small.len()..256 {
                            self.small.push(num::to_js(j as f64));
                        }
                    }
                    return Ok(self.small[i].clone());
                }
                num::to_js(*x)
            }
            Value::Undefined => self.names.get(a::UNDEFINED).clone(),
            Value::Null => self.names.get(a::NULL).clone(),
            Value::Bool(b) => self.names.get(if *b { a::TRUE } else { a::FALSE }).clone(),
            Value::Sym(_) => {
                return Err(self.type_error("cannot convert a Symbol value to a string"));
            }
            Value::Obj(_) => {
                let p = self.to_primitive(v, 1)?;
                return self.to_str(&p);
            }
            _ => JsStr::empty(),
        })
    }

    pub fn to_object(&mut self, v: &Value) -> Res<Obj> {
        let p = match v {
            Value::Obj(o) => return Ok(*o),
            Value::Str(_) => self.p.string,
            Value::Num(_) => self.p.number,
            Value::Bool(_) => self.p.boolean,
            Value::Sym(_) => self.p.symbol,
            _ => return Err(self.type_error("cannot convert undefined or null to object")),
        };
        Ok(self.add(p, Kind::Wrap(v.clone())))
    }

    pub fn callable(&self, v: &Value) -> bool {
        let Value::Obj(o) = v else { return false };
        matches!(self.heap.get(*o).kind, Kind::Function(_) | Kind::Native { .. } | Kind::Bound { .. } | Kind::Proxy(_, true, _))
    }

    pub fn constructor(&self, v: &Value) -> bool {
        let Value::Obj(o) = v else { return false };
        match &self.heap.get(*o).kind {
            Kind::Function(c) => c.code.ctor != crate::compiler::Ctor::No,
            Kind::Native { ctor, .. } => *ctor,
            Kind::Bound { target, .. } => self.constructor(&Value::Obj(*target)),
            Kind::Proxy(_, _, c) => *c,
            _ => false,
        }
    }

    pub fn type_of(&self, v: &Value) -> &'static str {
        match v {
            Value::Undefined => "undefined",
            Value::Bool(_) => "boolean",
            Value::Num(_) => "number",
            Value::Str(_) => "string",
            Value::Sym(_) => "symbol",
            v if self.callable(v) => "function",
            _ => "object",
        }
    }

    pub fn loose_eq(&mut self, x: &Value, y: &Value) -> Res<bool> {
        Ok(match (x, y) {
            (Value::Undefined | Value::Null, Value::Undefined | Value::Null) => true,
            (Value::Undefined | Value::Null, _) | (_, Value::Undefined | Value::Null) => false,
            (Value::Obj(_), Value::Obj(_))
            | (Value::Str(_), Value::Str(_))
            | (Value::Num(_), Value::Num(_))
            | (Value::Sym(_), Value::Sym(_))
            | (Value::Bool(_), Value::Bool(_)) => x.strict_eq(y),
            (Value::Obj(_), _) => {
                let p = self.to_primitive(x, 0)?;
                self.loose_eq(&p, y)?
            }
            (_, Value::Obj(_)) => {
                let p = self.to_primitive(y, 0)?;
                self.loose_eq(x, &p)?
            }
            (Value::Sym(_), _) | (_, Value::Sym(_)) => false,
            _ => self.to_num(x)? == self.to_num(y)?,
        })
    }

    /// `x < y`; NaN varsa `None`
    fn less(&mut self, x: &Value, y: &Value, left_first: bool) -> Res<Option<Ordering>> {
        if let (Value::Num(x), Value::Num(y)) = (x, y) {
            return Ok(x.partial_cmp(y));
        }
        let (x, y) = if left_first {
            let x = self.to_primitive(x, 2)?;
            (x, self.to_primitive(y, 2)?)
        } else {
            let y = self.to_primitive(y, 2)?;
            (self.to_primitive(x, 2)?, y)
        };
        if let (Value::Str(x), Value::Str(y)) = (&x, &y) {
            return Ok(Some(x.cmp(y)));
        }
        let x = self.to_num(&x)?;
        Ok(x.partial_cmp(&self.to_num(&y)?))
    }

    pub fn instance_of(&mut self, v: &Value, f: &Value) -> Res<bool> {
        if f.obj().is_none() {
            return Err(self.type_error("right-hand side of 'instanceof' is not an object"));
        }
        let h = self.method_of(f, Key::sym(SYM_HAS_INSTANCE))?;
        match h {
            Some(Value::Obj(h)) if h == self.p.has_instance => {}
            Some(h) => return Ok(self.call(&h, f.clone(), core::slice::from_ref(v))?.truthy()),
            None => {}
        }
        if !self.callable(f) {
            return Err(self.type_error("right-hand side of 'instanceof' is not callable"));
        }
        self.has_instance(f, v)
    }

    pub fn has_instance(&mut self, f: &Value, v: &Value) -> Res<bool> {
        let Value::Obj(fo) = f else { return Ok(false) };
        if !self.callable(f) {
            return Ok(false);
        }
        if let Kind::Bound { target, .. } = &self.heap.get(*fo).kind {
            let t = Value::Obj(*target);
            return self.instance_of(v, &t);
        }
        let Value::Obj(v) = v else { return Ok(false) };
        let Value::Obj(p) = self.get(*fo, Key::atom(a::PROTOTYPE))? else {
            return Err(self.type_error("function has non-object prototype in instanceof check"));
        };
        let mut c = self.get_proto(*v)?;
        while let Some(o) = c {
            if o == p {
                return Ok(true);
            }
            c = self.get_proto(o)?;
        }
        Ok(false)
    }

    pub fn binary(&mut self, op: Bin, x: Value, y: Value) -> Res<Value> {
        if let (Value::Num(x), Value::Num(y)) = (&x, &y)
            && !matches!(op, Bin::In | Bin::InstanceOf)
        {
            return Ok(arith(op, *x, *y));
        }
        Ok(match op {
            Bin::Add => {
                if let (Value::Str(x), Value::Str(y)) = (&x, &y) {
                    return self.concat(x, y).map(Value::Str);
                }
                let x = self.to_primitive(&x, 0)?;
                let y = self.to_primitive(&y, 0)?;
                if matches!(x, Value::Str(_)) || matches!(y, Value::Str(_)) {
                    let x = self.to_str(&x)?;
                    let y = self.to_str(&y)?;
                    return self.concat(&x, &y).map(Value::Str);
                }
                let x = self.to_num(&x)?;
                Value::Num(x + self.to_num(&y)?)
            }
            Bin::SEq => x.strict_eq(&y).into(),
            Bin::SNe => (!x.strict_eq(&y)).into(),
            Bin::Eq => self.loose_eq(&x, &y)?.into(),
            Bin::Ne => (!self.loose_eq(&x, &y)?).into(),
            Bin::Lt => (self.less(&x, &y, true)? == Some(Ordering::Less)).into(),
            Bin::Gt => (self.less(&x, &y, true)? == Some(Ordering::Greater)).into(),
            Bin::Le => matches!(self.less(&x, &y, true)?, Some(Ordering::Less | Ordering::Equal)).into(),
            Bin::Ge => matches!(self.less(&x, &y, true)?, Some(Ordering::Greater | Ordering::Equal)).into(),
            Bin::In => {
                let Value::Obj(o) = y else {
                    return Err(self.type_error("cannot use 'in' operator on a non-object"));
                };
                let k = self.key(&x)?;
                self.has(o, k)?.into()
            }
            Bin::InstanceOf => self.instance_of(&x, &y)?.into(),
            _ => {
                let x = self.to_num(&x)?;
                let y = self.to_num(&y)?;
                arith(op, x, y)
            }
        })
    }

    pub fn concat(&mut self, x: &JsStr, y: &JsStr) -> Res<JsStr> {
        if x.len() + y.len() > 1 << 28 {
            return Err(self.range_error("invalid string length"));
        }
        self.heap.fresh += if x.len() + y.len() < 48 { 64 + x.len() + y.len() } else { 96 };
        Ok(x.concat(y))
    }

    /// Hata nesnesi
    pub fn error(&mut self, proto: Obj, m: &str) -> Value {
        let o = self.add(proto, Kind::Error);
        self.def(o, Key::atom(a::MESSAGE), m.into(), HIDDEN);
        self.set_stack(o);
        o.into()
    }

    pub fn type_error(&mut self, m: &str) -> Value {
        self.error(self.p.type_error, m)
    }

    pub fn range_error(&mut self, m: &str) -> Value {
        self.error(self.p.range_error, m)
    }

    pub fn ref_error(&mut self, m: &str) -> Value {
        self.error(self.p.reference_error, m)
    }

    pub fn ref_error_uninit(&mut self, k: Key) -> Value {
        let m = alloc::format!("cannot access '{}' before initialization", self.key_text(k));
        self.ref_error(&m)
    }

    /// `{ value, done }`
    pub fn iter_result(&mut self, v: Value, done: bool) -> Value {
        let o = self.object();
        let p = &mut self.heap.get_mut(o).props;
        p.push(Key::atom(a::VALUE), v, ALL);
        p.push(Key::atom(a::DONE), done.into(), ALL);
        o.into()
    }

    pub fn regexp(&mut self, re: alloc::rc::Rc<crate::regexp::Regex>, src: JsStr, flags: JsStr) -> Obj {
        let o = self.add(self.p.regexp, Kind::RegExp(re, src, flags));
        self.heap.get_mut(o).props.push(Key::atom(a::LAST_INDEX), Value::Num(0.0), W);
        o
    }

    /// Tek sahipli kapanış nesnesi
    pub fn closure(&mut self, proto: Obj, c: Closure) -> Obj {
        self.heap.add(Object { proto: Some(proto), extensible: true, props: Props::default(), kind: Kind::Function(Box::new(c)), lazy: true })
    }
}

pub fn arith(op: Bin, x: f64, y: f64) -> Value {
    let i = num::to_int32;
    Value::Num(match op {
        Bin::Add => x + y,
        Bin::Sub => x - y,
        Bin::Mul => x * y,
        Bin::Div => x / y,
        Bin::Mod => {
            if y != 0.0 && x >= 0.0 && x <= 4294967295.0 && y > 0.0 && y <= 4294967295.0 && x == x as u32 as f64 && y == y as u32 as f64 && !x.is_sign_negative() {
                (x as u32 % y as u32) as f64
            } else {
                libm::fmod(x, y)
            }
        }
        Bin::Exp => pow(x, y),
        Bin::BitAnd => (i(x) & i(y)) as f64,
        Bin::BitOr => (i(x) | i(y)) as f64,
        Bin::BitXor => (i(x) ^ i(y)) as f64,
        Bin::Shl => i(x).wrapping_shl(i(y) as u32 & 31) as f64,
        Bin::Shr => (i(x) >> (i(y) as u32 & 31)) as f64,
        Bin::UShr => ((i(x) as u32) >> (i(y) as u32 & 31)) as f64,
        Bin::Eq | Bin::SEq => return (x == y).into(),
        Bin::Ne | Bin::SNe => return (x != y).into(),
        Bin::Lt => return (x < y).into(),
        Bin::Le => return (x <= y).into(),
        Bin::Gt => return (x > y).into(),
        Bin::Ge => return (x >= y).into(),
        Bin::In | Bin::InstanceOf => return Value::Bool(false),
    })
}

pub fn pow(x: f64, y: f64) -> f64 {
    if y.is_nan() || x.abs() == 1.0 && y.is_infinite() { f64::NAN } else { libm::pow(x, y) }
}
