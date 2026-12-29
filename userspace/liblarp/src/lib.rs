//! Larp kullanıcı programları için standart kütüphane.
//!
//! Programlar `#![no_std]` + `#![no_main]` ile yazılır ve [`main!`] makrosuyla
//! giriş noktasını bildirir:
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//! larp::main!(main);
//! fn main() -> i32 { larp::println!("Merhaba!"); 0 }
//! ```

#![no_std]

extern crate alloc;

pub mod allocator;
pub mod audio;
pub mod cli;
pub mod disk;
pub mod crypto;
pub mod brotli;
pub mod deflate;
pub mod prefix;
pub mod env;
pub mod fb;
pub mod fs;
pub mod git;
pub mod glob;
pub mod http;
pub mod io;
pub mod linediff;
pub mod local;
pub mod math;
pub mod mem;
pub mod net;
pub mod process;
pub mod regex;
pub mod signal;
pub mod sound;
pub mod sync;
pub mod sys;
pub mod system;
pub mod term;
pub mod thread;
pub mod time;
pub mod ssh;
pub mod sshnet;
pub mod tls;
pub mod tty;
pub mod users;
pub mod web;
pub mod webnet;
pub mod ws;

pub use alloc::{
    borrow::ToOwned, boxed::Box, format, string::String, string::ToString, vec, vec::Vec,
};
pub use core::format_args;
pub use larp_abi as abi;
pub use larp_abi::dil;

/// Sistem çağrısı hatası (errno).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub isize);

impl Error {
    pub fn code(self) -> isize {
        self.0
    }
    pub fn describe(self) -> &'static str {
        larp_abi::errno::describe(self.0)
    }
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.describe())
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// Programın giriş noktasını tanımlar. İşlev `fn() -> i32` olmalıdır.
#[macro_export]
macro_rules! main {
    ($f:path) => {
        #[unsafe(no_mangle)]
        fn __larp_main() -> i32 {
            $f()
        }
    };
}

unsafe extern "Rust" {
    fn __larp_main() -> i32;
}

/// Kernel'in atladığı gerçek giriş noktası: `rdi` = argc, `rsi` = (ptr, len) çiftleri.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".text._start")]
extern "C" fn _start(argc: usize, argv: *const [u64; 2], envc: usize, envp: *const [u64; 2]) -> ! {
    unsafe { env::init(argc, argv, envc, envp) };
    system::load_language();
    let code = unsafe { __larp_main() };
    io::flush();
    sys::exit(code)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    io::flush();
    let name = env::program_name();
    if dil::en() {
        let _ = io::write_fmt_to(2, format_args!("\x1b[1;31m{name}: panic: {info}\x1b[0m\n"));
    } else {
        let _ = io::write_fmt_to(2, format_args!("\x1b[1;31m{name}: panik: {info}\x1b[0m\n"));
    }
    sys::exit(101)
}
