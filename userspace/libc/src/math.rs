//! math.h: libm (musl'un Rust taşıması) üzerinde ince sarmalayıcılar.
//! `long double` sürümleri C tarafında `double`'a dönüştürülerek yapılır.

use core::ffi::{c_char, c_int, c_long, c_longlong};

macro_rules! one {
    ($($d:ident $f:ident;)*) => {$(
        #[unsafe(no_mangle)]
        pub extern "C" fn $d(x: f64) -> f64 { libm::$d(x) }
        #[unsafe(no_mangle)]
        pub extern "C" fn $f(x: f32) -> f32 { libm::$f(x) }
    )*};
}
macro_rules! two {
    ($($d:ident $f:ident;)*) => {$(
        #[unsafe(no_mangle)]
        pub extern "C" fn $d(x: f64, y: f64) -> f64 { libm::$d(x, y) }
        #[unsafe(no_mangle)]
        pub extern "C" fn $f(x: f32, y: f32) -> f32 { libm::$f(x, y) }
    )*};
}

one! {
    acos acosf;
    asin asinf;
    atan atanf;
    cos cosf;
    sin sinf;
    tan tanf;
    acosh acoshf;
    asinh asinhf;
    atanh atanhf;
    cosh coshf;
    sinh sinhf;
    tanh tanhf;
    exp expf;
    exp2 exp2f;
    expm1 expm1f;
    log logf;
    log10 log10f;
    log1p log1pf;
    log2 log2f;
    cbrt cbrtf;
    sqrt sqrtf;
    fabs fabsf;
    ceil ceilf;
    floor floorf;
    round roundf;
    trunc truncf;
    rint rintf;
    erf erff;
    erfc erfcf;
    tgamma tgammaf;
    lgamma lgammaf;
}
two! {
    atan2 atan2f;
    pow powf;
    fmod fmodf;
    remainder remainderf;
    hypot hypotf;
    copysign copysignf;
    fdim fdimf;
    fmax fmaxf;
    fmin fminf;
    nextafter nextafterf;
}

