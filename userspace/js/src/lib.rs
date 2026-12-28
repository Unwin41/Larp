//! Larp'ın JavaScript motoru.
//!
//! Kaynak metin sırayla sözcüklere ([`lexer`]), ağaca ([`parser`], [`ast`]) ve
//! bayt koduna ([`compiler`]) çevrilir; yığın tabanlı bir sanal makine ([`vm`])
//! çalıştırır. Nesneler işaretle-süpür çöp toplayıcılı bir havuzdadır
//! ([`heap`]). Yerleşik kitaplık [`builtins`], `prelude.js` ve `intl.js`tedir.
//!
//! Dil: ES2015 ve sonrasının yaygın bölümü (sınıflar, üreteçler, async/await,
//! modüller, vekil nesneler, düzenli ifadeler…). Doğrudan `eval`in yerel
//! kapsamı ve BigInt yoktur. Uyum test262 ile ölçülür.
//!
//! Yalnızca `core`/`alloc` kullanır; ana makinede de derlenip sınanır.

#![no_std]

extern crate alloc;

pub mod ast;
pub mod builtins;
pub mod compiler;
mod convert;
pub mod heap;
pub mod lexer;
pub mod num;
mod object;
pub mod parser;
pub mod regexp;
pub mod str;
mod unicode;
pub mod vm;

pub use heap::{Heap, Key, Kind, Marker, Obj, Value};
pub use str::JsStr;
pub use vm::{Args, Host, Res, Vm};
