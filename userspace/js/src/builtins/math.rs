//! Math.

use crate::heap::*;
use crate::vm::*;

pub fn install(vm: &mut Vm, _: Obj) {
    let m = vm.plain();
    vm.expose("Math", m);
    vm.tag(m, "Math");
    use core::f64::consts as c;
    for (n, x) in
        [("E", c::E), ("LN10", c::LN_10), ("LN2", c::LN_2), ("LOG10E", c::LOG10_E), ("LOG2E", c::LOG2_E), ("PI", c::PI), ("SQRT1_2", c::FRAC_1_SQRT_2), ("SQRT2", c::SQRT_2)]
    {
        vm.constant(m, n, x);
    }
    macro_rules! one {
        ($($n:literal $f:expr;)*) => {
            $(vm.method(m, $n, 1, |vm, a| {
                let f: fn(f64) -> f64 = $f;
                Ok(Value::Num(f(vm.to_num(&a.get(0))?)))
            });)*
        };
    }
    one! {
        "abs" f64::abs;
        "acos" libm::acos;
        "acosh" libm::acosh;
        "asin" libm::asin;
        "asinh" |x| if x == 0.0 || x.is_infinite() { x } else { libm::asinh(x) };
        "atan" libm::atan;
        "atanh" libm::atanh;
        "cbrt" libm::cbrt;
        "ceil" libm::ceil;
        "clz32" |x| (crate::num::to_int32(x) as u32).leading_zeros() as f64;
        "cos" libm::cos;
        "cosh" libm::cosh;
        "exp" libm::exp;
        "expm1" libm::expm1;
        "floor" libm::floor;
        "fround" |x| x as f32 as f64;
        "log" libm::log;
        "log10" libm::log10;
        "log1p" libm::log1p;
        "log2" libm::log2;
        // Yarımlar artı sonsuza doğru yuvarlanır, eksi sıfır korunur
        "round" |x| {
            let f = libm::floor(x);
            let r = if x - f >= 0.5 { f + 1.0 } else { f };
            if r == 0.0 && x.is_sign_negative() { -0.0 } else { r }
        };
        "sign" |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { x };
        "sin" libm::sin;
        "sinh" libm::sinh;
        "sqrt" libm::sqrt;
        "tan" libm::tan;
        "tanh" libm::tanh;
        "trunc" libm::trunc;
    }
    vm.method(m, "atan2", 2, |vm, a| {
        let y = vm.to_num(&a.get(0))?;
        Ok(Value::Num(libm::atan2(y, vm.to_num(&a.get(1))?)))
    });
    vm.method(m, "pow", 2, |vm, a| {
        let x = vm.to_num(&a.get(0))?;
        Ok(Value::Num(crate::convert::pow(x, vm.to_num(&a.get(1))?)))
    });
    vm.method(m, "imul", 2, |vm, a| {
        let x = vm.to_i32(&a.get(0))?;
        Ok(Value::Num(x.wrapping_mul(vm.to_i32(&a.get(1))?) as f64))
    });
    vm.method(m, "max", 2, |vm, a| fold(vm, a, f64::NEG_INFINITY, |m, x| x > m || x == 0.0 && m == 0.0 && !x.is_sign_negative()));
    vm.method(m, "min", 2, |vm, a| fold(vm, a, f64::INFINITY, |m, x| x < m || x == 0.0 && m == 0.0 && x.is_sign_negative()));
    vm.method(m, "hypot", 2, |vm, a| {
        let mut l = alloc::vec::Vec::new();
        for v in &a.args {
            l.push(vm.to_num(v)?.abs());
        }
        if l.iter().any(|x| x.is_infinite()) {
            return Ok(Value::Num(f64::INFINITY));
        }
        let m = l.iter().fold(0.0, |m: f64, &x| if x > m || x.is_nan() { x } else { m });
        if m == 0.0 || m.is_nan() || l.iter().any(|x| x.is_nan()) {
            return Ok(Value::Num(if m == 0.0 { 0.0 } else { f64::NAN }));
        }
        // Yuvarlama hataları toplanmasın (Kahan)
        let (mut sum, mut c) = (0.0, 0.0);
        for x in l {
            let y = (x / m) * (x / m) - c;
            let t = sum + y;
            c = (t - sum) - y;
            sum = t;
        }
        Ok(Value::Num(libm::sqrt(sum) * m))
    });
    vm.method(m, "random", 0, |vm, _| Ok(Value::Num(vm.host.random())));
}

fn fold(vm: &mut Vm, a: &Args, start: f64, better: fn(f64, f64) -> bool) -> Res<Value> {
    let mut m = start;
    let mut nan = false;
    for v in &a.args {
        let x = vm.to_num(v)?;
        nan |= x.is_nan();
        if better(m, x) {
            m = x;
        }
    }
    Ok(Value::Num(if nan { f64::NAN } else { m }))
}