#[unsafe(no_mangle)]
pub extern "C" fn nearbyint(x: f64) -> f64 {
    libm::rint(x)
}
#[unsafe(no_mangle)]
pub extern "C" fn nearbyintf(x: f32) -> f32 {
    libm::rintf(x)
}
#[unsafe(no_mangle)]
pub extern "C" fn logb(x: f64) -> f64 {
    if x == 0.0 {
        return -f64::INFINITY;
    }
    if !x.is_finite() {
        return x * x;
    }
    libm::ilogb(x) as f64
}
#[unsafe(no_mangle)]
pub extern "C" fn logbf(x: f32) -> f32 {
    logb(x as f64) as f32
}
#[unsafe(no_mangle)]
pub extern "C" fn fma(x: f64, y: f64, z: f64) -> f64 {
    libm::fma(x, y, z)
}
#[unsafe(no_mangle)]
pub extern "C" fn fmaf(x: f32, y: f32, z: f32) -> f32 {
    libm::fmaf(x, y, z)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn frexp(x: f64, e: *mut c_int) -> f64 {
    let (m, ex) = libm::frexp(x);
    unsafe { *e = ex };
    m
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn frexpf(x: f32, e: *mut c_int) -> f32 {
    let (m, ex) = libm::frexpf(x);
    unsafe { *e = ex };
    m
}
#[unsafe(no_mangle)]
pub extern "C" fn ldexp(x: f64, e: c_int) -> f64 {
    libm::ldexp(x, e)
}
#[unsafe(no_mangle)]
pub extern "C" fn ldexpf(x: f32, e: c_int) -> f32 {
    libm::ldexpf(x, e)
}
#[unsafe(no_mangle)]
pub extern "C" fn scalbn(x: f64, e: c_int) -> f64 {
    libm::scalbn(x, e)
}
#[unsafe(no_mangle)]
pub extern "C" fn scalbnf(x: f32, e: c_int) -> f32 {
    libm::scalbnf(x, e)
}
#[unsafe(no_mangle)]
pub extern "C" fn scalbln(x: f64, e: c_long) -> f64 {
    libm::scalbn(x, e.clamp(c_int::MIN as c_long, c_int::MAX as c_long) as c_int)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn modf(x: f64, ip: *mut f64) -> f64 {
    let (f, i) = libm::modf(x);
    unsafe { *ip = i };
    f
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn modff(x: f32, ip: *mut f32) -> f32 {
    let (f, i) = libm::modff(x);
    unsafe { *ip = i };
    f
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn remquo(x: f64, y: f64, q: *mut c_int) -> f64 {
    let (r, qq) = libm::remquo(x, y);
    unsafe { *q = qq };
    r
}
#[unsafe(no_mangle)]
pub extern "C" fn ilogb(x: f64) -> c_int {
    libm::ilogb(x)
}
#[unsafe(no_mangle)]
pub extern "C" fn ilogbf(x: f32) -> c_int {
    libm::ilogbf(x)
}
#[unsafe(no_mangle)]
pub extern "C" fn lround(x: f64) -> c_long {
    libm::round(x) as c_long
}
#[unsafe(no_mangle)]
pub extern "C" fn lroundf(x: f32) -> c_long {
    libm::roundf(x) as c_long
}
#[unsafe(no_mangle)]
pub extern "C" fn llround(x: f64) -> c_longlong {
    libm::round(x) as c_longlong
}
#[unsafe(no_mangle)]
pub extern "C" fn lrint(x: f64) -> c_long {
    libm::rint(x) as c_long
}
#[unsafe(no_mangle)]
pub extern "C" fn llrint(x: f64) -> c_longlong {
    libm::rint(x) as c_longlong
}
#[unsafe(no_mangle)]
pub extern "C" fn nan(_tag: *const c_char) -> f64 {
    f64::NAN
}
#[unsafe(no_mangle)]
pub extern "C" fn nanf(_tag: *const c_char) -> f32 {
    f32::NAN
}
#[unsafe(no_mangle)]
pub extern "C" fn j0(x: f64) -> f64 {
    libm::j0(x)
}
#[unsafe(no_mangle)]
pub extern "C" fn j1(x: f64) -> f64 {
    libm::j1(x)
}
#[unsafe(no_mangle)]
pub extern "C" fn y0(x: f64) -> f64 {
    libm::y0(x)
}
#[unsafe(no_mangle)]
pub extern "C" fn y1(x: f64) -> f64 {
    libm::y1(x)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sincos(x: f64, s: *mut f64, c: *mut f64) {
    let (a, b) = libm::sincos(x);
    unsafe {
        *s = a;
        *c = b;
    }
}

const FP_NAN: c_int = 0;
const FP_INFINITE: c_int = 1;
const FP_ZERO: c_int = 2;
const FP_SUBNORMAL: c_int = 3;
const FP_NORMAL: c_int = 4;

#[unsafe(no_mangle)]
pub extern "C" fn __fpclassify(x: f64) -> c_int {
    use core::num::FpCategory::*;
    match x.classify() {
        Nan => FP_NAN,
        Infinite => FP_INFINITE,
        Zero => FP_ZERO,
        Subnormal => FP_SUBNORMAL,
        Normal => FP_NORMAL,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __fpclassifyf(x: f32) -> c_int {
    use core::num::FpCategory::*;
    match x.classify() {
        Nan => FP_NAN,
        Infinite => FP_INFINITE,
        Zero => FP_ZERO,
        Subnormal => FP_SUBNORMAL,
        Normal => FP_NORMAL,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __signbit(x: f64) -> c_int {
    x.is_sign_negative() as c_int
}
#[unsafe(no_mangle)]
pub extern "C" fn __signbitf(x: f32) -> c_int {
    x.is_sign_negative() as c_int
}
