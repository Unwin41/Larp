//! Larp C kütüphanesi: Rust tarafı.
//!
//! C programları için `libc.a` iki parçadan oluşur: buradaki Rust kodu
//! (bellek ayırma, sistem çağrıları, sayı dönüşümleri, matematik, süreçler,
//! sinyaller) ve `csrc/` altındaki C kodu (stdio, printf/scanf, dizgi
//! işlevleri, zaman biçimlendirme). Program `liblarp`'ın `_start`'ı ile başlar;
//! `__larp_main` C `main`'ini argv/envp dizileriyle çağırır.

#![no_std]
#![allow(clippy::missing_safety_doc)]

extern crate alloc;

use larp as _;

pub mod dir;
pub mod malloc;
pub mod math;
pub mod num;
pub mod pencere;
pub mod posix;
pub mod signal;
pub mod spawn;
pub mod start;
pub mod util;
